//! Picture controls: display mode, sharpness, gamma and vendor codes.
//!
//! MCCS defines three extra picture controls besides the colour settings:
//! display mode `0xDC` (a named list), sharpness `0x87` and gamma `0x72`
//! (usually continuous ranges). Some monitors also offer brand-specific
//! controls in the manufacturer range `0xE0`-`0xFF`; those are declared by a
//! quirk with a friendly label and optional named values.
//!
//! [`picture_controls`] builds the list a card can show from the monitor's
//! [`EffectiveControls`] and its [`ProbeResult`], keeping only controls the
//! monitor lists and the probe confirmed. Writes are checked with
//! [`checked_write`] / [`write_control`]: list controls only accept the values
//! the monitor lists, continuous controls are clamped to their maximum, and
//! factory reset `0x04` is always refused.
//!
//! This module is pure except for the small read/write helpers. The worker
//! thread calls them; the UI only sends [`crate::worker::Command`]s.

use std::collections::BTreeMap;

use super::caps::Capabilities;
use super::probe::ProbeResult;
use super::quirks::{EffectiveControls, Quirk, VendorCode, is_vendor_code};
use super::{Backend, Error, MonitorId, Result, VcpCode, VcpValue, check_write, vcp};
use crate::worker::{Command, MonitorState, WorkerHandle};

/// The MCCS picture control codes, in the order a card shows them.
pub const PICTURE_CODES: [VcpCode; 3] = [vcp::DISPLAY_MODE, vcp::SHARPNESS, vcp::GAMMA];

/// Standard friendly names for MCCS display mode (`0xDC`) values.
pub const DISPLAY_MODE_NAMES: [(u16, &str); 12] = [
    (0x00, "Standard/Default"),
    (0x01, "Productivity"),
    (0x02, "Mixed"),
    (0x03, "Movie"),
    (0x04, "User defined"),
    (0x05, "Games"),
    (0x06, "Sports"),
    (0x07, "Professional (all signal types)"),
    (0x08, "Standard/Default with intermediate power"),
    (0x09, "Standard/Default with low power"),
    (0x0A, "Demonstration"),
    (0xF0, "Dynamic contrast"),
];

/// One named choice of a list picture control.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PictureValue {
    /// The value written to the monitor's VCP code.
    pub value: u16,
    /// Friendly label shown to the user.
    pub label: String,
}

/// The kind of a picture control.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PictureKind {
    /// Pick one of a fixed list of named values.
    List(Vec<PictureValue>),
    /// A continuous range, usually shown as a slider.
    Range {
        /// Lowest value written (zero for continuous MCCS controls).
        min: u16,
        /// Highest value written; writes above it are clamped.
        max: u16,
    },
}

impl PictureKind {
    /// Whether this control is a list of named values.
    pub fn is_list(&self) -> bool {
        matches!(self, Self::List(_))
    }

    /// The listed choices, or an empty slice for a range.
    pub fn values(&self) -> &[PictureValue] {
        match self {
            Self::List(values) => values,
            Self::Range { .. } => &[],
        }
    }

    /// The values a list control accepts, in order.
    pub fn allowed_values(&self) -> Vec<u16> {
        self.values().iter().map(|choice| choice.value).collect()
    }

    /// The highest value this control accepts.
    pub fn max(&self) -> u16 {
        match self {
            Self::List(values) => values.iter().map(|choice| choice.value).max().unwrap_or(0),
            Self::Range { max, .. } => *max,
        }
    }
}

/// One picture control to show on a monitor card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PictureControl {
    /// The VCP code read and written.
    pub code: VcpCode,
    /// Friendly label, e.g. `Games`, `Sharpness`, `Gamma` or `Blue light`.
    pub label: String,
    /// Named list or continuous range.
    pub kind: PictureKind,
    /// Current value reported by the monitor.
    pub current: u16,
}

impl PictureControl {
    /// Whether this control is a list of named values.
    pub fn is_list(&self) -> bool {
        self.kind.is_list()
    }

    /// The listed choices, or an empty slice for a range.
    pub fn values(&self) -> &[PictureValue] {
        self.kind.values()
    }

    /// The values a list control accepts.
    pub fn allowed_values(&self) -> Vec<u16> {
        self.kind.allowed_values()
    }

    /// The highest value this control accepts.
    pub fn max(&self) -> u16 {
        self.kind.max()
    }

    /// The friendly name of the current value.
    ///
    /// List controls show the matching choice label, or their value in hex when
    /// the monitor reports one it didn't list. Range controls show the number.
    pub fn current_label(&self) -> String {
        match &self.kind {
            PictureKind::List(values) => values
                .iter()
                .find(|choice| choice.value == self.current)
                .map(|choice| choice.label.clone())
                .unwrap_or_else(|| format!("0x{:02X}", self.current)),
            PictureKind::Range { .. } => self.current.to_string(),
        }
    }

    /// One read-only line, e.g. `Display mode: Games` or `Sharpness: 60`.
    pub fn summary(&self) -> String {
        format!("{}: {}", self.label, self.current_label())
    }
}

/// Whether a VCP code can be a picture control: the three MCCS codes or a
/// manufacturer-specific code in `0xE0`-`0xFF`.
pub fn is_picture_code(code: VcpCode) -> bool {
    PICTURE_CODES.contains(&code) || is_vendor_code(code)
}

/// The standard MCCS name of a display mode (`0xDC`) value.
pub fn display_mode_name(value: u16) -> Option<&'static str> {
    DISPLAY_MODE_NAMES
        .iter()
        .find(|(candidate, _)| *candidate == value)
        .map(|(_, label)| *label)
}

/// The fixed label of a standard picture control.
fn standard_label(code: VcpCode) -> Option<&'static str> {
    match code {
        vcp::DISPLAY_MODE => Some("Display mode"),
        vcp::SHARPNESS => Some("Sharpness"),
        vcp::GAMMA => Some("Gamma"),
        _ => None,
    }
}

/// Whether a code should be offered: it is listed by the effective controls
/// and, when a probe result exists, the probe confirmed it.
fn offered(effective: &EffectiveControls, probe: Option<&ProbeResult>, code: VcpCode) -> bool {
    code != vcp::FACTORY_RESET
        && is_picture_code(code)
        && effective.supports(code)
        && probe.is_none_or(|probe| probe.supports(code))
}

/// The picture codes a monitor offers, before their current values are read.
///
/// Standard codes come first in card order, followed by quirk vendor codes in
/// code order.
pub fn candidate_codes(effective: &EffectiveControls, probe: Option<&ProbeResult>) -> Vec<VcpCode> {
    let mut codes = Vec::new();
    for &code in &PICTURE_CODES {
        if offered(effective, probe, code) {
            codes.push(code);
        }
    }
    for &code in effective.vendor_codes.keys() {
        if offered(effective, probe, code) {
            codes.push(code);
        }
    }
    codes
}

/// Build the picture controls for a monitor from its effective controls, probe
/// result and current values.
///
/// Only controls the monitor lists and the probe confirmed are included, and a
/// control whose current value wasn't read is left out too. Standard display
/// mode values get MCCS names, overridden by the quirk's `value_maps` when it
/// declares one.
pub fn picture_controls(
    effective: &EffectiveControls,
    probe: Option<&ProbeResult>,
    values: &BTreeMap<VcpCode, VcpValue>,
) -> Vec<PictureControl> {
    let mut controls = Vec::new();
    for code in candidate_codes(effective, probe) {
        let Some(value) = values.get(&code).copied() else {
            continue;
        };
        let Some(label) = control_label(effective, code) else {
            continue;
        };
        let kind = control_kind(effective, code, value.max);
        controls.push(PictureControl {
            code,
            label,
            kind,
            current: value.current,
        });
    }
    controls
}

/// Read the picture controls that a monitor offers, using `backend`.
///
/// A failed read leaves that control out, just like the card controls.
pub fn read_picture_controls(
    backend: &mut dyn Backend,
    id: &MonitorId,
    effective: &EffectiveControls,
    probe: Option<&ProbeResult>,
) -> Vec<PictureControl> {
    let mut values = BTreeMap::new();
    for code in candidate_codes(effective, probe) {
        if let Ok(value) = backend.get_vcp(id, code) {
            values.insert(code, value);
        }
    }
    picture_controls(effective, probe, &values)
}

/// Build picture controls from the pieces a [`MonitorState`] stores.
///
/// This is a convenience for profiles and cards: it uses the monitor's
/// effective capabilities, its matched quirk (for vendor code metadata) and
/// the current values already read by the worker.
pub fn controls_from_parts(
    caps: &Capabilities,
    quirk: Option<&Quirk>,
    value_maps: &BTreeMap<VcpCode, BTreeMap<u16, String>>,
    probe: Option<&ProbeResult>,
    values: &BTreeMap<VcpCode, VcpValue>,
) -> Vec<PictureControl> {
    let vendor_codes = quirk
        .map(|quirk| quirk.vendor_codes.clone())
        .unwrap_or_default();
    let mut names = value_maps.clone();
    for (&code, vendor) in &vendor_codes {
        let entry = names.entry(code).or_default();
        for (&value, label) in &vendor.values {
            entry.entry(value).or_insert_with(|| label.clone());
        }
    }
    let effective = EffectiveControls {
        capabilities: caps.clone(),
        display_name: quirk.and_then(|quirk| quirk.display_name.clone()),
        value_maps: names,
        vendor_codes,
        max_overrides: quirk
            .map(|quirk| quirk.max_overrides.clone())
            .unwrap_or_default(),
        write_delay_ms: quirk.and_then(|quirk| quirk.write_delay_ms),
        software_brightness: quirk.is_some_and(|quirk| quirk.software_brightness),
        notes: quirk.and_then(|quirk| quirk.notes.clone()),
    };
    picture_controls(&effective, probe, values)
}

/// The picture controls a monitor state offers.
///
/// The worker fills `picture_controls` on every refresh; tests and older
/// states without it fall back to building the controls from the state's
/// capabilities, quirk, probe result and values.
pub fn state_picture_controls(state: &MonitorState) -> Vec<PictureControl> {
    if !state.picture_controls.is_empty() {
        return state.picture_controls.clone();
    }
    let Some(caps) = state.caps.as_ref() else {
        return Vec::new();
    };
    controls_from_parts(
        caps,
        state.quirk.as_ref(),
        &state.value_maps,
        state.probe.as_ref(),
        &state.values,
    )
}

/// Parse a VCP code written as text, e.g. `"0xDC"` or `"DC"`.
pub fn parse_code_key(text: &str) -> Option<VcpCode> {
    let trimmed = text.trim();
    let digits = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    if digits.is_empty() {
        return None;
    }
    u8::from_str_radix(digits, 16).ok().map(VcpCode)
}

fn control_label(effective: &EffectiveControls, code: VcpCode) -> Option<String> {
    if let Some(label) = standard_label(code) {
        return Some(label.to_owned());
    }
    effective
        .vendor_codes
        .get(&code)
        .map(|vendor| vendor.label.clone())
}

fn control_kind(effective: &EffectiveControls, code: VcpCode, reported_max: u16) -> PictureKind {
    if code == vcp::DISPLAY_MODE {
        let values = match effective.allowed_values(code) {
            Some(allowed) if !allowed.is_empty() => allowed.to_vec(),
            _ => DISPLAY_MODE_NAMES.iter().map(|(value, _)| *value).collect(),
        };
        return list_kind(effective, code, &values);
    }

    if let Some(vendor) = effective.vendor_codes.get(&code) {
        return vendor_kind(effective, code, vendor, reported_max);
    }

    if let Some(allowed) = effective
        .allowed_values(code)
        .filter(|values| !values.is_empty())
    {
        return list_kind(effective, code, allowed);
    }

    PictureKind::Range {
        min: 0,
        max: effective.max_for(code, reported_max),
    }
}

fn vendor_kind(
    effective: &EffectiveControls,
    code: VcpCode,
    vendor: &VendorCode,
    reported_max: u16,
) -> PictureKind {
    if let Some(allowed) = effective
        .allowed_values(code)
        .filter(|values| !values.is_empty())
    {
        return list_kind(effective, code, allowed);
    }
    if !vendor.values.is_empty() {
        let values = vendor.values.keys().copied().collect::<Vec<_>>();
        return list_kind(effective, code, &values);
    }
    PictureKind::Range {
        min: 0,
        max: effective.max_for(code, reported_max),
    }
}

fn list_kind(effective: &EffectiveControls, code: VcpCode, allowed: &[u16]) -> PictureKind {
    let mut values = Vec::with_capacity(allowed.len());
    let vendor_values = effective
        .vendor_codes
        .get(&code)
        .map(|vendor| &vendor.values);
    for &value in allowed {
        let label = if let Some(name) = effective.value_name(code, value) {
            name.to_owned()
        } else if let Some(name) = vendor_values.and_then(|names| names.get(&value)) {
            name.clone()
        } else if code == vcp::DISPLAY_MODE {
            display_mode_name(value)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("0x{value:02X}"))
        } else {
            format!("0x{value:02X}")
        };
        values.push(PictureValue { value, label });
    }
    PictureKind::List(values)
}

/// Check a picture write and return the value that should be sent.
///
/// List controls refuse values the monitor doesn't list with
/// [`Error::NotAllowed`]. Continuous controls are clamped to their maximum.
/// Every write goes through [`check_write`], so factory reset `0x04` is always
/// refused.
pub fn checked_write(control: &PictureControl, value: u16) -> Result<u16> {
    // Runs the factory-reset refusal before any clamping or list lookup.
    check_write(control.code, value, u16::MAX)?;

    match &control.kind {
        PictureKind::List(values) => {
            if !values.iter().any(|choice| choice.value == value) {
                return Err(Error::NotAllowed {
                    code: control.code,
                    value,
                });
            }
            let max = values
                .iter()
                .map(|choice| choice.value)
                .max()
                .unwrap_or(value);
            check_write(control.code, value, max)?;
            Ok(value)
        }
        PictureKind::Range { min, max } => {
            let max = (*max).max(*min);
            let clamped = value.max(*min).min(max);
            check_write(control.code, clamped, max)?;
            Ok(clamped)
        }
    }
}

/// Write one picture value to a monitor on the current (worker) thread.
///
/// The value is validated with [`checked_write`] before it reaches the
/// backend. Most callers should send [`Command::SetVcp`] through the worker
/// instead, using [`set_picture`].
pub fn write_control(
    backend: &mut dyn Backend,
    id: &MonitorId,
    control: &PictureControl,
    value: u16,
) -> Result<()> {
    let value = checked_write(control, value)?;
    backend.set_vcp(id, control.code, value)
}

/// Build the worker command for one picture write, checked against a monitor's
/// controls.
pub fn write_command(state: &MonitorState, code: VcpCode, value: u16) -> Result<Command> {
    let control = state
        .picture_controls
        .iter()
        .find(|control| control.code == code)
        .ok_or(Error::Unsupported(code))?;
    let value = checked_write(control, value)?;
    Ok(Command::SetVcp {
        id: state.info.id.clone(),
        code,
        value,
    })
}

/// Queue a picture write on the worker thread.
///
/// Checks the request against the monitor's present picture controls, then
/// sends [`Command::SetVcp`] so the hardware call never runs on the UI thread.
pub fn set_picture(
    worker: &WorkerHandle,
    states: &[MonitorState],
    id: &MonitorId,
    code: VcpCode,
    value: u16,
) -> Result<()> {
    let state = states
        .iter()
        .find(|state| &state.info.id == id)
        .ok_or_else(|| Error::NotFound(id.clone()))?;
    let command = write_command(state, code, value)?;
    worker
        .send(command)
        .map_err(|_| Error::Os("the worker thread is not running".to_owned()))
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;
    use crate::monitors::caps::{self, Capabilities};
    use crate::monitors::fake::{FakeBackend, FakeMonitor};
    use crate::monitors::probe;
    use crate::monitors::quirks::{self, Quirk, VendorCode};

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    fn effective(caps_text: &str, quirk: &Quirk) -> EffectiveControls {
        let caps = caps::parse(caps_text)
            .unwrap_or_else(|error| panic!("test capabilities should parse: {error}"));
        quirks::apply(&caps, quirk)
    }

    fn probe_result(codes: &[VcpCode]) -> ProbeResult {
        ProbeResult {
            working: codes.iter().copied().collect(),
            probed_at: 1,
            version: probe::PROBE_VERSION,
        }
    }

    fn value(current: u16, max: u16) -> VcpValue {
        VcpValue { current, max }
    }

    fn monitor(caps: &str, values: &[(VcpCode, VcpValue)]) -> (FakeBackend, MonitorId) {
        let id = MonitorId(r"DISPLAY\TST0107\FAKE".into());
        let mut map = BTreeMap::new();
        for &(code, val) in values {
            map.insert(code, val);
        }
        let backend = FakeBackend::new(vec![FakeMonitor {
            info: crate::monitors::MonitorInfo {
                id: id.clone(),
                name: "Test picture monitor".into(),
                kind: crate::monitors::BackendKind::Fake,
                silent: false,
            },
            caps: Some(caps.to_owned()),
            values: map.into_iter().collect(),
            lying: BTreeSet::new(),
            gains_switch_preset: false,
            self_change: None,
        }]);
        (backend, id)
    }

    #[test]
    fn display_mode_names_match_mccs() {
        let expected = [
            (0x00, "Standard/Default"),
            (0x01, "Productivity"),
            (0x02, "Mixed"),
            (0x03, "Movie"),
            (0x04, "User defined"),
            (0x05, "Games"),
            (0x06, "Sports"),
            (0x07, "Professional (all signal types)"),
            (0x08, "Standard/Default with intermediate power"),
            (0x09, "Standard/Default with low power"),
            (0x0A, "Demonstration"),
            (0xF0, "Dynamic contrast"),
        ];
        for (value, label) in expected {
            assert_eq!(display_mode_name(value), Some(label));
        }
        assert_eq!(display_mode_name(0x0B), None);
    }

    #[test]
    fn builds_list_and_range_picture_controls() -> TestResult {
        let effective = effective("vcp(10 12 DC(01 03 05) 87 72)", &Quirk::default());
        let probe = probe_result(&[vcp::DISPLAY_MODE, vcp::SHARPNESS, vcp::GAMMA]);
        let values = BTreeMap::from([
            (vcp::DISPLAY_MODE, value(0x05, 0x0A)),
            (vcp::SHARPNESS, value(60, 100)),
            (vcp::GAMMA, value(2, 5)),
        ]);

        let controls = picture_controls(&effective, Some(&probe), &values);

        assert_eq!(controls.len(), 3);
        assert_eq!(controls[0].code, vcp::DISPLAY_MODE);
        assert_eq!(controls[0].label, "Display mode");
        assert_eq!(controls[0].allowed_values(), vec![0x01, 0x03, 0x05]);
        assert_eq!(
            controls[0]
                .values()
                .iter()
                .map(|choice| choice.label.as_str())
                .collect::<Vec<_>>(),
            ["Productivity", "Movie", "Games"]
        );
        assert_eq!(controls[0].current, 0x05);

        assert_eq!(controls[1].code, vcp::SHARPNESS);
        assert_eq!(controls[1].label, "Sharpness");
        assert_eq!(controls[1].kind, PictureKind::Range { min: 0, max: 100 });
        assert_eq!(controls[1].current, 60);

        assert_eq!(controls[2].code, vcp::GAMMA);
        assert_eq!(controls[2].label, "Gamma");
        assert_eq!(controls[2].kind, PictureKind::Range { min: 0, max: 5 });
        assert_eq!(controls[2].current, 2);
        assert_eq!(controls[0].summary(), "Display mode: Games");
        assert_eq!(controls[1].summary(), "Sharpness: 60");
        assert_eq!(controls[2].summary(), "Gamma: 2");
        Ok(())
    }

    #[test]
    fn picture_current_label_falls_back_to_hex_for_unlisted_values() {
        let control = PictureControl {
            code: vcp::DISPLAY_MODE,
            label: "Display mode".into(),
            kind: PictureKind::List(vec![PictureValue {
                value: 0x01,
                label: "Productivity".into(),
            }]),
            current: 0x0E,
        };
        assert_eq!(control.current_label(), "0x0E");
        assert_eq!(control.summary(), "Display mode: 0x0E");
    }

    #[test]
    fn display_mode_without_listed_values_uses_the_mccs_list() -> TestResult {
        let effective = effective("vcp(10 DC)", &Quirk::default());
        let probe = probe_result(&[vcp::DISPLAY_MODE]);
        let values = BTreeMap::from([(vcp::DISPLAY_MODE, value(0x01, 0x0A))]);

        let controls = picture_controls(&effective, Some(&probe), &values);

        assert_eq!(controls.len(), 1);
        assert_eq!(controls[0].allowed_values().len(), 12);
        assert_eq!(
            controls[0].values()[0],
            PictureValue {
                value: 0x00,
                label: "Standard/Default".into()
            }
        );
        assert_eq!(
            controls[0]
                .values()
                .iter()
                .find(|choice| choice.value == 0xF0)
                .map(|choice| choice.label.as_str()),
            Some("Dynamic contrast")
        );
        Ok(())
    }

    #[test]
    fn quirk_value_maps_override_display_mode_names() -> TestResult {
        let quirk = Quirk {
            value_maps: BTreeMap::from([(
                vcp::DISPLAY_MODE,
                BTreeMap::from([(0x05, "Game (my name)".to_owned())]),
            )]),
            ..Quirk::default()
        };
        let effective = effective("vcp(DC(03 05))", &quirk);
        let probe = probe_result(&[vcp::DISPLAY_MODE]);
        let values = BTreeMap::from([(vcp::DISPLAY_MODE, value(0x05, 0x0F))]);

        let controls = picture_controls(&effective, Some(&probe), &values);

        assert_eq!(
            controls[0]
                .values()
                .iter()
                .map(|choice| choice.label.as_str())
                .collect::<Vec<_>>(),
            ["Movie", "Game (my name)"]
        );
        Ok(())
    }

    #[test]
    fn probe_must_confirm_listed_controls_and_msi_has_none() -> TestResult {
        let msi = effective(crate::monitors::fake::MSI_MP251_CAPS, &Quirk::default());
        let msi_probe = probe_result(&[
            vcp::BRIGHTNESS,
            vcp::CONTRAST,
            vcp::COLOR_PRESET,
            vcp::INPUT_SOURCE,
        ]);
        let msi_values = BTreeMap::from([(vcp::BRIGHTNESS, value(50, 100))]);
        assert!(picture_controls(&msi, Some(&msi_probe), &msi_values).is_empty());

        let effective = effective("vcp(DC 87 72)", &Quirk::default());
        let values = BTreeMap::from([
            (vcp::DISPLAY_MODE, value(0x01, 0x0F)),
            (vcp::SHARPNESS, value(50, 100)),
            (vcp::GAMMA, value(2, 5)),
        ]);
        // The probe confirmed contrast but not the picture codes.
        let unconfirmed = probe_result(&[vcp::CONTRAST]);
        assert!(picture_controls(&effective, Some(&unconfirmed), &values).is_empty());

        // Only the confirmed codes are listed.
        let confirmed = probe_result(&[vcp::DISPLAY_MODE, vcp::SHARPNESS]);
        let controls = picture_controls(&effective, Some(&confirmed), &values);
        assert_eq!(
            controls
                .iter()
                .map(|control| control.code)
                .collect::<Vec<_>>(),
            [vcp::DISPLAY_MODE, vcp::SHARPNESS]
        );
        Ok(())
    }

    #[test]
    fn unreadable_controls_are_left_out() -> TestResult {
        let effective = effective("vcp(DC 87 72)", &Quirk::default());
        let probe = probe_result(&[vcp::DISPLAY_MODE, vcp::SHARPNESS, vcp::GAMMA]);
        // Gamma did not read, so there is no current value for it.
        let values = BTreeMap::from([
            (vcp::DISPLAY_MODE, value(0x01, 0x0F)),
            (vcp::SHARPNESS, value(50, 100)),
        ]);

        let controls = picture_controls(&effective, Some(&probe), &values);

        assert_eq!(controls.len(), 2);
        assert!(controls.iter().all(|control| control.code != vcp::GAMMA));
        Ok(())
    }

    #[test]
    fn quirk_vendor_codes_add_named_or_continuous_controls() -> TestResult {
        let quirk: Quirk = quirks::parse_file(
            r#"
[[quirks]]
model = "Test monitor"

[quirks.vendor_codes."0xE3"]
label = "Blue light"
values = { 0 = "Off", 1 = "Low", 2 = "High" }

[quirks.vendor_codes."0xE4"]
label = "Overdrive"
"#,
        )
        .ok()
        .and_then(|mut entries| entries.drain(..).next())
        .ok_or("test quirks should parse")?;
        let effective = effective("vcp(10)", &quirk);

        assert!(effective.supports(VcpCode(0xE3)));
        assert!(effective.supports(VcpCode(0xE4)));
        assert_eq!(
            effective.allowed_values(VcpCode(0xE3)),
            Some(&[0u16, 1, 2][..])
        );
        assert_eq!(effective.value_name(VcpCode(0xE3), 2), Some("High"));

        let probe = probe_result(&[VcpCode(0xE3), VcpCode(0xE4)]);
        let values = BTreeMap::from([
            (VcpCode(0xE3), value(1, 2)),
            (VcpCode(0xE4), value(30, 100)),
        ]);

        let controls = picture_controls(&effective, Some(&probe), &values);

        assert_eq!(controls.len(), 2);
        assert_eq!(controls[0].code, VcpCode(0xE3));
        assert_eq!(controls[0].label, "Blue light");
        assert_eq!(
            controls[0]
                .values()
                .iter()
                .map(|choice| (choice.value, choice.label.as_str()))
                .collect::<Vec<_>>(),
            [(0, "Off"), (1, "Low"), (2, "High")]
        );
        assert_eq!(controls[0].current, 1);

        assert_eq!(controls[1].code, VcpCode(0xE4));
        assert_eq!(controls[1].label, "Overdrive");
        assert_eq!(controls[1].kind, PictureKind::Range { min: 0, max: 100 });
        assert_eq!(controls[1].current, 30);
        Ok(())
    }

    #[test]
    fn listed_picture_codes_are_read_and_probed() -> TestResult {
        let caps_text = "type(LCD)vcp(10 12 DC(01 05) 87 72)";
        let (mut backend, id) = monitor(
            caps_text,
            &[
                (vcp::BRIGHTNESS, value(50, 100)),
                (vcp::CONTRAST, value(70, 100)),
                (vcp::DISPLAY_MODE, value(0x01, 0x0F)),
                (vcp::SHARPNESS, value(60, 100)),
                (vcp::GAMMA, value(2, 5)),
            ],
        );
        let plan = probe::plan(Some(caps_text));
        assert!(plan.write_back.contains(&vcp::SHARPNESS));
        assert!(plan.write_back.contains(&vcp::GAMMA));
        assert!(plan.read_only.contains(&vcp::DISPLAY_MODE));

        let result = probe::probe(&mut backend, &id, Some(caps_text));
        assert!(result.supports(vcp::DISPLAY_MODE));
        assert!(result.supports(vcp::SHARPNESS));
        assert!(result.supports(vcp::GAMMA));
        assert!(
            backend
                .writes
                .iter()
                .all(|(_, code, _)| *code != vcp::DISPLAY_MODE),
            "display mode must never be test-written"
        );

        let effective = effective(caps_text, &Quirk::default());
        let controls = read_picture_controls(&mut backend, &id, &effective, Some(&result));
        assert_eq!(
            controls
                .iter()
                .map(|control| control.code)
                .collect::<Vec<_>>(),
            [vcp::DISPLAY_MODE, vcp::SHARPNESS, vcp::GAMMA]
        );
        assert_eq!(
            controls
                .iter()
                .map(|control| control.current)
                .collect::<Vec<_>>(),
            [0x01, 60, 2]
        );
        Ok(())
    }

    #[test]
    fn writes_check_lists_ranges_and_factory_reset() -> TestResult {
        let list = PictureControl {
            code: vcp::DISPLAY_MODE,
            label: "Display mode".into(),
            kind: PictureKind::List(vec![
                PictureValue {
                    value: 0x01,
                    label: "Productivity".into(),
                },
                PictureValue {
                    value: 0x03,
                    label: "Movie".into(),
                },
            ]),
            current: 0x01,
        };
        assert_eq!(checked_write(&list, 0x03)?, 0x03);
        assert_eq!(
            checked_write(&list, 0x05),
            Err(Error::NotAllowed {
                code: vcp::DISPLAY_MODE,
                value: 0x05,
            })
        );

        let range = PictureControl {
            code: vcp::SHARPNESS,
            label: "Sharpness".into(),
            kind: PictureKind::Range { min: 0, max: 100 },
            current: 60,
        };
        assert_eq!(checked_write(&range, 40)?, 40);
        assert_eq!(checked_write(&range, 500)?, 100);

        let reset = PictureControl {
            code: vcp::FACTORY_RESET,
            label: "Reset".into(),
            kind: PictureKind::Range { min: 0, max: 1 },
            current: 0,
        };
        assert!(matches!(checked_write(&reset, 0), Err(Error::Refused(_))));
        Ok(())
    }

    #[test]
    fn write_control_writes_lists_and_clamps_ranges() -> TestResult {
        let caps_text = "vcp(10 DC(01 03) 87)";
        let (mut backend, id) = monitor(
            caps_text,
            &[
                (vcp::BRIGHTNESS, value(50, 100)),
                (vcp::DISPLAY_MODE, value(0x01, 0x0F)),
                (vcp::SHARPNESS, value(60, 100)),
            ],
        );
        let effective = effective(caps_text, &Quirk::default());
        let probe = probe_result(&[vcp::DISPLAY_MODE, vcp::SHARPNESS]);
        let values = BTreeMap::from([
            (vcp::DISPLAY_MODE, value(0x01, 0x0F)),
            (vcp::SHARPNESS, value(60, 100)),
        ]);
        let controls = picture_controls(&effective, Some(&probe), &values);
        let mode = &controls[0];
        let sharpness = &controls[1];

        assert_eq!(
            write_control(&mut backend, &id, mode, 0x05),
            Err(Error::NotAllowed {
                code: vcp::DISPLAY_MODE,
                value: 0x05,
            })
        );
        assert!(backend.writes.is_empty());

        write_control(&mut backend, &id, mode, 0x03)?;
        write_control(&mut backend, &id, sharpness, 500)?;
        assert_eq!(
            backend.writes,
            vec![
                (id.clone(), vcp::DISPLAY_MODE, 0x03),
                (id.clone(), vcp::SHARPNESS, 100),
            ]
        );
        assert_eq!(backend.get_vcp(&id, vcp::DISPLAY_MODE)?.current, 0x03);
        assert_eq!(backend.get_vcp(&id, vcp::SHARPNESS)?.current, 100);
        Ok(())
    }

    #[test]
    fn vendor_codes_without_named_values_are_continuous() {
        let quirk = Quirk {
            vendor_codes: BTreeMap::from([(
                VcpCode(0xE5),
                VendorCode {
                    label: "Colour temp".into(),
                    values: BTreeMap::new(),
                },
            )]),
            ..Quirk::default()
        };
        let caps = Capabilities::default();
        let effective = quirks::apply(&caps, &quirk);
        let probe = probe_result(&[VcpCode(0xE5)]);
        let values = BTreeMap::from([(VcpCode(0xE5), value(5, 12))]);
        let controls = picture_controls(&effective, Some(&probe), &values);
        assert_eq!(controls.len(), 1);
        assert_eq!(controls[0].kind, PictureKind::Range { min: 0, max: 12 });
    }
}
