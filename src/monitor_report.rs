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

use crate::monitors::connection::{Connection, ConnectionInfo};
use crate::monitors::probe::ProbeResult;
use crate::monitors::quirks::EdidId;
use crate::monitors::{BackendKind, VcpCode, vcp};

/// The GitHub issue form for monitor reports.
pub const ISSUE_TEMPLATE: &str = "monitor-report.yml";

/// Base of the pre-filled monitor report issue.
pub const ISSUE_URL_PREFIX: &str =
    "https://github.com/Dannyz15/lumenix/issues/new?template=monitor-report.yml";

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
    /// Monitor brand and model, e.g. `MSI PRO MP251`.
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
    /// Which backend controls the screen.
    pub backend: BackendKind,
    /// Name of the quirks entry used, when one matched.
    pub quirk_entry: Option<String>,
    /// Short summary for the issue form's "What works" field.
    pub works: String,
    /// Lumenix version shown in the report.
    pub lumenix_version: String,
    /// Windows version shown in the report.
    pub windows_version: String,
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
            backend: BackendKind::Ddc,
            quirk_entry: Some("MSI PRO MP251".to_owned()),
            works: "Working: Brightness, Contrast, Input".to_owned(),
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

    #[test]
    fn control_and_backend_labels_are_friendly() {
        assert_eq!(control_text(vcp::BRIGHTNESS), "0x10 Brightness");
        assert_eq!(control_text(VcpCode(0xCC)), "0xCC OSD language");
        assert_eq!(backend_label(BackendKind::Ddc), "DDC/CI");
        assert_eq!(backend_label(BackendKind::Laptop), "Laptop");
        assert_eq!(backend_label(BackendKind::Software), "Software");
    }
}
