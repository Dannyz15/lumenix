//! The Settings → Monitors page state and what each screen reports.
//!
//! This is pure presentation logic: it turns the worker's monitor states into
//! one row per monitor. The worker already applies the probe, quirks,
//! connection detection and software routing, so the page and the report read
//! the same data as the monitor cards.

use std::collections::{BTreeMap, BTreeSet};

use crate::monitor_report::{self, ReportData};
use crate::monitors::details::{self, MonitorDetails, MonitorDetailsView};
use crate::monitors::probe;
use crate::monitors::quirks::Quirk;
use crate::monitors::{BackendKind, MonitorId, VcpCode, caps, vcp};
use crate::worker::MonitorState;

/// Everything the Monitors page shows for one monitor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorPageRow {
    pub id: MonitorId,
    /// Friendly name (the worker already applied a quirk display name).
    pub name: String,
    /// Connection label, e.g. `Direct (HDMI)` or `Unknown`.
    pub connection_label: String,
    /// Backend label: `DDC/CI`, `Laptop`, `USB`, `Software`, ...
    pub backend: String,
    /// Whether Windows HDR is on for this screen: `"On"` or `"Off"`.
    pub hdr: String,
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
    /// Read-only picture control lines, e.g. `Display mode: Games`.
    pub picture_controls: Vec<String>,
    /// Read-only monitor details read from the monitor and its capabilities.
    pub details: MonitorDetailsView,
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
    states: &[MonitorState],
    lumenix_version: &str,
    windows_version: &str,
) -> MonitorsPage {
    build_page_with_picture(states, lumenix_version, windows_version, true)
}

/// Build the Monitors page state, optionally hiding picture controls.
pub fn build_page_with_picture(
    states: &[MonitorState],
    lumenix_version: &str,
    windows_version: &str,
    picture_enabled: bool,
) -> MonitorsPage {
    build_page_with_details(
        states,
        &BTreeMap::new(),
        lumenix_version,
        windows_version,
        picture_enabled,
    )
}

/// Build the Monitors page state with read-only monitor details from the worker.
pub fn build_page_with_details(
    states: &[MonitorState],
    details: &BTreeMap<MonitorId, MonitorDetails>,
    lumenix_version: &str,
    windows_version: &str,
    picture_enabled: bool,
) -> MonitorsPage {
    let rows = states
        .iter()
        .map(|state| {
            let monitor_details = details.get(&state.info.id);
            page_row(
                state,
                monitor_details,
                lumenix_version,
                windows_version,
                picture_enabled,
            )
        })
        .collect();
    MonitorsPage { rows }
}

fn page_row(
    state: &MonitorState,
    monitor_details: Option<&MonitorDetails>,
    lumenix_version: &str,
    windows_version: &str,
    picture_enabled: bool,
) -> MonitorPageRow {
    let working = working_controls(state);
    let reasons = problem_reasons(state, &working);
    let has_problem = !reasons.is_empty();
    let quirk_entry = quirk_entry_label(state.quirk.as_ref());
    let model = model_name(state);
    let edid = probe::edid_from_id(&state.info.id).or_else(|| {
        state.quirk.as_ref().and_then(|quirk| {
            match (&quirk.edid_manufacturer, quirk.edid_product) {
                (Some(manufacturer), Some(product)) => {
                    Some(crate::monitors::quirks::EdidId::new(manufacturer, product))
                }
                _ => None,
            }
        })
    });

    let connection = state.connection.connection;
    let connection_label = state.connection.label.to_owned();
    let backend_kind = if state.info.kind == BackendKind::Software || state.software_brightness {
        BackendKind::Software
    } else {
        state.info.kind
    };

    let controls_text = controls_text(&working);
    let problem_text = reasons.join(", ");
    let works = works_summary(&working, &reasons);
    let picture_controls = if picture_enabled {
        crate::monitors::vendor::state_picture_controls(state)
            .iter()
            .map(crate::monitors::vendor::PictureControl::summary)
            .collect()
    } else {
        Vec::new()
    };

    let reported_caps = state
        .caps_text
        .as_deref()
        .and_then(|text| caps::parse(text).ok())
        .or_else(|| state.caps.clone());
    let empty_details = MonitorDetails::default();
    let details_view = if is_laptop_panel(state) {
        MonitorDetailsView::with_status(details::LAPTOP_STATUS)
    } else if !ddc_answers(state) {
        MonitorDetailsView::with_status(details::NO_DDC_STATUS)
    } else {
        details::build_details(
            reported_caps.as_ref(),
            monitor_details.unwrap_or(&empty_details),
        )
    };

    let report = ReportData {
        model: model.clone(),
        edid,
        caps: state.caps_text.clone(),
        working_controls: working.clone(),
        probe: state.probe.clone(),
        connection,
        connection_label: connection_label.clone(),
        output_technology: state.connection.output_technology,
        ddc_answers: ddc_answers(state),
        backend: backend_kind,
        quirk_entry: quirk_entry.clone(),
        works,
        details: details_view.clone(),
        lumenix_version: lumenix_version.to_owned(),
        windows_version: windows_version.to_owned(),
    };

    let hdr = if state.hdr.enabled { "On" } else { "Off" }.to_owned();

    MonitorPageRow {
        id: state.info.id.clone(),
        name: model,
        connection_label,
        backend: monitor_report::backend_label(backend_kind).to_owned(),
        hdr,
        working_controls: working,
        controls_text,
        quirk_entry,
        has_problem,
        problem_text,
        picture_controls,
        details: details_view,
        report,
    }
}

/// Whether DDC/CI answered for this screen at all.
///
/// Software-dimmed screens, silent screens and DisplayLink docks don't have a
/// DDC/CI answer. A `software_brightness` quirk still answers DDC/CI for the
/// rest of its controls, so it counts as answering.
fn ddc_answers(state: &MonitorState) -> bool {
    matches!(state.info.kind, BackendKind::Ddc | BackendKind::Fake)
        && !state.info.silent
        && state.connection.connection != crate::monitors::connection::Connection::DisplayLink
        && state.note != crate::worker::DDC_TIP
        && (state.caps_text.is_some() || state.brightness.is_some() || !state.values.is_empty())
}

/// Whether this is the built-in laptop panel, which has no DDC/CI details.
fn is_laptop_panel(state: &MonitorState) -> bool {
    state.info.kind == BackendKind::Laptop
        || (state.caps_text.is_none()
            && state.info.kind != BackendKind::Software
            && (state.connection.connection == crate::monitors::connection::Connection::Internal
                || state.info.name.to_ascii_lowercase().contains("laptop")))
}

fn model_name(state: &MonitorState) -> String {
    let raw = {
        let name = state.info.name.trim();
        if !name.is_empty() {
            name
        } else {
            state
                .caps
                .as_ref()
                .and_then(|caps| caps.model.as_deref())
                .map(str::trim)
                .filter(|model| !model.is_empty())
                .unwrap_or("Unknown monitor")
        }
    };
    let cleaned = monitor_report::strip_serials(raw);
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        "Unknown monitor".to_owned()
    } else {
        cleaned.to_owned()
    }
}

/// Plain words for the working controls shown on the Monitors page.
///
/// Codes with no friendly name are left out; they still appear in the report.
/// Red, green and blue gain are merged into "RGB gains".
fn controls_text(working: &BTreeSet<VcpCode>) -> String {
    let text = details::plain_controls(working.iter().copied());
    if text.is_empty() {
        "No controls found".to_owned()
    } else {
        text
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

/// Controls that work for a monitor, from the worker's effective controls.
///
/// A laptop panel or software-only screen has no capabilities string but still
/// works for brightness.
pub fn working_controls(state: &MonitorState) -> BTreeSet<VcpCode> {
    let mut working = BTreeSet::new();
    if let Some(caps) = &state.caps {
        working.extend(caps.vcp.keys().copied());
    }
    if state.brightness.is_some() {
        working.insert(vcp::BRIGHTNESS);
    }
    working.remove(&vcp::FACTORY_RESET);
    working
}

/// Whether a monitor card should offer "Report this monitor".
///
/// A problem is no working controls, a Software fallback, or a failed probe.
pub fn has_problem(state: &MonitorState) -> bool {
    let working = working_controls(state);
    !problem_reasons(state, &working).is_empty()
}

fn problem_reasons(state: &MonitorState, working: &BTreeSet<VcpCode>) -> Vec<&'static str> {
    let mut reasons = Vec::new();
    let invalid_caps = state.caps_text.as_deref().is_some_and(|text| {
        let trimmed = text.trim();
        !trimmed.is_empty() && caps::parse(trimmed).is_err()
    });
    let no_controls = working.is_empty();
    let failed_probe = state
        .probe
        .as_ref()
        .is_some_and(|result| result.working.is_empty())
        || invalid_caps;
    if no_controls {
        reasons.push("No controls found");
    }
    if failed_probe {
        reasons.push("Probe failed");
    }
    if state.info.kind == BackendKind::Software || state.software_brightness {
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
    use crate::monitors::connection::{self, ConnectionHints, OutputTechnology};
    use crate::monitors::fake::{FakeBackend, FakeMonitor, MSI_MP251_CAPS};
    use crate::monitors::probe::{PROBE_VERSION, ProbeResult};
    use crate::monitors::{Backend, MonitorInfo, VcpValue};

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
        let quirk = crate::monitors::quirks::lookup(
            crate::monitors::quirks::EdidId::from_monitor_id(id),
            &info.name,
        )
        .cloned();
        Ok(MonitorState {
            info,
            brightness,
            caps_text,
            caps,
            values: BTreeMap::new(),
            value_maps: BTreeMap::new(),
            picture_controls: Vec::new(),
            note: String::new(),
            connection: crate::monitors::connection::ConnectionInfo::direct(),
            quirk,
            probe: None,
            software_brightness: false,
            hdr: Default::default(),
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

    fn direct_hdmi() -> connection::ConnectionInfo {
        connection::describe(&ConnectionHints {
            adapter_name: "NVIDIA GeForce RTX 4070".to_owned(),
            adapter_path: r"PCI\VEN_10DE&DEV_2786".to_owned(),
            device_path: r"\\?\DISPLAY#CND60D2#5&1&0&UID4352".to_owned(),
            topology: String::new(),
            output_technology: OutputTechnology::Hdmi,
        })
    }

    #[test]
    fn page_lists_the_fake_monitor_set_with_connection_backend_and_quirk() -> TestResult {
        let mut msi = msi_state()?;
        msi.connection = direct_hdmi();
        let mut laptop = laptop_state()?;
        laptop.info.kind = BackendKind::Laptop;
        laptop.connection = connection::describe(&ConnectionHints {
            output_technology: OutputTechnology::Internal,
            ..ConnectionHints::default()
        });

        let page = build_page(&[msi, laptop], "0.3.0", "Windows 11 10.0.26100");

        assert_eq!(page.rows.len(), 2);
        let msi_row = &page.rows[0];
        assert_eq!(msi_row.name, "MSI PRO MP251");
        assert_eq!(msi_row.connection_label, "Direct (HDMI)");
        assert_eq!(msi_row.backend, "Fake");
        assert!(msi_row.working_controls.contains(&vcp::BRIGHTNESS));
        assert!(msi_row.working_controls.contains(&vcp::CONTRAST));
        assert_eq!(
            msi_row.controls_text,
            "Brightness, contrast, colour preset, RGB gains, input, OSD language, power"
        );
        assert!(!msi_row.controls_text.contains("0x"));
        assert_eq!(msi_row.quirk_entry.as_deref(), Some("MSI PRO MP251"));
        assert!(msi_row.picture_controls.is_empty());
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
        assert_eq!(msi_row.report.connection, connection::Connection::Direct);
        assert_eq!(msi_row.report.output_technology, OutputTechnology::Hdmi);
        assert!(msi_row.report.ddc_answers);
        assert_eq!(msi_row.report.backend, BackendKind::Fake);

        let laptop_row = &page.rows[1];
        assert_eq!(laptop_row.name, "Laptop screen");
        assert_eq!(laptop_row.connection_label, "Built-in");
        assert_eq!(laptop_row.backend, "Laptop");
        assert_eq!(
            laptop_row.working_controls,
            BTreeSet::from([vcp::BRIGHTNESS])
        );
        assert_eq!(laptop_row.controls_text, "Brightness");
        assert_eq!(laptop_row.quirk_entry, None);
        assert!(!laptop_row.has_problem);
        Ok(())
    }

    #[test]
    fn page_reads_the_probe_result_from_the_worker_state() -> TestResult {
        let mut msi = msi_state()?;
        let probe = ProbeResult {
            working: BTreeSet::from([vcp::BRIGHTNESS, vcp::INPUT_SOURCE]),
            probed_at: 123,
            version: PROBE_VERSION,
        };
        msi.caps = Some(caps::parse("vcp(10 60)")?);
        msi.probe = Some(probe.clone());

        let page = build_page(&[msi], "0.3.0", "Windows 11");

        let row = &page.rows[0];
        assert_eq!(
            row.working_controls,
            BTreeSet::from([vcp::BRIGHTNESS, vcp::INPUT_SOURCE])
        );
        assert_eq!(row.controls_text, "Brightness, input");
        assert_eq!(row.report.probe.as_ref(), Some(&probe));
        assert!(row.report.works.contains("Brightness"));
        Ok(())
    }

    #[test]
    fn problems_are_flagged_for_no_controls_software_and_failed_probe() {
        let mut state = MonitorState {
            info: MonitorInfo {
                id: MonitorId(r"DISPLAY\CND60D2\TEST".into()),
                name: "Broken".into(),
                kind: BackendKind::Ddc,
                silent: false,
            },
            brightness: None,
            caps_text: None,
            caps: None,
            values: BTreeMap::new(),
            value_maps: BTreeMap::new(),
            picture_controls: Vec::new(),
            note: String::new(),
            connection: connection::ConnectionInfo::direct(),
            quirk: None,
            probe: None,
            software_brightness: false,
            hdr: Default::default(),
        };
        assert!(has_problem(&state));

        state.info.kind = BackendKind::Software;
        state.brightness = Some(value(50, 100));
        state.software_brightness = true;
        assert!(has_problem(&state), "software fallback is a problem");

        state.info.kind = BackendKind::Ddc;
        state.software_brightness = false;
        state.caps_text = Some("not a capabilities string".into());
        assert!(has_problem(&state), "broken caps is a failed probe");

        state.caps_text = Some(MSI_MP251_CAPS.into());
        state.caps = caps::parse(MSI_MP251_CAPS).ok();
        state.brightness = None;
        assert!(!has_problem(&state));

        let empty_probe = ProbeResult {
            working: BTreeSet::new(),
            probed_at: 123,
            version: PROBE_VERSION,
        };
        state.probe = Some(empty_probe);
        assert!(has_problem(&state));
    }

    #[test]
    fn page_lists_picture_controls_and_hides_them_when_the_feature_is_off() -> TestResult {
        let mut state = msi_state()?;
        let caps_text = "type(LCD)model(PIC)vcp(10 DC(01 03 05) 87 72)";
        state.info.name = "Picture monitor".into();
        state.caps_text = Some(caps_text.into());
        state.caps = Some(caps::parse(caps_text)?);
        state.values = BTreeMap::from([
            (vcp::DISPLAY_MODE, value(0x05, 0x0F)),
            (vcp::SHARPNESS, value(60, 100)),
            (vcp::GAMMA, value(2, 5)),
        ]);
        state.picture_controls = crate::monitors::vendor::controls_from_parts(
            state.caps.as_ref().ok_or("picture caps should parse")?,
            None,
            &state.value_maps,
            None,
            &state.values,
        );

        let page = build_page(&[state.clone()], "0.3.0", "Windows 11");
        assert_eq!(
            page.rows[0].picture_controls,
            ["Display mode: Games", "Sharpness: 60", "Gamma: 2"]
        );

        let hidden = build_page_with_picture(&[state], "0.3.0", "Windows 11", false);
        assert!(hidden.rows[0].picture_controls.is_empty());
        Ok(())
    }

    #[test]
    fn software_brightness_shows_the_software_backend_and_reports_it() -> TestResult {
        let mut msi = msi_state()?;
        msi.software_brightness = true;

        let page = build_page(&[msi], "0.3.0", "Windows 11");

        let row = &page.rows[0];
        assert_eq!(row.backend, "Software");
        assert_eq!(row.report.backend, BackendKind::Software);
        assert!(row.has_problem);
        assert_eq!(row.problem_text, "Software fallback");
        Ok(())
    }

    #[test]
    fn working_controls_use_plain_words_and_skip_unknown_codes() {
        let full_msi_like = BTreeSet::from([
            VcpCode(0x02),
            vcp::BRIGHTNESS,
            vcp::CONTRAST,
            vcp::COLOR_PRESET,
            vcp::RED_GAIN,
            vcp::GREEN_GAIN,
            vcp::BLUE_GAIN,
            vcp::INPUT_SOURCE,
            vcp::POWER_MODE,
        ]);

        assert_eq!(
            controls_text(&full_msi_like),
            "Brightness, contrast, colour preset, RGB gains, input, power"
        );
        assert_eq!(
            controls_text(&BTreeSet::from([vcp::BRIGHTNESS])),
            "Brightness"
        );
        assert_eq!(controls_text(&BTreeSet::new()), "No controls found");
        assert_eq!(
            controls_text(&BTreeSet::from([VcpCode(0x02)])),
            "No controls found"
        );
    }

    #[test]
    fn page_shows_monitor_details_and_report_includes_them() -> TestResult {
        let mut msi = msi_state()?;
        let caps_text = "type(LCD)model(CND)mccs_ver(2.2)vcp(10 12 B6 C0 C9 E2)";
        msi.caps_text = Some(caps_text.into());
        msi.caps = Some(caps::parse(caps_text)?);
        let mut details = MonitorDetails::default();
        details.insert(
            crate::monitors::details::FIRMWARE_VERSION,
            value(0x0102, u16::MAX),
        );
        details.insert(crate::monitors::details::USAGE_HOURS, value(1234, u16::MAX));
        details.insert(
            crate::monitors::details::DISPLAY_TECHNOLOGY,
            value(0x02, 0x05),
        );
        details.insert(VcpCode(0xE2), value(3, 10));
        let details = BTreeMap::from([(msi.info.id.clone(), details)]);

        let page = build_page_with_details(&[msi], &details, "0.3.0", "Windows 11", true);

        let row = &page.rows[0];
        assert_eq!(row.details.monitor_type.as_deref(), Some("LCD"));
        assert_eq!(row.details.model.as_deref(), Some("CND"));
        assert_eq!(row.details.ddc_ci_version.as_deref(), Some("2.2"));
        assert_eq!(row.details.firmware_version.as_deref(), Some("1.2"));
        assert_eq!(row.details.usage_hours.as_deref(), Some("1,234 hours"));
        assert_eq!(row.details.display_technology.as_deref(), Some("LCD"));
        assert_eq!(row.details.reported_controls, "Brightness, contrast");
        assert_eq!(row.details.other_codes, ["0xE2 = 3 (max 10)"]);
        assert!(row.report.details.has_rows());

        let report = monitor_report::format_report(&row.report);
        assert!(report.contains("Monitor details:"));
        assert!(report.contains("- Type: LCD"));
        assert!(report.contains("- Reported model: CND"));
        assert!(report.contains("- DDC/CI version 2.2"));
        assert!(report.contains("- Firmware version: 1.2"));
        assert!(report.contains("- Usage hours: 1,234 hours"));
        assert!(report.contains("- Display technology: LCD"));
        assert!(report.contains("- Reported controls: Brightness, contrast"));
        assert!(report.contains("- 0xE2 = 3 (max 10)"));
        Ok(())
    }

    #[test]
    fn page_shows_laptop_and_software_detail_status_without_ddc_rows() -> TestResult {
        let laptop = laptop_state()?;
        let software_page = {
            let mut software = msi_state()?;
            software.info.kind = BackendKind::Software;
            software.software_brightness = true;
            software.brightness = Some(value(50, 100));
            software.caps = None;
            software.caps_text = None;
            software.values.clear();
            software.note = crate::worker::DDC_TIP.into();
            software
        };

        let page = build_page(&[laptop, software_page], "0.3.0", "Windows 11");

        let laptop_row = &page.rows[0];
        assert_eq!(
            laptop_row.details.status.as_deref(),
            Some("Laptop screen (WMI)")
        );
        assert!(laptop_row.details.monitor_type.is_none());
        assert!(laptop_row.details.reported_controls.is_empty());
        assert!(
            monitor_report::format_report(&laptop_row.report).contains("- Laptop screen (WMI)")
        );

        let software_row = &page.rows[1];
        assert_eq!(
            software_row.details.status.as_deref(),
            Some("No DDC/CI answer")
        );
        assert!(software_row.details.monitor_type.is_none());
        assert!(monitor_report::format_report(&software_row.report).contains("- No DDC/CI answer"));
        Ok(())
    }

    #[test]
    fn page_leaves_out_unanswered_detail_rows() -> TestResult {
        let mut msi = msi_state()?;
        let caps_text = "type(LCD)model(CND)mccs_ver(2.2)vcp(10 12 B6 C0 C9)";
        msi.caps_text = Some(caps_text.into());
        msi.caps = Some(caps::parse(caps_text)?);
        let page = build_page(&[msi], "0.3.0", "Windows 11");
        let row = &page.rows[0];
        assert_eq!(row.details.firmware_version, None);
        assert_eq!(row.details.usage_hours, None);
        assert_eq!(row.details.display_technology, None);
        let report = monitor_report::format_report(&row.report);
        assert!(!report.contains("Firmware version:"));
        assert!(!report.contains("Usage hours:"));
        assert!(!report.contains("Display technology:"));
        assert!(report.contains("- DDC/CI version 2.2"));
        Ok(())
    }

    #[test]
    fn monitors_page_shows_hdr_state_and_the_usb_backend() -> TestResult {
        let mut msi = msi_state()?;
        msi.hdr = crate::monitors::hdr::HdrState {
            supported: true,
            enabled: true,
            sdr_level: Some(50),
            writable: true,
        };
        let mut usb = msi_state()?;
        usb.info = MonitorInfo {
            id: MonitorId(r"DISPLAY\APP1114\USB".into()),
            name: "Apple Studio Display".into(),
            kind: BackendKind::Usb,
            silent: false,
        };
        usb.caps = None;
        usb.caps_text = None;
        usb.values.clear();
        usb.brightness = Some(value(60, 100));
        usb.note = crate::worker::USB_NOTE.into();

        let page = build_page(&[msi, usb], "0.3.0", "Windows 11");

        assert_eq!(page.rows[0].hdr, "On");
        assert_eq!(page.rows[1].hdr, "Off");
        assert_eq!(page.rows[1].backend, "USB");
        assert_eq!(page.rows[1].report.backend, BackendKind::Usb);
        assert_eq!(
            page.rows[1].working_controls,
            BTreeSet::from([vcp::BRIGHTNESS])
        );
        Ok(())
    }

    #[test]
    fn monitor_details_show_caps_fields_and_read_values_in_page_and_report() -> TestResult {
        let mut msi = msi_state()?;
        let caps_text = "type(LCD)model(CND)mccs_ver(2.2)vcp(10 12 16 18 1A 60 CC D6 B6 C0 C9 E2)";
        msi.caps_text = Some(caps_text.into());
        msi.caps = Some(caps::parse(caps_text)?);
        let id = msi.info.id.clone();
        let mut details = MonitorDetails::default();
        details.insert(details::FIRMWARE_VERSION, value(0x0102, 0xFFFF));
        details.insert(details::USAGE_HOURS, value(1234, 0xFFFF));
        details.insert(details::DISPLAY_TECHNOLOGY, value(0x02, 0x03));
        details.insert(VcpCode(0xE2), value(3, 10));
        let read = BTreeMap::from([(id, details)]);

        let page = build_page_with_details(&[msi], &read, "0.3.0", "Windows 11", true);
        let row = &page.rows[0];

        assert_eq!(row.details.monitor_type.as_deref(), Some("LCD"));
        assert_eq!(row.details.model.as_deref(), Some("CND"));
        assert_eq!(row.details.ddc_ci_version.as_deref(), Some("2.2"));
        assert_eq!(row.details.firmware_version.as_deref(), Some("1.2"));
        assert_eq!(row.details.usage_hours.as_deref(), Some("1,234 hours"));
        assert_eq!(row.details.display_technology.as_deref(), Some("LCD"));
        assert_eq!(
            row.details.reported_controls,
            "Brightness, contrast, RGB gains, input, OSD language, power"
        );
        assert_eq!(row.details.other_codes, ["0xE2 = 3 (max 10)"]);
        assert!(row.details.has_rows());
        assert_eq!(row.report.details, row.details);

        let report = monitor_report::format_report(&row.report);
        assert!(report.contains("- DDC/CI version 2.2"));
        assert!(report.contains("- Firmware version: 1.2"));
        assert!(report.contains("- Usage hours: 1,234 hours"));
        assert!(report.contains("- 0xE2 = 3 (max 10)"));
        Ok(())
    }

    #[test]
    fn monitor_details_leave_out_unanswered_reads() -> TestResult {
        let mut msi = msi_state()?;
        let caps_text = "type(LCD)model(CND)mccs_ver(2.2)vcp(10 B6 C0 C9)";
        msi.caps_text = Some(caps_text.into());
        msi.caps = Some(caps::parse(caps_text)?);
        let id = msi.info.id.clone();
        let mut details = MonitorDetails::default();
        details.insert(details::FIRMWARE_VERSION, value(0x0102, 0xFFFF));
        let read = BTreeMap::from([(id, details)]);

        let page = build_page_with_details(&[msi], &read, "0.3.0", "Windows 11", true);
        let row = &page.rows[0];

        assert_eq!(row.details.firmware_version.as_deref(), Some("1.2"));
        assert_eq!(row.details.usage_hours, None);
        assert_eq!(row.details.display_technology, None);
        assert!(row.details.other_codes.is_empty());
        Ok(())
    }

    #[test]
    fn laptop_and_software_screens_show_details_status_instead_of_ddc_fields() -> TestResult {
        let mut laptop = laptop_state()?;
        laptop.info.kind = BackendKind::Laptop;
        let mut software = msi_state()?;
        software.info.kind = BackendKind::Software;
        software.software_brightness = true;

        let page = build_page(&[laptop, software], "0.3.0", "Windows 11");

        assert_eq!(
            page.rows[0].details.status.as_deref(),
            Some("Laptop screen (WMI)")
        );
        assert_eq!(page.rows[0].details.monitor_type, None);
        assert_eq!(page.rows[0].details.reported_controls, "");
        assert_eq!(
            page.rows[1].details.status.as_deref(),
            Some("No DDC/CI answer")
        );
        assert_eq!(page.rows[1].details.firmware_version, None);
        assert!(
            monitor_report::format_report(&page.rows[0].report).contains("- Laptop screen (WMI)")
        );
        assert!(monitor_report::format_report(&page.rows[1].report).contains("- No DDC/CI answer"));
        Ok(())
    }
}
