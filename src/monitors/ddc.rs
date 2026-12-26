//! DDC/CI backend (Windows `dxva2` high-level monitor configuration API).
//!
//! Controls external monitors over DDC/CI: enumerate physical monitors with
//! `EnumDisplayMonitors` + `GetPhysicalMonitorsFromHMONITOR`, read the
//! capabilities string, and get/set VCP codes with
//! `GetVCPFeatureAndVCPFeatureReply` / `SetVCPFeature`.
//!
//! Every monitor is identified by its device path, the device interface name
//! Windows reports for it (for example `\\?\DISPLAY#CND60D2#5&249ec5&0&UID4352#{…}`).
//! The path doesn't depend on where the monitor is in a list, so it can be used to
//! remember settings for it. Monitors that don't answer DDC/CI are still listed,
//! flagged with [`MonitorInfo::silent`], so the app can dim them in software
//! instead of losing the screen.
//!
//! On other operating systems the backend is a stub that lists no monitors.

/// The real backend, talking to Windows.
#[cfg(windows)]
mod imp {
    use std::collections::HashMap;
    use std::fmt;
    use std::mem::{size_of, take};
    use std::ptr;
    use std::thread;
    use std::time::Duration;

    use windows::Win32::Devices::Display::{
        CapabilitiesRequestAndCapabilitiesReply, DestroyPhysicalMonitors,
        GetCapabilitiesStringLength, GetNumberOfPhysicalMonitorsFromHMONITOR,
        GetPhysicalMonitorsFromHMONITOR, GetVCPFeatureAndVCPFeatureReply, MC_VCP_CODE_TYPE,
        PHYSICAL_MONITOR, SetVCPFeature,
    };
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        DISPLAY_DEVICEW, EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR,
        MONITORINFOEXW,
    };
    use windows::core::{BOOL, PCWSTR};

    use crate::monitors::identity::EdidIdentity;
    use crate::monitors::{
        Backend, BackendKind, Error, MonitorId, MonitorInfo, Result, VcpCode, VcpValue,
        check_write, identity, vcp,
    };

    /// How many times a failed DDC/CI request is sent again before the monitor
    /// counts as silent.
    const MAX_RETRIES: u32 = 3;

    /// Pause before a failed DDC/CI request is sent again.
    const RETRY_DELAY: Duration = Duration::from_millis(50);

    /// Largest capabilities string accepted, in bytes. Real ones are a few
    /// hundred bytes long; anything longer means the monitor answered nonsense.
    const MAX_CAPS_LENGTH: usize = 8 * 1024;

    /// `EDD_GET_DEVICE_INTERFACE_NAME`: makes `EnumDisplayDevicesW` report the
    /// device interface path of a monitor.
    ///
    /// Same value as in the Windows header `wingdi.h`. It is declared here
    /// because the bindings only offer it with a feature
    /// (`Win32_UI_WindowsAndMessaging`) that nothing else needs.
    const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 1;

    /// The Windows API calls the backend is built on, one attempt each.
    ///
    /// [`Win32`] is the real implementation. Tests script their own, so the
    /// logic built on top of it (retries, write checks, handle lifetime) is
    /// tested without real monitors.
    trait Transport: Send {
        /// Opens every physical monitor attached to the desktop.
        fn open(&mut self) -> Result<Vec<DdcMonitor>>;

        /// Releases monitors, which makes their handles unusable.
        fn close(&mut self, monitors: &[DdcMonitor]);

        /// Reads a VCP feature from the monitor.
        fn get_vcp(&mut self, monitor: &DdcMonitor, code: VcpCode) -> Result<VcpValue>;

        /// Writes a VCP feature to the monitor.
        fn set_vcp(&mut self, monitor: &DdcMonitor, code: VcpCode, value: u16) -> Result<()>;

        /// Requests the monitor's MCCS capabilities string, empty if it has none.
        fn capabilities(&mut self, monitor: &DdcMonitor) -> Result<String>;
    }

    /// One physical monitor, as opened by [`Transport::open`].
    #[derive(Clone)]
    struct DdcMonitor {
        /// The monitor's device path.
        id: MonitorId,
        /// Description reported by Windows. Empty if it has none.
        description: String,
        /// Maker code and name read from the monitor's EDID, when Windows
        /// only gave a generic description and WMI knew the monitor.
        edid: Option<EdidIdentity>,
        /// Whether the monitor failed the brightness check on the last
        /// enumeration. A silent monitor is still listed, so the worker can
        /// dim it in software, but no DDC/CI requests are sent to it.
        silent: bool,
        /// Handle for DDC/CI requests, valid until [`Transport::close`].
        handle: PhysicalMonitor,
    }

    impl DdcMonitor {
        fn info(&self) -> MonitorInfo {
            MonitorInfo {
                id: self.id.clone(),
                name: self.description.clone(),
                kind: BackendKind::Ddc,
                silent: self.silent,
            }
        }
    }

    /// An open handle from `GetPhysicalMonitorsFromHMONITOR`.
    #[derive(Clone, Copy)]
    struct PhysicalMonitor(PHYSICAL_MONITOR);

    // SAFETY: a physical monitor handle is an opaque value with no thread
    // affinity, so it may be used from whichever thread runs the backend. Each
    // handle belongs to exactly one `DdcMonitor`, which gives it to
    // `DestroyPhysicalMonitors` a single time.
    unsafe impl Send for PhysicalMonitor {}

    /// The backend's logic, over any [`Transport`].
    struct Inner<T: Transport> {
        transport: T,
        /// Monitors that answered DDC/CI at the last enumeration, with their
        /// open handles.
        monitors: Vec<DdcMonitor>,
        /// The newest maximum each monitor reported for a code. It saves a slow
        /// extra request before every slider step. Every read refreshes it, and
        /// it is forgotten when the monitors are listed again.
        maxima: HashMap<(MonitorId, VcpCode), u16>,
    }

    impl<T: Transport> Inner<T> {
        fn new(transport: T) -> Self {
            Self {
                transport,
                monitors: Vec::new(),
                maxima: HashMap::new(),
            }
        }

        /// Closes every open handle and forgets the monitors.
        fn release(&mut self) {
            let monitors = take(&mut self.monitors);
            self.transport.close(&monitors);
            self.maxima.clear();
        }
    }

    impl<T: Transport> Drop for Inner<T> {
        fn drop(&mut self) {
            self.release();
        }
    }

    impl<T: Transport> fmt::Debug for Inner<T> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_list()
                .entries(self.monitors.iter().map(DdcMonitor::info))
                .finish()
        }
    }

    /// The open monitor with this ID.
    fn find<'a>(monitors: &'a [DdcMonitor], id: &MonitorId) -> Result<&'a DdcMonitor> {
        monitors
            .iter()
            .find(|monitor| &monitor.id == id)
            .ok_or_else(|| Error::NotFound(id.clone()))
    }

    /// The open monitor with this ID, if it answered the last check.
    ///
    /// Silent monitors are kept in the list so the app can still show them
    /// with software dimming, but they get no DDC/CI requests at all: replies
    /// cost their retries and writes must never reach a screen that doesn't
    /// answer.
    fn find_answering<'a>(monitors: &'a [DdcMonitor], id: &MonitorId) -> Result<&'a DdcMonitor> {
        let monitor = find(monitors, id)?;
        if monitor.silent {
            return Err(Error::NoResponse(id.clone()));
        }
        Ok(monitor)
    }

    /// Sends a DDC/CI request, again when it fails, up to [`MAX_RETRIES`] times.
    ///
    /// Monitors often drop a request and answer the next one, so a failed
    /// request is sent again after a short [`RETRY_DELAY`]. A monitor that
    /// fails every time gets [`Error::NoResponse`].
    fn retry<T>(id: &MonitorId, mut request: impl FnMut() -> Result<T>) -> Result<T> {
        for attempt in 0..=MAX_RETRIES {
            if attempt > 0 {
                thread::sleep(RETRY_DELAY);
            }
            if let Ok(value) = request() {
                return Ok(value);
            }
        }
        Err(Error::NoResponse(id.clone()))
    }

    impl<T: Transport> Backend for Inner<T> {
        fn kind(&self) -> BackendKind {
            BackendKind::Ddc
        }

        fn enumerate(&mut self) -> Result<Vec<MonitorInfo>> {
            self.release();
            let mut kept = Vec::new();
            let mut unnamed = 0;
            for mut monitor in self.transport.open()? {
                // Brightness is only asked to find out whether the monitor answers
                // DDC/CI at all. It is retried like every other request, so one
                // dropped reply doesn't mark a working monitor as silent.
                let probe = monitor.id.clone();
                monitor.silent =
                    retry(&probe, || self.transport.get_vcp(&monitor, vcp::BRIGHTNESS)).is_err();
                match identity::display_name(&monitor.description, monitor.edid.as_ref(), None) {
                    Some(name) => monitor.description = name,
                    None => {
                        unnamed += 1;
                        monitor.description = format!("Monitor {unnamed}");
                    }
                }
                kept.push(monitor);
            }
            self.monitors = kept;
            Ok(self.monitors.iter().map(DdcMonitor::info).collect())
        }

        fn capabilities(&mut self, id: &MonitorId) -> Result<Option<String>> {
            let monitor = find_answering(&self.monitors, id)?;
            let caps = retry(id, || self.transport.capabilities(monitor))?;
            Ok((!caps.is_empty()).then_some(caps))
        }

        fn get_vcp(&mut self, id: &MonitorId, code: VcpCode) -> Result<VcpValue> {
            let monitor = find_answering(&self.monitors, id)?;
            let value = retry(id, || self.transport.get_vcp(monitor, code))?;
            self.maxima.insert((id.clone(), code), value.max);
            Ok(value)
        }

        fn set_vcp(&mut self, id: &MonitorId, code: VcpCode, value: u16) -> Result<()> {
            // Checked before anything is sent, so a factory reset is refused
            // without the monitor being involved.
            check_write(code, value, u16::MAX)?;
            let monitor = find_answering(&self.monitors, id)?;
            // The limit comes from the monitor itself, so nothing above it is
            // ever written.
            let key = (id.clone(), code);
            let max = match self.maxima.get(&key) {
                Some(max) => *max,
                None => {
                    let max = retry(id, || self.transport.get_vcp(monitor, code))?.max;
                    self.maxima.insert(key, max);
                    max
                }
            };
            check_write(code, value, max)?;
            retry(id, || self.transport.set_vcp(monitor, code, value))
        }
    }

    /// The real [`Transport`]: monitors are found with the Windows display API
    /// and controlled through `dxva2`.
    #[derive(Debug, Default)]
    struct Win32;

    impl Transport for Win32 {
        fn open(&mut self) -> Result<Vec<DdcMonitor>> {
            let mut monitors = Vec::new();
            // WMI is only asked for once per enumeration, and only when a
            // monitor needs its EDID name. Enumeration runs on the worker.
            let mut identities: Option<HashMap<String, EdidIdentity>> = None;
            for hmonitor in hmonitors()? {
                // Without a device path there is no stable ID, so the monitor is skipped.
                let Some(path) = device_path(hmonitor) else {
                    continue;
                };
                // Some display drivers (remote desktop, virtual screens) have no
                // physical monitors to talk to.
                let Ok(physical) = physical_monitors(hmonitor) else {
                    continue;
                };
                // A screen is normally one physical monitor. If a driver reports
                // several, they share one path, so it gets a number to keep the
                // IDs apart.
                for (index, physical) in physical.into_iter().enumerate() {
                    // `PHYSICAL_MONITOR` is packed, so its fields are copied out
                    // before they are used.
                    let description = physical.szPhysicalMonitorDescription;
                    let description = utf16(&description);
                    let edid = if identity::needs_edid_name(&description) {
                        let identities = identities.get_or_insert_with(identity::wmi_identities);
                        identity::monitor_instance_key(&path)
                            .and_then(|key| identities.get(&key).cloned())
                    } else {
                        None
                    };
                    let id = match index {
                        0 => path.clone(),
                        _ => format!("{path}#{index}"),
                    };
                    monitors.push(DdcMonitor {
                        id: MonitorId(id),
                        description,
                        edid,
                        silent: false,
                        handle: PhysicalMonitor(physical),
                    });
                }
            }
            Ok(monitors)
        }

        fn close(&mut self, monitors: &[DdcMonitor]) {
            if monitors.is_empty() {
                return;
            }
            // `DestroyPhysicalMonitors` takes the array as it was filled in.
            let physical: Vec<PHYSICAL_MONITOR> =
                monitors.iter().map(|monitor| monitor.handle.0).collect();
            // SAFETY: every entry was returned by `GetPhysicalMonitorsFromHMONITOR`,
            // and the backend gives each handle to this function exactly once.
            //
            // A failure is not reported: the handle is dropped either way, and
            // there is no caller left to tell.
            let _ = unsafe { DestroyPhysicalMonitors(&physical) };
        }

        fn get_vcp(&mut self, monitor: &DdcMonitor, code: VcpCode) -> Result<VcpValue> {
            let mut kind = MC_VCP_CODE_TYPE::default();
            let mut current = 0;
            let mut max = 0;
            // SAFETY: the handle is open (see `PhysicalMonitor`) and all
            // out-pointers are valid for the duration of the call.
            ddc_result("GetVCPFeatureAndVCPFeatureReply", unsafe {
                GetVCPFeatureAndVCPFeatureReply(
                    monitor.handle.0.hPhysicalMonitor,
                    code.0,
                    Some(&mut kind),
                    &mut current,
                    Some(&mut max),
                )
            })?;
            Ok(VcpValue {
                current: clamp_to_u16(current),
                max: clamp_to_u16(max),
            })
        }

        fn set_vcp(&mut self, monitor: &DdcMonitor, code: VcpCode, value: u16) -> Result<()> {
            // SAFETY: the handle is open (see `PhysicalMonitor`).
            ddc_result("SetVCPFeature", unsafe {
                SetVCPFeature(monitor.handle.0.hPhysicalMonitor, code.0, u32::from(value))
            })
        }

        fn capabilities(&mut self, monitor: &DdcMonitor) -> Result<String> {
            let mut length = 0;
            // SAFETY: the handle is open (see `PhysicalMonitor`), and `length`
            // is a valid out-pointer.
            ddc_result("GetCapabilitiesStringLength", unsafe {
                GetCapabilitiesStringLength(monitor.handle.0.hPhysicalMonitor, &mut length)
            })?;
            // The length counts the terminating NUL, so nothing follows it.
            if length <= 1 {
                return Ok(String::new());
            }
            let length = usize::try_from(length)
                .ok()
                .filter(|&length| length <= MAX_CAPS_LENGTH)
                .ok_or_else(|| {
                    Error::Os(format!("implausible capabilities string length: {length}"))
                })?;
            let mut caps = vec![0; length];
            // SAFETY: `caps` has exactly the number of bytes the monitor asked
            // for, which the function passes on as the buffer size.
            ddc_result("CapabilitiesRequestAndCapabilitiesReply", unsafe {
                CapabilitiesRequestAndCapabilitiesReply(
                    monitor.handle.0.hPhysicalMonitor,
                    &mut caps,
                )
            })?;
            Ok(ascii(&caps))
        }
    }

    /// DDC/CI backend for external monitors.
    ///
    /// Monitors are opened by the first [`Backend::enumerate`]. Until then the
    /// backend knows none.
    pub struct DdcBackend(Inner<Win32>);

    impl DdcBackend {
        /// Creates a backend that talks to the real monitors.
        pub fn new() -> Self {
            Self(Inner::new(Win32))
        }
    }

    impl Default for DdcBackend {
        fn default() -> Self {
            Self::new()
        }
    }

    impl fmt::Debug for DdcBackend {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            self.0.fmt(f)
        }
    }

    impl Backend for DdcBackend {
        fn kind(&self) -> BackendKind {
            self.0.kind()
        }

        fn enumerate(&mut self) -> Result<Vec<MonitorInfo>> {
            self.0.enumerate()
        }

        fn capabilities(&mut self, id: &MonitorId) -> Result<Option<String>> {
            self.0.capabilities(id)
        }

        fn get_vcp(&mut self, id: &MonitorId, code: VcpCode) -> Result<VcpValue> {
            self.0.get_vcp(id, code)
        }

        fn set_vcp(&mut self, id: &MonitorId, code: VcpCode, value: u16) -> Result<()> {
            self.0.set_vcp(id, code, value)
        }
    }

    /// Every monitor attached to the desktop (`EnumDisplayMonitors`).
    fn hmonitors() -> Result<Vec<HMONITOR>> {
        unsafe extern "system" fn collect(
            hmonitor: HMONITOR,
            _hdc: HDC,
            _rect: *mut RECT,
            data: LPARAM,
        ) -> BOOL {
            // SAFETY: `data` is the pointer to the caller's list passed below.
            // The list outlives the call and is not used anywhere else meanwhile.
            let monitors = unsafe { &mut *(data.0 as *mut Vec<HMONITOR>) };
            monitors.push(hmonitor);
            // Carry on with the next monitor.
            BOOL(1)
        }

        let mut monitors = Vec::new();
        // SAFETY: no device context and no clip rectangle select every monitor,
        // and `collect` only writes into `monitors`.
        let found = unsafe {
            EnumDisplayMonitors(
                None,
                None,
                Some(collect),
                LPARAM(ptr::from_mut(&mut monitors) as isize),
            )
        };
        found
            .ok()
            .map_err(|error| Error::Os(format!("EnumDisplayMonitors failed: {error}")))?;
        Ok(monitors)
    }

    /// The device path of the monitor shown through `hmonitor`, for example
    /// `\\?\DISPLAY#CND60D2#5&249ec5&0&UID4352#{…}`. `None` if Windows reports none.
    fn device_path(hmonitor: HMONITOR) -> Option<String> {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: `info` is a zeroed `MONITORINFOEXW` with `cbSize` set, which is
        // all `GetMonitorInfoW` asks for.
        unsafe { GetMonitorInfoW(hmonitor, &mut info.monitorInfo) }
            .ok()
            .ok()?;

        let mut device = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        // SAFETY: `device` is a zeroed `DISPLAY_DEVICEW` with `cb` set, and the
        // device name is the NUL-terminated string Windows just returned.
        unsafe {
            EnumDisplayDevicesW(
                PCWSTR(info.szDevice.as_ptr()),
                0,
                &mut device,
                EDD_GET_DEVICE_INTERFACE_NAME,
            )
        }
        .ok()
        .ok()?;

        let path = utf16(&device.DeviceID);
        (!path.is_empty()).then_some(path)
    }

    /// The physical monitors behind one screen handle, normally exactly one.
    fn physical_monitors(hmonitor: HMONITOR) -> Result<Vec<PHYSICAL_MONITOR>> {
        let mut count = 0;
        // SAFETY: `hmonitor` came from `EnumDisplayMonitors` and is still valid,
        // and `count` is a valid out-pointer.
        unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(hmonitor, &mut count) }.map_err(
            |error| {
                Error::Os(format!(
                    "GetNumberOfPhysicalMonitorsFromHMONITOR failed: {error}"
                ))
            },
        )?;

        let mut monitors = vec![PHYSICAL_MONITOR::default(); count as usize];
        // SAFETY: the slice has exactly as many elements as the driver asked for.
        unsafe { GetPhysicalMonitorsFromHMONITOR(hmonitor, &mut monitors) }.map_err(|error| {
            Error::Os(format!("GetPhysicalMonitorsFromHMONITOR failed: {error}"))
        })?;
        Ok(monitors)
    }

    /// Turns the result of a DDC/CI function into a `Result`.
    ///
    /// These functions return a one-byte `BOOLEAN`, which the bindings declare
    /// as `i32`. Only the low byte says whether the call worked; the other bits
    /// are whatever the function left behind and must not be relied on.
    fn ddc_result(function: &str, result: i32) -> Result<()> {
        if result as u8 != 0 {
            return Ok(());
        }
        Err(Error::Os(format!(
            "{function} failed: {}",
            std::io::Error::last_os_error()
        )))
    }

    /// Decodes a NUL-terminated UTF-16 string from Windows.
    fn utf16(text: &[u16]) -> String {
        let end = text
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(text.len());
        String::from_utf16_lossy(&text[..end]).trim().to_string()
    }

    /// Decodes a NUL-terminated ASCII string from a monitor.
    fn ascii(bytes: &[u8]) -> String {
        let end = bytes
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(bytes.len());
        String::from_utf8_lossy(&bytes[..end]).trim().to_string()
    }

    /// Narrows a value reported by a monitor to `u16`, the width of a VCP value.
    /// A larger one becomes `u16::MAX`, which still keeps every write at or
    /// below it.
    fn clamp_to_u16(value: u32) -> u16 {
        u16::try_from(value).unwrap_or(u16::MAX)
    }

    #[cfg(test)]
    mod tests {
        use std::collections::HashMap;
        use std::sync::{Arc, Mutex, MutexGuard};

        use super::*;

        /// A monitor as [`Fake`] simulates it.
        struct Simulated {
            /// What [`Transport::open`] hands out.
            monitor: DdcMonitor,
            /// Values the monitor answers with. Empty means it ignores every DDC/CI request.
            values: HashMap<VcpCode, VcpValue>,
            /// Capabilities string the monitor sends, empty if it has none.
            caps: String,
        }

        /// What [`Fake`] was told to do and has done so far.
        #[derive(Default)]
        struct Script {
            monitors: Vec<Simulated>,
            /// How many upcoming reads, writes and capability requests fail.
            fail_gets: u32,
            fail_sets: u32,
            fail_caps: u32,
            /// Every DDC/CI request and release, in order.
            log: Vec<String>,
        }

        /// A scripted [`Transport`]: fixed monitors, failures to inject and a log.
        ///
        /// Tests keep a clone to read the log while the backend owns the transport.
        #[derive(Clone, Default)]
        struct Fake(Arc<Mutex<Script>>);

        impl Fake {
            fn new(monitors: impl IntoIterator<Item = Simulated>) -> Self {
                let script = Script {
                    monitors: monitors.into_iter().collect(),
                    ..Script::default()
                };
                Self(Arc::new(Mutex::new(script)))
            }

            /// A backend that talks to this fake instead of real monitors.
            fn backend(&self) -> Inner<Fake> {
                Inner::new(self.clone())
            }

            /// Makes the next `gets` reads, `sets` writes and `caps` capability
            /// requests fail.
            fn fail_next(&self, gets: u32, sets: u32, caps: u32) {
                let mut script = self.lock();
                script.fail_gets += gets;
                script.fail_sets += sets;
                script.fail_caps += caps;
            }

            fn log(&self) -> Vec<String> {
                self.lock().log.clone()
            }

            fn lock(&self) -> MutexGuard<'_, Script> {
                self.0
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
            }
        }

        impl Transport for Fake {
            fn open(&mut self) -> Result<Vec<DdcMonitor>> {
                Ok(self
                    .lock()
                    .monitors
                    .iter()
                    .map(|simulated| simulated.monitor.clone())
                    .collect())
            }

            fn close(&mut self, monitors: &[DdcMonitor]) {
                let mut script = self.lock();
                script.log.extend(
                    monitors
                        .iter()
                        .map(|monitor| format!("close {}", monitor.id)),
                );
            }

            fn get_vcp(&mut self, monitor: &DdcMonitor, code: VcpCode) -> Result<VcpValue> {
                let mut script = self.lock();
                script.log.push(format!("get {} {code}", monitor.id));
                if script.fail_gets > 0 {
                    script.fail_gets -= 1;
                    return Err(Error::Os("injected read failure".into()));
                }
                script
                    .monitors
                    .iter()
                    .find(|simulated| simulated.monitor.id == monitor.id)
                    .and_then(|simulated| simulated.values.get(&code).copied())
                    .ok_or_else(|| Error::Os("the monitor did not answer".into()))
            }

            fn set_vcp(&mut self, monitor: &DdcMonitor, code: VcpCode, value: u16) -> Result<()> {
                let mut script = self.lock();
                script
                    .log
                    .push(format!("set {} {code} {value}", monitor.id));
                if script.fail_sets > 0 {
                    script.fail_sets -= 1;
                    return Err(Error::Os("injected write failure".into()));
                }
                let current = script
                    .monitors
                    .iter_mut()
                    .find(|simulated| simulated.monitor.id == monitor.id)
                    .and_then(|simulated| simulated.values.get_mut(&code));
                match current {
                    Some(current) => {
                        current.current = value;
                        Ok(())
                    }
                    None => Err(Error::Os("the monitor did not answer".into())),
                }
            }

            fn capabilities(&mut self, monitor: &DdcMonitor) -> Result<String> {
                let mut script = self.lock();
                script.log.push(format!("caps {}", monitor.id));
                if script.fail_caps > 0 {
                    script.fail_caps -= 1;
                    return Err(Error::Os("injected capabilities failure".into()));
                }
                script
                    .monitors
                    .iter()
                    .find(|simulated| simulated.monitor.id == monitor.id)
                    .map(|simulated| simulated.caps.clone())
                    .ok_or_else(|| Error::Os("the monitor did not answer".into()))
            }
        }

        /// A monitor with brightness `40/max` that answers every request.
        fn answering(id: &str, description: &str, max: u16) -> Simulated {
            Simulated {
                monitor: DdcMonitor {
                    id: MonitorId(id.into()),
                    description: description.into(),
                    edid: None,
                    silent: false,
                    handle: PhysicalMonitor(PHYSICAL_MONITOR::default()),
                },
                values: HashMap::from([(vcp::BRIGHTNESS, VcpValue { current: 40, max })]),
                caps: "(prot(monitor)type(LCD)model(CND))".into(),
            }
        }

        /// A monitor that ignores every DDC/CI request, like a laptop panel.
        fn silent(id: &str) -> Simulated {
            Simulated {
                monitor: DdcMonitor {
                    id: MonitorId(id.into()),
                    description: "Laptop screen".into(),
                    edid: None,
                    silent: false,
                    handle: PhysicalMonitor(PHYSICAL_MONITOR::default()),
                },
                values: HashMap::new(),
                caps: String::new(),
            }
        }

        fn id(id: &str) -> MonitorId {
            MonitorId(id.into())
        }

        /// The names of the monitors the backend lists.
        fn names(backend: &mut Inner<Fake>) -> Result<Vec<String>> {
            Ok(backend
                .enumerate()?
                .into_iter()
                .map(|monitor| monitor.name)
                .collect())
        }

        /// How often an entry appears in the fake's log.
        fn count(log: &[String], entry: &str) -> usize {
            log.iter().filter(|logged| logged.as_str() == entry).count()
        }

        #[test]
        fn a_drag_asks_for_the_maximum_only_once() -> Result<()> {
            let fake = Fake::new([answering("one", "One", 100)]);
            let mut backend = fake.backend();
            backend.enumerate()?;
            for value in 1..=20 {
                backend.set_vcp(&id("one"), vcp::BRIGHTNESS, value)?;
            }
            let get = format!("get one {}", vcp::BRIGHTNESS);
            // Once to list the monitor and at most once for the maximum.
            assert!(count(&fake.log(), &get) <= 2);
            // The remembered maximum still guards every write.
            assert!(backend.set_vcp(&id("one"), vcp::BRIGHTNESS, 101).is_err());

            // Listing the monitors again forgets it.
            backend.enumerate()?;
            assert!(backend.maxima.is_empty());
            Ok(())
        }

        #[test]
        fn monitor_that_drops_a_reply_is_still_listed() -> Result<()> {
            let fake = Fake::new([answering("one", "One", 100)]);
            // The first request to the monitor, the check made while enumerating, fails.
            fake.fail_next(1, 0, 0);
            let mut backend = fake.backend();

            let listed = backend.enumerate()?;
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].name, "One");
            assert!(!listed[0].silent, "one dropped reply is retried");
            assert_eq!(fake.log(), ["get one 0x10", "get one 0x10"]);
            Ok(())
        }

        #[test]
        fn silent_monitors_are_kept_with_their_handles_and_flagged() -> Result<()> {
            let fake = Fake::new([
                answering("one", "First", 100),
                silent("two"),
                answering("three", "Second", 100),
            ]);
            let mut backend = fake.backend();

            let listed = backend.enumerate()?;
            assert_eq!(backend.kind(), BackendKind::Ddc);
            let summary: Vec<_> = listed
                .iter()
                .map(|monitor| (monitor.name.as_str(), monitor.silent))
                .collect();
            assert_eq!(
                summary,
                [("First", false), ("Laptop screen", true), ("Second", false)]
            );

            // The silent monitor was asked again before it was given up on, and
            // no handle was closed: all three monitors stay listed.
            let log = fake.log();
            assert_eq!(count(&log, "get one 0x10"), 1);
            assert_eq!(count(&log, "get three 0x10"), 1);
            assert_eq!(count(&log, "get two 0x10"), 1 + MAX_RETRIES as usize);
            assert!(
                !log.iter().any(|entry| entry.starts_with("close ")),
                "no monitor should be released just for staying silent: {log:?}"
            );

            // Nothing more is sent to the silent monitor: not reads, not writes.
            let after_enumeration = log.len();
            assert_eq!(
                backend.get_brightness(&id("two")),
                Err(Error::NoResponse(id("two")))
            );
            assert_eq!(
                backend.capabilities(&id("two")),
                Err(Error::NoResponse(id("two")))
            );
            assert_eq!(
                backend.set_brightness(&id("two"), 30),
                Err(Error::NoResponse(id("two")))
            );
            assert_eq!(fake.log().len(), after_enumeration);
            // The answering monitors keep working as before.
            assert_eq!(backend.get_brightness(&id("one"))?.current, 40);
            Ok(())
        }

        #[test]
        fn no_monitors_is_not_an_error() -> Result<()> {
            let mut backend = Fake::default().backend();

            assert!(backend.enumerate()?.is_empty());
            assert_eq!(
                backend.get_vcp(&id("one"), vcp::BRIGHTNESS),
                Err(Error::NotFound(id("one")))
            );
            Ok(())
        }

        #[test]
        fn monitor_without_description_gets_a_numbered_name() -> Result<()> {
            let fake = Fake::new([
                answering("one", "", 100),
                silent("two"),
                answering("three", "", 100),
            ]);

            // Only unnamed monitors are counted, so the numbers have no gaps.
            assert_eq!(
                names(&mut fake.backend())?,
                ["Monitor 1", "Laptop screen", "Monitor 2"]
            );
            Ok(())
        }

        #[test]
        fn generic_and_empty_descriptions_use_edid_names_with_numbered_fallbacks() -> Result<()> {
            let mut generic = answering("one", "Generic PnP Monitor", 100);
            generic.monitor.edid = Some(EdidIdentity {
                maker_code: "CND".into(),
                name: "MP251 E14L".into(),
            });
            let mut empty = answering("two", "", 100);
            empty.monitor.edid = Some(EdidIdentity {
                maker_code: "DEL".into(),
                name: "P2422H".into(),
            });
            let mut unknown_maker = answering("three", "Generic Non-PnP Monitor", 100);
            unknown_maker.monitor.edid = Some(EdidIdentity {
                maker_code: "XYZ".into(),
                name: "Custom 27".into(),
            });
            let mut no_edid_name = answering("four", "Default Monitor", 100);
            no_edid_name.monitor.edid = Some(EdidIdentity {
                maker_code: "CMN".into(),
                name: String::new(),
            });
            let good_description = answering("five", "Dell P2422H", 100);

            let fake = Fake::new([
                generic,
                empty,
                unknown_maker,
                no_edid_name,
                good_description,
            ]);

            assert_eq!(
                names(&mut fake.backend())?,
                [
                    "MSI MP251 E14L",
                    "Dell P2422H",
                    "Custom 27",
                    "Monitor 1",
                    "Dell P2422H"
                ]
            );
            Ok(())
        }

        #[test]
        fn unknown_monitor_is_not_found() -> Result<()> {
            let fake = Fake::new([answering("one", "One", 100)]);
            let mut backend = fake.backend();
            backend.enumerate()?;

            assert_eq!(
                backend.get_vcp(&id("nope"), vcp::BRIGHTNESS),
                Err(Error::NotFound(id("nope")))
            );
            // Nothing was sent to any monitor.
            assert_eq!(fake.log(), ["get one 0x10"]);
            Ok(())
        }

        #[test]
        fn read_is_repeated_until_the_monitor_answers() -> Result<()> {
            let fake = Fake::new([answering("one", "One", 100)]);
            let mut backend = fake.backend();
            backend.enumerate()?;
            fake.fail_next(2, 0, 0);

            let value = backend.get_vcp(&id("one"), vcp::BRIGHTNESS)?;

            assert_eq!(
                value,
                VcpValue {
                    current: 40,
                    max: 100
                }
            );
            // One request from enumerating, then three attempts for the read.
            assert_eq!(fake.log(), ["get one 0x10"; 4]);
            Ok(())
        }

        #[test]
        fn silent_answers_end_in_no_response() -> Result<()> {
            let fake = Fake::new([answering("one", "One", 100)]);
            let mut backend = fake.backend();
            backend.enumerate()?;
            fake.fail_next(MAX_RETRIES + 1, 0, 0);

            assert_eq!(
                backend.get_vcp(&id("one"), vcp::BRIGHTNESS),
                Err(Error::NoResponse(id("one")))
            );
            // One request, then `MAX_RETRIES` more.
            assert_eq!(fake.log().len(), 1 + 1 + MAX_RETRIES as usize);
            Ok(())
        }

        #[test]
        fn factory_reset_is_refused_without_a_request() -> Result<()> {
            let fake = Fake::new([answering("one", "One", 100)]);
            let mut backend = fake.backend();
            backend.enumerate()?;

            assert!(matches!(
                backend.set_vcp(&id("one"), vcp::FACTORY_RESET, 1),
                Err(Error::Refused(_))
            ));
            // Only the request made while enumerating: nothing else was sent.
            assert_eq!(fake.log(), ["get one 0x10"]);
            Ok(())
        }

        #[test]
        fn writes_above_the_monitor_maximum_are_refused() -> Result<()> {
            let fake = Fake::new([answering("one", "One", 100)]);
            let mut backend = fake.backend();
            backend.enumerate()?;

            assert_eq!(
                backend.set_vcp(&id("one"), vcp::BRIGHTNESS, 101),
                Err(Error::OutOfRange {
                    code: vcp::BRIGHTNESS,
                    value: 101,
                    max: 100,
                })
            );
            // The maximum was read from the monitor, then nothing was written.
            assert_eq!(fake.log(), ["get one 0x10", "get one 0x10"]);

            // The maximum itself is allowed.
            backend.set_vcp(&id("one"), vcp::BRIGHTNESS, 100)?;
            assert_eq!(backend.get_vcp(&id("one"), vcp::BRIGHTNESS)?.current, 100);
            Ok(())
        }

        #[test]
        fn write_is_repeated_until_the_monitor_answers() -> Result<()> {
            let fake = Fake::new([answering("one", "One", 100)]);
            let mut backend = fake.backend();
            backend.enumerate()?;
            fake.fail_next(0, 1, 0);

            backend.set_brightness(&id("one"), 30)?;

            assert_eq!(
                fake.log(),
                [
                    "get one 0x10",
                    "get one 0x10",
                    "set one 0x10 30",
                    "set one 0x10 30"
                ]
            );
            assert_eq!(backend.get_brightness(&id("one"))?.current, 30);
            Ok(())
        }

        #[test]
        fn failing_writes_end_in_no_response() -> Result<()> {
            let fake = Fake::new([answering("one", "One", 100)]);
            let mut backend = fake.backend();
            backend.enumerate()?;
            fake.fail_next(0, MAX_RETRIES + 1, 0);

            assert_eq!(
                backend.set_brightness(&id("one"), 30),
                Err(Error::NoResponse(id("one")))
            );
            Ok(())
        }

        #[test]
        fn capabilities_are_optional() -> Result<()> {
            let mut without_caps = answering("two", "Two", 100);
            without_caps.caps.clear();
            let fake = Fake::new([answering("one", "One", 100), without_caps]);
            let mut backend = fake.backend();
            backend.enumerate()?;

            assert_eq!(
                backend.capabilities(&id("one"))?,
                Some("(prot(monitor)type(LCD)model(CND))".to_string())
            );
            assert_eq!(backend.capabilities(&id("two"))?, None);
            Ok(())
        }

        #[test]
        fn failing_capabilities_requests_end_in_no_response() -> Result<()> {
            let fake = Fake::new([answering("one", "One", 100)]);
            let mut backend = fake.backend();
            backend.enumerate()?;
            fake.fail_next(0, 0, MAX_RETRIES + 1);

            assert_eq!(
                backend.capabilities(&id("one")),
                Err(Error::NoResponse(id("one")))
            );
            Ok(())
        }

        #[test]
        fn enumerating_again_releases_the_previous_handles() -> Result<()> {
            let fake = Fake::new([answering("one", "One", 100)]);
            let mut backend = fake.backend();
            backend.enumerate()?;

            assert_eq!(names(&mut backend)?, ["One"]);

            assert_eq!(fake.log(), ["get one 0x10", "close one", "get one 0x10"]);
            // The handles are fresh, so the monitor can still be used.
            assert_eq!(backend.get_brightness(&id("one"))?.current, 40);
            Ok(())
        }

        #[test]
        fn dropping_the_backend_releases_the_handles() -> Result<()> {
            let fake = Fake::new([answering("one", "One", 100), answering("two", "Two", 100)]);
            let mut backend = fake.backend();
            backend.enumerate()?;

            drop(backend);

            assert_eq!(
                fake.log(),
                ["get one 0x10", "get two 0x10", "close one", "close two"]
            );
            Ok(())
        }

        #[test]
        fn real_backend_lists_nothing_until_enumerated() {
            let mut backend = DdcBackend::default();

            assert_eq!(backend.kind(), BackendKind::Ddc);
            // Never enumerated, so no monitor was opened and none is known.
            assert_eq!(
                backend.get_vcp(&id("one"), vcp::BRIGHTNESS),
                Err(Error::NotFound(id("one")))
            );
        }

        #[test]
        fn only_the_low_byte_of_a_result_counts() {
            assert_eq!(ddc_result("F", 1), Ok(()));
            assert_eq!(ddc_result("F", 0x0101), Ok(()));
            assert!(ddc_result("F", 0).is_err());
            assert!(ddc_result("F", 0x0100).is_err());
        }

        #[test]
        fn text_ends_at_the_terminating_nul() {
            assert_eq!(utf16(&[u16::from(b'A'), 0, u16::from(b'B')]), "A");
            assert_eq!(
                utf16(&[u16::from(b' '), u16::from(b'A'), u16::from(b' ')]),
                "A"
            );
            assert_eq!(utf16(&[]), "");
            assert_eq!(ascii(&[b'A', 0, b'B']), "A");
            assert_eq!(ascii(b"()\r\n"), "()");
        }

        #[test]
        fn values_are_narrowed_to_u16() {
            assert_eq!(clamp_to_u16(100), 100);
            assert_eq!(clamp_to_u16(u32::from(u16::MAX)), u16::MAX);
            assert_eq!(clamp_to_u16(u32::from(u16::MAX) + 1), u16::MAX);
            assert_eq!(clamp_to_u16(u32::MAX), u16::MAX);
        }
    }
}

/// A stub on other operating systems, so the crate still builds there.
#[cfg(not(windows))]
mod imp {
    use crate::monitors::{
        Backend, BackendKind, Error, MonitorId, MonitorInfo, Result, VcpCode, VcpValue,
    };

    /// DDC/CI backend. Not available on this operating system: every call
    /// returns [`Error::NotImplemented`] and no monitors are listed.
    #[derive(Debug, Default)]
    pub struct DdcBackend;

    impl DdcBackend {
        pub fn new() -> Self {
            Self
        }
    }

    impl Backend for DdcBackend {
        fn kind(&self) -> BackendKind {
            BackendKind::Ddc
        }

        fn enumerate(&mut self) -> Result<Vec<MonitorInfo>> {
            Ok(Vec::new())
        }

        fn capabilities(&mut self, _id: &MonitorId) -> Result<Option<String>> {
            Err(Error::NotImplemented("DDC/CI backend (milestone 1)"))
        }

        fn get_vcp(&mut self, _id: &MonitorId, _code: VcpCode) -> Result<VcpValue> {
            Err(Error::NotImplemented("DDC/CI backend (milestone 1)"))
        }

        fn set_vcp(&mut self, _id: &MonitorId, _code: VcpCode, _value: u16) -> Result<()> {
            Err(Error::NotImplemented("DDC/CI backend (milestone 1)"))
        }
    }
}

pub use imp::DdcBackend;
