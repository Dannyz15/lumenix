//! The Settings → Monitors page state and what each screen reports.
//!
//! This is pure presentation logic: it turns the worker's monitor states plus
//! the cached probe, quirks lookup and connection result into one row per
//! monitor. The app gathers those inputs from the same data the monitor cards
//! use, so the page and the cards never disagree.

use std::collections::BTreeSet;

use crate::monitor_report::{self, ReportData};
use crate::monitors::connection::{Connection, ConnectionInfo};
use crate::monitors::probe::{self, ProbeResult};
use crate::monitors::quirks::{self, Quirk};
use crate::monitors::{BackendKind, MonitorId, VcpCode, caps, vcp};
use crate::worker::MonitorState;

/// The inputs for one row of the Monitors page.
pub struct MonitorPageSource<'a> {
    /// The monitor as the worker reported it.
    pub state: &'a MonitorState,
    /// The cached probe result for its model, when one exists.
    pub probe: Option<&'a ProbeResult>,
    /// The quirks entry that matched it, when any.
    pub quirk: Option<&'a Quirk>,
    /// How Windows says the monitor is connected, when detection finished.
    pub connection: Option<&'a ConnectionInfo>,
}

/// Everything the Monitors page shows for one monitor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorPageRow {
    pub id: MonitorId,
    /// Friendly name (including a quirk display name when one is set).
    pub name: String,
    /// Connection label, e.g. `Direct (HDMI)` or `Unknown`.
    pub connection_label: String,
    /// Backend label: `DDC/CI`, `Laptop`, `Software`, ...
    pub backend: String,
    /// Controls that work, sorted by VCP code.
    pub working_controls: BTreeSet<VcpCode>,
    /// Human-readable list of [`Self::working_controls`].
    pub controls_text: String,
    /// The matching quirks entry, when one is used.
    pub quirk_entry: Option<String>,
    /// Whether the card should offer the "Report this monitor" link.
    pub has_problem: bool,
    /// Short explanation of the problem, empty when there is none.
    pub problem_text: String,
    /// Everything the report preview and GitHub link need.
    pub report: ReportData,
}

/// One row per monitor, in the order the worker listed them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorsPage {
    pub rows: Vec<MonitorPageRow>,
}

/// Build the Monitors page state from the worker's monitors.
pub fn build_page(
    sources: &[MonitorPageSource<'_>],
    lumenix_version: &str,
    windows_version: &str,
) -> MonitorsPage {
    let rows = sources
        .iter()
        .map(|source| page_row(source, lumenix_version, windows_version))
        .collect();
    MonitorsPage { rows }
}

fn page_row(
    source: &MonitorPageSource<'_>,
    lumenix_version: &str,
    windows_version: &str,
) -> MonitorPageRow {
    let state = source.state;
    let working = working_controls(state, source.probe, source.quirk);
    let reasons = problem_reasons(state, source.probe, &working);
    let has_problem = !reasons.is_empty();
    let quirk_entry = quirk_entry_label(source.quirk);
    let model = model_name(state, source.quirk);
    let edid = probe::edid_from_id(&state.info.id);

    let (connection, connection_label) = match source.connection {
        Some(info) => (info.connection, info.label.to_owned()),
        None => (Connection::Unknown, "Unknown".to_owned()),
    };

    let controls_text = if working.is_empty() {
        "No controls found".to_owned()
    } else {
        working
            .iter()
            .map(|&code| monitor_report::control_text(code))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let problem_text = reasons.join(", ");
    let works = works_summary(&working, &reasons);

    let card_badge = state.info.kind;
    let report = ReportData {
        model: model.clone(),
        edid,
        caps: state.caps_text.clone(),
        working_controls: working.clone(),
        probe: source.probe.cloned(),
        connection,
        connection_label: connection_label.clone(),
        backend: card_badge,
        quirk_entry: quirk_entry.clone(),
        works,
        lumenix_version: lumenix_version.to_owned(),
        windows_version: windows_version.to_owned(),
    };

    MonitorPageRow {
        id: state.info.id.clone(),
        name: model,
        connection_label,
        backend: monitor_report::backend_label(state.info.kind).to_owned(),
        working_controls: working,
        controls_text,
        quirk_entry,
        has_problem,
        problem_text,
        report,
    }
}

fn model_name(state: &MonitorState, quirk: Option<&Quirk>) -> String {
    let raw = quirk
        .and_then(|entry| entry.display_name.as_deref())
        .or_else(|| {
            let name = state.info.name.trim();
            (!name.is_empty()).then_some(name)
        })
        .or_else(|| {
            state
                .caps
                .as_ref()
                .and_then(|caps| caps.model.as_deref())
                .map(str::trim)
                .filter(|model| !model.is_empty())
        })
        .unwrap_or("Unknown monitor");
    let cleaned = monitor_report::strip_serials(raw);
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        "Unknown monitor".to_owned()
    } else {
        cleaned.to_owned()
    }
}

fn works_summary(working: &BTreeSet<VcpCode>, reasons: &[&str]) -> String {
    let mut summary = if working.is_empty() {
        "No controls found".to_owned()
    } else {
        let names = working
            .iter()
            .filter_map(|&code| monitor_report::control_name(code))
            .map(str::to_owned)
            .collect::<Vec<_>>();
        if names.is_empty() {
            format!(
                "Working: {}",
                working
                    .iter()
                    .map(|&code| code.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        } else {
            format!("Working: {}", names.join(", "))
        }
    };
    for reason in reasons {
        if *reason == "No controls found" && working.is_empty() {
            continue;
        }
        if !summary.is_empty() {
            summary.push_str("; ");
        }
        summary.push_str(reason);
    }
    summary
}

/// Controls that work for a monitor.
///
/// Quirk hides and additions are applied to the parsed capabilities, and a
/// cached probe result narrows the list to what really answered. A laptop
/// panel has no capabilities string but still works for brightness.
pub fn working_controls(
    state: &MonitorState,
    probe: Option<&ProbeResult>,
    quirk: Option<&Quirk>,
) -> BTreeSet<VcpCode> {
    let mut working = BTreeSet::new();
    if let Some(caps) = &state.caps {
        let capabilities = match quirk {
            Some(quirk) => quirks::apply(caps, quirk).capabilities,
            None => caps.clone(),
        };
        working.extend(capabilities.vcp.keys().copied());
    } else if state.brightness.is_some() {
        working.insert(vcp::BRIGHTNESS);
    }
    if let Some(probe) = probe {
        working.retain(|code| probe.supports(*code));
    }
    working.remove(&vcp::FACTORY_RESET);
    working
}

/// Whether a monitor card should offer "Report this monitor".
///
/// A problem is no working controls, a Software fallback, or a failed probe.
pub fn has_problem(state: &MonitorState, probe: Option<&ProbeResult>) -> bool {
    has_problem_with_quirk(state, probe, None)
}

/// Whether a monitor has a problem, taking a quirks entry into account.
pub fn has_problem_with_quirk(
    state: &MonitorState,
    probe: Option<&ProbeResult>,
    quirk: Option<&Quirk>,
) -> bool {
    let working = working_controls(state, probe, quirk);
    !problem_reasons(state, probe, &working).is_empty()
}

fn problem_reasons(
    state: &MonitorState,
    probe: Option<&ProbeResult>,
    working: &BTreeSet<VcpCode>,
) -> Vec<&'static str> {
    let mut reasons = Vec::new();
    let invalid_caps = state.caps_text.as_deref().is_some_and(|text| {
        let trimmed = text.trim();
        !trimmed.is_empty() && caps::parse(trimmed).is_err()
    });
    let no_controls = working.is_empty();
    let failed_probe = probe.is_some_and(|result| result.working.is_empty()) || invalid_caps;
    if no_controls {
        reasons.push("No controls found");
    }
    if failed_probe {
        reasons.push("Probe failed");
    }
    if state.info.kind == BackendKind::Software {
        reasons.push("Software fallback");
    }
    reasons
}

/// The human label of the quirk entry a monitor matched.
pub fn quirk_entry_label(quirk: Option<&Quirk>) -> Option<String> {
    let quirk = quirk?;
    if let Some(name) = quirk
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        return Some(name.to_owned());
    }
    if let Some(model) = quirk
        .model
        .as_deref()
        .map(str::trim)
        .filter(|model| !model.is_empty())
    {
        return Some(model.to_owned());
    }
    match (&quirk.edid_manufacturer, quirk.edid_product) {
        (Some(manufacturer), Some(product)) => {
            Some(format!("{} 0x{product:04X}", manufacturer.trim()))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::error::Error as StdError;

    use super::*;
    use crate::monitors::connection::{ConnectionHints, OutputTechnology, describe};
    use crate::monitors::fake::{FakeBackend, FakeMonitor, MSI_MP251_CAPS};
    use crate::monitors::probe::PROBE_VERSION;
    use crate::monitors::{Backend, BackendKind, MonitorInfo, VcpValue};

    type TestResult<T = ()> = std::result::Result<T, Box<dyn StdError>>;

    fn value(current: u16, max: u16) -> VcpValue {
        VcpValue { current, max }
    }

    fn read_state(backend: &mut FakeBackend, id: &MonitorId) -> TestResult<MonitorState> {
        let info = backend
            .enumerate()?
            .into_iter()
            .find(|monitor| &monitor.id == id)
            .ok_or("the fake monitor is missing")?;
        let brightness = backend.get_brightness(id).ok();
        let caps_text = backend.capabilities(id)?;
        let caps = caps_text.as_deref().and_then(|text| caps::parse(text).ok());
        Ok(MonitorState {
            info,
            brightness,
            caps_text,
            caps,
            values: BTreeMap::new(),
        })
    }

    fn msi_state() -> TestResult<MonitorState> {
        let mut backend = FakeBackend::user_setup();
        let id = FakeMonitor::msi_mp251().info.id;
        read_state(&mut backend, &id)
    }

    fn laptop_state() -> TestResult<MonitorState> {
        let mut backend = FakeBackend::user_setup();
        let id = FakeMonitor::laptop_panel().info.id;
        read_state(&mut backend, &id)
    }

    fn direct_hdmi() -> ConnectionInfo {
        describe(&ConnectionHints {
            adapter_name: "NVIDIA GeForce RTX 4070".to_owned(),
            adapter_path: r"PCI\VEN_10DE&DEV_2786".to_owned(),
            device_path: r"\\?\DISPLAY#CND60D2#5&1&0&UID4352".to_owned(),
            topology: String::new(),
            output_technology: OutputTechnology::Hdmi,
        })
    }

    #[test]
    fn page_lists_the_fake_monitor_set_with_connection_backend_and_quirk() -> TestResult {
        let msi = msi_state()?;
        let mut laptop = laptop_state()?;
        laptop.info.kind = BackendKind::Laptop;
        let internal = describe(&ConnectionHints {
            output_technology: OutputTechnology::Internal,
            ..ConnectionHints::default()
        });
        let hdmi = direct_hdmi();
        let msi_quirk = quirks::lookup(probe::edid_from_id(&msi.info.id), &msi.info.name);
        let laptop_quirk = quirks::lookup(probe::edid_from_id(&laptop.info.id), &laptop.info.name);

        let sources = [
            MonitorPageSource {
                state: &msi,
                probe: None,
                quirk: msi_quirk,
                connection: Some(&hdmi),
            },
            MonitorPageSource {
                state: &laptop,
                probe: None,
                quirk: laptop_quirk,
                connection: Some(&internal),
            },
        ];
        let page = build_page(&sources, "0.3.0", "Windows 11 10.0.26100");

        assert_eq!(page.rows.len(), 2);
        let msi_row = &page.rows[0];
        assert_eq!(msi_row.name, "MSI PRO MP251");
        assert_eq!(msi_row.connection_label, "Direct (HDMI)");
        assert_eq!(msi_row.backend, "Fake");
        assert!(msi_row.working_controls.contains(&vcp::BRIGHTNESS));
        assert!(msi_row.working_controls.contains(&vcp::CONTRAST));
        assert!(msi_row.controls_text.contains("0x10 Brightness"));
        assert!(msi_row.controls_text.contains("0x60 Input"));
        assert_eq!(msi_row.quirk_entry.as_deref(), Some("MSI PRO MP251"));
        assert!(!msi_row.has_problem);
        assert!(
            msi_row
                .report
                .caps
                .as_deref()
                .is_some_and(|caps| caps.contains("vcp("))
        );
        assert_eq!(
            msi_row
                .report
                .edid
                .as_ref()
                .map(|edid| edid.manufacturer.as_str()),
            Some("CND")
        );
        assert_eq!(
            msi_row.report.edid.as_ref().map(|edid| edid.product),
            Some(0x60D2)
        );
        assert_eq!(msi_row.report.connection, Connection::Direct);
        assert_eq!(msi_row.report.backend, BackendKind::Fake);

        let laptop_row = &page.rows[1];
        assert_eq!(laptop_row.name, "Laptop screen");
        assert_eq!(laptop_row.connection_label, "Built-in");
        assert_eq!(laptop_row.backend, "Laptop");
        assert_eq!(
            laptop_row.working_controls,
            BTreeSet::from([vcp::BRIGHTNESS])
        );
        assert_eq!(laptop_row.controls_text, "0x10 Brightness");
        assert_eq!(laptop_row.quirk_entry, None);
        assert!(!laptop_row.has_problem);
        Ok(())
    }

    #[test]
    fn cached_probe_result_narrows_the_working_controls() -> TestResult {
        let msi = msi_state()?;
        let probe = ProbeResult {
            working: BTreeSet::from([vcp::BRIGHTNESS, vcp::INPUT_SOURCE]),
            probed_at: 123,
            version: PROBE_VERSION,
        };
        let quirk = quirks::lookup(probe::edid_from_id(&msi.info.id), &msi.info.name);
        let sources = [MonitorPageSource {
            state: &msi,
            probe: Some(&probe),
            quirk,
            connection: None,
        }];

        let page = build_page(&sources, "0.3.0", "Windows 11");

        let row = &page.rows[0];
        assert_eq!(
            row.working_controls,
            BTreeSet::from([vcp::BRIGHTNESS, vcp::INPUT_SOURCE])
        );
        assert_eq!(row.controls_text, "0x10 Brightness, 0x60 Input");
        assert_eq!(row.connection_label, "Unknown");
        assert_eq!(row.report.connection, Connection::Unknown);
        assert_eq!(
            row.report.probe.as_ref().map(|probe| probe.version),
            Some(PROBE_VERSION)
        );
        Ok(())
    }

    #[test]
    fn problems_are_flagged_for_no_controls_software_and_failed_probe() {
        let mut state = MonitorState {
            info: MonitorInfo {
                id: MonitorId(r"DISPLAY\CND60D2\TEST".into()),
                name: "Broken".into(),
                kind: BackendKind::Ddc,
            },
            brightness: None,
            caps_text: None,
            caps: None,
            values: BTreeMap::new(),
        };
        assert!(has_problem(&state, None));

        state.info.kind = BackendKind::Software;
        state.brightness = Some(value(50, 100));
        assert!(has_problem(&state, None), "software fallback is a problem");

        state.info.kind = BackendKind::Ddc;
        state.caps_text = Some("not a capabilities string".into());
        assert!(has_problem(&state, None), "broken caps is a failed probe");

        state.caps_text = Some(MSI_MP251_CAPS.into());
        state.caps = caps::parse(MSI_MP251_CAPS).ok();
        assert!(!has_problem(&state, None));

        let empty_probe = ProbeResult {
            working: BTreeSet::new(),
            probed_at: 123,
            version: PROBE_VERSION,
        };
        assert!(has_problem(&state, Some(&empty_probe)));
    }

    #[test]
    fn working_controls_apply_quirk_hides_and_additions() -> TestResult {
        let state = msi_state()?;
        let quirk = quirks::parse_file(
            r#"
[[quirks]]
model = "Test"
add_codes = ["0xDC"]
hide_codes = ["0x12"]
"#,
        )?
        .into_iter()
        .next()
        .ok_or("quirk should parse")?;
        let working = working_controls(&state, None, Some(&quirk));
        assert!(working.contains(&vcp::DISPLAY_MODE));
        assert!(!working.contains(&vcp::CONTRAST));
        assert!(!working.contains(&vcp::FACTORY_RESET));
        Ok(())
    }
}
