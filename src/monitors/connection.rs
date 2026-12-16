//! How a monitor is connected, and whether hardware control is possible.
//!
//! Lumenix asks Windows, read-only, how each monitor is attached: the display
//! adapter name (DisplayLink adapters are named like `DisplayLink USB Device`),
//! the DisplayConfig output technology (HDMI, DisplayPort, internal, ...), and
//! the device paths that may contain an MST or dock hint. The Windows calls
//! only gather strings and numbers; all decisions live in pure mapping
//! functions so they can be tested with sample values.
//!
//! [`detect`] calls Windows APIs and may take a few milliseconds, so run it
//! off the UI thread, or use [`detect_in_background`]. When the connection
//! cannot be told reliably the result is [`Connection::Unknown`].

use std::fmt;
use std::sync::mpsc::{self, Receiver};

use super::MonitorId;

/// How a monitor is connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Connection {
    /// A monitor plugged straight into the graphics adapter over HDMI, DVI,
    /// VGA or DisplayPort.
    Direct,
    /// A USB-C connection, including DisplayPort over a USB-C tunnel.
    UsbC,
    /// A Thunderbolt or USB4 connection (usually through a dock).
    Thunderbolt,
    /// A monitor behind a DisplayPort MST (Multi-Stream Transport) hub.
    MstHub,
    /// A monitor on a DisplayLink dock or adapter. Hardware control isn't
    /// possible because DisplayLink creates a virtual display adapter.
    DisplayLink,
    /// A built-in laptop panel.
    Internal,
    /// Windows didn't report enough to tell reliably.
    Unknown,
}

impl Connection {
    /// Short base label without the connector type.
    pub fn label(self) -> &'static str {
        match self {
            Self::Direct => "Direct",
            Self::UsbC => "USB-C",
            Self::Thunderbolt => "Thunderbolt",
            Self::MstHub => "MST hub",
            Self::DisplayLink => "DisplayLink dock",
            Self::Internal => "Built-in",
            Self::Unknown => "Unknown",
        }
    }

    /// Short label for the monitor card, with the connector where it helps,
    /// for example `Direct (HDMI)`, `USB-C`, `MST hub` or `Built-in`.
    pub fn label_for(self, output_technology: OutputTechnology) -> &'static str {
        match self {
            Self::Direct => match output_technology {
                OutputTechnology::Hdmi => "Direct (HDMI)",
                OutputTechnology::DisplayPortExternal => "Direct (DisplayPort)",
                OutputTechnology::DisplayPortUsbTunnel => "Direct (USB-C)",
                OutputTechnology::Dvi => "Direct (DVI)",
                OutputTechnology::Vga => "Direct (VGA)",
                _ => "Direct",
            },
            other => other.label(),
        }
    }

    /// Explanation line for the monitor card and Settings when hardware
    /// control is limited. `None` when it should work normally.
    ///
    /// DisplayLink always reports that hardware control isn't possible,
    /// because its virtual adapter cannot pass DDC/CI to the monitor.
    pub fn explanation(self) -> Option<&'static str> {
        match self {
            Self::Direct | Self::Internal => None,
            Self::DisplayLink => Some(
                "Connected through a DisplayLink dock, so hardware control isn't possible. Using software dimming.",
            ),
            Self::MstHub => Some(
                "Connected through an MST hub. Some MST hubs don't pass DDC/CI through, so hardware control may be limited. Software dimming is used when it isn't available.",
            ),
            Self::UsbC => Some(
                "Connected over USB-C. Some USB-C docks and adapters don't pass DDC/CI through, so hardware control may be limited. Software dimming is used when it isn't available.",
            ),
            Self::Thunderbolt => Some(
                "Connected over Thunderbolt. Some docks don't pass DDC/CI through, so hardware control may be limited. Software dimming is used when it isn't available.",
            ),
            Self::Unknown => Some(
                "Lumenix couldn't tell how this monitor is connected, so hardware control depends on the monitor answering DDC/CI.",
            ),
        }
    }

    /// Whether hardware control is possible for this connection type.
    ///
    /// DisplayLink is the only connection that can never carry DDC/CI or WMI
    /// brightness control. The other types can, even if a dock or hub blocks it
    /// in practice, so the monitor's own answers still decide.
    pub const fn hardware_control_possible(self) -> bool {
        !matches!(self, Self::DisplayLink)
    }
}

impl fmt::Display for Connection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Output connector type, mirroring the relevant
/// `DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY` values from Windows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum OutputTechnology {
    /// Built-in panel connection (`DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL`).
    Internal,
    /// External DisplayPort connector (`..._DISPLAYPORT_EXTERNAL`).
    DisplayPortExternal,
    /// Embedded DisplayPort, normally a laptop panel (`..._DISPLAYPORT_EMBEDDED`).
    DisplayPortEmbedded,
    /// DisplayPort tunneled over USB-C/USB4 (`..._DISPLAYPORT_USB_TUNNEL`).
    DisplayPortUsbTunnel,
    /// HDMI connector (`..._HDMI`).
    Hdmi,
    /// DVI connector (`..._DVI`).
    Dvi,
    /// VGA / HD15 connector (`..._HD15`).
    Vga,
    /// LVDS connector, normally a built-in laptop panel (`..._LVDS`).
    Lvds,
    /// A connector Windows identifies as something else.
    Other,
    /// Windows did not report a usable connector type.
    #[default]
    Unknown,
}

impl OutputTechnology {
    /// Map the raw `DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY` integer Windows
    /// reports. Values that don't describe a direct connector become
    /// [`OutputTechnology::Unknown`] rather than a guess.
    pub const fn from_raw(raw: i32) -> Self {
        match raw {
            i32::MIN => Self::Internal, // 0x80000000, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL
            -1 => Self::Other,          // DISPLAYCONFIG_OUTPUT_TECHNOLOGY_OTHER
            0 => Self::Vga,             // HD15
            4 => Self::Dvi,
            5 => Self::Hdmi,
            6 => Self::Lvds,
            10 => Self::DisplayPortExternal,
            11 => Self::DisplayPortEmbedded,
            13 => Self::Internal, // embedded UDI
            18 => Self::DisplayPortUsbTunnel,
            _ => Self::Unknown,
        }
    }

    /// Map an output technology name, accepting names as written in the
    /// Windows header (`DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI`) or plain labels
    /// such as `HDMI` and `DisplayPort external`.
    pub fn from_name(name: &str) -> Self {
        let trimmed = name.trim();
        let trimmed = trimmed
            .strip_prefix("DISPLAYCONFIG_OUTPUT_TECHNOLOGY_")
            .unwrap_or(trimmed);
        let normalized: String = trimmed
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() {
                    ch.to_ascii_uppercase()
                } else {
                    '_'
                }
            })
            .collect();
        match normalized.trim_matches('_') {
            "INTERNAL" => Self::Internal,
            "DISPLAYPORT_EXTERNAL" | "DISPLAYPORTEXTERNAL" | "DP_EXTERNAL" => {
                Self::DisplayPortExternal
            }
            "DISPLAYPORT_EMBEDDED" | "DISPLAYPORTEMBEDDED" | "DP_EMBEDDED" => {
                Self::DisplayPortEmbedded
            }
            "DISPLAYPORT_USB_TUNNEL" | "DISPLAYPORTUSB_TUNNEL" | "DISPLAYPORTUSB" => {
                Self::DisplayPortUsbTunnel
            }
            "HDMI" => Self::Hdmi,
            "DVI" => Self::Dvi,
            "HD15" | "VGA" => Self::Vga,
            "LVDS" => Self::Lvds,
            "OTHER" => Self::Other,
            _ => Self::Unknown,
        }
    }
}

/// What Windows exposed about one monitor's connection.
///
/// All fields are gathered read-only by [`detect`] (or supplied by tests) and
/// the mapping in [`classify`] and [`describe`] uses only these values, so the
/// connection rules are easier to read and test than on the Windows side.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConnectionHints {
    /// Friendly adapter / driver name, e.g. `"DisplayLink USB Device"` or
    /// `"NVIDIA GeForce RTX 4070"`.
    pub adapter_name: String,
    /// Device path of the display adapter, e.g. `USB\VID_17E9&PID_...` or
    /// `PCI\VEN_10DE...`.
    pub adapter_path: String,
    /// Device path of the monitor itself, normally the beginning of its
    /// [`MonitorId`].
    pub device_path: String,
    /// Optional topology hint from Windows, for example an MST hub or USB4
    /// path when the driver reports one.
    pub topology: String,
    /// Connector type reported by DisplayConfig.
    pub output_technology: OutputTechnology,
}

/// Detected connection, its label and its note for the monitor card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionInfo {
    pub connection: Connection,
    /// Short label such as `Direct (HDMI)` or `MST hub`.
    pub label: &'static str,
    /// Explanation shown when hardware control is limited, otherwise `None`.
    pub explanation: Option<&'static str>,
    /// Connector type Windows reported, when it was available.
    pub output_technology: OutputTechnology,
}

impl ConnectionInfo {
    /// A direct connection with no note.
    ///
    /// Used when connection detection isn't wired in, such as the worker's
    /// default test options.
    pub const fn direct() -> Self {
        Self {
            connection: Connection::Direct,
            label: "Direct",
            explanation: None,
            output_technology: OutputTechnology::Unknown,
        }
    }
}

/// Decide how a monitor is connected from the strings Windows gathered.
///
/// The checks go from the most specific and reliable to the least:
/// 1. DisplayLink adapter or vendor (hardware control can never work).
/// 2. Internal panel connector.
/// 3. Explicit MST indication in the device path or topology.
/// 4. Thunderbolt / USB4 hint.
/// 5. USB-C hint or DisplayPort-over-USB tunnel.
/// 6. A direct external connector (HDMI, DisplayPort, DVI, VGA).
/// 7. [`Connection::Unknown`] when none of the above applies.
pub fn classify(hints: &ConnectionHints) -> Connection {
    if is_display_link(hints) {
        return Connection::DisplayLink;
    }
    if matches!(
        hints.output_technology,
        OutputTechnology::Internal | OutputTechnology::DisplayPortEmbedded | OutputTechnology::Lvds
    ) {
        return Connection::Internal;
    }
    if has_mst_hint(hints) {
        return Connection::MstHub;
    }
    if has_hint(hints, &["thunderbolt", "usb4"]) {
        return Connection::Thunderbolt;
    }
    if hints.output_technology == OutputTechnology::DisplayPortUsbTunnel
        || has_hint(
            hints,
            &["usb-c", "usbc", "usb_c", "type-c", "typec", "type_c"],
        )
    {
        return Connection::UsbC;
    }
    match hints.output_technology {
        OutputTechnology::Hdmi
        | OutputTechnology::DisplayPortExternal
        | OutputTechnology::Dvi
        | OutputTechnology::Vga => Connection::Direct,
        _ => Connection::Unknown,
    }
}

/// Build the connection classification, card label, note and keep the raw
/// output technology for reports.
pub fn describe(hints: &ConnectionHints) -> ConnectionInfo {
    let connection = classify(hints);
    ConnectionInfo {
        connection,
        label: connection.label_for(hints.output_technology),
        explanation: connection.explanation(),
        output_technology: hints.output_technology,
    }
}

/// Detect how a monitor is connected.
///
/// This calls read-only Windows APIs (DisplayConfig and `EnumDisplayDevices`)
/// and may take a few milliseconds. Run it off the UI thread; the app can use
/// [`detect_in_background`] instead.
pub fn detect(id: &MonitorId) -> ConnectionInfo {
    describe(&gather_hints(id))
}

/// Detect how a monitor is connected on a background thread.
pub fn detect_in_background(id: MonitorId) -> Receiver<ConnectionInfo> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        // The receiver may have been dropped while Windows was answering.
        let _ = sender.send(detect(&id));
    });
    receiver
}

/// Whether any of the gathered strings contains one of `needles`.
fn has_hint(hints: &ConnectionHints, needles: &[&str]) -> bool {
    [
        hints.adapter_name.as_str(),
        hints.adapter_path.as_str(),
        hints.device_path.as_str(),
        hints.topology.as_str(),
    ]
    .iter()
    .any(|field| {
        let lower = field.to_ascii_lowercase();
        needles.iter().any(|needle| lower.contains(needle))
    })
}

fn is_display_link(hints: &ConnectionHints) -> bool {
    has_hint(
        hints,
        &["displaylink", "vid_17e9", "vid&000217e9", "vid17e9"],
    )
}

fn has_mst_hint(hints: &ConnectionHints) -> bool {
    if has_hint(
        hints,
        &[
            "mst hub",
            "mst-hub",
            "mst_hub",
            "msthub",
            "multistream",
            "multi-stream",
        ],
    ) {
        return true;
    }
    [
        hints.adapter_name.as_str(),
        hints.adapter_path.as_str(),
        hints.device_path.as_str(),
        hints.topology.as_str(),
    ]
    .iter()
    .any(|field| has_token(field, "mst"))
}

/// Whether `text` contains `token` as a whole word, ignoring case, so random
/// letters inside `SYSTEM` or a hardware ID don't look like an MST indicator.
fn has_token(text: &str, token: &str) -> bool {
    text.split(|ch: char| !ch.is_ascii_alphanumeric())
        .any(|word| word.eq_ignore_ascii_case(token))
}

/// Decode a NUL-terminated UTF-16 string from Windows.
#[cfg(windows)]
fn utf16(text: &[u16]) -> String {
    let end = text
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(text.len());
    String::from_utf16_lossy(&text[..end]).trim().to_string()
}

/// Gather the connection hints from Windows, read-only.
#[cfg(windows)]
fn gather_hints(id: &MonitorId) -> ConnectionHints {
    use windows::Win32::Devices::Display::{
        DISPLAYCONFIG_ADAPTER_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_ADAPTER_NAME,
        DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_MODE_INFO,
        DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_TARGET_DEVICE_NAME, DisplayConfigGetDeviceInfo,
        GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
    };
    use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS};
    use windows::Win32::Graphics::Gdi::{DISPLAY_DEVICEW, EnumDisplayDevicesW};
    use windows::core::PCWSTR;

    use std::mem::size_of;

    /// Enough adapters and monitors per adapter for any normal desktop.
    const MAX_ADAPTERS: u32 = 32;
    const MAX_MONITORS_PER_ADAPTER: u32 = 32;

    /// `EDD_GET_DEVICE_INTERFACE_NAME`: makes `EnumDisplayDevicesW` return the
    /// monitor's device interface path, matching [`MonitorId`].
    const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 1;

    struct DisplayPath {
        monitor_path: String,
        adapter_path: String,
        output_technology: OutputTechnology,
    }

    fn active_display_paths() -> Vec<DisplayPath> {
        // The display layout can change while querying, so retry a few times.
        for _ in 0..4 {
            let mut path_count = 0u32;
            let mut mode_count = 0u32;
            // SAFETY: the two out-pointers are valid for the call.
            let status = unsafe {
                GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
            };
            if status != ERROR_SUCCESS {
                return Vec::new();
            }
            if path_count == 0 || path_count > 1024 {
                return Vec::new();
            }
            let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
            let mut modes = if mode_count == 0 {
                Vec::new()
            } else {
                vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize]
            };
            // SAFETY: the buffers have exactly the element counts returned by
            // `GetDisplayConfigBufferSizes`, and the counts are valid out-pointers.
            let status = unsafe {
                QueryDisplayConfig(
                    QDC_ONLY_ACTIVE_PATHS,
                    &mut path_count,
                    paths.as_mut_ptr(),
                    &mut mode_count,
                    if modes.is_empty() {
                        std::ptr::null_mut()
                    } else {
                        modes.as_mut_ptr()
                    },
                    None,
                )
            };
            if status == ERROR_INSUFFICIENT_BUFFER {
                continue;
            }
            if status != ERROR_SUCCESS {
                return Vec::new();
            }
            paths.truncate(path_count as usize);

            return paths
                .iter()
                .map(|path| {
                    let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
                    target.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
                    target.header.size = size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
                    target.header.adapterId = path.targetInfo.adapterId;
                    target.header.id = path.targetInfo.id;
                    // SAFETY: `target` starts with a valid device-info header
                    // whose size matches the struct, as the API requires.
                    let target_status = unsafe { DisplayConfigGetDeviceInfo(&mut target.header) };
                    let monitor_path = if target_status == 0 {
                        utf16(&target.monitorDevicePath)
                    } else {
                        String::new()
                    };

                    let mut adapter = DISPLAYCONFIG_ADAPTER_NAME::default();
                    adapter.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_ADAPTER_NAME;
                    adapter.header.size = size_of::<DISPLAYCONFIG_ADAPTER_NAME>() as u32;
                    adapter.header.adapterId = path.targetInfo.adapterId;
                    // SAFETY: `adapter` starts with a valid device-info header
                    // whose size matches the struct, as the API requires.
                    let adapter_status = unsafe { DisplayConfigGetDeviceInfo(&mut adapter.header) };
                    let adapter_path = if adapter_status == 0 {
                        utf16(&adapter.adapterDevicePath)
                    } else {
                        String::new()
                    };

                    DisplayPath {
                        monitor_path,
                        adapter_path,
                        output_technology: OutputTechnology::from_raw(
                            path.targetInfo.outputTechnology.0,
                        ),
                    }
                })
                .collect();
        }
        Vec::new()
    }

    fn adapter_for_monitor(monitor_path: &str) -> (String, String) {
        for adapter_index in 0..MAX_ADAPTERS {
            let mut adapter = DISPLAY_DEVICEW {
                cb: size_of::<DISPLAY_DEVICEW>() as u32,
                ..Default::default()
            };
            // SAFETY: `adapter` has `cb` set, and a null device name asks for
            // the display adapters.
            let found =
                unsafe { EnumDisplayDevicesW(PCWSTR::null(), adapter_index, &mut adapter, 0) };
            if !found.as_bool() {
                break;
            }
            let adapter_name = utf16(&adapter.DeviceString);
            let adapter_id = utf16(&adapter.DeviceID);
            for monitor_index in 0..MAX_MONITORS_PER_ADAPTER {
                let mut monitor = DISPLAY_DEVICEW {
                    cb: size_of::<DISPLAY_DEVICEW>() as u32,
                    ..Default::default()
                };
                // SAFETY: `adapter.DeviceName` is the NUL-terminated GDI
                // device name Windows just returned, and `monitor` has `cb` set.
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
                if paths_match(&utf16(&monitor.DeviceID), monitor_path) {
                    return (adapter_name, adapter_id);
                }
            }
        }
        (String::new(), String::new())
    }

    let monitor_path = id.0.as_str();
    let mut hints = ConnectionHints {
        device_path: id.0.clone(),
        ..ConnectionHints::default()
    };

    if let Some(path) = active_display_paths()
        .into_iter()
        .find(|path| paths_match(&path.monitor_path, monitor_path))
    {
        hints.output_technology = path.output_technology;
        hints.adapter_path = path.adapter_path;
    }

    let (adapter_name, adapter_id) = adapter_for_monitor(monitor_path);
    hints.adapter_name = adapter_name;
    if hints.adapter_path.is_empty() {
        hints.adapter_path = adapter_id;
    }
    hints
}

/// The Windows hints aren't available off Windows.
#[cfg(not(windows))]
fn gather_hints(id: &MonitorId) -> ConnectionHints {
    ConnectionHints {
        device_path: id.0.clone(),
        ..ConnectionHints::default()
    }
}

/// Compare Windows device paths, ignoring case, the `\\?\` prefix and a
/// numeric suffix added when one path has several physical monitors.
pub(crate) fn paths_match(a: &str, b: &str) -> bool {
    fn normalize(path: &str) -> String {
        let mut normalized = path.trim().trim_start_matches(r"\\?\").replace('/', "\\");
        if let Some((head, tail)) = normalized.rsplit_once('#')
            && !tail.is_empty()
            && tail.bytes().all(|byte| byte.is_ascii_digit())
        {
            normalized = head.to_string();
        }
        normalized.to_ascii_lowercase()
    }

    let a = normalize(a);
    let b = normalize(b);
    !a.is_empty() && a == b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hints(
        adapter_name: &str,
        adapter_path: &str,
        device_path: &str,
        topology: &str,
        output_technology: OutputTechnology,
    ) -> ConnectionHints {
        ConnectionHints {
            adapter_name: adapter_name.to_owned(),
            adapter_path: adapter_path.to_owned(),
            device_path: device_path.to_owned(),
            topology: topology.to_owned(),
            output_technology,
        }
    }

    fn direct_hints(output_technology: OutputTechnology) -> ConnectionHints {
        hints(
            "NVIDIA GeForce RTX 4070",
            r"PCI\VEN_10DE&DEV_2786",
            r"\\?\DISPLAY#DEL41A0#5&1a2b3c&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}",
            "",
            output_technology,
        )
    }

    #[test]
    fn direct_connectors_get_labels_with_the_port() {
        let hdmi = describe(&direct_hints(OutputTechnology::Hdmi));
        assert_eq!(hdmi.connection, Connection::Direct);
        assert_eq!(hdmi.label, "Direct (HDMI)");
        assert_eq!(hdmi.explanation, None);

        let dp = describe(&direct_hints(OutputTechnology::DisplayPortExternal));
        assert_eq!(dp.connection, Connection::Direct);
        assert_eq!(dp.label, "Direct (DisplayPort)");
        assert_eq!(dp.explanation, None);

        let dvi = describe(&direct_hints(OutputTechnology::Dvi));
        assert_eq!(dvi.connection, Connection::Direct);
        assert_eq!(dvi.label, "Direct (DVI)");

        let vga = describe(&direct_hints(OutputTechnology::Vga));
        assert_eq!(vga.connection, Connection::Direct);
        assert_eq!(vga.label, "Direct (VGA)");
    }

    #[test]
    fn built_in_panels_are_internal() {
        for technology in [
            OutputTechnology::Internal,
            OutputTechnology::DisplayPortEmbedded,
            OutputTechnology::Lvds,
        ] {
            let info = describe(&hints(
                "Intel(R) UHD Graphics",
                r"PCI\VEN_8086&DEV_A7A0",
                r"\\?\DISPLAY#CMN1621#5&1234&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}",
                "",
                technology,
            ));
            assert_eq!(info.connection, Connection::Internal);
            assert_eq!(info.label, "Built-in");
            assert_eq!(info.explanation, None);
        }
    }

    #[test]
    fn displaylink_adapter_and_vendor_id_are_detected() {
        let by_name = describe(&hints(
            "DisplayLink USB Device",
            r"USB\VID_17E9&PID_4301",
            r"\\?\DISPLAY#DL1234#5&1&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}",
            "",
            OutputTechnology::Hdmi,
        ));
        assert_eq!(by_name.connection, Connection::DisplayLink);
        assert_eq!(by_name.label, "DisplayLink dock");
        let note = by_name.explanation.unwrap_or("");
        assert!(note.contains("DisplayLink dock"));
        assert!(note.contains("hardware control isn't possible"));
        assert!(note.contains("software dimming"));
        assert!(!Connection::DisplayLink.hardware_control_possible());

        // The vendor ID alone is enough when the adapter name is missing.
        let by_path = describe(&hints(
            "",
            r"USB\VID_17E9&PID_4301",
            "",
            "",
            OutputTechnology::Unknown,
        ));
        assert_eq!(by_path.connection, Connection::DisplayLink);
    }

    #[test]
    fn displaylink_always_reports_no_hardware_control() {
        for technology in [
            OutputTechnology::Internal,
            OutputTechnology::DisplayPortExternal,
            OutputTechnology::DisplayPortEmbedded,
            OutputTechnology::DisplayPortUsbTunnel,
            OutputTechnology::Hdmi,
            OutputTechnology::Dvi,
            OutputTechnology::Vga,
            OutputTechnology::Lvds,
            OutputTechnology::Other,
            OutputTechnology::Unknown,
        ] {
            let info = describe(&hints(
                "DisplayLink USB Device",
                r"USB\VID_17E9&PID_4301",
                "",
                "",
                technology,
            ));
            assert_eq!(info.connection, Connection::DisplayLink);
            assert!(
                info.explanation
                    .unwrap_or("")
                    .contains("hardware control isn't possible"),
                "missing DisplayLink limitation for {technology:?}"
            );
            assert!(!info.connection.hardware_control_possible());
        }
    }

    #[test]
    fn mst_hub_is_detected_from_paths_and_topology() {
        let from_path = describe(&hints(
            "NVIDIA GeForce RTX 4070",
            r"PCI\VEN_10DE&DEV_2786",
            r"\\?\DISPLAY#DEL41A0#MST#5&1a2b3c&0&UID4352",
            "",
            OutputTechnology::DisplayPortExternal,
        ));
        assert_eq!(from_path.connection, Connection::MstHub);
        assert_eq!(from_path.label, "MST hub");
        assert!(from_path.explanation.unwrap_or("").contains("MST hub"));

        let from_topology = describe(&hints(
            "AMD Radeon RX 7900",
            r"PCI\VEN_1002&DEV_744C",
            "",
            "DisplayPort MST hub",
            OutputTechnology::DisplayPortExternal,
        ));
        assert_eq!(from_topology.connection, Connection::MstHub);
    }

    #[test]
    fn mst_letters_inside_another_word_are_not_a_hint() {
        let info = describe(&hints(
            "NVIDIA GeForce RTX 4070",
            r"PCI\VEN_10DE&DEV_2786",
            r"\\?\DISPLAY#SYSTEM#5&1a2b3c&0&UID4352",
            "system topology",
            OutputTechnology::Hdmi,
        ));
        assert_eq!(info.connection, Connection::Direct);
        assert_eq!(info.label, "Direct (HDMI)");
    }

    #[test]
    fn usb_c_and_thunderbolt_are_detected() {
        let tunnel = describe(&hints(
            "Intel(R) Arc(TM) Graphics",
            r"PCI\VEN_8086&DEV_7D55",
            r"\\?\DISPLAY#DEL41A0#5&1a2b3c&0&UID4352",
            "",
            OutputTechnology::DisplayPortUsbTunnel,
        ));
        assert_eq!(tunnel.connection, Connection::UsbC);
        assert_eq!(tunnel.label, "USB-C");
        assert!(tunnel.explanation.unwrap_or("").contains("USB-C"));

        let named_usbc = describe(&hints(
            "Intel(R) Graphics",
            r"USB\VID_8086&PID_1111",
            r"\\?\USB#VID_8086#USB-C Dock",
            "",
            OutputTechnology::DisplayPortExternal,
        ));
        assert_eq!(named_usbc.connection, Connection::UsbC);

        let thunderbolt = describe(&hints(
            "Intel(R) Graphics",
            r"USB4\VIRTUAL_POWER_PDO\4&1234&0&0",
            r"\\?\DISPLAY#DEL41A0#5&1a2b3c&0&UID4352",
            "Thunderbolt dock",
            OutputTechnology::DisplayPortUsbTunnel,
        ));
        assert_eq!(thunderbolt.connection, Connection::Thunderbolt);
        assert_eq!(thunderbolt.label, "Thunderbolt");
        assert!(
            thunderbolt
                .explanation
                .unwrap_or("")
                .contains("Thunderbolt")
        );
    }

    #[test]
    fn unknown_when_windows_reports_nothing_reliable() {
        let info = describe(&ConnectionHints::default());
        assert_eq!(info.connection, Connection::Unknown);
        assert_eq!(info.label, "Unknown");
        assert!(info.explanation.is_some());

        let other = describe(&hints(
            "Microsoft Basic Display Adapter",
            r"ROOT\BASICDISPLAY",
            "",
            "",
            OutputTechnology::Other,
        ));
        assert_eq!(other.connection, Connection::Unknown);
    }

    #[test]
    fn output_technology_maps_from_windows_values() {
        assert_eq!(
            OutputTechnology::from_raw(i32::MIN),
            OutputTechnology::Internal
        );
        assert_eq!(OutputTechnology::from_raw(0), OutputTechnology::Vga);
        assert_eq!(OutputTechnology::from_raw(4), OutputTechnology::Dvi);
        assert_eq!(OutputTechnology::from_raw(5), OutputTechnology::Hdmi);
        assert_eq!(OutputTechnology::from_raw(6), OutputTechnology::Lvds);
        assert_eq!(
            OutputTechnology::from_raw(10),
            OutputTechnology::DisplayPortExternal
        );
        assert_eq!(
            OutputTechnology::from_raw(11),
            OutputTechnology::DisplayPortEmbedded
        );
        assert_eq!(
            OutputTechnology::from_raw(18),
            OutputTechnology::DisplayPortUsbTunnel
        );
        assert_eq!(OutputTechnology::from_raw(-1), OutputTechnology::Other);
        assert_eq!(OutputTechnology::from_raw(15), OutputTechnology::Unknown);
    }

    #[test]
    fn output_technology_maps_from_names() {
        assert_eq!(
            OutputTechnology::from_name("DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI"),
            OutputTechnology::Hdmi
        );
        assert_eq!(
            OutputTechnology::from_name("DisplayPort external"),
            OutputTechnology::DisplayPortExternal
        );
        assert_eq!(
            OutputTechnology::from_name("DisplayPort embedded"),
            OutputTechnology::DisplayPortEmbedded
        );
        assert_eq!(
            OutputTechnology::from_name("DISPLAYPORT_USB_TUNNEL"),
            OutputTechnology::DisplayPortUsbTunnel
        );
        assert_eq!(OutputTechnology::from_name("HD15"), OutputTechnology::Vga);
        assert_eq!(
            OutputTechnology::from_name("something else"),
            OutputTechnology::Unknown
        );
    }

    #[test]
    fn labels_and_explanations_cover_every_connection() {
        assert_eq!(Connection::Direct.label(), "Direct");
        assert_eq!(Connection::UsbC.label(), "USB-C");
        assert_eq!(Connection::Thunderbolt.label(), "Thunderbolt");
        assert_eq!(Connection::MstHub.label(), "MST hub");
        assert_eq!(Connection::DisplayLink.label(), "DisplayLink dock");
        assert_eq!(Connection::Internal.label(), "Built-in");
        assert_eq!(Connection::Unknown.label(), "Unknown");

        assert_eq!(Connection::Direct.explanation(), None);
        assert_eq!(Connection::Internal.explanation(), None);
        assert!(Connection::UsbC.explanation().is_some());
        assert!(Connection::Thunderbolt.explanation().is_some());
        assert!(Connection::MstHub.explanation().is_some());
        assert!(Connection::DisplayLink.explanation().is_some());
        assert!(Connection::Unknown.explanation().is_some());

        for connection in [
            Connection::Direct,
            Connection::Internal,
            Connection::UsbC,
            Connection::Thunderbolt,
            Connection::MstHub,
            Connection::Unknown,
        ] {
            assert!(connection.hardware_control_possible());
        }
        assert!(!Connection::DisplayLink.hardware_control_possible());
    }

    #[test]
    fn device_paths_match_without_prefix_case_or_monitor_suffix() {
        let interface =
            r"\\?\DISPLAY#CND60D2#5&249ec5&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
        assert!(paths_match(interface, interface));
        assert!(paths_match(
            interface,
            r"display#cnd60d2#5&249ec5&0&uid4352#{E6F07B5F-EE97-4A90-B076-33F57BF4EAA7}"
        ));
        assert!(paths_match(&format!("{interface}#1"), interface));
        assert!(paths_match(interface, &format!("{interface}#2")));
        assert!(!paths_match(interface, ""));
        assert!(!paths_match(
            interface,
            r"\\?\DISPLAY#DEL41A0#5&249ec5&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"
        ));
    }

    #[cfg(not(windows))]
    #[test]
    fn real_detection_is_unknown_without_windows() {
        let info = detect(&MonitorId(r"DISPLAY\CND60D2\FAKE".into()));
        assert_eq!(info.connection, Connection::Unknown);
    }
}
