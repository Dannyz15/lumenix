//! Auto-detect: find out which controls a monitor really supports.
//!
//! A monitor's capabilities string is only a claim. Some monitors list a
//! control they don't implement, or don't answer it. The probe checks the safe
//! controls for real:
//!
//! - Brightness `0x10`, contrast `0x12` and colour preset `0x14` are read,
//!   written back with the value just read, and read again. They count as
//!   working only if all three calls succeed and the value is unchanged, so
//!   the probe never changes anything visible.
//! - The RGB gains `0x16`/`0x18`/`0x1A` are only test-written when the current
//!   colour preset is already Custom (`0x0B`) or the monitor has no `0x14`.
//!   Writing a gain on many monitors switches the preset to Custom, so
//!   otherwise the gains are read only and just need a successful read.
//! - Continuous picture controls (sharpness `0x87`, gamma `0x72`, colour
//!   temperature `0x0C`, saturation `0x8A`, hue `0x90` and the RGB black
//!   levels `0x6C`/`0x6E`/`0x70`) are checked by writing back the value just
//!   read, like brightness.
//! - Input `0x60`, power mode `0xD6`, the non-continuous picture lists
//!   (display mode `0xDC`, image mode `0xDB`, scaling `0x86`) and quirk-listed
//!   vendor picture codes (`0xE0`-`0xFF`) are read only and are never
//!   test-written.
//! - Factory reset `0x04` is never read or written.
//! - At the end a safety net re-reads every write-back code that was read at
//!   the start and puts back any starting value that changed (colour preset
//!   last, after gains).
//!
//! A monitor with no caps string, or one that doesn't parse, gets the safe
//! fallback: read the common codes first, write back only the ones that read
//! successfully, and read inputs, display mode and power mode.
//!
//! This module is used on the worker thread only. Results are cached per model
//! in the settings file (see [`crate::config::Config`]) so later starts don't
//! probe the same model again. [`probe_again`] is the "Probe again" path.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::{Backend, Error, MonitorId, VcpCode, VcpValue, caps, check_write, vcp};
use crate::config::Config;

/// Version of the probe logic stored with cached results.
///
/// Bump this when the decisions below change, so old cache entries are probed
/// again on the next start.
pub const PROBE_VERSION: u32 = 4;

/// VCP codes that are checked by reading, writing the same value back, and
/// reading again.
pub const WRITE_BACK_CODES: [VcpCode; 14] = [
    vcp::BRIGHTNESS,
    vcp::CONTRAST,
    vcp::COLOR_PRESET,
    vcp::RED_GAIN,
    vcp::GREEN_GAIN,
    vcp::BLUE_GAIN,
    vcp::SHARPNESS,
    vcp::GAMMA,
    vcp::COLOR_TEMPERATURE,
    vcp::RED_BLACK_LEVEL,
    vcp::GREEN_BLACK_LEVEL,
    vcp::BLUE_BLACK_LEVEL,
    vcp::SATURATION,
    vcp::HUE,
];

/// VCP codes the fallback probes by reading only.
///
/// Power mode is not in this list: a missing caps string cannot tell us
/// whether `0xD6` is safe to use, and the decision for the fallback path is to
/// read `0x60` and `0xDC` only.
const FALLBACK_READ_ONLY_CODES: [VcpCode; 2] = [vcp::INPUT_SOURCE, vcp::DISPLAY_MODE];

/// VCP codes that are read only when the capabilities string lists them.
///
/// The picture lists (`0xDC`, `0xDB`, `0x86`) are never test-written because a
/// read-back cannot prove a non-continuous mode write is safe.
const CAPS_READ_ONLY_CODES: [VcpCode; 5] = [
    vcp::INPUT_SOURCE,
    vcp::POWER_MODE,
    vcp::DISPLAY_MODE,
    vcp::IMAGE_MODE,
    vcp::SCALING,
];

/// The result of probing one monitor model.
///
/// Stored under `[probe.<model key>]` in the settings file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProbeResult {
    /// VCP codes that answered the probe, sorted.
    pub working: BTreeSet<VcpCode>,
    /// When the probe ran, as Unix seconds.
    pub probed_at: u64,
    /// Version of the probe logic that produced the result.
    pub version: u32,
}

impl Default for ProbeResult {
    fn default() -> Self {
        Self {
            working: BTreeSet::new(),
            probed_at: 0,
            version: PROBE_VERSION,
        }
    }
}

impl ProbeResult {
    /// Whether the probe found this VCP code working.
    pub fn supports(&self, code: VcpCode) -> bool {
        self.working.contains(&code)
    }
}

/// What the probe will check for one monitor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbePlan {
    /// Codes checked by reading, writing the current value back and reading
    /// again.
    pub write_back: Vec<VcpCode>,
    /// Codes checked by reading only.
    pub read_only: Vec<VcpCode>,
    /// Whether the caps string was missing or broken and the safe fallback is
    /// being used.
    pub fallback: bool,
}

/// Decide which codes to probe from a capabilities string.
///
/// This is the pure part of the probe: it never talks to a monitor. A caps
/// string is trusted for which safe codes to check, but not for whether they
/// work. A missing, empty or unparseable string selects the safe fallback.
pub fn plan(caps: Option<&str>) -> ProbePlan {
    match caps.and_then(parse_caps) {
        Some(parsed) => plan_for_controls(&parsed),
        None => ProbePlan {
            write_back: WRITE_BACK_CODES.to_vec(),
            read_only: FALLBACK_READ_ONLY_CODES.to_vec(),
            fallback: true,
        },
    }
}

/// Decide which codes to probe from effective controls (capabilities after
/// the monitor's quirks were applied).
///
/// Quirk additions are probed like listed controls and quirk hides are never
/// touched.
pub fn plan_for_controls(controls: &caps::Capabilities) -> ProbePlan {
    let mut read_only: Vec<VcpCode> = CAPS_READ_ONLY_CODES
        .into_iter()
        .filter(|&code| controls.supports(code))
        .collect();
    // Quirk-added vendor picture codes are read only: brand-specific controls
    // are never test-written by the probe.
    read_only.extend(
        controls
            .vcp
            .keys()
            .copied()
            .filter(|code| super::quirks::is_vendor_code(*code)),
    );
    ProbePlan {
        write_back: WRITE_BACK_CODES
            .into_iter()
            .filter(|&code| controls.supports(code))
            .collect(),
        read_only,
        fallback: false,
    }
}

fn parse_caps(text: &str) -> Option<caps::Capabilities> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    caps::parse(text).ok()
}

/// Probe one monitor through `backend`.
///
/// This always talks to the monitor. Use [`probe_cached`] to skip a model that
/// was already probed, or [`probe_again`] to replace a cached result.
pub fn probe(backend: &mut dyn Backend, id: &MonitorId, caps: Option<&str>) -> ProbeResult {
    probe_with_plan(backend, id, &plan(caps))
}

/// Probe one monitor with an explicit plan.
///
/// The app builds the plan from the monitor's effective controls, so codes a
/// quirk added are tested and codes it hid are left alone.
pub fn probe_with_plan(backend: &mut dyn Backend, id: &MonitorId, plan: &ProbePlan) -> ProbeResult {
    let mut working = BTreeSet::new();

    // Read every write-back candidate once at the start. These values are
    // both the baseline for the write-back tests and what the safety net puts
    // back if anything changes during the probe.
    let mut starting: Vec<(VcpCode, VcpValue)> = Vec::new();
    let mut preset_unsupported = false;
    for &code in &plan.write_back {
        match backend.get_vcp(id, code) {
            Ok(value) => starting.push((code, value)),
            Err(Error::Unsupported(_)) if plan.fallback && code == vcp::COLOR_PRESET => {
                preset_unsupported = true;
            }
            Err(_) => {}
        }
    }

    let gains_write_back = gains_can_write_back(plan, &starting, preset_unsupported);
    for &(code, before) in &starting {
        if is_gain(code) && !gains_write_back {
            // Writing a gain would switch a non-Custom preset to Custom, so
            // the gains are probed read only and listed when they read.
            working.insert(code);
            continue;
        }
        if write_back_unchanged(backend, id, code, before) {
            working.insert(code);
        }
    }
    for &code in &plan.read_only {
        if read_works(backend, id, code) {
            working.insert(code);
        }
    }

    restore_changed_values(backend, id, &starting);

    ProbeResult {
        working,
        probed_at: now_unix(),
        version: PROBE_VERSION,
    }
}

/// Whether the RGB gains can be test-written without changing the preset.
///
/// They may be written back only when the monitor's current colour preset is
/// already Custom (`0x0B`), or when it has no `0x14` control at all.
fn gains_can_write_back(
    plan: &ProbePlan,
    starting: &[(VcpCode, VcpValue)],
    preset_unsupported: bool,
) -> bool {
    if !plan.write_back.contains(&vcp::COLOR_PRESET) {
        return true;
    }
    if let Some((_, preset)) = starting.iter().find(|(code, _)| *code == vcp::COLOR_PRESET) {
        return preset.current == vcp::PRESET_USER_1;
    }
    plan.fallback && preset_unsupported
}

fn is_gain(code: VcpCode) -> bool {
    matches!(code, vcp::RED_GAIN | vcp::GREEN_GAIN | vcp::BLUE_GAIN)
}

/// Write the value just read back, then read again and check it is unchanged.
fn write_back_unchanged(
    backend: &mut dyn Backend,
    id: &MonitorId,
    code: VcpCode,
    before: VcpValue,
) -> bool {
    if code == vcp::FACTORY_RESET || !WRITE_BACK_CODES.contains(&code) {
        return false;
    }
    // The backend clamps too; keeping the value inside the monitor's own range
    // here means a report above the maximum can never be written.
    let value = before.current.min(before.max);
    if check_write(code, value, before.max).is_err() {
        return false;
    }
    if backend.set_vcp(id, code, value).is_err() {
        return false;
    }
    match backend.get_vcp(id, code) {
        Ok(after) => unchanged(before, after),
        Err(_) => false,
    }
}

fn unchanged(before: VcpValue, after: VcpValue) -> bool {
    before.current == after.current
}

fn read_works(backend: &mut dyn Backend, id: &MonitorId, code: VcpCode) -> bool {
    if code == vcp::FACTORY_RESET || WRITE_BACK_CODES.contains(&code) {
        return false;
    }
    backend.get_vcp(id, code).is_ok()
}

/// Put back any write-back code whose value changed during the probe.
///
/// Colour preset is restored last, after the gains, because writing a gain can
/// switch the monitor to Custom. Input, power, display mode and factory reset
/// are never written.
fn restore_changed_values(
    backend: &mut dyn Backend,
    id: &MonitorId,
    starting: &[(VcpCode, VcpValue)],
) {
    let mut changed: BTreeMap<VcpCode, u16> = BTreeMap::new();
    for &(code, start) in starting {
        if !can_restore(code) {
            continue;
        }
        if let Ok(current) = backend.get_vcp(id, code)
            && current.current != start.current
        {
            changed.insert(code, current.current);
        }
    }
    if changed.is_empty() {
        return;
    }

    let mut attempted_restore = false;
    for &code in WRITE_BACK_CODES
        .iter()
        .filter(|&&code| code != vcp::COLOR_PRESET)
    {
        if !can_restore(code) {
            continue;
        }
        let Some(current) = changed.get(&code).copied() else {
            continue;
        };
        let Some(start) = start_value(starting, code) else {
            continue;
        };
        attempted_restore = true;
        restore_value(backend, id, code, start, current);
    }

    let Some(preset_start) = start_value(starting, vcp::COLOR_PRESET) else {
        return;
    };
    if let Some(&current) = changed.get(&vcp::COLOR_PRESET) {
        restore_value(backend, id, vcp::COLOR_PRESET, preset_start, current);
    } else if attempted_restore {
        // Restoring a gain may have switched the preset, so check it last.
        if let Ok(current) = backend.get_vcp(id, vcp::COLOR_PRESET)
            && current.current != preset_start.current
        {
            restore_value(
                backend,
                id,
                vcp::COLOR_PRESET,
                preset_start,
                current.current,
            );
        }
    }
}

fn start_value(starting: &[(VcpCode, VcpValue)], code: VcpCode) -> Option<VcpValue> {
    starting
        .iter()
        .find(|(candidate, _)| *candidate == code)
        .map(|(_, value)| *value)
}

fn can_restore(code: VcpCode) -> bool {
    WRITE_BACK_CODES.contains(&code)
        && code != vcp::FACTORY_RESET
        && code != vcp::INPUT_SOURCE
        && code != vcp::POWER_MODE
}

fn restore_value(
    backend: &mut dyn Backend,
    id: &MonitorId,
    code: VcpCode,
    start: VcpValue,
    current: u16,
) -> bool {
    if !can_restore(code) {
        return false;
    }
    let value = start.current.min(start.max);
    if check_write(code, value, start.max).is_err() {
        return false;
    }
    match backend.set_vcp(id, code, value) {
        Ok(()) => {
            eprintln!("lumenix: probe restored VCP {code} on {id} from {current} to {value}");
            true
        }
        Err(error) => {
            eprintln!(
                "lumenix: probe could not restore VCP {code} on {id} from {current} to {value}: {error}"
            );
            false
        }
    }
}

/// The cache key for a monitor model.
///
/// Uses the EDID manufacturer and product code from the Windows device path
/// (for example `CND60D2`) when it is there, otherwise the model from the
/// capabilities string, and as a last resort the monitor ID so a result is
/// still kept somewhere.
pub fn model_key(id: &MonitorId, caps: Option<&str>) -> String {
    if let Some(key) = edid_key(&id.0) {
        return key;
    }
    if let Some(model) = caps
        .and_then(parse_caps)
        .and_then(|parsed| parsed.model)
        .filter(|model| !model.trim().is_empty())
    {
        return model.trim().to_owned();
    }
    id.0.trim().to_owned()
}

/// EDID manufacturer and product code from a monitor ID, when the ID carries
/// them (for example `DISPLAY\CND60D2\...` gives `CND` and `0x60D2`).
pub fn edid_from_id(id: &MonitorId) -> Option<super::quirks::EdidId> {
    super::quirks::EdidId::from_monitor_id(id)
}

pub(crate) fn edid_key(id: &str) -> Option<String> {
    let parts: Vec<&str> = id
        .split(['\\', '#', '/'])
        .filter(|part| !part.is_empty())
        .collect();
    for pair in parts.windows(2) {
        if pair[0].eq_ignore_ascii_case("DISPLAY") && is_edid_key(pair[1]) {
            return Some(pair[1].to_ascii_uppercase());
        }
    }
    if is_edid_key(id.trim()) {
        return Some(id.trim().to_ascii_uppercase());
    }
    None
}

/// Three ASCII letters (manufacturer) followed by four hex digits (product).
fn is_edid_key(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 7
        && bytes[..3].iter().all(u8::is_ascii_alphabetic)
        && bytes[3..].iter().all(u8::is_ascii_hexdigit)
}

/// Probe a monitor once per model, using the cached result when it is current.
///
/// The result is stored in `config` under [`model_key`]. A cached result from
/// an older [`PROBE_VERSION`] is ignored and replaced.
pub fn probe_cached(
    backend: &mut dyn Backend,
    id: &MonitorId,
    caps: Option<&str>,
    config: &mut Config,
) -> ProbeResult {
    let key = model_key(id, caps);
    if let Some(cached) = config.cached_probe(&key) {
        return cached.clone();
    }
    let result = probe(backend, id, caps);
    config.store_probe(key, result.clone());
    result
}

/// "Probe again": always talk to the monitor and replace the cached result.
pub fn probe_again(
    backend: &mut dyn Backend,
    id: &MonitorId,
    caps: Option<&str>,
    config: &mut Config,
) -> ProbeResult {
    let key = model_key(id, caps);
    let result = probe(backend, id, caps);
    config.store_probe(key, result.clone());
    result
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::time::Duration;

    use super::*;
    use crate::monitors::fake::{FakeBackend, FakeMonitor, MSI_MP251_CAPS};
    use crate::monitors::{BackendKind, MonitorInfo, Result, VcpValue};

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    fn code(value: u8) -> VcpCode {
        VcpCode(value)
    }

    fn codes(values: &[u8]) -> BTreeSet<VcpCode> {
        values.iter().map(|&value| code(value)).collect()
    }

    fn fixture(text: &str) -> &'static str {
        match text {
            "msi" => include_str!("../../tests/fixtures/caps/msi-mp251.txt"),
            "dell" => include_str!("../../tests/fixtures/caps/dell-u2723qe.txt"),
            "lg" => include_str!("../../tests/fixtures/caps/lg-27gp850.txt"),
            "samsung" => include_str!("../../tests/fixtures/caps/samsung-odyssey-g7.txt"),
            "asus" => include_str!("../../tests/fixtures/caps/asus-proart-pa278qv.txt"),
            "benq" => include_str!("../../tests/fixtures/caps/benq-gw2780.txt"),
            "aoc" => include_str!("../../tests/fixtures/caps/aoc-24g2.txt"),
            "empty" => include_str!("../../tests/fixtures/caps/empty.txt"),
            "malformed" => include_str!("../../tests/fixtures/caps/malformed.txt"),
            other => panic!("unknown fixture {other}"),
        }
    }

    fn monitor_values(codes: &[VcpCode]) -> HashMap<VcpCode, VcpValue> {
        codes
            .iter()
            .map(|&code| {
                let value = match code {
                    vcp::BRIGHTNESS
                    | vcp::CONTRAST
                    | vcp::RED_GAIN
                    | vcp::GREEN_GAIN
                    | vcp::BLUE_GAIN => VcpValue {
                        current: 50,
                        max: 100,
                    },
                    vcp::COLOR_PRESET => VcpValue {
                        current: 0x05,
                        max: 0x0B,
                    },
                    vcp::INPUT_SOURCE => VcpValue {
                        current: 0x11,
                        max: 0x1B,
                    },
                    vcp::POWER_MODE => VcpValue {
                        current: 0x01,
                        max: 0x05,
                    },
                    vcp::DISPLAY_MODE => VcpValue {
                        current: 0x01,
                        max: 0x0F,
                    },
                    vcp::IMAGE_MODE => VcpValue {
                        current: 0x01,
                        max: 0x03,
                    },
                    vcp::SCALING => VcpValue {
                        current: 0x01,
                        max: 0x05,
                    },
                    vcp::COLOR_TEMPERATURE => VcpValue {
                        current: 6500,
                        max: 9300,
                    },
                    vcp::RED_BLACK_LEVEL
                    | vcp::GREEN_BLACK_LEVEL
                    | vcp::BLUE_BLACK_LEVEL
                    | vcp::SATURATION
                    | vcp::HUE => VcpValue {
                        current: 50,
                        max: 100,
                    },
                    _ => VcpValue { current: 1, max: 1 },
                };
                (code, value)
            })
            .collect()
    }

    /// A fake monitor that answers all the safe controls, with the given caps.
    fn backend_with_caps(caps: Option<&str>) -> (FakeBackend, MonitorId) {
        let id = MonitorId(r"DISPLAY\TST0001\PROBE".into());
        let all_codes = [
            vcp::BRIGHTNESS,
            vcp::CONTRAST,
            vcp::COLOR_PRESET,
            vcp::RED_GAIN,
            vcp::GREEN_GAIN,
            vcp::BLUE_GAIN,
            vcp::INPUT_SOURCE,
            vcp::POWER_MODE,
            vcp::DISPLAY_MODE,
        ];
        let monitor = FakeMonitor {
            info: MonitorInfo {
                id: id.clone(),
                name: "Test monitor".into(),
                kind: BackendKind::Fake,
                silent: false,
            },
            caps: caps.map(str::to_owned),
            values: monitor_values(&all_codes),
            lying: BTreeSet::new(),
            gains_switch_preset: false,
            self_change: None,
        };
        (FakeBackend::new(vec![monitor]), id)
    }

    #[test]
    fn plan_uses_the_safe_codes_listed_in_caps() {
        let plan = plan(Some(MSI_MP251_CAPS));

        assert!(!plan.fallback);
        assert_eq!(
            plan.write_back,
            vec![
                vcp::BRIGHTNESS,
                vcp::CONTRAST,
                vcp::COLOR_PRESET,
                vcp::RED_GAIN,
                vcp::GREEN_GAIN,
                vcp::BLUE_GAIN,
            ]
        );
        assert_eq!(plan.read_only, vec![vcp::INPUT_SOURCE, vcp::POWER_MODE]);
    }

    #[test]
    fn plan_falls_back_for_missing_empty_and_malformed_caps() {
        for caps in [None, Some(""), Some("   "), Some(fixture("malformed"))] {
            let plan = plan(caps);
            assert!(plan.fallback, "caps should have fallen back: {caps:?}");
            assert_eq!(plan.write_back, WRITE_BACK_CODES.to_vec());
            assert_eq!(plan.read_only, vec![vcp::INPUT_SOURCE, vcp::DISPLAY_MODE]);
        }
    }

    #[test]
    fn plan_checks_new_picture_sliders_by_write_back_and_lists_read_only() -> TestResult {
        let caps_text = "type(LCD)vcp(10 0C 6C 6E 70 86(01 02) 8A 90 DB(01 02) DC(00 01))";
        let plan = plan(Some(caps_text));

        assert!(!plan.fallback);
        assert_eq!(
            plan.write_back,
            vec![
                vcp::BRIGHTNESS,
                vcp::COLOR_TEMPERATURE,
                vcp::RED_BLACK_LEVEL,
                vcp::GREEN_BLACK_LEVEL,
                vcp::BLUE_BLACK_LEVEL,
                vcp::SATURATION,
                vcp::HUE,
            ]
        );
        assert_eq!(
            plan.read_only,
            vec![vcp::DISPLAY_MODE, vcp::IMAGE_MODE, vcp::SCALING]
        );

        let id = MonitorId(r"DISPLAY\TST0165\PROBE".into());
        let codes_to_answer = [
            vcp::BRIGHTNESS,
            vcp::COLOR_TEMPERATURE,
            vcp::RED_BLACK_LEVEL,
            vcp::GREEN_BLACK_LEVEL,
            vcp::BLUE_BLACK_LEVEL,
            vcp::SATURATION,
            vcp::HUE,
            vcp::DISPLAY_MODE,
            vcp::IMAGE_MODE,
            vcp::SCALING,
        ];
        let monitor = FakeMonitor {
            info: MonitorInfo {
                id: id.clone(),
                name: "New picture monitor".into(),
                kind: BackendKind::Fake,
                silent: false,
            },
            caps: Some(caps_text.into()),
            values: monitor_values(&codes_to_answer),
            lying: BTreeSet::new(),
            gains_switch_preset: false,
            self_change: None,
        };
        let mut backend = FakeBackend::new(vec![monitor]);

        let result = probe(&mut backend, &id, Some(caps_text));

        assert_eq!(
            result.working,
            codes(&[0x10, 0x0C, 0x6C, 0x6E, 0x70, 0x8A, 0x90, 0xDB, 0x86, 0xDC])
        );
        for (code, value) in [
            (vcp::COLOR_TEMPERATURE, 6500),
            (vcp::RED_BLACK_LEVEL, 50),
            (vcp::GREEN_BLACK_LEVEL, 50),
            (vcp::BLUE_BLACK_LEVEL, 50),
            (vcp::SATURATION, 50),
            (vcp::HUE, 50),
        ] {
            assert!(
                backend.writes.iter().any(|(_, written, written_value)| {
                    *written == code && *written_value == value
                }),
                "{code} should be write-back tested with its current value"
            );
        }
        assert!(
            backend
                .writes
                .iter()
                .all(|(_, code, _)| *code != vcp::DISPLAY_MODE
                    && *code != vcp::IMAGE_MODE
                    && *code != vcp::SCALING
                    && *code != vcp::FACTORY_RESET),
            "non-continuous picture lists must never be test-written"
        );
        Ok(())
    }

    #[test]
    fn each_brand_fixture_reports_its_expected_controls() -> TestResult {
        let cases: [(&str, &[u8]); 7] = [
            ("msi", &[0x10, 0x12, 0x14, 0x16, 0x18, 0x1A, 0x60, 0xD6]),
            (
                "dell",
                &[0x10, 0x12, 0x14, 0x16, 0x18, 0x1A, 0x60, 0xD6, 0xDC],
            ),
            ("lg", &[0x10, 0x12, 0x14, 0x16, 0x18, 0x1A, 0x60, 0xD6]),
            ("samsung", &[0x10, 0x14, 0x16, 0x18, 0x1A, 0x60, 0xD6]),
            (
                "asus",
                &[0x10, 0x12, 0x14, 0x16, 0x18, 0x1A, 0x60, 0xD6, 0xDC],
            ),
            ("benq", &[0x10, 0x12, 0x14, 0x60, 0xD6]),
            ("aoc", &[0x10, 0x12, 0x14, 0x16, 0x18, 0x1A, 0x60, 0xD6]),
        ];

        for (name, expected) in cases {
            let (mut backend, id) = backend_with_caps(Some(fixture(name)));
            let result = probe(&mut backend, &id, Some(fixture(name)));

            assert_eq!(
                result.working,
                codes(expected),
                "unexpected controls for {name} caps"
            );
            assert_eq!(result.version, PROBE_VERSION);
            assert!(result.probed_at > 0);
            assert!(
                backend
                    .writes
                    .iter()
                    .all(|(_, written, _)| *written != vcp::FACTORY_RESET),
                "{name} fixture tried to write factory reset"
            );
            assert!(
                backend
                    .writes
                    .iter()
                    .all(|(_, written, _)| *written != vcp::INPUT_SOURCE
                        && *written != vcp::POWER_MODE
                        && *written != vcp::DISPLAY_MODE),
                "{name} fixture test-wrote a read-only code"
            );
        }
        Ok(())
    }

    #[test]
    fn writes_back_only_the_current_value() -> TestResult {
        let (mut backend, id) = backend_with_caps(Some(MSI_MP251_CAPS));

        probe(&mut backend, &id, Some(MSI_MP251_CAPS));

        // The preset is Normal (0x05), so the gains are read only and never
        // written.
        let expected = [
            (vcp::BRIGHTNESS, 50),
            (vcp::CONTRAST, 50),
            (vcp::COLOR_PRESET, 0x05),
        ];
        assert_eq!(backend.writes.len(), expected.len());
        for (written, expected) in backend.writes.iter().zip(expected) {
            assert_eq!(written.1, expected.0);
            assert_eq!(written.2, expected.1);
        }
        Ok(())
    }

    #[test]
    fn gains_stay_read_only_when_a_gain_write_would_switch_preset() -> TestResult {
        let mut backend = FakeBackend::user_setup();
        let id = FakeMonitor::msi_mp251().info.id;
        backend.gains_switch_preset(&id)?;

        let result = probe(&mut backend, &id, Some(MSI_MP251_CAPS));

        assert_eq!(backend.get_vcp(&id, vcp::COLOR_PRESET)?.current, 0x05);
        assert!(result.supports(vcp::RED_GAIN));
        assert!(result.supports(vcp::GREEN_GAIN));
        assert!(result.supports(vcp::BLUE_GAIN));
        assert!(
            backend
                .writes
                .iter()
                .all(|(_, written, _)| !is_gain(*written)),
            "gains must not be test-written outside the Custom preset"
        );
        Ok(())
    }

    #[test]
    fn gains_are_write_back_tested_in_the_custom_preset() -> TestResult {
        let mut backend = FakeBackend::user_setup();
        let id = FakeMonitor::msi_mp251().info.id;
        backend.gains_switch_preset(&id)?;
        backend.set_vcp(&id, vcp::COLOR_PRESET, vcp::PRESET_USER_1)?;
        backend.writes.clear();

        let result = probe(&mut backend, &id, Some(MSI_MP251_CAPS));

        assert!(result.supports(vcp::RED_GAIN));
        assert!(result.supports(vcp::GREEN_GAIN));
        assert!(result.supports(vcp::BLUE_GAIN));
        for gain in [vcp::RED_GAIN, vcp::GREEN_GAIN, vcp::BLUE_GAIN] {
            assert!(
                backend
                    .writes
                    .iter()
                    .any(|(_, written, value)| *written == gain && *value == 50),
                "gain {gain} should be write-back tested in the Custom preset"
            );
        }
        assert_eq!(
            backend.get_vcp(&id, vcp::COLOR_PRESET)?.current,
            vcp::PRESET_USER_1
        );
        Ok(())
    }

    #[test]
    fn gains_are_write_back_tested_when_monitor_has_no_preset() -> TestResult {
        let caps = Some("vcp(10 16 18 1A)");
        let (mut backend, id) = backend_with_caps(caps);

        let result = probe(&mut backend, &id, caps);

        for gain in [vcp::RED_GAIN, vcp::GREEN_GAIN, vcp::BLUE_GAIN] {
            assert!(result.supports(gain));
            assert!(
                backend
                    .writes
                    .iter()
                    .any(|(_, written, value)| *written == gain && *value == 50),
                "gain {gain} should be write-back tested when there is no 0x14"
            );
        }
        assert!(
            backend
                .writes
                .iter()
                .all(|(_, written, _)| *written != vcp::COLOR_PRESET)
        );
        Ok(())
    }

    #[test]
    fn safety_net_restores_a_value_a_monitor_changed_by_itself() -> TestResult {
        let mut backend = FakeBackend::user_setup();
        let id = FakeMonitor::msi_mp251().info.id;
        backend.gains_switch_preset(&id)?;
        backend.change_after_read(&id, vcp::RED_GAIN, 30)?;

        let result = probe(&mut backend, &id, Some(MSI_MP251_CAPS));

        assert!(result.supports(vcp::RED_GAIN));
        assert_eq!(backend.get_vcp(&id, vcp::RED_GAIN)?.current, 50);
        assert_eq!(backend.get_vcp(&id, vcp::COLOR_PRESET)?.current, 0x05);
        assert!(
            backend
                .writes
                .iter()
                .any(|(_, code, value)| *code == vcp::RED_GAIN && *value == 50),
            "the safety net should put the gain back"
        );
        let last = backend.writes.last().ok_or("probe should write")?;
        assert_eq!(last.1, vcp::COLOR_PRESET);
        assert_eq!(last.2, 0x05, "colour preset is restored last");
        assert!(
            backend
                .writes
                .iter()
                .all(|(_, code, _)| WRITE_BACK_CODES.contains(code)),
            "the safety net must not write input, power or factory reset"
        );
        Ok(())
    }

    #[test]
    fn input_power_and_factory_reset_are_never_written() -> TestResult {
        let mut backend = FakeBackend::user_setup();
        let id = FakeMonitor::msi_mp251().info.id;

        let result = probe(&mut backend, &id, Some(MSI_MP251_CAPS));

        assert!(result.supports(vcp::INPUT_SOURCE));
        assert!(result.supports(vcp::POWER_MODE));
        assert!(
            backend
                .writes
                .iter()
                .all(|(_, written, _)| *written != vcp::INPUT_SOURCE
                    && *written != vcp::POWER_MODE
                    && *written != vcp::FACTORY_RESET)
        );
        assert!(!result.supports(vcp::FACTORY_RESET));
        Ok(())
    }

    #[test]
    fn lying_control_is_excluded() -> TestResult {
        let mut backend = FakeBackend::user_setup();
        let id = FakeMonitor::msi_mp251().info.id;
        backend.lie_about(&id, vcp::CONTRAST)?;

        let result = probe(&mut backend, &id, Some(MSI_MP251_CAPS));

        assert!(!result.supports(vcp::CONTRAST));
        assert!(result.supports(vcp::BRIGHTNESS));
        assert!(result.supports(vcp::COLOR_PRESET));
        Ok(())
    }

    #[test]
    fn missing_broken_and_empty_caps_use_the_safe_fallback() -> TestResult {
        let expected = codes(&[0x10, 0x12, 0x14, 0x16, 0x18, 0x1A, 0x60, 0xDC]);

        for caps in [
            None,
            Some(""),
            Some("   "),
            Some(fixture("empty")),
            Some(fixture("malformed")),
        ] {
            let (mut backend, id) = backend_with_caps(caps);
            let result = probe(&mut backend, &id, caps);

            assert_eq!(
                result.working, expected,
                "wrong fallback result for {caps:?}"
            );
            assert!(
                backend
                    .writes
                    .iter()
                    .all(|(_, written, _)| *written != vcp::FACTORY_RESET
                        && *written != vcp::INPUT_SOURCE
                        && *written != vcp::POWER_MODE
                        && *written != vcp::DISPLAY_MODE),
                "fallback test-wrote a safe-only code"
            );
            // Power mode is not in the fallback probe, so it is not claimed.
            assert!(
                backend
                    .writes
                    .iter()
                    .all(|(_, written, _)| *written != vcp::POWER_MODE)
            );
        }
        Ok(())
    }

    #[test]
    fn fallback_does_not_write_codes_that_failed_the_first_read() -> TestResult {
        let id = MonitorId(r"DISPLAY\TST0001\PROBE".into());
        // Only brightness and contrast answer in this fallback monitor.
        let monitor = FakeMonitor {
            info: MonitorInfo {
                id: id.clone(),
                name: "Broken monitor".into(),
                kind: BackendKind::Fake,
                silent: false,
            },
            caps: None,
            values: HashMap::from([
                (
                    vcp::BRIGHTNESS,
                    VcpValue {
                        current: 40,
                        max: 100,
                    },
                ),
                (
                    vcp::CONTRAST,
                    VcpValue {
                        current: 70,
                        max: 100,
                    },
                ),
                (
                    vcp::INPUT_SOURCE,
                    VcpValue {
                        current: 0x11,
                        max: 0x1B,
                    },
                ),
            ]),
            lying: BTreeSet::new(),
            gains_switch_preset: false,
            self_change: None,
        };
        let mut backend = FakeBackend::new(vec![monitor]);

        let result = probe(&mut backend, &id, None);

        assert_eq!(result.working, codes(&[0x10, 0x12, 0x60]));
        let written: Vec<VcpCode> = backend.writes.iter().map(|(_, code, _)| *code).collect();
        assert_eq!(written, vec![vcp::BRIGHTNESS, vcp::CONTRAST]);
        Ok(())
    }

    #[test]
    fn slow_replies_still_probe_cleanly() -> TestResult {
        let mut backend = FakeBackend::user_setup();
        backend.slow_replies(Duration::from_millis(1));
        let id = FakeMonitor::msi_mp251().info.id;

        let result = probe(&mut backend, &id, Some(MSI_MP251_CAPS));

        assert!(result.supports(vcp::BRIGHTNESS));
        assert!(result.supports(vcp::INPUT_SOURCE));
        Ok(())
    }

    #[derive(Clone, Copy)]
    enum ProbeFault {
        WriteFails,
        ReadBackChanges,
    }

    struct FaultyBackend {
        values: HashMap<VcpCode, VcpValue>,
        fault: ProbeFault,
    }

    impl Backend for FaultyBackend {
        fn kind(&self) -> BackendKind {
            BackendKind::Fake
        }

        fn enumerate(&mut self) -> Result<Vec<MonitorInfo>> {
            Ok(Vec::new())
        }

        fn capabilities(&mut self, _id: &MonitorId) -> Result<Option<String>> {
            Ok(None)
        }

        fn get_vcp(&mut self, _id: &MonitorId, code: VcpCode) -> Result<VcpValue> {
            self.values
                .get(&code)
                .copied()
                .ok_or(Error::Unsupported(code))
        }

        fn set_vcp(&mut self, _id: &MonitorId, code: VcpCode, value: u16) -> Result<()> {
            match self.fault {
                ProbeFault::WriteFails => Err(Error::Unsupported(code)),
                ProbeFault::ReadBackChanges => {
                    if let Some(entry) = self.values.get_mut(&code) {
                        entry.current = value.saturating_add(1);
                    }
                    Ok(())
                }
            }
        }
    }

    #[test]
    fn writes_that_fail_or_reads_that_change_exclude_the_control() {
        let values = HashMap::from([
            (
                vcp::BRIGHTNESS,
                VcpValue {
                    current: 40,
                    max: 100,
                },
            ),
            (
                vcp::CONTRAST,
                VcpValue {
                    current: 70,
                    max: 100,
                },
            ),
        ]);
        let id = MonitorId("MON-FAULT".into());
        let caps = Some("vcp(10 12)");

        for fault in [ProbeFault::WriteFails, ProbeFault::ReadBackChanges] {
            let mut backend = FaultyBackend {
                values: values.clone(),
                fault,
            };
            let result = probe(&mut backend, &id, caps);
            assert!(
                result.working.is_empty(),
                "a faulty control should not be reported as working"
            );
        }
    }

    #[test]
    fn model_key_prefers_edid_then_caps_model() {
        let msi_id = FakeMonitor::msi_mp251().info.id;
        assert_eq!(model_key(&msi_id, Some(MSI_MP251_CAPS)), "CND60D2");

        let interface_id = MonitorId(r"\\?\DISPLAY#DELA0F1#5&249ec5&0&UID4352#{e6f07b5f}".into());
        assert_eq!(model_key(&interface_id, None), "DELA0F1");

        let plain_id = MonitorId("MON-1".into());
        assert_eq!(
            model_key(&plain_id, Some("(type(LCD)model(U2723QE)vcp(10))")),
            "U2723QE"
        );
        assert_eq!(model_key(&plain_id, None), "MON-1");
    }

    #[test]
    fn cached_probe_skips_a_model_that_was_already_probed() -> TestResult {
        let mut config = Config::default();
        let mut backend = FakeBackend::user_setup();
        let id = FakeMonitor::msi_mp251().info.id;

        let first = probe_cached(&mut backend, &id, Some(MSI_MP251_CAPS), &mut config);
        assert!(!first.working.is_empty());
        assert_eq!(backend.writes.len(), 3);

        let writes_after_first = backend.writes.len();
        let second = probe_cached(&mut backend, &id, Some(MSI_MP251_CAPS), &mut config);
        assert_eq!(second, first);
        assert_eq!(
            backend.writes.len(),
            writes_after_first,
            "cached probe should not talk to the monitor again"
        );
        assert!(config.cached_probe("CND60D2").is_some());
        Ok(())
    }

    #[test]
    fn probe_again_replaces_the_cached_result() -> TestResult {
        let mut config = Config::default();
        let mut backend = FakeBackend::user_setup();
        let id = FakeMonitor::msi_mp251().info.id;

        let old = ProbeResult {
            working: codes(&[0x10]),
            probed_at: 123,
            version: PROBE_VERSION,
        };
        config.store_probe("CND60D2", old.clone());

        let fresh = probe_again(&mut backend, &id, Some(MSI_MP251_CAPS), &mut config);
        assert_ne!(fresh, old);
        assert!(fresh.supports(vcp::CONTRAST));
        assert_eq!(config.cached_probe("CND60D2"), Some(&fresh));
        Ok(())
    }

    #[test]
    fn a_stale_probe_version_is_probed_again() -> TestResult {
        let mut config = Config::default();
        let mut backend = FakeBackend::user_setup();
        let id = FakeMonitor::msi_mp251().info.id;
        config.store_probe(
            "CND60D2",
            ProbeResult {
                working: codes(&[0x10]),
                probed_at: 123,
                version: PROBE_VERSION - 1,
            },
        );
        assert!(config.needs_probe("CND60D2"));

        let result = probe_cached(&mut backend, &id, Some(MSI_MP251_CAPS), &mut config);
        assert_eq!(result.version, PROBE_VERSION);
        assert!(result.supports(vcp::CONTRAST));
        assert!(!config.needs_probe("CND60D2"));
        Ok(())
    }
}
