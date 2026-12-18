//! Monitor reports: the text the user previews, the GitHub issue link and the
//! clipboard copy.
//!
//! Lumenix never uploads a report by itself. [`ReportData`] is turned into a
//! plain-text report with [`format_report`]; [`issue_url`] builds the pre-filled
//! GitHub issue form link and drops the long `report` field when the URL would
//! be too long. The full report is always available to copy.
//!
//! Serial numbers are stripped before anything is formatted or put in a URL.
//! Reports never contain the monitor device path, user folders or a user name.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use crate::monitors::connection::{Connection, ConnectionInfo, OutputTechnology};
use crate::monitors::details::{self, MonitorDetailsView, OTHER_CODES_HEADING};
use crate::monitors::probe::ProbeResult;
use crate::monitors::quirks::EdidId;
use crate::monitors::{BackendKind, VcpCode, vcp};

/// The GitHub issue form for monitor reports.
pub const ISSUE_TEMPLATE: &str = "monitor-report.yml";

/// Base of the pre-filled monitor report issue.
pub const ISSUE_URL_PREFIX: &str =
    "https://github.com/Dannyz15/lumenix/issues/new?template=monitor-report.yml";

/// The GitHub issue form for hub reports.
pub const HUB_ISSUE_TEMPLATE: &str = "hub-report.yml";

/// Base of the pre-filled hub report issue.
pub const HUB_ISSUE_URL_PREFIX: &str =
    "https://github.com/Dannyz15/lumenix/issues/new?template=hub-report.yml";

/// Public list of USB hubs and docks that pass DDC/CI through.
pub const HUBS_URL: &str = "https://github.com/Dannyz15/lumenix/blob/main/docs/hubs.md";

/// The exact port dropdown options in the hub report issue form.
pub const HUB_PORT_OPTIONS: [&str; 5] = [
    "HDMI",
    "DisplayPort",
    "USB-C / Thunderbolt",
    "VGA",
    "Other / not sure",
];

/// Hub report result when DDC/CI answers through the hub.
pub const HUB_RESULT_WORKS: &str = "Hardware control works through the hub (DDC/CI passes)";

/// Hub report result when DDC/CI is blocked through the hub.
pub const HUB_RESULT_BLOCKED: &str = "DDC/CI is blocked (Lumenix uses software dimming)";

/// The optional result shown by the hub form when the user isn't sure.
pub const HUB_RESULT_NOT_SURE: &str = "Not sure";

/// Above about this many characters the full report is left out of the link
/// and copied to the clipboard instead.
pub const MAX_ISSUE_URL_LENGTH: usize = 8000;

/// The exact connection dropdown options in `.github/ISSUE_TEMPLATE/monitor-report.yml`.
pub const CONNECTION_OPTIONS: [&str; 6] = [
    "HDMI (direct)",
    "DisplayPort (direct)",
    "USB-C / Thunderbolt (direct or hub)",
    "MST hub / daisy chain",
    "DisplayLink dock",
    "Other / not sure",
];

/// Everything one monitor report shows, already collected from the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportData {
    /// Brand and model shown in the report, e.g. `MSI PRO MP251` or the
    /// brand and EDID name when Windows only gave a generic description.
    pub model: String,
    /// EDID manufacturer and product code, when the ID has them.
    pub edid: Option<EdidId>,
    /// Raw MCCS capabilities string, when the monitor reported one.
    pub caps: Option<String>,
    /// Controls that answered the probe, or the effective capabilities when
    /// the monitor hasn't been probed yet.
    pub working_controls: BTreeSet<VcpCode>,
    /// Cached probe result, when the model was probed.
    pub probe: Option<ProbeResult>,
    /// How the monitor is connected.
    pub connection: Connection,
    /// Short connection label, e.g. `Direct (HDMI)`.
    pub connection_label: String,
    /// Connector type Windows reported for the display output.
    pub output_technology: OutputTechnology,
    /// Whether DDC/CI answered for this screen at all.
    pub ddc_answers: bool,
    /// Which backend controls the screen.
    pub backend: BackendKind,
    /// Name of the quirks entry used, when one matched.
    pub quirk_entry: Option<String>,
    /// Short summary for the issue form's "What works" field.
    pub works: String,
    /// Read-only details reported by the monitor itself.
    pub details: MonitorDetailsView,
    /// Lumenix version shown in the report.
    pub lumenix_version: String,
    /// Windows version shown in the report.
    pub windows_version: String,
}

/// One present USB hub, Billboard or DisplayLink device in a hub report.
///
/// Only the friendly name and the extracted VID/PID are kept: instance paths,
/// serial numbers and location IDs never enter a report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsbHubDevice {
    /// Friendly name Windows reports for the device.
    pub name: String,
    /// Only the vendor and product IDs, e.g. `VID_05E3&PID_0610`.
    pub vid_pid: String,
}

/// Everything one hub report shows, built from the monitor report data plus
/// the present USB hub-related devices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubReportData {
    /// Brand and model shown in the report, e.g. `MSI PRO MP251` or the
    /// brand and EDID name when Windows only gave a generic description.
    pub model: String,
    /// EDID manufacturer and product code, when the ID has them.
    pub edid: Option<EdidId>,
    /// How the monitor is connected.
    pub connection: Connection,
    /// Short connection label, e.g. `Direct (HDMI)`.
    pub connection_label: String,
    /// Connector type Windows reported for the display output.
    pub output_technology: OutputTechnology,
    /// Whether DDC/CI answers for this screen.
    pub ddc_answers: bool,
    /// Which backend controls the screen.
    pub backend: BackendKind,
    /// Lumenix version shown in the report.
    pub lumenix_version: String,
    /// Windows version shown in the report.
    pub windows_version: String,
    /// Present USB hub-related devices found on the PC.
    pub usb_devices: Vec<UsbHubDevice>,
}

impl HubReportData {
    /// Build the hub report from the monitor's report data and USB devices.
    pub fn from_report(report: &ReportData, usb_devices: Vec<UsbHubDevice>) -> Self {
        Self {
            model: report.model.clone(),
            edid: report.edid.clone(),
            connection: report.connection,
            connection_label: report.connection_label.clone(),
            output_technology: report.output_technology,
            ddc_answers: report.ddc_answers,
            backend: report.backend,
            lumenix_version: report.lumenix_version.clone(),
            windows_version: report.windows_version.clone(),
            usb_devices,
        }
    }

    /// The hub form port option for this monitor's connector.
    pub fn port_option(&self) -> &'static str {
        hub_port_option(self.output_technology, self.connection)
    }

    /// The hub form result option for whether DDC/CI answers.
    pub fn result_option(&self) -> &'static str {
        hub_result_option(self.ddc_answers)
    }
}

/// The pre-filled GitHub issue link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueLink {
    /// The URL to open in the browser.
    pub url: String,
    /// Whether the full report is in the URL. When `false`, the report was
    /// left out because the URL was too long and must be pasted by the user.
    pub report_in_url: bool,
}

/// Human name of a VCP control for the Monitors page and reports.
pub fn control_name(code: VcpCode) -> Option<&'static str> {
    match code {
        vcp::BRIGHTNESS => Some("Brightness"),
        vcp::CONTRAST => Some("Contrast"),
        vcp::COLOR_PRESET => Some("Colour preset"),
        vcp::RED_GAIN => Some("Red gain"),
        vcp::GREEN_GAIN => Some("Green gain"),
        vcp::BLUE_GAIN => Some("Blue gain"),
        vcp::INPUT_SOURCE => Some("Input"),
        vcp::POWER_MODE => Some("Power mode"),
        vcp::GAMMA => Some("Gamma"),
        vcp::SHARPNESS => Some("Sharpness"),
        vcp::DISPLAY_MODE => Some("Display mode"),
        VcpCode(0xCC) => Some("OSD language"),
        _ => None,
    }
}

/// A VCP code with its friendly name, e.g. `0x10 Brightness`.
pub fn control_text(code: VcpCode) -> String {
    match control_name(code) {
        Some(name) => format!("{code} {name}"),
        None => code.to_string(),
    }
}

/// A short backend label for Settings and reports.
pub fn backend_label(kind: BackendKind) -> &'static str {
    match kind {
        BackendKind::Ddc => "DDC/CI",
        BackendKind::Laptop => "Laptop",
        BackendKind::Usb => "USB",
        BackendKind::Software => "Software",
        BackendKind::Fake => "Fake",
    }
}

/// The exact issue form dropdown option for a detected connection.
pub fn connection_option(connection: Connection, label: &str) -> &'static str {
    match connection {
        Connection::Direct => match label {
            "Direct (HDMI)" => "HDMI (direct)",
            "Direct (DisplayPort)" => "DisplayPort (direct)",
            _ => "Other / not sure",
        },
        Connection::UsbC | Connection::Thunderbolt => "USB-C / Thunderbolt (direct or hub)",
        Connection::MstHub => "MST hub / daisy chain",
        Connection::DisplayLink => "DisplayLink dock",
        Connection::Internal | Connection::Unknown => "Other / not sure",
    }
}

/// The exact issue form dropdown option for a detected connection.
pub fn connection_option_for(info: &ConnectionInfo) -> &'static str {
    connection_option(info.connection, info.label)
}

/// Format the full report shown in the preview and copied by **Copy**.
///
/// Serial fields in the capabilities string (such as `sn(...)` or
/// `serial(...)`) are removed before the text is built.
pub fn format_report(data: &ReportData) -> String {
    let model = clean(&data.model);
    let mut text = String::new();
    text.push_str("Monitor report\n\n");
    let _ = writeln!(text, "Model: {model}");
    match &data.edid {
        Some(edid) => {
            let _ = writeln!(
                text,
                "EDID: {} 0x{:04X}",
                clean(&edid.manufacturer),
                edid.product
            );
        }
        None => text.push_str("EDID: not reported\n"),
    }
    let _ = writeln!(text, "Connection: {}", clean(&data.connection_label));
    let _ = writeln!(text, "Backend: {}", backend_label(data.backend));
    let _ = writeln!(
        text,
        "Quirk entry: {}",
        data.quirk_entry
            .as_deref()
            .map(clean)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "None".to_owned())
    );
    let _ = writeln!(text, "Lumenix version: {}", clean(&data.lumenix_version));
    let _ = writeln!(text, "Windows version: {}", clean(&data.windows_version));

    text.push_str("\nMonitor details:\n");
    format_report_details(&mut text, &data.details);

    text.push_str("\nWorking controls:");
    if data.working_controls.is_empty() {
        text.push_str(" none found\n");
    } else {
        text.push('\n');
        for &code in &data.working_controls {
            let _ = writeln!(text, "- {}", control_text(code));
        }
    }

    text.push_str("\nProbe:\n");
    match &data.probe {
        Some(probe) => {
            let _ = writeln!(text, "- Version: {}", probe.version);
            let _ = writeln!(text, "- Probed at: {} (Unix time)", probe.probed_at);
            let working = probe
                .working
                .iter()
                .map(|&code| control_text(code))
                .collect::<Vec<_>>();
            if working.is_empty() {
                text.push_str("- Working controls: none\n");
            } else {
                let _ = writeln!(text, "- Working controls: {}", working.join(", "));
            }
        }
        None => text.push_str("- Not probed yet\n"),
    }

    text.push_str("\nCapabilities string:\n");
    match &data.caps {
        Some(caps) => {
            let cleaned = strip_serials(caps);
            let trimmed = cleaned.trim();
            if trimmed.is_empty() {
                text.push_str("(empty)\n");
            } else {
                text.push_str(trimmed);
                text.push('\n');
            }
        }
        None => text.push_str("(not reported)\n"),
    }

    strip_serials(&text)
}

/// Add the read-only monitor details lines to a report.
fn format_report_details(text: &mut String, details: &MonitorDetailsView) {
    if let Some(status) = details.status.as_deref() {
        let _ = writeln!(text, "- {}", clean(status));
        return;
    }

    let mut any = false;
    if let Some(value) = details.monitor_type.as_deref() {
        let _ = writeln!(text, "- Type: {}", clean(value));
        any = true;
    }
    if let Some(value) = details.model.as_deref() {
        let _ = writeln!(text, "- Reported model: {}", clean(value));
        any = true;
    }
    if let Some(value) = details.ddc_ci_version.as_deref() {
        let _ = writeln!(text, "- {}", details::format_ddc_ci_version(value));
        any = true;
    }
    if let Some(value) = details.firmware_version.as_deref() {
        let _ = writeln!(text, "- Firmware version: {}", clean(value));
        any = true;
    }
    if let Some(value) = details.usage_hours.as_deref() {
        let _ = writeln!(text, "- Usage hours: {}", clean(value));
        any = true;
    }
    if let Some(value) = details.display_technology.as_deref() {
        let _ = writeln!(text, "- Display technology: {}", clean(value));
        any = true;
    }
    if !details.reported_controls.is_empty() {
        let _ = writeln!(
            text,
            "- Reported controls: {}",
            clean(&details.reported_controls)
        );
        any = true;
    }
    if !details.other_codes.is_empty() {
        let _ = writeln!(text, "{}:", OTHER_CODES_HEADING);
        for line in &details.other_codes {
            let _ = writeln!(text, "- {}", clean(line));
        }
        any = true;
    }
    if !any {
        text.push_str("- Not reported\n");
    }
}

/// Build the pre-filled GitHub issue link.
///
/// Every value is URL-encoded. When the full URL would exceed
/// [`MAX_ISSUE_URL_LENGTH`], the `report` field is left out so the URL stays
/// short; the caller should copy the report to the clipboard and tell the user
/// to paste it into the **Report data** box.
pub fn issue_url(data: &ReportData, report: &str) -> IssueLink {
    let model = clean(&data.model);
    let works = clean(&data.works);
    let connection = connection_option(data.connection, &data.connection_label);
    let prefix = format!(
        "{}&title={}&model={}&connection={}&works={}",
        ISSUE_URL_PREFIX,
        url_encode(&model),
        url_encode(&model),
        url_encode(connection),
        url_encode(&works),
    );
    let full = format!("{prefix}&report={}", url_encode(report));
    if full.len() <= MAX_ISSUE_URL_LENGTH {
        IssueLink {
            url: full,
            report_in_url: true,
        }
    } else {
        IssueLink {
            url: prefix,
            report_in_url: false,
        }
    }
}

/// Human label for the Windows output connector type.
pub fn output_technology_label(technology: OutputTechnology) -> &'static str {
    match technology {
        OutputTechnology::Internal => "Internal",
        OutputTechnology::DisplayPortExternal => "DisplayPort (external)",
        OutputTechnology::DisplayPortEmbedded => "DisplayPort (embedded)",
        OutputTechnology::DisplayPortUsbTunnel => "DisplayPort over USB-C tunnel",
        OutputTechnology::Hdmi => "HDMI",
        OutputTechnology::Dvi => "DVI",
        OutputTechnology::Vga => "VGA",
        OutputTechnology::Lvds => "LVDS",
        OutputTechnology::Other => "Other",
        OutputTechnology::Unknown => "Unknown",
    }
}

/// The exact hub form port dropdown option for a connector.
pub fn hub_port_option(
    output_technology: OutputTechnology,
    connection: Connection,
) -> &'static str {
    match output_technology {
        OutputTechnology::Hdmi => "HDMI",
        OutputTechnology::DisplayPortExternal | OutputTechnology::DisplayPortEmbedded => {
            "DisplayPort"
        }
        OutputTechnology::DisplayPortUsbTunnel => "USB-C / Thunderbolt",
        OutputTechnology::Vga => "VGA",
        _ => match connection {
            Connection::UsbC | Connection::Thunderbolt => "USB-C / Thunderbolt",
            _ => "Other / not sure",
        },
    }
}

/// The exact hub form result dropdown option for whether DDC/CI answers.
pub fn hub_result_option(ddc_answers: bool) -> &'static str {
    if ddc_answers {
        HUB_RESULT_WORKS
    } else {
        HUB_RESULT_BLOCKED
    }
}

/// Extract only `VID_xxxx&PID_yyyy` from a USB instance or hardware ID.
///
/// Example: `USB\VID_05E3&PID_0610\5&1B517E09&0&13` becomes
/// `VID_05E3&PID_0610`. Any serial number, location or instance suffix is
/// dropped.
pub fn usb_vid_pid(instance_id: &str) -> Option<String> {
    let upper = instance_id.to_ascii_uppercase();
    let vid_start = upper.find("VID_")?;
    if vid_start > 0 {
        let previous = upper.as_bytes()[vid_start - 1];
        if previous.is_ascii_alphanumeric() || previous == b'_' {
            return None;
        }
    }
    let vid = upper.get(vid_start + 4..vid_start + 8)?;
    if !vid.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let rest = upper.get(vid_start + 8..)?.strip_prefix('&')?;
    let rest = rest.strip_prefix("PID_")?;
    let pid = rest.get(..4)?;
    if !pid.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    if rest
        .as_bytes()
        .get(4)
        .is_some_and(|byte| byte.is_ascii_hexdigit())
    {
        return None;
    }
    Some(format!("VID_{vid}&PID_{pid}"))
}

/// Whether an ID string contains a USB class code such as `Class_09`.
fn has_usb_class(text: &str, code: &str) -> bool {
    let upper = text.to_ascii_uppercase();
    let mut rest = upper.as_str();
    while let Some(position) = rest.find("CLASS_") {
        let after = &rest[position + "CLASS_".len()..];
        if after
            .get(..2)
            .is_some_and(|found| found.eq_ignore_ascii_case(code))
        {
            let boundary = after
                .as_bytes()
                .get(2)
                .is_none_or(|byte| !byte.is_ascii_hexdigit());
            if boundary {
                return true;
            }
        }
        rest = &after[1..];
    }
    false
}

/// Whether a USB device is a hub (class 0x09), a USB Billboard device
/// (USB-C alternate mode, class 0x11) or a DisplayLink device (VID 0x17E9).
pub fn is_usb_hub_related(
    instance_id: &str,
    hardware_ids: &[String],
    compatible_ids: &[String],
) -> bool {
    let displaylink = usb_vid_pid(instance_id).is_some_and(|id| id.starts_with("VID_17E9&"))
        || hardware_ids
            .iter()
            .any(|id| usb_vid_pid(id).is_some_and(|id| id.starts_with("VID_17E9&")));
    displaylink
        || hardware_ids
            .iter()
            .chain(compatible_ids.iter())
            .any(|id| has_usb_class(id, "09") || has_usb_class(id, "11") || is_usb_hub_id(id))
}

/// Whether an ID is Windows' generic hub ID, such as `USB\USB20_HUB` or
/// `USB\USB30_HUB`. Hubs driven by the inbox hub driver report these compatible
/// IDs instead of a `Class_09` code.
fn is_usb_hub_id(id: &str) -> bool {
    let upper = id.to_ascii_uppercase();
    upper
        .strip_prefix("USB\\USB")
        .is_some_and(|rest| rest.ends_with("_HUB"))
}

/// Build the report entry for one USB device when it is hub-related.
///
/// Only the cleaned friendly name and extracted VID/PID are kept.
pub fn usb_hub_device(
    name: &str,
    instance_id: &str,
    hardware_ids: &[String],
    compatible_ids: &[String],
) -> Option<UsbHubDevice> {
    if !is_usb_hub_related(instance_id, hardware_ids, compatible_ids) {
        return None;
    }
    let vid_pid =
        usb_vid_pid(instance_id).or_else(|| hardware_ids.iter().find_map(|id| usb_vid_pid(id)))?;
    let name = clean(name);
    let name = if name.is_empty() {
        "USB device".to_owned()
    } else {
        name
    };
    Some(UsbHubDevice { name, vid_pid })
}

/// Format the plain-text hub report shown in the preview and copied by Copy.
///
/// The report contains the monitor identity, connection and output technology,
/// whether DDC/CI answers, the backend, versions, and only the friendly names
/// and VID/PID pairs of present hub-related USB devices. Serial numbers,
/// user names and device instance paths are never included.
pub fn format_hub_report(data: &HubReportData) -> String {
    let model = clean(&data.model);
    let mut text = String::new();
    text.push_str("Hub report\n\n");
    let _ = writeln!(text, "Monitor: {model}");
    match &data.edid {
        Some(edid) => {
            let _ = writeln!(
                text,
                "EDID: {} 0x{:04X}",
                clean(&edid.manufacturer),
                edid.product
            );
        }
        None => text.push_str("EDID: not reported\n"),
    }
    let _ = writeln!(text, "Connection: {}", clean(&data.connection_label));
    let _ = writeln!(
        text,
        "Windows output technology: {}",
        output_technology_label(data.output_technology)
    );
    let _ = writeln!(
        text,
        "DDC/CI answers: {}",
        if data.ddc_answers { "yes" } else { "no" }
    );
    let _ = writeln!(text, "Backend: {}", backend_label(data.backend));
    let _ = writeln!(text, "Lumenix version: {}", clean(&data.lumenix_version));
    let _ = writeln!(text, "Windows version: {}", clean(&data.windows_version));

    text.push_str("\nUSB hub-related devices:\n");
    if data.usb_devices.is_empty() {
        text.push_str("- None found\n");
    } else {
        for device in &data.usb_devices {
            let name = clean(&device.name);
            let name = if name.is_empty() {
                "USB device"
            } else {
                name.as_str()
            };
            let vid_pid = clean(&device.vid_pid);
            let _ = writeln!(text, "- {name} ({vid_pid})");
        }
    }
    strip_serials(&text)
}

/// Build the pre-filled GitHub hub report issue link.
///
/// Uses the same length limit and fallback as [`issue_url`]: when the full URL
/// would exceed [`MAX_ISSUE_URL_LENGTH`], the `report` field is left out and
/// the caller copies the report to the clipboard.
pub fn hub_issue_url(data: &HubReportData, report: &str) -> IssueLink {
    let model = clean(&data.model);
    let title = format!("Hub report: {model}");
    let result = data.result_option();
    // The `hub`, `port` and `direct` fields stay empty for the user to fill
    // in. Windows only knows the computer side of the link (a hub with an
    // HDMI port often shows as DisplayPort over USB-C), so the hub's own port
    // can't be guessed; the report text still lists what Windows reports.
    let prefix = format!(
        "{}&title={}&hub=&monitor={}&port=&result={}&direct=",
        HUB_ISSUE_URL_PREFIX,
        url_encode(&title),
        url_encode(&model),
        url_encode(result),
    );
    let full = format!("{prefix}&report={}", url_encode(report));
    if full.len() <= MAX_ISSUE_URL_LENGTH {
        IssueLink {
            url: full,
            report_in_url: true,
        }
    } else {
        IssueLink {
            url: prefix,
            report_in_url: false,
        }
    }
}

/// Enumerate present USB hub-related devices for a hub report.
///
/// This calls SetupAPI and can take a little while, so run it on a background
/// thread, never on the UI thread.
#[cfg(windows)]
pub fn list_usb_hub_devices() -> Vec<UsbHubDevice> {
    use std::mem::size_of;

    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        DIGCF_ALLCLASSES, DIGCF_PRESENT, HDEVINFO, SP_DEVINFO_DATA, SPDRP_COMPATIBLEIDS,
        SPDRP_DEVICEDESC, SPDRP_FRIENDLYNAME, SPDRP_HARDWAREID, SetupDiDestroyDeviceInfoList,
        SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
    };
    use windows::core::PCWSTR;

    struct DeviceInfoSet(HDEVINFO);
    impl Drop for DeviceInfoSet {
        fn drop(&mut self) {
            // SAFETY: the handle came from SetupDiGetClassDevsW and is
            // destroyed exactly once here.
            let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
        }
    }

    // SAFETY: the class GUID filter is null (all classes) and the enumerator
    // and parent window are null/static. The flags only select present devices.
    let Ok(info_set) = (unsafe {
        SetupDiGetClassDevsW(None, PCWSTR::null(), None, DIGCF_PRESENT | DIGCF_ALLCLASSES)
    }) else {
        return Vec::new();
    };
    let info_set = DeviceInfoSet(info_set);

    let mut devices = Vec::new();
    let mut index = 0u32;
    loop {
        let mut info = SP_DEVINFO_DATA {
            cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };
        // SAFETY: `info_set` is live and `info` is a valid output struct with
        // its size set.
        if unsafe { SetupDiEnumDeviceInfo(info_set.0, index, &mut info) }.is_err() {
            break;
        }
        index += 1;
        let Some(instance_id) = device_instance_id(info_set.0, &info) else {
            continue;
        };
        if !instance_id.to_ascii_uppercase().starts_with("USB\\") {
            continue;
        }
        let hardware_ids = registry_multi_string(info_set.0, &info, SPDRP_HARDWAREID);
        let compatible_ids = registry_multi_string(info_set.0, &info, SPDRP_COMPATIBLEIDS);
        if !is_usb_hub_related(&instance_id, &hardware_ids, &compatible_ids) {
            continue;
        }
        let name = registry_string(info_set.0, &info, SPDRP_FRIENDLYNAME)
            .or_else(|| registry_string(info_set.0, &info, SPDRP_DEVICEDESC))
            .unwrap_or_default();
        if let Some(device) = usb_hub_device(&name, &instance_id, &hardware_ids, &compatible_ids) {
            devices.push(device);
        }
    }
    devices.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.vid_pid.cmp(&right.vid_pid))
    });
    devices
}

/// There is no USB hub enumeration outside Windows.
#[cfg(not(windows))]
pub fn list_usb_hub_devices() -> Vec<UsbHubDevice> {
    Vec::new()
}

/// Read one device's instance ID (used only to find its class and VID/PID;
/// the ID itself is never put in a report).
#[cfg(windows)]
fn device_instance_id(
    info_set: windows::Win32::Devices::DeviceAndDriverInstallation::HDEVINFO,
    info: &windows::Win32::Devices::DeviceAndDriverInstallation::SP_DEVINFO_DATA,
) -> Option<String> {
    use windows::Win32::Devices::DeviceAndDriverInstallation::SetupDiGetDeviceInstanceIdW;

    let mut required = 0u32;
    // SAFETY: `info_set` and `info` are valid; no buffer is passed, only the
    // out-pointer for the required size.
    let _ = unsafe { SetupDiGetDeviceInstanceIdW(info_set, info, None, Some(&mut required)) };
    if required == 0 || required > 1024 {
        return None;
    }
    let mut buffer = vec![0u16; required as usize];
    // SAFETY: `buffer` has `required` UTF-16 units and is valid for the call.
    unsafe { SetupDiGetDeviceInstanceIdW(info_set, info, Some(&mut buffer), None) }.ok()?;
    let end = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..end]))
}

/// Read one REG_SZ/REG_MULTI_SZ registry property as raw bytes.
#[cfg(windows)]
fn registry_property_bytes(
    info_set: windows::Win32::Devices::DeviceAndDriverInstallation::HDEVINFO,
    info: &windows::Win32::Devices::DeviceAndDriverInstallation::SP_DEVINFO_DATA,
    property: windows::Win32::Devices::DeviceAndDriverInstallation::SETUP_DI_REGISTRY_PROPERTY,
) -> Option<Vec<u8>> {
    use windows::Win32::Devices::DeviceAndDriverInstallation::SetupDiGetDeviceRegistryPropertyW;

    let mut required = 0u32;
    // SAFETY: `info_set` and `info` are valid; no buffer is passed, only the
    // out-pointer for the required size.
    let _ = unsafe {
        SetupDiGetDeviceRegistryPropertyW(info_set, info, property, None, None, Some(&mut required))
    };
    if required == 0 || required > 64 * 1024 {
        return None;
    }
    let mut buffer = vec![0u8; required as usize];
    // SAFETY: `buffer` has `required` bytes and is valid for the call.
    let result = unsafe {
        SetupDiGetDeviceRegistryPropertyW(
            info_set,
            info,
            property,
            None,
            Some(buffer.as_mut_slice()),
            None,
        )
    };
    result.ok()?;
    Some(buffer)
}

/// Decode UTF-16 bytes into a single trimmed string.
#[cfg(windows)]
fn decode_utf16_single(bytes: &[u8]) -> String {
    let (chunks, _) = bytes.as_chunks::<2>();
    let units: Vec<u16> = chunks
        .iter()
        .map(|chunk| u16::from_ne_bytes(*chunk))
        .collect();
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end]).trim().to_owned()
}

/// Decode a REG_MULTI_SZ property into trimmed non-empty strings.
#[cfg(windows)]
fn decode_utf16_multi(bytes: &[u8]) -> Vec<String> {
    let (chunks, _) = bytes.as_chunks::<2>();
    let units: Vec<u16> = chunks
        .iter()
        .map(|chunk| u16::from_ne_bytes(*chunk))
        .collect();
    let mut strings = Vec::new();
    let mut start = 0usize;
    while start < units.len() {
        let end = units[start..]
            .iter()
            .position(|&unit| unit == 0)
            .map(|offset| start + offset)
            .unwrap_or(units.len());
        if end == start {
            break;
        }
        let text = String::from_utf16_lossy(&units[start..end]);
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            strings.push(trimmed.to_owned());
        }
        start = end + 1;
    }
    strings
}

/// Read one single-string device registry property.
#[cfg(windows)]
fn registry_string(
    info_set: windows::Win32::Devices::DeviceAndDriverInstallation::HDEVINFO,
    info: &windows::Win32::Devices::DeviceAndDriverInstallation::SP_DEVINFO_DATA,
    property: windows::Win32::Devices::DeviceAndDriverInstallation::SETUP_DI_REGISTRY_PROPERTY,
) -> Option<String> {
    let bytes = registry_property_bytes(info_set, info, property)?;
    let text = decode_utf16_single(&bytes);
    (!text.is_empty()).then_some(text)
}

/// Read one multi-string device registry property.
#[cfg(windows)]
fn registry_multi_string(
    info_set: windows::Win32::Devices::DeviceAndDriverInstallation::HDEVINFO,
    info: &windows::Win32::Devices::DeviceAndDriverInstallation::SP_DEVINFO_DATA,
    property: windows::Win32::Devices::DeviceAndDriverInstallation::SETUP_DI_REGISTRY_PROPERTY,
) -> Vec<String> {
    registry_property_bytes(info_set, info, property)
        .map(|bytes| decode_utf16_multi(&bytes))
        .unwrap_or_default()
}

/// Percent-encode one URL query value, leaving only RFC 3986 unreserved bytes.
pub fn url_encode(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for &byte in text.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(&mut encoded, "%{byte:02X}");
        }
    }
    encoded
}

/// Remove serial fields from text.
///
/// MCCS capabilities strings and some descriptions can carry `sn(...)`,
/// `ser(...)`, `serial(...)` or similar fields. The whole field is removed so
/// no serial number ever reaches the preview, clipboard or issue URL.
pub fn strip_serials(text: &str) -> String {
    let without_groups = strip_serial_groups(text);
    let mut cleaned = String::with_capacity(without_groups.len());
    for line in without_groups.split_inclusive('\n') {
        if is_serial_line(line) {
            continue;
        }
        cleaned.push_str(line);
    }
    cleaned
}

fn clean(text: &str) -> String {
    strip_serials(text).trim().to_owned()
}

fn strip_serial_groups(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut last = 0usize;
    let mut index = 0usize;

    while index < bytes.len() {
        if !is_ident_start(bytes[index]) {
            index += 1;
            continue;
        }
        let start = index;
        let mut end = index + 1;
        while end < bytes.len() && is_ident_byte(bytes[end]) {
            end += 1;
        }
        let key = &text[start..end];
        let mut open = end;
        while open < bytes.len() && bytes[open].is_ascii_whitespace() {
            open += 1;
        }
        if open < bytes.len() && bytes[open] == b'(' && is_serial_key(key) {
            let mut depth = 0usize;
            let mut group_end = bytes.len();
            let mut cursor = open;
            while cursor < bytes.len() {
                match bytes[cursor] {
                    b'(' => depth += 1,
                    b')' => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            group_end = cursor + 1;
                            break;
                        }
                    }
                    _ => {}
                }
                cursor += 1;
            }
            out.push_str(&text[last..start]);
            last = group_end;
            index = group_end;
            continue;
        }
        index = end;
    }

    out.push_str(&text[last..]);
    out
}

fn is_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn is_serial_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    matches!(
        key.as_str(),
        "sn" | "ser" | "sernum" | "ser_num" | "serial" | "serialnumber" | "serial_number"
    ) || key.contains("serial")
}

fn is_serial_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("serial") || lower.starts_with("sn:") || lower.starts_with("sn =")
}

/// The Windows version string used in reports.
pub fn windows_version() -> String {
    #[cfg(windows)]
    {
        use std::sync::OnceLock;
        static CACHED: OnceLock<String> = OnceLock::new();
        CACHED.get_or_init(read_windows_version).clone()
    }
    #[cfg(not(windows))]
    {
        "Unknown".to_owned()
    }
}

#[cfg(windows)]
fn read_windows_version() -> String {
    const VERSION_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

    fn dword(name: &str) -> Option<u32> {
        use std::ffi::c_void;
        use std::mem::size_of;

        use windows::Win32::Foundation::ERROR_SUCCESS;
        use windows::Win32::System::Registry::{
            HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW,
        };
        use windows::core::HSTRING;

        let subkey = HSTRING::from(VERSION_KEY);
        let value_name = HSTRING::from(name);
        let mut value = 0u32;
        let mut size = size_of::<u32>() as u32;
        // SAFETY: the names are valid null-terminated strings, `value` points
        // to a live u32 and `size` is its byte size. RegGetValueW only writes
        // into that buffer and reports how many bytes it used.
        let result = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                &subkey,
                &value_name,
                RRF_RT_REG_DWORD,
                None,
                Some(&mut value as *mut u32 as *mut c_void),
                Some(&mut size),
            )
        };
        (result == ERROR_SUCCESS).then_some(value)
    }

    fn string(name: &str) -> Option<String> {
        use windows::Win32::Foundation::ERROR_SUCCESS;
        use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
        use windows::core::HSTRING;

        let subkey = HSTRING::from(VERSION_KEY);
        let value_name = HSTRING::from(name);
        let mut size = 0u32;
        // SAFETY: both names are valid null-terminated strings. With no data
        // buffer, RegGetValueW only reports the size in bytes in `size`.
        let result = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                &subkey,
                &value_name,
                RRF_RT_REG_SZ,
                None,
                None,
                Some(&mut size),
            )
        };
        if result != ERROR_SUCCESS || size == 0 {
            return None;
        }
        let units = usize::try_from(size).ok()?.div_ceil(2);
        let mut buffer = vec![0u16; units];
        let mut bytes = size;
        // SAFETY: `buffer` has room for `bytes` bytes and stays alive for the
        // duration of the call, and `bytes` is a valid size out-pointer.
        let result = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                &subkey,
                &value_name,
                RRF_RT_REG_SZ,
                None,
                Some(buffer.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        if result != ERROR_SUCCESS {
            return None;
        }
        let count = (usize::try_from(bytes).ok()? / 2).min(buffer.len());
        let end = buffer[..count]
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(count);
        Some(String::from_utf16_lossy(&buffer[..end]).trim().to_owned())
    }

    let major = dword("CurrentMajorVersionNumber").unwrap_or(10);
    let minor = dword("CurrentMinorVersionNumber").unwrap_or(0);
    let build = string("CurrentBuildNumber").unwrap_or_default();
    let build_number = build.parse::<u32>().ok();
    let product = if major >= 10 && build_number.is_some_and(|build| build >= 22_000) {
        "Windows 11"
    } else if major >= 10 {
        "Windows 10"
    } else {
        "Windows"
    };
    if build.is_empty() {
        format!("{product} {major}.{minor}")
    } else {
        format!("{product} {major}.{minor}.{build}")
    }
}

/// Copy text to the Windows clipboard.
#[cfg(windows)]
pub fn copy_text(text: &str) -> Result<(), String> {
    use std::mem::size_of;

    use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};

    /// `CF_UNICODETEXT`, the clipboard format for UTF-16 text.
    const CF_UNICODETEXT: u32 = 13;

    struct ClipboardGuard;
    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            // SAFETY: `OpenClipboard` succeeded for this guard and nothing else
            // can take the clipboard until it is closed.
            let _ = unsafe { CloseClipboard() };
        }
    }

    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = wide.len() * size_of::<u16>();
    // SAFETY: `OpenClipboard(None)` takes no pointers and associates the
    // clipboard with the current task.
    unsafe {
        OpenClipboard(None).map_err(|error| format!("cannot open the clipboard: {error}"))?;
    }
    let _guard = ClipboardGuard;
    // SAFETY: the clipboard is open for this task.
    unsafe {
        EmptyClipboard().map_err(|error| format!("cannot clear the clipboard: {error}"))?;
    }
    // SAFETY: `bytes` is the size of the UTF-16 buffer including its null.
    let block: HGLOBAL = unsafe {
        GlobalAlloc(GMEM_MOVEABLE, bytes)
            .map_err(|error| format!("cannot allocate clipboard memory: {error}"))?
    };
    // SAFETY: `block` is a live global allocation from `GlobalAlloc`.
    let pointer = unsafe { GlobalLock(block) };
    if pointer.is_null() {
        // SAFETY: `block` was just allocated and is not owned anywhere else.
        let _ = unsafe { GlobalFree(Some(block)) };
        return Err("cannot lock the clipboard memory".to_owned());
    }
    // SAFETY: `pointer` points to `bytes` writable bytes because `block` was
    // allocated with that size and `wide` is exactly `bytes` bytes long.
    unsafe {
        std::ptr::copy_nonoverlapping(wide.as_ptr().cast::<u8>(), pointer.cast::<u8>(), bytes);
    }
    // SAFETY: `block` is locked once by this function. The return value is
    // ignored because Windows reports a final unlock with zero as well.
    let _ = unsafe { GlobalUnlock(block) };
    // SAFETY: `block` is unlocked and ready to hand to the clipboard. On
    // success the system owns the memory; on failure this function frees it.
    match unsafe { SetClipboardData(CF_UNICODETEXT, Some(HANDLE(block.0))) } {
        Ok(_) => Ok(()),
        Err(error) => {
            // SAFETY: the clipboard did not take ownership of `block`.
            let _ = unsafe { GlobalFree(Some(block)) };
            Err(format!("cannot set the clipboard: {error}"))
        }
    }
}

/// The clipboard is only available on Windows.
#[cfg(not(windows))]
pub fn copy_text(_text: &str) -> Result<(), String> {
    Err("the clipboard is only available on Windows".to_owned())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::monitors::connection::{Connection, OutputTechnology};
    use crate::monitors::probe::ProbeResult;
    use crate::monitors::quirks::EdidId;
    use crate::monitors::{BackendKind, VcpCode, vcp};

    fn codes(values: &[u8]) -> BTreeSet<VcpCode> {
        values.iter().map(|&value| VcpCode(value)).collect()
    }

    fn sample_report() -> ReportData {
        ReportData {
            model: "MSI PRO MP251".to_owned(),
            edid: Some(EdidId::new("CND", 0x60D2)),
            caps: Some(
                "(prot(monitor)type(LCD)model(CND)sn(SN12345678)serial(SECRET9876)vcp(10 12 60))"
                    .to_owned(),
            ),
            working_controls: codes(&[0x10, 0x12, 0x60]),
            probe: Some(ProbeResult {
                working: codes(&[0x10, 0x12, 0x60]),
                probed_at: 1_765_800_000,
                version: 2,
            }),
            connection: Connection::Direct,
            connection_label: "Direct (HDMI)".to_owned(),
            output_technology: OutputTechnology::Hdmi,
            ddc_answers: true,
            backend: BackendKind::Ddc,
            quirk_entry: Some("MSI PRO MP251".to_owned()),
            works: "Working: Brightness, Contrast, Input".to_owned(),
            details: MonitorDetailsView::default(),
            lumenix_version: "0.3.0".to_owned(),
            windows_version: "Windows 11 10.0.26100".to_owned(),
        }
    }

    #[test]
    fn report_text_formats_every_known_field() {
        let text = format_report(&sample_report());

        assert!(text.contains("Model: MSI PRO MP251"));
        assert!(text.contains("EDID: CND 0x60D2"));
        assert!(text.contains("Connection: Direct (HDMI)"));
        assert!(text.contains("Backend: DDC/CI"));
        assert!(text.contains("Quirk entry: MSI PRO MP251"));
        assert!(text.contains("Lumenix version: 0.3.0"));
        assert!(text.contains("Windows version: Windows 11 10.0.26100"));
        assert!(text.contains("- 0x10 Brightness"));
        assert!(text.contains("- 0x12 Contrast"));
        assert!(text.contains("- 0x60 Input"));
        assert!(text.contains("- Version: 2"));
        assert!(text.contains("- Probed at: 1765800000"));
        assert!(text.contains("Capabilities string:"));
        assert!(text.contains("vcp(10 12 60)"));
    }

    #[test]
    fn report_strips_serial_fields_and_serial_lines() {
        let mut data = sample_report();
        data.model = "Monitor SN(ABC123)".to_owned();
        data.caps = Some(
            "(prot(monitor)sn(\"SERIAL-1\")serial_number(12345678)ser(ABCD)vcp(10))".to_owned(),
        );

        let text = format_report(&data);

        let fake_serials = [
            "SN12345678",
            "SECRET9876",
            "SERIAL-1",
            "12345678",
            "ABCD",
            "ABC123",
        ];
        let leaked: Vec<&str> = fake_serials
            .into_iter()
            .filter(|fake| text.contains(fake))
            .collect();
        assert!(
            leaked.is_empty(),
            "{} fake serial value(s) leaked into the report",
            leaked.len()
        );
        assert!(text.contains("vcp(10)"));
        assert!(text.contains("Model: Monitor"));
    }

    #[test]
    fn strip_serials_keeps_normal_capabilities_and_other_lines() {
        let caps = "(prot(monitor)type(LCD)model(CND)vcp(10 12 14(04 05 0B)))";
        assert_eq!(strip_serials(caps), caps);
        assert_eq!(
            strip_serials("Line one\nSerial: ABC123\nLine two\n"),
            "Line one\nLine two\n"
        );
    }

    #[test]
    fn report_includes_the_edid_model_name_and_maker_code() {
        let mut data = sample_report();
        data.model = "Dell P2422H".to_owned();
        data.edid = Some(EdidId::new("DEL", 0xA0F1));
        data.quirk_entry = None;

        let text = format_report(&data);

        assert!(text.contains("Model: Dell P2422H"));
        assert!(text.contains("EDID: DEL 0xA0F1"));
    }

    #[test]
    fn report_text_includes_monitor_details_and_other_codes() {
        let mut data = sample_report();
        data.details = MonitorDetailsView {
            status: None,
            monitor_type: Some("LCD".to_owned()),
            model: Some("CND".to_owned()),
            ddc_ci_version: Some("2.2".to_owned()),
            firmware_version: Some("1.2".to_owned()),
            usage_hours: Some("1,234 hours".to_owned()),
            display_technology: Some("LCD".to_owned()),
            reported_controls: "Brightness, contrast, input".to_owned(),
            other_codes: vec!["0xE2 = 3 (max 10)".to_owned()],
        };

        let text = format_report(&data);

        assert!(text.contains("Monitor details:"));
        assert!(text.contains("- Type: LCD"));
        assert!(text.contains("- Reported model: CND"));
        assert!(text.contains("- DDC/CI version 2.2"));
        assert!(text.contains("- Firmware version: 1.2"));
        assert!(text.contains("- Usage hours: 1,234 hours"));
        assert!(text.contains("- Display technology: LCD"));
        assert!(text.contains("- Reported controls: Brightness, contrast, input"));
        assert!(text.contains(OTHER_CODES_HEADING));
        assert!(text.contains("- 0xE2 = 3 (max 10)"));

        let mut laptop = sample_report();
        laptop.details = MonitorDetailsView::with_status(details::LAPTOP_STATUS);
        assert!(format_report(&laptop).contains("- Laptop screen (WMI)"));

        let mut software = sample_report();
        software.details = MonitorDetailsView::with_status(details::NO_DDC_STATUS);
        assert!(format_report(&software).contains("- No DDC/CI answer"));

        // No details and no status still produces a readable section.
        let plain = format_report(&sample_report());
        assert!(plain.contains("Monitor details:\n- Not reported"));
    }

    #[test]
    fn report_without_edid_caps_or_probe_stays_readable() {
        let mut data = sample_report();
        data.edid = None;
        data.caps = None;
        data.probe = None;
        data.working_controls.clear();
        data.quirk_entry = None;

        let text = format_report(&data);

        assert!(text.contains("EDID: not reported"));
        assert!(text.contains("Quirk entry: None"));
        assert!(text.contains("Working controls: none found"));
        assert!(text.contains("- Not probed yet"));
        assert!(text.contains("Capabilities string:\n(not reported)"));
    }

    #[test]
    fn issue_url_encodes_every_parameter_and_uses_form_field_ids() {
        let mut data = sample_report();
        data.model = "Dell U2723QE & Co".to_owned();
        data.works = "Brightness works; colour doesn't".to_owned();
        let report = format_report(&data);

        let link = issue_url(&data, &report);

        assert!(link.report_in_url);
        assert!(link.url.starts_with(ISSUE_URL_PREFIX));
        assert!(link.url.contains("&title=Dell%20U2723QE%20%26%20Co"));
        assert!(link.url.contains("&model=Dell%20U2723QE%20%26%20Co"));
        assert!(link.url.contains("&connection=HDMI%20%28direct%29"));
        assert!(
            link.url
                .contains("&works=Brightness%20works%3B%20colour%20doesn%27t")
        );
        assert!(link.url.contains("&report=Monitor%20report%0A%0AModel"));
        assert!(!link.url.contains("body="));
        assert!(link.url.len() <= MAX_ISSUE_URL_LENGTH);
    }

    #[test]
    fn url_encoding_covers_reserved_and_non_ascii_bytes() {
        assert_eq!(
            url_encode("a b&c=d/e?f#g+h~._-"),
            "a%20b%26c%3Dd%2Fe%3Ff%23g%2Bh~._-"
        );
        assert_eq!(url_encode("café"), "caf%C3%A9");
    }

    #[test]
    fn connection_options_match_the_issue_form_dropdown() {
        let cases = [
            (Connection::Direct, "Direct (HDMI)", "HDMI (direct)"),
            (
                Connection::Direct,
                "Direct (DisplayPort)",
                "DisplayPort (direct)",
            ),
            (
                Connection::UsbC,
                "USB-C",
                "USB-C / Thunderbolt (direct or hub)",
            ),
            (
                Connection::Thunderbolt,
                "Thunderbolt",
                "USB-C / Thunderbolt (direct or hub)",
            ),
            (Connection::MstHub, "MST hub", "MST hub / daisy chain"),
            (
                Connection::DisplayLink,
                "DisplayLink dock",
                "DisplayLink dock",
            ),
            (Connection::Internal, "Built-in", "Other / not sure"),
            (Connection::Unknown, "Unknown", "Other / not sure"),
        ];
        for (connection, label, expected) in cases {
            let option = connection_option(connection, label);
            assert!(CONNECTION_OPTIONS.contains(&option));
            assert_eq!(option, expected);
        }
        assert_eq!(
            connection_option(Connection::Direct, "Direct (DVI)"),
            "Other / not sure"
        );
        assert_eq!(
            connection_option_for(&ConnectionInfo {
                connection: Connection::Direct,
                label: "Direct (HDMI)",
                explanation: None,
                output_technology: OutputTechnology::Hdmi,
            }),
            "HDMI (direct)"
        );
        // Keep the connection module's real labels in step with this mapping.
        assert_eq!(
            Connection::Direct.label_for(OutputTechnology::Hdmi),
            "Direct (HDMI)"
        );
    }

    #[test]
    fn a_long_report_is_left_out_of_the_link() {
        let mut data = sample_report();
        data.caps = Some("x".repeat(12_000));
        let report = format_report(&data);

        let link = issue_url(&data, &report);

        assert!(!link.report_in_url);
        assert!(!link.url.contains("&report="));
        assert!(link.url.len() <= MAX_ISSUE_URL_LENGTH);
        assert!(link.url.contains("?template=monitor-report.yml"));
        assert!(link.url.contains("&title=MSI%20PRO%20MP251"));
        assert!(link.url.contains("&connection=HDMI%20%28direct%29"));
    }

    #[test]
    fn a_report_just_under_the_limit_stays_in_the_link() {
        let data = sample_report();
        let base = issue_url(&data, "").url;
        let room = MAX_ISSUE_URL_LENGTH - base.len();
        // A report made only of unreserved bytes is copied one-for-one.
        let report = "a".repeat(room);

        let link = issue_url(&data, &report);

        assert!(link.report_in_url);
        assert!(link.url.ends_with(&format!("&report={report}")));
        assert_eq!(link.url.len(), MAX_ISSUE_URL_LENGTH);
    }

    fn sample_hub_report() -> HubReportData {
        let mut report = sample_report();
        report.model = "MSI PRO MP251".to_owned();
        report.connection = Connection::UsbC;
        report.connection_label = "USB-C".to_owned();
        report.output_technology = OutputTechnology::Hdmi;
        report.ddc_answers = false;
        report.backend = BackendKind::Software;
        let hardware_ids = vec![r"USB\VID_05E3&PID_0610&REV_0610".to_owned()];
        let compatible_ids = vec![
            r"USB\Class_09&SubClass_00&Prot_02".to_owned(),
            r"USB\Class_09".to_owned(),
        ];
        let device = usb_hub_device(
            "Generic USB Hub",
            r"USB\VID_05E3&PID_0610\5&1B517E09&0&13",
            &hardware_ids,
            &compatible_ids,
        )
        .unwrap_or_else(|| panic!("the sample hub should be recognized"));
        HubReportData::from_report(&report, vec![device])
    }

    #[test]
    fn hub_report_text_lists_clean_fields_and_usb_ids_only() {
        let data = sample_hub_report();
        let text = format_hub_report(&data);

        assert!(text.contains("Hub report"));
        assert!(text.contains("Monitor: MSI PRO MP251"));
        assert!(text.contains("EDID: CND 0x60D2"));
        assert!(text.contains("Connection: USB-C"));
        assert!(text.contains("Windows output technology: HDMI"));
        assert!(text.contains("DDC/CI answers: no"));
        assert!(text.contains("Backend: Software"));
        assert!(text.contains("Lumenix version: 0.3.0"));
        assert!(text.contains("Windows version: Windows 11 10.0.26100"));
        assert!(text.contains("USB hub-related devices:"));
        assert!(text.contains("- Generic USB Hub (VID_05E3&PID_0610)"));
        assert!(!text.contains("5&1B517E09&0&13"));
        assert!(!text.contains(r"USB\VID_05E3"));
        assert!(!text.contains("SN12345678"));
        assert!(!text.contains("SECRET9876"));

        let mut working = data.clone();
        working.ddc_answers = true;
        working.backend = BackendKind::Ddc;
        working.usb_devices.clear();
        let text = format_hub_report(&working);
        assert!(text.contains("DDC/CI answers: yes"));
        assert!(text.contains("Backend: DDC/CI"));
        assert!(text.contains("- None found"));
    }

    #[test]
    fn hub_issue_url_uses_form_ids_encoding_and_result_text() {
        let data = sample_hub_report();
        let report = format_hub_report(&data);
        let link = hub_issue_url(&data, &report);

        assert!(link.report_in_url);
        assert!(link.url.starts_with(HUB_ISSUE_URL_PREFIX));
        assert!(link.url.contains("?template=hub-report.yml"));
        assert!(
            link.url
                .contains("&title=Hub%20report%3A%20MSI%20PRO%20MP251")
        );
        assert!(link.url.contains("&hub=&monitor=MSI%20PRO%20MP251"));
        assert!(link.url.contains("&port=&result="));
        assert!(link.url.contains(
            "&result=DDC%2FCI%20is%20blocked%20%28Lumenix%20uses%20software%20dimming%29"
        ));
        assert!(link.url.contains("&direct=&report=Hub%20report%0A"));
        assert!(!link.url.contains("monitor-report.yml"));
        assert!(link.url.len() <= MAX_ISSUE_URL_LENGTH);

        let mut working = data.clone();
        working.model = "Dell U2723QE & Co".to_owned();
        working.ddc_answers = true;
        let link = hub_issue_url(&working, "report");
        assert!(
            link.url
                .contains("&title=Hub%20report%3A%20Dell%20U2723QE%20%26%20Co")
        );
        assert!(link.url.contains("&monitor=Dell%20U2723QE%20%26%20Co"));
        assert!(link.url.contains(
            "&result=Hardware%20control%20works%20through%20the%20hub%20%28DDC%2FCI%20passes%29"
        ));
    }

    #[test]
    fn a_long_hub_report_is_left_out_of_the_link() {
        let data = sample_hub_report();
        let report = "x".repeat(MAX_ISSUE_URL_LENGTH);
        let link = hub_issue_url(&data, &report);

        assert!(!link.report_in_url);
        assert!(!link.url.contains("&report="));
        assert!(link.url.starts_with(HUB_ISSUE_URL_PREFIX));
        assert!(link.url.contains("&port=&result="));
        assert!(link.url.len() <= MAX_ISSUE_URL_LENGTH);
    }

    #[test]
    fn generic_windows_hub_ids_count_as_hubs() {
        let device = usb_hub_device(
            "Generic SuperSpeed USB Hub",
            r"USB\VID_05E3&PID_0626\6&FE1817A&1&3",
            &[
                r"USB\VID_05E3&PID_0626&REV_0663".to_owned(),
                r"USB\VID_05E3&PID_0626".to_owned(),
            ],
            &[r"USB\USB30_HUB".to_owned()],
        );
        assert_eq!(
            device,
            Some(UsbHubDevice {
                name: "Generic SuperSpeed USB Hub".to_owned(),
                vid_pid: "VID_05E3&PID_0626".to_owned(),
            })
        );
        assert!(is_usb_hub_related(
            r"USB\VID_05E3&PID_0610\5&1B517E09&0&13",
            &[],
            &[r"USB\USB20_HUB".to_owned()]
        ));
        assert!(!is_usb_hub_related(
            r"USB\VID_04F2&PID_B802\1",
            &[],
            &[r"USB\COMPOSITE".to_owned()]
        ));
    }

    #[test]
    fn hub_port_options_match_the_form_dropdown() {
        let cases = [
            (OutputTechnology::Hdmi, Connection::Direct, "HDMI"),
            (
                OutputTechnology::DisplayPortExternal,
                Connection::Direct,
                "DisplayPort",
            ),
            (
                OutputTechnology::DisplayPortUsbTunnel,
                Connection::UsbC,
                "USB-C / Thunderbolt",
            ),
            (OutputTechnology::Vga, Connection::Direct, "VGA"),
            (
                OutputTechnology::Dvi,
                Connection::Direct,
                "Other / not sure",
            ),
            (
                OutputTechnology::Unknown,
                Connection::UsbC,
                "USB-C / Thunderbolt",
            ),
            (
                OutputTechnology::Unknown,
                Connection::Unknown,
                "Other / not sure",
            ),
        ];
        for (technology, connection, expected) in cases {
            let option = hub_port_option(technology, connection);
            assert!(HUB_PORT_OPTIONS.contains(&option));
            assert_eq!(option, expected);
        }
        assert_eq!(
            hub_result_option(true),
            "Hardware control works through the hub (DDC/CI passes)"
        );
        assert_eq!(
            hub_result_option(false),
            "DDC/CI is blocked (Lumenix uses software dimming)"
        );
        assert_eq!(HUB_RESULT_WORKS, hub_result_option(true));
        assert_eq!(HUB_RESULT_BLOCKED, hub_result_option(false));
        assert_eq!(HUB_RESULT_NOT_SURE, "Not sure");
    }

    #[test]
    fn usb_vid_pid_keeps_only_the_vendor_and_product_ids() {
        assert_eq!(
            usb_vid_pid(r"USB\VID_05E3&PID_0610\5&1B517E09&0&13"),
            Some("VID_05E3&PID_0610".to_owned())
        );
        assert_eq!(
            usb_vid_pid(r"usb\vid_17e9&pid_4301\5&2"),
            Some("VID_17E9&PID_4301".to_owned())
        );
        assert_eq!(usb_vid_pid(r"USB\ROOT_HUB30\4&1234"), None);
        assert_eq!(usb_vid_pid(r"USB\VID_05E3\5&1234"), None);
        assert_eq!(usb_vid_pid("not a usb id"), None);
    }

    #[test]
    fn hub_related_usb_devices_follow_hub_billboard_and_displaylink_rules() {
        let instance = r"USB\VID_05E3&PID_0610\5&1B517E09&0&13";
        let hardware = vec![r"USB\VID_05E3&PID_0610&REV_0610".to_owned()];
        let hub_compatible = vec![
            r"USB\Class_09&SubClass_00&Prot_02".to_owned(),
            r"USB\Class_09".to_owned(),
        ];
        assert!(is_usb_hub_related(instance, &hardware, &hub_compatible));
        let Some(device) = usb_hub_device("Generic USB Hub", instance, &hardware, &hub_compatible)
        else {
            panic!("the generic hub should be included");
        };
        assert_eq!(
            device,
            UsbHubDevice {
                name: "Generic USB Hub".to_owned(),
                vid_pid: "VID_05E3&PID_0610".to_owned(),
            }
        );

        let billboard_compatible = vec![r"USB\Class_11&SubClass_00&Prot_00".to_owned()];
        assert!(is_usb_hub_related(
            r"USB\VID_05E3&PID_0626\5&1B517E09&0&14",
            &[],
            &billboard_compatible
        ));

        let displaylink = r"USB\VID_17E9&PID_4301\5&3";
        let displaylink_hardware = vec![r"USB\VID_17E9&PID_4301".to_owned()];
        assert!(is_usb_hub_related(displaylink, &[], &[]));
        assert!(is_usb_hub_related(displaylink, &displaylink_hardware, &[]));
        let Some(link) = usb_hub_device(
            "DisplayLink USB Device",
            displaylink,
            &displaylink_hardware,
            &[],
        ) else {
            panic!("the DisplayLink device should be included");
        };
        assert_eq!(link.vid_pid, "VID_17E9&PID_4301");

        let unrelated = vec![r"USB\Class_08&SubClass_06&Prot_50".to_owned()];
        assert!(!is_usb_hub_related(
            r"USB\VID_1234&PID_5678\5&4",
            &[],
            &unrelated
        ));
        assert_eq!(
            usb_hub_device(
                "Mass storage",
                r"USB\VID_1234&PID_5678\5&4",
                &[],
                &unrelated
            ),
            None
        );
        // A serial suffix that looks like a class code is ignored: class
        // codes only come from the hardware/compatible ID properties.
        assert!(!is_usb_hub_related(
            r"USB\VID_1234&PID_5678\Class_09",
            &[],
            &[]
        ));
        // Hub-related devices without a VID/PID can't be reduced to the
        // report's VID/PID only format.
        assert_eq!(
            usb_hub_device(
                "USB Root Hub",
                r"USB\ROOT_HUB30\4&1234",
                &[],
                &hub_compatible
            ),
            None
        );
    }

    #[test]
    fn control_and_backend_labels_are_friendly() {
        assert_eq!(control_text(vcp::BRIGHTNESS), "0x10 Brightness");
        assert_eq!(control_text(VcpCode(0xCC)), "0xCC OSD language");
        assert_eq!(backend_label(BackendKind::Ddc), "DDC/CI");
        assert_eq!(backend_label(BackendKind::Laptop), "Laptop");
        assert_eq!(backend_label(BackendKind::Software), "Software");
    }
}
