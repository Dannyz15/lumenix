//! Laptop panel backend (WMI `root\wmi`: `WmiMonitorBrightness` /
//! `WmiMonitorBrightnessMethods.WmiSetBrightness`).
//!
//! Internal laptop panels don't speak DDC/CI; Windows exposes their brightness
//! through WMI instead. Brightness only, no other VCP codes.
//!
//! Each panel is identified by its device interface path, built from the WMI
//! instance name (for example `DISPLAY\CMN1621\4&150725c9&3&UID8388688_0`
//! becomes `\\?\DISPLAY#CMN1621#4&150725c9&3&UID8388688#{…}`). That is the same
//! form the DDC/CI backend uses, so a monitor keeps one ID whichever backend
//! lists it.
//!
//! On other operating systems the backend is a stub that lists no monitors.

/// The real backend, talking to Windows.
#[cfg(windows)]
mod imp {
    use std::fmt;

    use serde::{Deserialize, Serialize};
    use wmi::{WMIConnection, quote_and_escape_wql_str};

    use crate::monitors::{
        Backend, BackendKind, Error, MonitorId, MonitorInfo, Result, VcpCode, VcpValue,
        check_write, vcp,
    };

    /// Laptop panel brightness is a percentage, so its maximum is always 100.
    const MAX_BRIGHTNESS: u16 = 100;

    /// `GUID_DEVINTERFACE_MONITOR`: the device interface class of a monitor.
    const MONITOR_INTERFACE_GUID: &str = "e6f07b5f-ee97-4a90-b076-33f57bf4eaa7";

    /// The WMI namespace that holds the monitor classes.
    const WMI_NAMESPACE: &str = "ROOT\\WMI";

    /// The WMI calls the backend is built on.
    ///
    /// [`Win32`] is the real implementation. Tests script their own, so the
    /// logic built on top of it (filtering, write checks, ID mapping) is tested
    /// without a real laptop panel.
    trait Transport: Send {
        /// Every panel WMI reports, active or not.
        fn panels(&mut self) -> Result<Vec<Panel>>;

        /// Reads the current brightness of a panel.
        fn get_brightness(&mut self, panel: &Panel) -> Result<u16>;

        /// Writes the brightness of a panel, in the range `0..=100`.
        fn set_brightness(&mut self, panel: &Panel, value: u16) -> Result<()>;
    }

    /// One panel, as reported by WMI.
    #[derive(Clone, Debug)]
    struct Panel {
        /// The monitor's device interface path.
        id: MonitorId,
        /// WMI instance name, used for reads and method calls.
        instance_name: String,
        /// Whether Windows currently considers the panel active.
        active: bool,
    }

    impl Panel {
        fn info(&self) -> MonitorInfo {
            MonitorInfo {
                id: self.id.clone(),
                name: "Laptop screen".into(),
                kind: BackendKind::Laptop,
            }
        }
    }

    /// The backend's logic, over any [`Transport`].
    struct Inner<T: Transport> {
        transport: T,
        /// Active panels from the last enumeration.
        panels: Vec<Panel>,
    }

    impl<T: Transport> Inner<T> {
        fn new(transport: T) -> Self {
            Self {
                transport,
                panels: Vec::new(),
            }
        }
    }

    impl<T: Transport> fmt::Debug for Inner<T> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_list()
                .entries(self.panels.iter().map(Panel::info))
                .finish()
        }
    }

    /// The panel with this ID, if it was listed by the last enumeration.
    fn find<'a>(panels: &'a [Panel], id: &MonitorId) -> Result<&'a Panel> {
        panels
            .iter()
            .find(|panel| &panel.id == id)
            .ok_or_else(|| Error::NotFound(id.clone()))
    }

    impl<T: Transport> Backend for Inner<T> {
        fn kind(&self) -> BackendKind {
            BackendKind::Laptop
        }

        fn enumerate(&mut self) -> Result<Vec<MonitorInfo>> {
            self.panels = self
                .transport
                .panels()?
                .into_iter()
                .filter(|panel| panel.active)
                .collect();
            Ok(self.panels.iter().map(Panel::info).collect())
        }

        fn capabilities(&mut self, _id: &MonitorId) -> Result<Option<String>> {
            // Laptop panels have no MCCS capabilities string.
            Ok(None)
        }

        fn get_vcp(&mut self, id: &MonitorId, code: VcpCode) -> Result<VcpValue> {
            match code {
                vcp::BRIGHTNESS => self.get_brightness(id),
                _ => Err(Error::Unsupported(code)),
            }
        }

        fn set_vcp(&mut self, id: &MonitorId, code: VcpCode, value: u16) -> Result<()> {
            match code {
                vcp::BRIGHTNESS => self.set_brightness(id, value),
                _ => Err(Error::Unsupported(code)),
            }
        }

        fn get_brightness(&mut self, id: &MonitorId) -> Result<VcpValue> {
            let panel = find(&self.panels, id)?;
            let current = self.transport.get_brightness(panel)?;
            Ok(VcpValue {
                current: current.min(MAX_BRIGHTNESS),
                max: MAX_BRIGHTNESS,
            })
        }

        fn set_brightness(&mut self, id: &MonitorId, value: u16) -> Result<()> {
            // Checked before anything is sent, so the panel never sees a value
            // outside its range.
            check_write(vcp::BRIGHTNESS, value, MAX_BRIGHTNESS)?;
            let panel = find(&self.panels, id)?;
            self.transport.set_brightness(panel, value)
        }
    }

    /// The real [`Transport`]: queries `root\wmi` through WMI.
    #[derive(Debug, Default)]
    struct Win32;

    impl Transport for Win32 {
        fn panels(&mut self) -> Result<Vec<Panel>> {
            let rows = brightness_rows()?;
            Ok(rows
                .into_iter()
                .map(|row| Panel {
                    id: device_interface_path(&row.instance_name),
                    instance_name: row.instance_name,
                    active: row.active,
                })
                .collect())
        }

        fn get_brightness(&mut self, panel: &Panel) -> Result<u16> {
            let row = brightness_rows()?
                .into_iter()
                .find(|row| row.instance_name == panel.instance_name)
                .ok_or_else(|| Error::NotFound(panel.id.clone()))?;
            Ok(narrow_brightness(row.current_brightness))
        }

        fn set_brightness(&mut self, panel: &Panel, value: u16) -> Result<()> {
            let brightness = u8::try_from(value).map_err(|_| Error::OutOfRange {
                code: vcp::BRIGHTNESS,
                value,
                max: MAX_BRIGHTNESS,
            })?;
            // WMI object paths escape backslashes, which instance names have.
            let path = format!(
                "WmiMonitorBrightnessMethods.InstanceName={}",
                quote_and_escape_wql_str(&panel.instance_name)
            );
            let input = SetBrightness {
                timeout: 1,
                brightness,
            };
            // `WmiSetBrightness` has no out parameters.
            let _: () = connection()?
                .exec_instance_method::<BrightnessMethods, _>(path, "WmiSetBrightness", input)
                .map_err(wmi_error)?;
            Ok(())
        }
    }

    /// WMI backend for laptop panels.
    ///
    /// Panels are listed by the first [`Backend::enumerate`]. Until then the
    /// backend knows none.
    pub struct WmiBackend(Inner<Win32>);

    impl WmiBackend {
        /// Creates a backend that talks to the real laptop panel.
        pub fn new() -> Self {
            Self(Inner::new(Win32))
        }
    }

    impl Default for WmiBackend {
        fn default() -> Self {
            Self::new()
        }
    }

    impl fmt::Debug for WmiBackend {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            self.0.fmt(f)
        }
    }

    impl Backend for WmiBackend {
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

        fn get_brightness(&mut self, id: &MonitorId) -> Result<VcpValue> {
            self.0.get_brightness(id)
        }

        fn set_brightness(&mut self, id: &MonitorId, value: u16) -> Result<()> {
            self.0.set_brightness(id, value)
        }
    }

    /// One row of `WmiMonitorBrightness`.
    #[derive(Deserialize)]
    #[serde(rename = "WmiMonitorBrightness")]
    #[serde(rename_all = "PascalCase")]
    struct BrightnessRow {
        instance_name: String,
        current_brightness: u32,
        active: bool,
    }

    /// The method class. Only its name is needed, for the method definition.
    #[derive(Deserialize)]
    #[serde(rename = "WmiMonitorBrightnessMethods")]
    struct BrightnessMethods;

    /// Input parameters of `WmiSetBrightness`.
    #[derive(Serialize)]
    #[serde(rename_all = "PascalCase")]
    struct SetBrightness {
        /// Seconds WMI waits for the panel to apply the change.
        timeout: u32,
        /// Percentage, 0 to 100.
        brightness: u8,
    }

    /// Opens a connection to the monitor namespace.
    ///
    /// A connection is made for each call instead of being kept: the WMI crate
    /// types are tied to the thread that created them, and the backend must be
    /// `Send` to live on the worker thread.
    fn connection() -> Result<WMIConnection> {
        WMIConnection::with_namespace_path(WMI_NAMESPACE).map_err(wmi_error)
    }

    /// Reads the brightness of every panel WMI knows about.
    fn brightness_rows() -> Result<Vec<BrightnessRow>> {
        connection()?
            .raw_query("SELECT InstanceName, CurrentBrightness, Active FROM WmiMonitorBrightness")
            .map_err(wmi_error)
    }

    /// Converts a WMI instance name into the monitor's device interface path.
    ///
    /// WMI appends `_0` to the instance name; the path doesn't have it. Paths
    /// are `\\?\` followed by the instance ID with `#` between its parts and the
    /// monitor interface GUID at the end.
    fn device_interface_path(instance_name: &str) -> MonitorId {
        let instance = instance_name.strip_suffix("_0").unwrap_or(instance_name);
        let path = instance.replace('\\', "#");
        MonitorId(format!(r"\\?\{path}#{{{MONITOR_INTERFACE_GUID}}}"))
    }

    /// Narrows a WMI brightness to `u16`, never above the 100% maximum.
    fn narrow_brightness(value: u32) -> u16 {
        u16::try_from(value).map_or(MAX_BRIGHTNESS, |value| value.min(MAX_BRIGHTNESS))
    }

    /// Turns a WMI error into a backend error.
    fn wmi_error(error: wmi::WMIError) -> Error {
        Error::Os(format!("WMI: {error}"))
    }

    #[cfg(test)]
    mod tests {
        use std::sync::{Arc, Mutex, MutexGuard};

        use super::*;

        /// A panel as [`Fake`] simulates it.
        struct Simulated {
            panel: Panel,
            current: u16,
        }

        /// What [`Fake`] was told to do and has done so far.
        #[derive(Default)]
        struct Script {
            panels: Vec<Simulated>,
            /// How many upcoming reads and writes fail.
            fail_gets: u32,
            fail_sets: u32,
            /// Every call, in order.
            log: Vec<String>,
        }

        /// A scripted [`Transport`]: fixed panels, failures to inject and a log.
        ///
        /// Tests keep a clone to read the log while the backend owns the
        /// transport.
        #[derive(Clone, Default)]
        struct Fake(Arc<Mutex<Script>>);

        impl Fake {
            fn new(panels: impl IntoIterator<Item = Simulated>) -> Self {
                let script = Script {
                    panels: panels.into_iter().collect(),
                    ..Script::default()
                };
                Self(Arc::new(Mutex::new(script)))
            }

            /// A backend that talks to this fake instead of real WMI.
            fn backend(&self) -> Inner<Fake> {
                Inner::new(self.clone())
            }

            /// Makes the next `gets` reads and `sets` writes fail.
            fn fail_next(&self, gets: u32, sets: u32) {
                let mut script = self.lock();
                script.fail_gets += gets;
                script.fail_sets += sets;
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
            fn panels(&mut self) -> Result<Vec<Panel>> {
                let mut script = self.lock();
                script.log.push("panels".into());
                Ok(script
                    .panels
                    .iter()
                    .map(|simulated| simulated.panel.clone())
                    .collect())
            }

            fn get_brightness(&mut self, panel: &Panel) -> Result<u16> {
                let mut script = self.lock();
                script.log.push(format!("get {}", panel.id));
                if script.fail_gets > 0 {
                    script.fail_gets -= 1;
                    return Err(Error::Os("injected read failure".into()));
                }
                script
                    .panels
                    .iter()
                    .find(|simulated| simulated.panel.id == panel.id)
                    .map(|simulated| simulated.current)
                    .ok_or_else(|| Error::NotFound(panel.id.clone()))
            }

            fn set_brightness(&mut self, panel: &Panel, value: u16) -> Result<()> {
                let mut script = self.lock();
                script.log.push(format!("set {} {value}", panel.id));
                if script.fail_sets > 0 {
                    script.fail_sets -= 1;
                    return Err(Error::Os("injected write failure".into()));
                }
                let simulated = script
                    .panels
                    .iter_mut()
                    .find(|simulated| simulated.panel.id == panel.id)
                    .ok_or_else(|| Error::NotFound(panel.id.clone()))?;
                simulated.current = value;
                Ok(())
            }
        }

        const LAPTOP: &str = r"DISPLAY\CMN1621\4&150725c9&3&UID8388688_0";

        fn id(instance_name: &str) -> MonitorId {
            device_interface_path(instance_name)
        }

        /// A panel with the WMI instance name `instance_name`.
        fn panel(instance_name: &str, active: bool, current: u16) -> Simulated {
            Simulated {
                panel: Panel {
                    id: id(instance_name),
                    instance_name: instance_name.into(),
                    active,
                },
                current,
            }
        }

        #[test]
        fn instance_name_maps_to_the_device_interface_path() {
            assert_eq!(
                device_interface_path(LAPTOP),
                MonitorId(
                    r"\\?\DISPLAY#CMN1621#4&150725c9&3&UID8388688#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"
                        .into()
                )
            );
            // Without the WMI `_0` suffix the rest is unchanged.
            assert_eq!(
                device_interface_path(r"DISPLAY\CND60D2\5&249ec5&0&UID4352"),
                MonitorId(
                    r"\\?\DISPLAY#CND60D2#5&249ec5&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"
                        .into()
                )
            );
        }

        #[test]
        fn lists_only_active_panels_as_laptop_screens() -> Result<()> {
            let fake = Fake::new([
                panel(LAPTOP, true, 40),
                panel(r"DISPLAY\AAA111\5&1&0&UID1_0", false, 20),
            ]);
            let mut backend = fake.backend();

            assert_eq!(
                backend.enumerate()?,
                [MonitorInfo {
                    id: id(LAPTOP),
                    name: "Laptop screen".into(),
                    kind: BackendKind::Laptop,
                }]
            );
            assert_eq!(backend.kind(), BackendKind::Laptop);
            Ok(())
        }

        #[test]
        fn no_panel_is_not_an_error() -> Result<()> {
            let mut backend = Fake::default().backend();

            assert!(backend.enumerate()?.is_empty());
            assert_eq!(
                backend.get_brightness(&id(LAPTOP)),
                Err(Error::NotFound(id(LAPTOP)))
            );
            Ok(())
        }

        #[test]
        fn brightness_is_a_percentage_with_max_100() -> Result<()> {
            let fake = Fake::new([panel(LAPTOP, true, 40)]);
            let mut backend = fake.backend();
            backend.enumerate()?;

            assert_eq!(
                backend.get_brightness(&id(LAPTOP))?,
                VcpValue {
                    current: 40,
                    max: 100
                }
            );
            // Brightness is also reachable through its VCP code.
            assert_eq!(
                backend.get_vcp(&id(LAPTOP), vcp::BRIGHTNESS)?,
                VcpValue {
                    current: 40,
                    max: 100
                }
            );
            assert_eq!(backend.capabilities(&id(LAPTOP))?, None);
            Ok(())
        }

        #[test]
        fn a_reported_brightness_above_100_is_clamped() -> Result<()> {
            let fake = Fake::new([panel(LAPTOP, true, 150)]);
            let mut backend = fake.backend();
            backend.enumerate()?;

            assert_eq!(backend.get_brightness(&id(LAPTOP))?.current, 100);
            Ok(())
        }

        #[test]
        fn write_is_read_back() -> Result<()> {
            let fake = Fake::new([panel(LAPTOP, true, 40)]);
            let mut backend = fake.backend();
            backend.enumerate()?;

            backend.set_brightness(&id(LAPTOP), 35)?;

            assert_eq!(
                backend.get_brightness(&id(LAPTOP))?,
                VcpValue {
                    current: 35,
                    max: 100
                }
            );
            assert_eq!(fake.lock().panels[0].current, 35);
            Ok(())
        }

        #[test]
        fn values_above_100_are_refused_without_a_write() -> Result<()> {
            let fake = Fake::new([panel(LAPTOP, true, 40)]);
            let mut backend = fake.backend();
            backend.enumerate()?;

            assert_eq!(
                backend.set_brightness(&id(LAPTOP), 101),
                Err(Error::OutOfRange {
                    code: vcp::BRIGHTNESS,
                    value: 101,
                    max: 100,
                })
            );
            // Enumerating was the only call; nothing was written.
            assert_eq!(fake.log(), ["panels"]);

            // 100 itself is allowed.
            backend.set_brightness(&id(LAPTOP), 100)?;
            assert_eq!(backend.get_brightness(&id(LAPTOP))?.current, 100);
            Ok(())
        }

        #[test]
        fn other_vcp_codes_are_unsupported() -> Result<()> {
            let fake = Fake::new([panel(LAPTOP, true, 40)]);
            let mut backend = fake.backend();
            backend.enumerate()?;

            assert_eq!(
                backend.get_vcp(&id(LAPTOP), vcp::CONTRAST),
                Err(Error::Unsupported(vcp::CONTRAST))
            );
            assert_eq!(
                backend.set_vcp(&id(LAPTOP), vcp::FACTORY_RESET, 1),
                Err(Error::Unsupported(vcp::FACTORY_RESET))
            );
            Ok(())
        }

        #[test]
        fn unknown_panel_is_not_found() -> Result<()> {
            let fake = Fake::new([panel(LAPTOP, true, 40)]);
            let mut backend = fake.backend();
            backend.enumerate()?;
            let other = id(r"DISPLAY\GONE\1&2&3&UID4_0");

            assert_eq!(
                backend.get_brightness(&other),
                Err(Error::NotFound(other.clone()))
            );
            assert_eq!(
                backend.set_brightness(&other, 50),
                Err(Error::NotFound(other))
            );
            // Nothing was sent to WMI for the unknown panel.
            assert_eq!(fake.log(), ["panels"]);
            Ok(())
        }

        #[test]
        fn failed_reads_are_reported() -> Result<()> {
            let fake = Fake::new([panel(LAPTOP, true, 40)]);
            let mut backend = fake.backend();
            backend.enumerate()?;
            fake.fail_next(1, 1);

            assert_eq!(
                backend.get_brightness(&id(LAPTOP)),
                Err(Error::Os("injected read failure".into()))
            );
            assert_eq!(
                backend.set_brightness(&id(LAPTOP), 30),
                Err(Error::Os("injected write failure".into()))
            );
            Ok(())
        }

        #[test]
        fn real_backend_lists_nothing_until_enumerated() {
            let mut backend = WmiBackend::default();

            assert_eq!(backend.kind(), BackendKind::Laptop);
            // Never enumerated, so no panel was queried and none is known.
            assert_eq!(
                backend.get_brightness(&id(LAPTOP)),
                Err(Error::NotFound(id(LAPTOP)))
            );
        }
    }
}

/// A stub on other operating systems, so the crate still builds there.
#[cfg(not(windows))]
mod imp {
    use crate::monitors::{
        Backend, BackendKind, Error, MonitorId, MonitorInfo, Result, VcpCode, VcpValue,
    };

    /// WMI backend. Not available on this operating system: no monitors are
    /// listed and brightness calls return [`Error::NotImplemented`].
    #[derive(Debug, Default)]
    pub struct WmiBackend;

    impl WmiBackend {
        pub fn new() -> Self {
            Self
        }
    }

    impl Backend for WmiBackend {
        fn kind(&self) -> BackendKind {
            BackendKind::Laptop
        }

        fn enumerate(&mut self) -> Result<Vec<MonitorInfo>> {
            Ok(Vec::new())
        }

        fn capabilities(&mut self, _id: &MonitorId) -> Result<Option<String>> {
            // Laptop panels have no MCCS capabilities string.
            Ok(None)
        }

        fn get_vcp(&mut self, _id: &MonitorId, code: VcpCode) -> Result<VcpValue> {
            Err(Error::Unsupported(code))
        }

        fn set_vcp(&mut self, _id: &MonitorId, code: VcpCode, _value: u16) -> Result<()> {
            Err(Error::Unsupported(code))
        }

        fn get_brightness(&mut self, _id: &MonitorId) -> Result<VcpValue> {
            Err(Error::NotImplemented("WMI laptop backend"))
        }

        fn set_brightness(&mut self, _id: &MonitorId, _value: u16) -> Result<()> {
            Err(Error::NotImplemented("WMI laptop backend"))
        }
    }
}

pub use imp::WmiBackend;
