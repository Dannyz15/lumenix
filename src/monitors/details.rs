//! Read-only monitor details read from the monitor itself.
//!
//! The capabilities string already says what the monitor claims (type, model,
//! MCCS version and VCP codes). The read-only detail codes add firmware
//! version (`0xC9`), display usage hours (`0xC0`) and display technology
//! (`0xB6`). Brand-specific codes (`0xE0`–`0xFF`) and other unknown codes are
//! read, never written.
//!
//! Everything here is pure formatting and grouping. The worker is the only
//! place that talks to a monitor.

use std::collections::BTreeMap;

use super::caps::Capabilities;
use super::{VcpCode, VcpValue, vcp};

/// Firmware version VCP code.
pub const FIRMWARE_VERSION: VcpCode = VcpCode(0xC9);
/// Display usage hours VCP code.
pub const USAGE_HOURS: VcpCode = VcpCode(0xC0);
/// Display technology type VCP code.
pub const DISPLAY_TECHNOLOGY: VcpCode = VcpCode(0xB6);

/// The read-only detail codes shown in their own rows.
pub const DETAIL_CODES: [VcpCode; 3] = [FIRMWARE_VERSION, USAGE_HOURS, DISPLAY_TECHNOLOGY];

/// Text shown for a laptop panel instead of DDC/CI details.
pub const LAPTOP_STATUS: &str = "Laptop screen (WMI)";
/// Text shown for a screen that doesn't answer DDC/CI.
pub const NO_DDC_STATUS: &str = "No DDC/CI answer";
/// Heading for codes Lumenix doesn't know.
pub const OTHER_CODES_HEADING: &str = "Other codes the monitor reports (not changed by Lumenix)";

/// Values read from one monitor for the read-only details block.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MonitorDetails {
    /// Answered reads, including the detail codes and unknown codes.
    pub values: BTreeMap<VcpCode, VcpValue>,
}

impl MonitorDetails {
    /// Remember an answered read.
    pub fn insert(&mut self, code: VcpCode, value: VcpValue) {
        self.values.insert(code, value);
    }

    /// The value read for a code, when the monitor answered.
    pub fn get(&self, code: VcpCode) -> Option<VcpValue> {
        self.values.get(&code).copied()
    }

    /// Whether no read answered.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}

/// Everything the read-only "Monitor details" block shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MonitorDetailsView {
    /// Set instead of the DDC/CI fields for laptop and software-only screens.
    pub status: Option<String>,
    /// Capabilities `type`, e.g. `LCD`.
    pub monitor_type: Option<String>,
    /// Capabilities `model`, e.g. `CND`.
    pub model: Option<String>,
    /// Capabilities `mccs_ver`, e.g. `2.2`.
    pub ddc_ci_version: Option<String>,
    /// Firmware version read from `0xC9`, e.g. `1.2`.
    pub firmware_version: Option<String>,
    /// Usage hours read from `0xC0`, e.g. `1,234 hours`.
    pub usage_hours: Option<String>,
    /// Display technology read from `0xB6`, e.g. `LCD`.
    pub display_technology: Option<String>,
    /// Known controls reported in the capabilities string, in plain words.
    pub reported_controls: String,
    /// Unknown codes that answered a read, e.g. `0xE2 = 3 (max 10)`.
    pub other_codes: Vec<String>,
}

impl MonitorDetailsView {
    /// A status-only view for a laptop panel or a screen without DDC/CI.
    pub fn with_status(status: impl Into<String>) -> Self {
        Self {
            status: Some(status.into()),
            ..Self::default()
        }
    }

    /// Whether the block has anything to show.
    pub fn has_rows(&self) -> bool {
        self.status.is_some()
            || self.monitor_type.is_some()
            || self.model.is_some()
            || self.ddc_ci_version.is_some()
            || self.firmware_version.is_some()
            || self.usage_hours.is_some()
            || self.display_technology.is_some()
            || !self.reported_controls.is_empty()
            || !self.other_codes.is_empty()
    }
}

/// Build the details view from the raw capabilities and the answered reads.
pub fn build_details(caps: Option<&Capabilities>, details: &MonitorDetails) -> MonitorDetailsView {
    let mut view = MonitorDetailsView {
        monitor_type: clean_option(caps.and_then(|caps| caps.kind.as_deref())),
        model: clean_option(caps.and_then(|caps| caps.model.as_deref())),
        ddc_ci_version: clean_option(caps.and_then(|caps| caps.mccs_version.as_deref())),
        firmware_version: details
            .get(FIRMWARE_VERSION)
            .map(|value| format_firmware_version(value.current)),
        usage_hours: details
            .get(USAGE_HOURS)
            .map(|value| format_usage_hours(value.current)),
        display_technology: details
            .get(DISPLAY_TECHNOLOGY)
            .map(|value| display_technology_name(value.current)),
        ..MonitorDetailsView::default()
    };

    if let Some(caps) = caps {
        let (known, unknown) = split_reported_codes(caps);
        view.reported_controls = plain_controls(known.iter().copied());
        view.other_codes = unknown
            .into_iter()
            .filter_map(|code| {
                details
                    .get(code)
                    .map(|value| format_other_code(code, value))
            })
            .collect();
    }

    view
}

fn clean_option(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// Split the capabilities' VCP codes into known controls and unknown codes.
///
/// Detail codes are shown separately and factory reset is never shown or read.
pub fn split_reported_codes(caps: &Capabilities) -> (Vec<VcpCode>, Vec<VcpCode>) {
    let mut known = Vec::new();
    let mut unknown = Vec::new();
    for &code in caps.vcp.keys() {
        if is_detail_code(code) || code == vcp::FACTORY_RESET {
            continue;
        }
        if is_known_control(code) {
            known.push(code);
        } else {
            unknown.push(code);
        }
    }
    (known, unknown)
}

/// Whether a code has its own detail row rather than a control list entry.
pub fn is_detail_code(code: VcpCode) -> bool {
    DETAIL_CODES.contains(&code)
}

/// Whether Lumenix already knows this code as a normal control.
pub fn is_known_control(code: VcpCode) -> bool {
    control_word(code).is_some() || matches!(code, vcp::RED_GAIN | vcp::GREEN_GAIN | vcp::BLUE_GAIN)
}

/// The short lowercase name of one known control, or `None` when unknown.
pub fn control_word(code: VcpCode) -> Option<&'static str> {
    match code {
        vcp::BRIGHTNESS => Some("brightness"),
        vcp::CONTRAST => Some("contrast"),
        vcp::COLOR_PRESET => Some("colour preset"),
        vcp::INPUT_SOURCE => Some("input"),
        vcp::POWER_MODE => Some("power"),
        vcp::GAMMA => Some("gamma"),
        vcp::SHARPNESS => Some("sharpness"),
        vcp::DISPLAY_MODE => Some("display mode"),
        VcpCode(0xCC) => Some("OSD language"),
        _ => None,
    }
}

/// Plain words for known controls, merging the RGB gains into one name.
///
/// Returns an empty string when there are no known codes.
pub fn plain_controls(codes: impl IntoIterator<Item = VcpCode>) -> String {
    let mut names = Vec::new();
    let mut has_rgb_gains = false;
    for code in codes {
        if matches!(code, vcp::RED_GAIN | vcp::GREEN_GAIN | vcp::BLUE_GAIN) {
            if !has_rgb_gains {
                names.push("RGB gains");
                has_rgb_gains = true;
            }
            continue;
        }
        if let Some(name) = control_word(code) {
            names.push(name);
        }
    }
    if names.is_empty() {
        return String::new();
    }
    let mut text = names.join(", ");
    if let Some(first) = text.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    text
}

/// Format firmware version `0xC9` as major.minor, e.g. `1.2`.
///
/// MCCS firmware versions are 16-bit values with the major version in the high
/// byte and the minor version in the low byte.
pub fn format_firmware_version(value: u16) -> String {
    let major = value >> 8;
    let minor = value & 0xFF;
    format!("{major}.{minor}")
}

/// Format usage hours `0xC0` with a comma thousands separator, e.g. `1,234 hours`.
pub fn format_usage_hours(value: u16) -> String {
    let digits = value.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    if value == 1 {
        format!("{grouped} hour")
    } else {
        format!("{grouped} hours")
    }
}

/// Format the MCCS version as the phrase shown on the Monitors page.
pub fn format_ddc_ci_version(version: &str) -> String {
    format!("DDC/CI version {}", version.trim())
}

/// Plain name for display technology type `0xB6`.
pub fn display_technology_name(value: u16) -> String {
    match value {
        0x01 => "CRT".to_owned(),
        0x02 => "LCD".to_owned(),
        0x03 => "LED".to_owned(),
        0x04 => "PDP".to_owned(),
        0x05 => "OLED".to_owned(),
        other => format!("0x{other:02X}"),
    }
}

/// Format one unknown code with its read value, e.g. `0xE2 = 3 (max 10)`.
pub fn format_other_code(code: VcpCode, value: VcpValue) -> String {
    format!("{code} = {} (max {})", value.current, value.max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitors::caps;

    fn value(current: u16, max: u16) -> VcpValue {
        VcpValue { current, max }
    }

    #[test]
    fn formats_firmware_hours_ddc_ci_version_and_panel_type() {
        assert_eq!(format_firmware_version(0x0102), "1.2");
        assert_eq!(format_firmware_version(0x0210), "2.16");
        assert_eq!(format_firmware_version(0x0100), "1.0");

        assert_eq!(format_usage_hours(0), "0 hours");
        assert_eq!(format_usage_hours(1), "1 hour");
        assert_eq!(format_usage_hours(42), "42 hours");
        assert_eq!(format_usage_hours(1234), "1,234 hours");
        assert_eq!(format_usage_hours(65_535), "65,535 hours");

        assert_eq!(format_ddc_ci_version("2.2"), "DDC/CI version 2.2");

        assert_eq!(display_technology_name(0x01), "CRT");
        assert_eq!(display_technology_name(0x02), "LCD");
        assert_eq!(display_technology_name(0x03), "LED");
        assert_eq!(display_technology_name(0x04), "PDP");
        assert_eq!(display_technology_name(0x05), "OLED");
        assert_eq!(display_technology_name(0x7F), "0x7F");

        assert_eq!(
            format_other_code(VcpCode(0xE2), value(3, 10)),
            "0xE2 = 3 (max 10)"
        );
    }

    #[test]
    fn groups_known_controls_and_unknown_codes() -> Result<(), Box<dyn std::error::Error>> {
        let caps = caps::parse(
            "type(LCD)model(TEST)mccs_ver(2.2)vcp(10 12 14 16 18 1A 60 CC D6 B6 C0 C9 E2 02 04)",
        )?;
        let (known, unknown) = split_reported_codes(&caps);

        assert_eq!(
            known,
            [
                vcp::BRIGHTNESS,
                vcp::CONTRAST,
                vcp::COLOR_PRESET,
                vcp::RED_GAIN,
                vcp::GREEN_GAIN,
                vcp::BLUE_GAIN,
                vcp::INPUT_SOURCE,
                VcpCode(0xCC),
                vcp::POWER_MODE,
            ]
        );
        // Detail codes and factory reset are not in either list; unknown codes
        // stay separate.
        assert_eq!(unknown, [VcpCode(0x02), VcpCode(0xE2)]);
        assert!(
            DETAIL_CODES
                .iter()
                .all(|code| !known.contains(code) && !unknown.contains(code))
        );
        Ok(())
    }

    #[test]
    fn builds_every_reported_field_and_other_code_values() -> Result<(), Box<dyn std::error::Error>>
    {
        let caps = caps::parse(
            "type(LCD)model(CND)mccs_ver(2.2)vcp(10 12 14 16 18 1A 60 CC D6 B6 C0 C9 E2 02)",
        )?;
        let mut details = MonitorDetails::default();
        details.insert(FIRMWARE_VERSION, value(0x0102, 0xFFFF));
        details.insert(USAGE_HOURS, value(1234, 0xFFFF));
        details.insert(DISPLAY_TECHNOLOGY, value(0x02, 0x03));
        details.insert(VcpCode(0xE2), value(3, 10));
        details.insert(VcpCode(0x02), value(1, 1));

        let view = build_details(Some(&caps), &details);

        assert_eq!(view.monitor_type.as_deref(), Some("LCD"));
        assert_eq!(view.model.as_deref(), Some("CND"));
        assert_eq!(view.ddc_ci_version.as_deref(), Some("2.2"));
        assert_eq!(view.firmware_version.as_deref(), Some("1.2"));
        assert_eq!(view.usage_hours.as_deref(), Some("1,234 hours"));
        assert_eq!(view.display_technology.as_deref(), Some("LCD"));
        assert_eq!(
            view.reported_controls,
            "Brightness, contrast, colour preset, RGB gains, input, OSD language, power"
        );
        assert_eq!(view.other_codes, ["0x02 = 1 (max 1)", "0xE2 = 3 (max 10)"]);
        assert!(view.has_rows());
        Ok(())
    }

    #[test]
    fn leaves_out_unanswered_rows() -> Result<(), Box<dyn std::error::Error>> {
        let caps = caps::parse("type(LCD)model(CND)mccs_ver(2.2)vcp(10 B6 C0 C9 E2)")?;
        let mut details = MonitorDetails::default();
        details.insert(FIRMWARE_VERSION, value(0x0102, 0xFFFF));

        let view = build_details(Some(&caps), &details);

        assert_eq!(view.firmware_version.as_deref(), Some("1.2"));
        assert_eq!(view.usage_hours, None);
        assert_eq!(view.display_technology, None);
        assert!(view.other_codes.is_empty());
        assert_eq!(view.reported_controls, "Brightness");

        // With no answer at all only the capabilities fields remain.
        let empty = build_details(Some(&caps), &MonitorDetails::default());
        assert_eq!(empty.firmware_version, None);
        assert_eq!(empty.usage_hours, None);
        assert_eq!(empty.display_technology, None);
        assert!(empty.other_codes.is_empty());
        assert!(empty.has_rows());

        // A status-only view has exactly one message and no DDC fields.
        let laptop = MonitorDetailsView::with_status(LAPTOP_STATUS);
        assert_eq!(laptop.status.as_deref(), Some("Laptop screen (WMI)"));
        assert!(laptop.has_rows());
        assert!(laptop.monitor_type.is_none());
        assert!(laptop.reported_controls.is_empty());
        Ok(())
    }

    #[test]
    fn plain_controls_merges_rgb_gains_and_capitalises() {
        assert_eq!(
            plain_controls([
                vcp::BRIGHTNESS,
                vcp::GREEN_GAIN,
                vcp::RED_GAIN,
                vcp::BLUE_GAIN
            ]),
            "Brightness, RGB gains"
        );
        assert_eq!(plain_controls([]), "");
        assert_eq!(plain_controls([VcpCode(0xE2)]), "");
    }
}
