//! USB HID monitor backend (Apple Studio Display, Pro Display XDR, LG UltraFine).
//!
//! Some USB-C / Thunderbolt monitors don't speak DDC/CI at all. Apple's Studio
//! Display and Pro Display XDR and LG's UltraFine displays expose brightness
//! as a HID feature report on the Monitor Control usage page (`0x0080` /
//! `0x0001`) instead. This module finds those known devices, reads and writes
//! their brightness feature report and converts the device's raw range to
//! 0–100 %.
//!
//! Brightness only: no colour, input or power controls are offered over USB.
//! Each monitor is matched to its Windows display by the EDID manufacturer and
//! (when known) product code in the display device path, so the app lists one
//! card per screen instead of a DDC/CI card and a USB card. If a display can't
//! be matched, it is listed as its own card named after the product.
//!
//! HID enumeration and all reads/writes run on the worker thread, never on the
//! UI thread. On other operating systems the backend is a stub that lists no
//! monitors; tests use a fake HID transport and never touch real hardware.

/// The real backend, talking to Windows.
#[cfg(windows)]
mod imp {
    use std::fmt;
    use std::mem::size_of;
    use std::ptr;

    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, HDEVINFO, SP_DEVICE_INTERFACE_DATA,
        SP_DEVICE_INTERFACE_DETAIL_DATA_W, SetupDiDestroyDeviceInfoList,
        SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
    };
    use windows::Win32::Devices::HumanInterfaceDevice::{
        HIDD_ATTRIBUTES, HIDP_CAPS, HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetFeature,
        HidD_GetHidGuid, HidD_GetPreparsedData, HidD_SetFeature, HidP_GetCaps,
        PHIDP_PREPARSED_DATA,
    };
    use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, NTSTATUS};
    use windows::Win32::Graphics::Gdi::{DISPLAY_DEVICEW, EnumDisplayDevicesW};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_MODE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        OPEN_EXISTING,
    };
    use windows::core::PCWSTR;

    use crate::monitors::quirks::EdidId;
    use crate::monitors::{
        Backend, BackendKind, Error, MonitorId, MonitorInfo, Result, VcpCode, VcpValue,
        check_write, vcp,
    };

    /// `EDD_GET_DEVICE_INTERFACE_NAME`: makes `EnumDisplayDevicesW` report the
    /// monitor's device interface path, matching [`MonitorId`].
    const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 1;

    /// HID usage page "Monitor" and top-level usage "Monitor Control". Both
    /// Apple and LG displays put their brightness feature report there.
    const MONITOR_USAGE_PAGE: u16 = 0x0080;
    const MONITOR_CONTROL_USAGE: u16 = 0x0001;

    /// Brightness is always shown as a 0–100 % value.
    const MAX_BRIGHTNESS: u16 = 100;

    /// Maximum adapters and monitors per adapter visited while looking for
    /// Windows display paths to match against.
    const MAX_ADAPTERS: u32 = 32;
    const MAX_MONITORS_PER_ADAPTER: u32 = 32;

    /// USB vendor IDs.
    const VENDOR_APPLE: u16 = 0x05AC;
    const VENDOR_LG: u16 = 0x043E;

    /// How one display family carries brightness in its HID feature report.
    ///
    /// The laid-out bytes include the leading report ID byte, which is what
    /// Windows' `HidD_GetFeature` / `HidD_SetFeature` expect. The raw value is
    /// a little-endian integer covering `min_raw..=max_raw`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct ReportSpec {
        /// HID report ID. `0` is an unnumbered report whose first byte is 0.
        report_id: u8,
        /// Total feature report length in bytes, including the report ID byte.
        report_len: usize,
        /// Byte offset of the raw brightness value in the report buffer.
        value_offset: usize,
        /// Width of the raw brightness value in bytes (1–4).
        value_width: usize,
        /// Raw value corresponding to 0 %.
        min_raw: u32,
        /// Raw value corresponding to 100 %.
        max_raw: u32,
    }

    /// Which Windows display belongs to a known USB device.
    ///
    /// The EDID manufacturer is the three-letter PNP ID in the display device
    /// path (for example `DISPLAY\GSM5B10\...`). `products` lists the EDID
    /// product codes known to belong to the family; an empty list matches any
    /// product from that manufacturer when the exact code varies by revision.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct EdidHint {
        manufacturer: &'static str,
        products: &'static [u16],
    }

    impl EdidHint {
        fn matches(&self, edid: &EdidId) -> bool {
            if !edid.manufacturer.eq_ignore_ascii_case(self.manufacturer) {
                return false;
            }
            self.products.is_empty() || self.products.contains(&edid.product)
        }
    }

    /// One known USB monitor family: its USB IDs, EDID identity and brightness
    /// feature report layout. Every entry is documented with where the
    /// protocol was published by the open-source projects for these screens.
    #[derive(Debug, Clone, Copy)]
    struct DisplayModel {
        vendor_id: u16,
        product_id: u16,
        name: &'static str,
        edid: EdidHint,
        report: ReportSpec,
    }

    /// The built-in table of supported USB monitor families.
    ///
    /// Kept in one place so a new revision only needs one entry. The known
    /// protocols are:
    /// - Apple Studio Display and Pro Display XDR: report ID `0x01`, 7 bytes
    ///   (`[id, value u32 LE, padding 2]`), raw range 400–60000 (hundredths of
    ///   a nit). Documented by the open-source `studio-brightness`,
    ///   `MonitorControl` and `apple_studio_display_xdr_brightness_control`
    ///   projects; the brightness collection is on interface 7 and reports
    ///   Usage Page `0x0080`, Usage `0x0001` (brightness is Usage Page `0x0082`,
    ///   Usage `0x0010`).
    /// - LG UltraFine 4K/5K: unnumbered report ID `0x00`, 7 bytes
    ///   (`[0, value u16 LE, padding 4]`), raw range 400–54000. Documented by
    ///   `LG-Ultrafine-Brightness`, `LGBright` and `ei-grad/usb-hid-brightness`;
    ///   the brightness collection has Usage Page `0x0080`, Usage `0x0001`.
    static MODELS: &[DisplayModel] = &[
        // Apple Studio Display, USB PID 0x1114 (2022 27-inch).
        DisplayModel {
            vendor_id: VENDOR_APPLE,
            product_id: 0x1114,
            name: "Apple Studio Display",
            edid: EdidHint {
                manufacturer: "APP",
                products: &[],
            },
            report: ReportSpec {
                report_id: 0x01,
                report_len: 7,
                value_offset: 1,
                value_width: 4,
                min_raw: 400,
                max_raw: 60000,
            },
        },
        // Apple Studio Display, USB PID 0x1115 (newer revision).
        DisplayModel {
            vendor_id: VENDOR_APPLE,
            product_id: 0x1115,
            name: "Apple Studio Display",
            edid: EdidHint {
                manufacturer: "APP",
                products: &[],
            },
            report: ReportSpec {
                report_id: 0x01,
                report_len: 7,
                value_offset: 1,
                value_width: 4,
                min_raw: 400,
                max_raw: 60000,
            },
        },
        // Apple Studio Display, USB PID 0x1116 (second revision; also reported
        // as Studio Display XDR by newer hardware tools).
        DisplayModel {
            vendor_id: VENDOR_APPLE,
            product_id: 0x1116,
            name: "Apple Studio Display",
            edid: EdidHint {
                manufacturer: "APP",
                products: &[],
            },
            report: ReportSpec {
                report_id: 0x01,
                report_len: 7,
                value_offset: 1,
                value_width: 4,
                min_raw: 400,
                max_raw: 60000,
            },
        },
        // Apple Studio Display, USB PID 0x1117 (newer revision).
        DisplayModel {
            vendor_id: VENDOR_APPLE,
            product_id: 0x1117,
            name: "Apple Studio Display",
            edid: EdidHint {
                manufacturer: "APP",
                products: &[],
            },
            report: ReportSpec {
                report_id: 0x01,
                report_len: 7,
                value_offset: 1,
                value_width: 4,
                min_raw: 400,
                max_raw: 60000,
            },
        },
        // Apple Pro Display XDR, USB PID 0x9243.
        DisplayModel {
            vendor_id: VENDOR_APPLE,
            product_id: 0x9243,
            name: "Apple Pro Display XDR",
            edid: EdidHint {
                manufacturer: "APP",
                products: &[],
            },
            report: ReportSpec {
                report_id: 0x01,
                report_len: 7,
                value_offset: 1,
                value_width: 4,
                min_raw: 400,
                max_raw: 60000,
            },
        },
        // LG UltraFine (27MD5KA / 4K panel, USB PID 0x9A40).
        DisplayModel {
            vendor_id: VENDOR_LG,
            product_id: 0x9A40,
            name: "LG UltraFine",
            edid: EdidHint {
                manufacturer: "GSM",
                products: &[0x5B10, 0x5B11, 0x5BC1, 0x5BC2],
            },
            report: ReportSpec {
                report_id: 0x00,
                report_len: 7,
                value_offset: 1,
                value_width: 2,
                min_raw: 400,
                max_raw: 54000,
            },
        },
        // LG UltraFine 24MD4KL (USB PID 0x9A63).
        DisplayModel {
            vendor_id: VENDOR_LG,
            product_id: 0x9A63,
            name: "LG UltraFine",
            edid: EdidHint {
                manufacturer: "GSM",
                products: &[0x5B10, 0x5B11, 0x5BC1, 0x5BC2],
            },
            report: ReportSpec {
                report_id: 0x00,
                report_len: 7,
                value_offset: 1,
                value_width: 2,
                min_raw: 400,
                max_raw: 54000,
            },
        },
        // LG UltraFine 27MD5KL (USB PID 0x9A70).
        DisplayModel {
            vendor_id: VENDOR_LG,
            product_id: 0x9A70,
            name: "LG UltraFine",
            edid: EdidHint {
                manufacturer: "GSM",
                products: &[0x5B10, 0x5B11, 0x5BC1, 0x5BC2],
            },
            report: ReportSpec {
                report_id: 0x00,
                report_len: 7,
                value_offset: 1,
                value_width: 2,
                min_raw: 400,
                max_raw: 54000,
            },
        },
    ];

    fn known_model(vendor_id: u16, product_id: u16) -> Option<&'static DisplayModel> {
        MODELS
            .iter()
            .find(|model| model.vendor_id == vendor_id && model.product_id == product_id)
    }

    /// One raw HID interface returned by the transport.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct RawDevice {
        /// Windows device interface path, used to open the device and as part
        /// of the stable ID when it can't be matched to a Windows display.
        path: String,
        vendor_id: u16,
        product_id: u16,
        usage_page: u16,
        usage: u16,
    }

    /// One Windows display, identified by its device interface path.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct WindowsDisplay {
        id: MonitorId,
    }

    /// The HID and Windows display calls the backend is built on.
    ///
    /// [`Win32`] is the real implementation. Tests script their own, so
    /// enumeration, clamping, matching and error handling are tested without
    /// real USB hardware.
    trait Transport: Send {
        /// All present HID interfaces.
        fn devices(&mut self) -> Result<Vec<RawDevice>>;

        /// All monitors Windows currently knows about.
        fn displays(&mut self) -> Vec<WindowsDisplay>;

        /// Reads a HID feature report through `HidD_GetFeature`.
        fn get_feature(&mut self, device: &RawDevice, report: &mut [u8]) -> Result<()>;

        /// Writes a HID feature report through `HidD_SetFeature`.
        fn set_feature(&mut self, device: &RawDevice, report: &[u8]) -> Result<()>;
    }

    /// One USB monitor the backend can control.
    #[derive(Debug, Clone)]
    struct UsbMonitor {
        info: MonitorInfo,
        device: RawDevice,
        report: ReportSpec,
    }

    impl UsbMonitor {
        fn info(&self) -> MonitorInfo {
            self.info.clone()
        }
    }

    /// The backend's logic, over any [`Transport`].
    struct Inner<T: Transport> {
        transport: T,
        /// USB monitors found at the last enumeration.
        monitors: Vec<UsbMonitor>,
    }

    impl<T: Transport> Inner<T> {
        fn new(transport: T) -> Self {
            Self {
                transport,
                monitors: Vec::new(),
            }
        }
    }

    impl<T: Transport> fmt::Debug for Inner<T> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_list()
                .entries(self.monitors.iter().map(UsbMonitor::info))
                .finish()
        }
    }

    fn find<'a>(monitors: &'a [UsbMonitor], id: &MonitorId) -> Result<&'a UsbMonitor> {
        monitors
            .iter()
            .find(|monitor| &monitor.info.id == id)
            .ok_or_else(|| Error::NotFound(id.clone()))
    }

    /// A stable ID for a USB monitor that couldn't be matched to a Windows
    /// display. The device path is unique per HID interface and doesn't
    /// depend on list order.
    fn unmatched_id(device: &RawDevice) -> MonitorId {
        MonitorId(format!(
            "USB\\VID_{:04X}&PID_{:04X}\\{}",
            device.vendor_id, device.product_id, device.path
        ))
    }

    fn layout_is_valid(spec: &ReportSpec) -> bool {
        spec.report_len > 0
            && spec.value_width > 0
            && spec.value_width <= 4
            && spec
                .value_offset
                .checked_add(spec.value_width)
                .is_some_and(|end| end <= spec.report_len)
            && spec.max_raw > spec.min_raw
    }

    fn write_le(buffer: &mut [u8], offset: usize, width: usize, value: u32) {
        for index in 0..width {
            if let Some(byte) = buffer.get_mut(offset + index) {
                *byte = ((value >> (index * 8)) & 0xFF) as u8;
            }
        }
    }

    fn read_le(buffer: &[u8], offset: usize, width: usize) -> Option<u32> {
        if width == 0 || width > 4 {
            return None;
        }
        let end = offset.checked_add(width)?;
        let bytes = buffer.get(offset..end)?;
        Some(
            bytes
                .iter()
                .enumerate()
                .fold(0u32, |value, (index, &byte)| {
                    value | (u32::from(byte) << (index * 8))
                }),
        )
    }

    /// Builds the feature report for writing `raw` to a device using `spec`.
    fn report_for(spec: &ReportSpec, raw: u32) -> Vec<u8> {
        let mut report = vec![0u8; spec.report_len];
        if let Some(first) = report.first_mut() {
            *first = spec.report_id;
        }
        write_le(&mut report, spec.value_offset, spec.value_width, raw);
        report
    }

    /// Converts a raw brightness reading to 0–100 %, clamping the raw value to
    /// the device's documented range first.
    fn percent_from_raw(spec: &ReportSpec, raw: u32) -> u16 {
        let span = spec.max_raw.saturating_sub(spec.min_raw);
        if span == 0 {
            return 0;
        }
        let clamped = raw.clamp(spec.min_raw, spec.max_raw);
        let scaled = u64::from(clamped - spec.min_raw) * 100 + u64::from(span) / 2;
        let percent = scaled / u64::from(span);
        u16::try_from(percent).unwrap_or(MAX_BRIGHTNESS)
    }

    /// Converts a 0–100 % brightness to the device's raw range, clamped to the
    /// range and rounded to the nearest raw step.
    fn raw_from_percent(spec: &ReportSpec, percent: u16) -> u32 {
        let percent = percent.min(MAX_BRIGHTNESS);
        let span = spec.max_raw.saturating_sub(spec.min_raw);
        let offset = (u64::from(percent) * u64::from(span) + 50) / 100;
        let raw = u64::from(spec.min_raw) + offset;
        u32::try_from(raw.clamp(u64::from(spec.min_raw), u64::from(spec.max_raw)))
            .unwrap_or(spec.max_raw)
    }

    impl<T: Transport> Backend for Inner<T> {
        fn kind(&self) -> BackendKind {
            BackendKind::Usb
        }

        fn enumerate(&mut self) -> Result<Vec<MonitorInfo>> {
            let raw_devices = self.transport.devices()?;
            let displays = self.transport.displays();
            let mut claimed = vec![false; displays.len()];
            let mut monitors = Vec::new();

            for device in raw_devices {
                if device.usage_page != MONITOR_USAGE_PAGE || device.usage != MONITOR_CONTROL_USAGE
                {
                    continue;
                }
                let Some(model) = known_model(device.vendor_id, device.product_id) else {
                    continue;
                };
                if !layout_is_valid(&model.report) {
                    continue;
                }

                // Match to a Windows display by the EDID in its device path.
                // Each display is claimed at most once so two USB interfaces
                // can't both take the same screen's ID.
                let matched = displays.iter().enumerate().find_map(|(index, display)| {
                    if claimed[index] {
                        return None;
                    }
                    let edid = EdidId::from_monitor_id(&display.id)?;
                    model.edid.matches(&edid).then_some(index)
                });
                let id = match matched {
                    Some(index) => {
                        claimed[index] = true;
                        displays[index].id.clone()
                    }
                    None => unmatched_id(&device),
                };

                monitors.push(UsbMonitor {
                    info: MonitorInfo {
                        id,
                        name: model.name.to_owned(),
                        kind: BackendKind::Usb,
                        silent: false,
                    },
                    device,
                    report: model.report,
                });
            }

            self.monitors = monitors;
            Ok(self.monitors.iter().map(UsbMonitor::info).collect())
        }

        fn capabilities(&mut self, _id: &MonitorId) -> Result<Option<String>> {
            // USB HID displays don't provide an MCCS capabilities string.
            Ok(None)
        }

        fn get_vcp(&mut self, id: &MonitorId, code: VcpCode) -> Result<VcpValue> {
            match code {
                vcp::BRIGHTNESS => self.get_brightness(id),
                _ => Err(Error::Unsupported(code)),
            }
        }

        fn set_vcp(&mut self, id: &MonitorId, code: VcpCode, value: u16) -> Result<()> {
            if code == vcp::FACTORY_RESET {
                return Err(Error::Refused(
                    "factory reset needs explicit user confirmation",
                ));
            }
            check_write(code, value, MAX_BRIGHTNESS)?;
            match code {
                vcp::BRIGHTNESS => self.set_brightness(id, value),
                _ => Err(Error::Unsupported(code)),
            }
        }

        fn get_brightness(&mut self, id: &MonitorId) -> Result<VcpValue> {
            let monitor = find(&self.monitors, id)?;
            if !layout_is_valid(&monitor.report) {
                return Err(Error::Os("invalid USB brightness report layout".into()));
            }
            let mut report = vec![0u8; monitor.report.report_len];
            if let Some(first) = report.first_mut() {
                *first = monitor.report.report_id;
            }
            self.transport.get_feature(&monitor.device, &mut report)?;
            let raw = read_le(
                &report,
                monitor.report.value_offset,
                monitor.report.value_width,
            )
            .ok_or_else(|| Error::Os("short USB brightness report".into()))?;
            Ok(VcpValue {
                current: percent_from_raw(&monitor.report, raw),
                max: MAX_BRIGHTNESS,
            })
        }

        fn set_brightness(&mut self, id: &MonitorId, value: u16) -> Result<()> {
            // Refuse out-of-range values before touching the device.
            check_write(vcp::BRIGHTNESS, value, MAX_BRIGHTNESS)?;
            let monitor = find(&self.monitors, id)?;
            if !layout_is_valid(&monitor.report) {
                return Err(Error::Os("invalid USB brightness report layout".into()));
            }
            let raw = raw_from_percent(&monitor.report, value);
            let report = report_for(&monitor.report, raw);
            self.transport.set_feature(&monitor.device, &report)
        }
    }

    /// A Windows HID handle, closed when dropped.
    struct OpenHid(HANDLE);

    impl Drop for OpenHid {
        fn drop(&mut self) {
            // SAFETY: the handle came from CreateFileW in `open_path` and is
            // closed exactly once here.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    /// The real [`Transport`]: enumerates HID interfaces and Windows displays
    /// through the Windows API.
    #[derive(Debug, Default)]
    struct Win32;

    impl Transport for Win32 {
        fn devices(&mut self) -> Result<Vec<RawDevice>> {
            // SAFETY: HidD_GetHidGuid takes no arguments and returns the GUID
            // by value.
            let guid = unsafe { HidD_GetHidGuid() };
            // SAFETY: the GUID is live for the call and the remaining
            // arguments select present device interfaces.
            let info_set = unsafe {
                SetupDiGetClassDevsW(
                    Some(&guid),
                    PCWSTR::null(),
                    None,
                    DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
                )
            }
            .map_err(|error| Error::Os(format!("SetupDiGetClassDevsW failed: {error}")))?;

            let result = enumerate_hid_devices(info_set, &guid);
            // SAFETY: `info_set` came from SetupDiGetClassDevsW above and is
            // destroyed exactly once here.
            let _ = unsafe { SetupDiDestroyDeviceInfoList(info_set) };
            result
        }

        fn displays(&mut self) -> Vec<WindowsDisplay> {
            let mut displays = Vec::new();
            for adapter_index in 0..MAX_ADAPTERS {
                let mut adapter = DISPLAY_DEVICEW {
                    cb: size_of::<DISPLAY_DEVICEW>() as u32,
                    ..Default::default()
                };
                // SAFETY: `adapter` has `cb` set, and a null device name asks
                // for the display adapters.
                let found =
                    unsafe { EnumDisplayDevicesW(PCWSTR::null(), adapter_index, &mut adapter, 0) };
                if !found.as_bool() {
                    break;
                }
                for monitor_index in 0..MAX_MONITORS_PER_ADAPTER {
                    let mut monitor = DISPLAY_DEVICEW {
                        cb: size_of::<DISPLAY_DEVICEW>() as u32,
                        ..Default::default()
                    };
                    // SAFETY: `adapter.DeviceName` is the NUL-terminated GDI
                    // display name Windows just returned, and `monitor` has
                    // `cb` set.
                    let found = unsafe {
                        EnumDisplayDevicesW(
                            PCWSTR(adapter.DeviceName.as_ptr()),
                            monitor_index,
                            &mut monitor,
                            EDD_GET_DEVICE_INTERFACE_NAME,
                        )
                    };
                    if !found.as_bool() {
                        break;
                    }
                    let path = utf16(&monitor.DeviceID);
                    if path.is_empty()
                        || displays
                            .iter()
                            .any(|display: &WindowsDisplay| display.id.0 == path)
                    {
                        continue;
                    }
                    displays.push(WindowsDisplay {
                        id: MonitorId(path),
                    });
                }
            }
            displays
        }

        fn get_feature(&mut self, device: &RawDevice, report: &mut [u8]) -> Result<()> {
            let handle = open_path(&device.path)?;
            let length = u32::try_from(report.len())
                .map_err(|_| Error::Os("HID feature report is too large".into()))?;
            // SAFETY: `handle` is an open HID device and `report` is a valid
            // mutable buffer of `length` bytes for the call.
            let ok = unsafe { HidD_GetFeature(handle.0, report.as_mut_ptr().cast(), length) };
            if ok != 0 {
                Ok(())
            } else {
                Err(Error::Os(format!(
                    "HidD_GetFeature failed: {}",
                    std::io::Error::last_os_error()
                )))
            }
        }

        fn set_feature(&mut self, device: &RawDevice, report: &[u8]) -> Result<()> {
            let handle = open_path(&device.path)?;
            let length = u32::try_from(report.len())
                .map_err(|_| Error::Os("HID feature report is too large".into()))?;
            // SAFETY: `handle` is an open HID device and `report` is a valid
            // buffer of `length` bytes for the call.
            let ok = unsafe { HidD_SetFeature(handle.0, report.as_ptr().cast(), length) };
            if ok != 0 {
                Ok(())
            } else {
                Err(Error::Os(format!(
                    "HidD_SetFeature failed: {}",
                    std::io::Error::last_os_error()
                )))
            }
        }
    }

    /// Enumerates every present HID interface and keeps the ones whose top-level
    /// collection is Monitor Control.
    fn enumerate_hid_devices(
        info_set: HDEVINFO,
        guid: &windows::core::GUID,
    ) -> Result<Vec<RawDevice>> {
        let mut devices = Vec::new();
        let mut index = 0u32;
        loop {
            let mut interface = SP_DEVICE_INTERFACE_DATA {
                cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
                ..Default::default()
            };
            // SAFETY: `info_set` is live and `interface` is a valid output
            // struct with `cbSize` set.
            let found =
                unsafe { SetupDiEnumDeviceInterfaces(info_set, None, guid, index, &mut interface) };
            if found.is_err() {
                break;
            }
            index += 1;
            let Some(path) = interface_path(info_set, &interface) else {
                continue;
            };
            if let Some(device) = read_device(&path) {
                devices.push(device);
            }
        }
        Ok(devices)
    }

    /// Reads the device interface path from one SetupAPI interface entry.
    fn interface_path(info_set: HDEVINFO, interface: &SP_DEVICE_INTERFACE_DATA) -> Option<String> {
        let mut required = 0u32;
        // The first call asks for the buffer size and is expected to fail with
        // ERROR_INSUFFICIENT_BUFFER.
        // SAFETY: `info_set` and `interface` are valid; no detail buffer is
        // passed, only the out-pointer for the required size.
        let _ = unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                info_set,
                interface,
                None,
                0,
                Some(&mut required),
                None,
            )
        };
        if required < size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32 {
            return None;
        }

        // `Vec<u32>` is 4-byte aligned, which SP_DEVICE_INTERFACE_DETAIL_DATA_W
        // requires, and holds the flexible DevicePath array after cbSize.
        let words = (required as usize).div_ceil(4);
        let mut buffer = vec![0u32; words];
        let detail = buffer
            .as_mut_ptr()
            .cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
        // SAFETY: `detail` points at a zeroed buffer large enough for the
        // struct header.
        unsafe {
            (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
        }
        let size = u32::try_from(buffer.len().checked_mul(4)?).ok()?;
        // SAFETY: `detail` points at a writable buffer of `size` bytes.
        let found = unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                info_set,
                interface,
                Some(detail),
                size,
                Some(&mut required),
                None,
            )
        };
        found.ok()?;

        // SAFETY: the successful call wrote the NUL-terminated UTF-16 path
        // starting at the DevicePath field inside the buffer.
        let path_ptr = unsafe { ptr::addr_of!((*detail).DevicePath).cast::<u16>() };
        let max_words = buffer.len().saturating_mul(2).saturating_sub(2);
        let mut length = 0usize;
        while length < max_words {
            // SAFETY: `length` is below the number of UTF-16 words allocated
            // in `buffer`.
            let unit = unsafe { *path_ptr.add(length) };
            if unit == 0 {
                break;
            }
            length += 1;
        }
        // SAFETY: the pointer is valid for `length` UTF-16 units in `buffer`.
        let path =
            String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(path_ptr, length) });
        (!path.is_empty()).then_some(path)
    }

    /// Reads the USB attributes, HID caps and product string of one HID path.
    /// Returns `None` for non-HID/non-Monitor-Control interfaces and devices
    /// that can't be opened.
    fn read_device(path: &str) -> Option<RawDevice> {
        let handle = open_path(path).ok()?;
        let mut attributes = HIDD_ATTRIBUTES {
            Size: size_of::<HIDD_ATTRIBUTES>() as u32,
            ..Default::default()
        };
        // SAFETY: `handle` is an open HID device and `attributes` has `Size` set.
        // Win32 `BOOLEAN` is `u8` (0 = false, nonzero = true).
        if unsafe { HidD_GetAttributes(handle.0, &mut attributes) } == 0 {
            return None;
        }

        let mut preparsed = PHIDP_PREPARSED_DATA::default();
        // SAFETY: `handle` is an open HID device and `preparsed` is a valid
        // out-pointer.
        if unsafe { HidD_GetPreparsedData(handle.0, &mut preparsed) } == 0 {
            return None;
        }
        let mut caps = HIDP_CAPS::default();
        // SAFETY: `preparsed` came from HidD_GetPreparsedData and `caps` is a
        // valid out-pointer.
        let status = unsafe { HidP_GetCaps(preparsed, &mut caps) };
        // SAFETY: `preparsed` is released exactly once here.
        let _ = unsafe { HidD_FreePreparsedData(preparsed) };
        if status != NTSTATUS(0) {
            return None;
        }
        if caps.UsagePage != MONITOR_USAGE_PAGE || caps.Usage != MONITOR_CONTROL_USAGE {
            return None;
        }

        Some(RawDevice {
            path: path.to_owned(),
            vendor_id: attributes.VendorID,
            product_id: attributes.ProductID,
            usage_page: caps.UsagePage,
            usage: caps.Usage,
        })
    }

    /// Opens a HID device path for feature report reads and writes.
    fn open_path(path: &str) -> Result<OpenHid> {
        let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        let access = GENERIC_READ.0 | GENERIC_WRITE.0;
        let share = FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0);
        // SAFETY: `wide` is a NUL-terminated UTF-16 path that lives for the
        // call; no security attributes or template handle are needed.
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                access,
                share,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }
        .map_err(|error| Error::Os(format!("cannot open HID device {path}: {error}")))?;
        Ok(OpenHid(handle))
    }

    /// Decodes a NUL-terminated UTF-16 string from Windows.
    fn utf16(text: &[u16]) -> String {
        let end = text
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(text.len());
        String::from_utf16_lossy(&text[..end]).trim().to_string()
    }

    /// USB HID backend for Apple Studio Display, Pro Display XDR and LG
    /// UltraFine monitors.
    ///
    /// Monitors are found by the first [`Backend::enumerate`]. Until then the
    /// backend knows none.
    pub struct UsbHidBackend(Inner<Win32>);

    impl UsbHidBackend {
        /// Creates a backend that talks to real USB HID monitors.
        pub fn new() -> Self {
            Self(Inner::new(Win32))
        }
    }

    impl Default for UsbHidBackend {
        fn default() -> Self {
            Self::new()
        }
    }

    impl fmt::Debug for UsbHidBackend {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            self.0.fmt(f)
        }
    }

    impl Backend for UsbHidBackend {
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

    #[cfg(test)]
    mod tests {
        use std::sync::{Arc, Mutex, MutexGuard};

        use super::*;

        /// A HID device as [`Fake`] simulates it.
        struct Simulated {
            raw: RawDevice,
            /// Current feature report bytes, including the report ID byte.
            report: Vec<u8>,
            present: bool,
        }

        /// What [`Fake`] has been told to do and has done so far.
        #[derive(Default)]
        struct Script {
            devices: Vec<Simulated>,
            displays: Vec<WindowsDisplay>,
            fail_gets: u32,
            fail_sets: u32,
            log: Vec<String>,
        }

        /// A scripted [`Transport`]: fake HID devices, Windows displays,
        /// injected failures and a log.
        #[derive(Clone, Default)]
        struct Fake(Arc<Mutex<Script>>);

        impl Fake {
            fn new(devices: impl IntoIterator<Item = Simulated>) -> Self {
                let script = Script {
                    devices: devices.into_iter().collect(),
                    ..Script::default()
                };
                Self(Arc::new(Mutex::new(script)))
            }

            fn with_displays(displays: impl IntoIterator<Item = WindowsDisplay>) -> Self {
                let script = Script {
                    displays: displays.into_iter().collect(),
                    ..Script::default()
                };
                Self(Arc::new(Mutex::new(script)))
            }

            fn add(&self, device: Simulated) {
                self.lock().devices.push(device);
            }

            fn backend(&self) -> Inner<Fake> {
                Inner::new(self.clone())
            }

            fn fail_next(&self, gets: u32, sets: u32) {
                let mut script = self.lock();
                script.fail_gets += gets;
                script.fail_sets += sets;
            }

            fn unplug(&self, path: &str) {
                let mut script = self.lock();
                if let Some(device) = script.devices.iter_mut().find(|d| d.raw.path == path) {
                    device.present = false;
                }
            }

            fn log(&self) -> Vec<String> {
                self.lock().log.clone()
            }

            fn stored_report(&self, path: &str) -> Option<Vec<u8>> {
                self.lock()
                    .devices
                    .iter()
                    .find(|d| d.raw.path == path)
                    .map(|d| d.report.clone())
            }

            fn lock(&self) -> MutexGuard<'_, Script> {
                self.0
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
            }
        }

        impl Transport for Fake {
            fn devices(&mut self) -> Result<Vec<RawDevice>> {
                let mut script = self.lock();
                script.log.push("devices".into());
                Ok(script
                    .devices
                    .iter()
                    .filter(|device| device.present)
                    .map(|device| device.raw.clone())
                    .collect())
            }

            fn displays(&mut self) -> Vec<WindowsDisplay> {
                self.lock().displays.clone()
            }

            fn get_feature(&mut self, device: &RawDevice, report: &mut [u8]) -> Result<()> {
                let mut script = self.lock();
                script.log.push(format!("get {}", device.path));
                if script.fail_gets > 0 {
                    script.fail_gets -= 1;
                    return Err(Error::Os("injected read failure".into()));
                }
                let simulated = script
                    .devices
                    .iter()
                    .find(|simulated| simulated.raw.path == device.path)
                    .ok_or_else(|| Error::Os("device disappeared".into()))?;
                if !simulated.present {
                    return Err(Error::Os("device unplugged".into()));
                }
                let count = report.len().min(simulated.report.len());
                report[..count].copy_from_slice(&simulated.report[..count]);
                Ok(())
            }

            fn set_feature(&mut self, device: &RawDevice, report: &[u8]) -> Result<()> {
                let mut script = self.lock();
                script.log.push(format!("set {}", device.path));
                if script.fail_sets > 0 {
                    script.fail_sets -= 1;
                    return Err(Error::Os("injected write failure".into()));
                }
                let simulated = script
                    .devices
                    .iter_mut()
                    .find(|simulated| simulated.raw.path == device.path)
                    .ok_or_else(|| Error::Os("device disappeared".into()))?;
                if !simulated.present {
                    return Err(Error::Os("device unplugged".into()));
                }
                simulated.report.clear();
                simulated.report.extend_from_slice(report);
                Ok(())
            }
        }

        const APPLE_PATH: &str =
            r"\\?\hid#vid_05ac&pid_1114&mi_07#7&1111&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        const LG_PATH: &str =
            r"\\?\hid#vid_043e&pid_9a40&mi_01#7&2222&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";

        fn display_path(key: &str) -> MonitorId {
            MonitorId(format!(
                r"\\?\DISPLAY#{key}#5&249ec5&0&UID4352#{{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}}"
            ))
        }

        fn model(vendor_id: u16, product_id: u16) -> &'static DisplayModel {
            match known_model(vendor_id, product_id) {
                Some(model) => model,
                None => panic!("test model {vendor_id:04x}:{product_id:04x} is in the table"),
            }
        }

        fn simulated(vendor_id: u16, product_id: u16, path: &str, raw: u32) -> Simulated {
            let model = model(vendor_id, product_id);
            Simulated {
                raw: RawDevice {
                    path: path.into(),
                    vendor_id,
                    product_id,
                    usage_page: MONITOR_USAGE_PAGE,
                    usage: MONITOR_CONTROL_USAGE,
                },
                report: report_for(&model.report, raw),
                present: true,
            }
        }

        fn apple(path: &str, raw: u32) -> Simulated {
            simulated(VENDOR_APPLE, 0x1114, path, raw)
        }

        fn lg(path: &str, raw: u32) -> Simulated {
            simulated(VENDOR_LG, 0x9A40, path, raw)
        }

        fn id(info: &MonitorInfo) -> MonitorId {
            info.id.clone()
        }

        #[test]
        fn lists_known_devices_as_usb_monitors() -> Result<()> {
            let fake = Fake::new([apple(APPLE_PATH, 20000), lg(LG_PATH, 27000)]);
            let mut backend = fake.backend();

            let monitors = backend.enumerate()?;
            assert_eq!(backend.kind(), BackendKind::Usb);
            assert_eq!(monitors.len(), 2);
            assert_eq!(monitors[0].name, "Apple Studio Display");
            assert_eq!(monitors[0].kind, BackendKind::Usb);
            assert_eq!(monitors[1].name, "LG UltraFine");
            assert_eq!(monitors[1].kind, BackendKind::Usb);
            assert_ne!(monitors[0].id, monitors[1].id);

            let apple_id = id(&monitors[0]);
            assert_eq!(backend.capabilities(&apple_id)?, None);
            Ok(())
        }

        #[test]
        fn ignores_unknown_devices_and_wrong_usage_collections() -> Result<()> {
            let mut unknown = apple(
                r"\\?\hid#vid_1234&pid_5678#1&1&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}",
                20000,
            );
            unknown.raw.vendor_id = 0x1234;
            unknown.raw.product_id = 0x5678;

            let mut audio = apple(
                r"\\?\hid#vid_05ac&pid_1114&mi_00#7&3333&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}",
                20000,
            );
            audio.raw.usage_page = 0x0001;

            let mut keyboard = apple(
                r"\\?\hid#vid_05ac&pid_1114&mi_01#7&4444&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}",
                20000,
            );
            keyboard.raw.usage = 0x0002;

            let fake = Fake::new([unknown, audio, keyboard, apple(APPLE_PATH, 20000)]);
            let mut backend = fake.backend();

            let monitors = backend.enumerate()?;
            assert_eq!(monitors.len(), 1);
            assert_eq!(monitors[0].name, "Apple Studio Display");
            Ok(())
        }

        #[test]
        fn matches_windows_displays_by_edid_manufacturer_and_product() -> Result<()> {
            let fake = Fake::with_displays([
                WindowsDisplay {
                    id: display_path("GSM5B10"),
                },
                WindowsDisplay {
                    id: display_path("APP1114"),
                },
            ]);
            fake.add(apple(APPLE_PATH, 20000));
            fake.add(lg(LG_PATH, 27000));
            let mut backend = fake.backend();

            let monitors = backend.enumerate()?;
            assert_eq!(monitors.len(), 2);
            assert_eq!(monitors[0].id, display_path("APP1114"));
            assert_eq!(monitors[1].id, display_path("GSM5B10"));

            // The matched IDs address the same monitor through the backend.
            assert_eq!(
                backend.get_brightness(&display_path("APP1114"))?,
                VcpValue {
                    current: 33,
                    max: 100
                }
            );
            assert_eq!(
                backend.get_brightness(&display_path("GSM5B10"))?,
                VcpValue {
                    current: 50,
                    max: 100
                }
            );
            Ok(())
        }

        #[test]
        fn unmatched_device_is_its_own_card_named_after_the_product() -> Result<()> {
            // A display from the same maker but a product code not known for
            // the UltraFine family is not matched.
            let fake = Fake::with_displays([WindowsDisplay {
                id: display_path("GSM9999"),
            }]);
            fake.add(lg(LG_PATH, 27000));
            let mut backend = fake.backend();

            let monitors = backend.enumerate()?;
            assert_eq!(monitors.len(), 1);
            assert_eq!(monitors[0].name, "LG UltraFine");
            assert_eq!(monitors[0].kind, BackendKind::Usb);
            assert_ne!(monitors[0].id, display_path("GSM9999"));
            assert!(monitors[0].id.0.starts_with("USB\\VID_043E&PID_9A40\\"));
            Ok(())
        }

        #[test]
        fn one_windows_display_is_matched_at_most_once() -> Result<()> {
            let fake = Fake::with_displays([WindowsDisplay {
                id: display_path("GSM5B10"),
            }]);
            fake.add(lg(LG_PATH, 27000));
            fake.add(lg(
                r"\\?\hid#vid_043e&pid_9a40&mi_01#7&2223&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}",
                40000,
            ));
            let mut backend = fake.backend();

            let monitors = backend.enumerate()?;
            assert_eq!(monitors.len(), 2);
            assert_eq!(monitors[0].id, display_path("GSM5B10"));
            assert!(monitors[1].id.0.starts_with("USB\\VID_043E&PID_9A40\\"));
            assert_ne!(monitors[0].id, monitors[1].id);
            Ok(())
        }

        #[test]
        fn reads_brightness_as_percentage() -> Result<()> {
            let fake = Fake::new([
                apple(APPLE_PATH, 400),
                apple(
                    r"\\?\hid#vid_05ac&pid_1114&mi_07#7&1112&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}",
                    20000,
                ),
                apple(
                    r"\\?\hid#vid_05ac&pid_1114&mi_07#7&1113&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}",
                    60000,
                ),
                lg(LG_PATH, 27200),
            ]);
            let mut backend = fake.backend();
            let monitors = backend.enumerate()?;

            assert_eq!(backend.get_brightness(&monitors[0].id)?.current, 0);
            assert_eq!(backend.get_brightness(&monitors[1].id)?.current, 33);
            assert_eq!(backend.get_brightness(&monitors[2].id)?.current, 100);
            assert_eq!(backend.get_brightness(&monitors[3].id)?.current, 50);

            // Brightness is also reachable through its VCP code.
            assert_eq!(
                backend.get_vcp(&monitors[1].id, vcp::BRIGHTNESS)?,
                VcpValue {
                    current: 33,
                    max: 100
                }
            );
            Ok(())
        }

        #[test]
        fn clamps_out_of_range_raw_readings() -> Result<()> {
            let fake = Fake::new([
                apple(APPLE_PATH, 0),
                apple(
                    r"\\?\hid#vid_05ac&pid_1114&mi_07#7&1112&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}",
                    100000,
                ),
                lg(LG_PATH, 0),
            ]);
            let mut backend = fake.backend();
            let monitors = backend.enumerate()?;

            assert_eq!(backend.get_brightness(&monitors[0].id)?.current, 0);
            assert_eq!(backend.get_brightness(&monitors[1].id)?.current, 100);
            assert_eq!(backend.get_brightness(&monitors[2].id)?.current, 0);
            Ok(())
        }

        #[test]
        fn writes_raw_range_for_percentage_and_reads_back() -> Result<()> {
            let fake = Fake::new([apple(APPLE_PATH, 20000), lg(LG_PATH, 27000)]);
            let mut backend = fake.backend();
            let monitors = backend.enumerate()?;
            let apple_id = id(&monitors[0]);
            let lg_id = id(&monitors[1]);

            backend.set_brightness(&apple_id, 50)?;
            let apple_model = model(VENDOR_APPLE, 0x1114);
            assert_eq!(
                fake.stored_report(APPLE_PATH),
                Some(report_for(&apple_model.report, 30200))
            );
            assert_eq!(backend.get_brightness(&apple_id)?.current, 50);

            backend.set_brightness(&apple_id, 0)?;
            assert_eq!(
                fake.stored_report(APPLE_PATH),
                Some(report_for(&apple_model.report, 400))
            );
            assert_eq!(backend.get_brightness(&apple_id)?.current, 0);

            backend.set_brightness(&apple_id, 100)?;
            assert_eq!(
                fake.stored_report(APPLE_PATH),
                Some(report_for(&apple_model.report, 60000))
            );
            assert_eq!(backend.get_brightness(&apple_id)?.current, 100);

            backend.set_brightness(&lg_id, 37)?;
            let lg_model = model(VENDOR_LG, 0x9A40);
            assert_eq!(
                fake.stored_report(LG_PATH),
                Some(report_for(&lg_model.report, 20232))
            );
            assert_eq!(backend.get_brightness(&lg_id)?.current, 37);
            // The LG report is unnumbered and uses two little-endian bytes
            // starting at byte 1.
            let stored = fake.stored_report(LG_PATH).unwrap_or_default();
            assert_eq!(stored.first().copied(), Some(0));
            assert_eq!(
                &stored[1..3],
                &[20232u16.to_le_bytes()[0], 20232u16.to_le_bytes()[1]]
            );
            Ok(())
        }

        #[test]
        fn values_above_100_are_rejected_without_a_write() -> Result<()> {
            let fake = Fake::new([apple(APPLE_PATH, 20000)]);
            let mut backend = fake.backend();
            let monitor_id = id(&backend.enumerate()?[0]);

            assert_eq!(
                backend.set_brightness(&monitor_id, 101),
                Err(Error::OutOfRange {
                    code: vcp::BRIGHTNESS,
                    value: 101,
                    max: 100,
                })
            );
            assert_eq!(fake.log(), ["devices"]);

            backend.set_brightness(&monitor_id, 100)?;
            assert_eq!(backend.get_brightness(&monitor_id)?.current, 100);
            Ok(())
        }

        #[test]
        fn only_brightness_is_supported() -> Result<()> {
            let fake = Fake::new([apple(APPLE_PATH, 20000)]);
            let mut backend = fake.backend();
            let monitor_id = id(&backend.enumerate()?[0]);

            assert_eq!(
                backend.get_vcp(&monitor_id, vcp::CONTRAST),
                Err(Error::Unsupported(vcp::CONTRAST))
            );
            assert_eq!(
                backend.set_vcp(&monitor_id, vcp::CONTRAST, 50),
                Err(Error::Unsupported(vcp::CONTRAST))
            );
            assert!(matches!(
                backend.set_vcp(&monitor_id, vcp::FACTORY_RESET, 1),
                Err(Error::Refused(_))
            ));
            assert_eq!(fake.log(), ["devices"]);
            Ok(())
        }

        #[test]
        fn unknown_monitor_is_not_found() -> Result<()> {
            let fake = Fake::new([apple(APPLE_PATH, 20000)]);
            let mut backend = fake.backend();
            backend.enumerate()?;
            let other = MonitorId(r"USB\VID_0000&PID_0000\missing".into());

            assert_eq!(
                backend.get_brightness(&other),
                Err(Error::NotFound(other.clone()))
            );
            assert_eq!(
                backend.set_brightness(&other, 50),
                Err(Error::NotFound(other))
            );
            assert_eq!(fake.log(), ["devices"]);
            Ok(())
        }

        #[test]
        fn unplug_during_a_write_is_an_error_without_panicking() -> Result<()> {
            let fake = Fake::new([apple(APPLE_PATH, 20000)]);
            let mut backend = fake.backend();
            let monitor_id = id(&backend.enumerate()?[0]);

            fake.unplug(APPLE_PATH);

            assert!(matches!(
                backend.set_brightness(&monitor_id, 40),
                Err(Error::Os(_))
            ));
            assert!(matches!(
                backend.get_brightness(&monitor_id),
                Err(Error::Os(_))
            ));
            // A fresh enumeration no longer lists the unplugged display.
            assert!(backend.enumerate()?.is_empty());
            assert_eq!(
                backend.set_brightness(&monitor_id, 40),
                Err(Error::NotFound(monitor_id))
            );
            Ok(())
        }

        #[test]
        fn failed_reads_and_writes_are_reported() -> Result<()> {
            let fake = Fake::new([apple(APPLE_PATH, 20000)]);
            let mut backend = fake.backend();
            let monitor_id = id(&backend.enumerate()?[0]);
            fake.fail_next(1, 1);

            assert_eq!(
                backend.get_brightness(&monitor_id),
                Err(Error::Os("injected read failure".into()))
            );
            assert_eq!(
                backend.set_brightness(&monitor_id, 30),
                Err(Error::Os("injected write failure".into()))
            );
            Ok(())
        }

        #[test]
        fn real_backend_lists_nothing_until_enumerated() {
            let mut backend = UsbHidBackend::default();
            let other = MonitorId(r"USB\VID_0000&PID_0000\missing".into());

            assert_eq!(backend.kind(), BackendKind::Usb);
            // Never enumerated, so no HID device was opened and none is known.
            assert_eq!(
                backend.get_brightness(&other),
                Err(Error::NotFound(other.clone()))
            );
            assert_eq!(
                backend.set_brightness(&other, 50),
                Err(Error::NotFound(other))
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

    /// USB HID backend. Not available on this operating system: no monitors are
    /// listed and brightness calls return [`Error::NotImplemented`].
    #[derive(Debug, Default)]
    pub struct UsbHidBackend;

    impl UsbHidBackend {
        pub fn new() -> Self {
            Self
        }
    }

    impl Backend for UsbHidBackend {
        fn kind(&self) -> BackendKind {
            BackendKind::Usb
        }

        fn enumerate(&mut self) -> Result<Vec<MonitorInfo>> {
            Ok(Vec::new())
        }

        fn capabilities(&mut self, _id: &MonitorId) -> Result<Option<String>> {
            // USB HID displays have no MCCS capabilities string.
            Ok(None)
        }

        fn get_vcp(&mut self, _id: &MonitorId, code: VcpCode) -> Result<VcpValue> {
            Err(Error::Unsupported(code))
        }

        fn set_vcp(&mut self, _id: &MonitorId, code: VcpCode, _value: u16) -> Result<()> {
            Err(Error::Unsupported(code))
        }

        fn get_brightness(&mut self, _id: &MonitorId) -> Result<VcpValue> {
            Err(Error::NotImplemented("USB HID backend"))
        }

        fn set_brightness(&mut self, _id: &MonitorId, _value: u16) -> Result<()> {
            Err(Error::NotImplemented("USB HID backend"))
        }
    }
}

pub use imp::UsbHidBackend;
