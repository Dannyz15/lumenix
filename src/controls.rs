//! Monitor card data and colour rules.
//!
//! Turns a [`MonitorState`] from the worker into the data the flyout draws on
//! one monitor card, and keeps the rules for colour presets and RGB gains in
//! one testable place. No I/O happens here.

use crate::monitors::connection::Connection;
use crate::monitors::hdr::HdrState;
use crate::monitors::vendor::PictureControl;
use crate::monitors::{BackendKind, MonitorId, VcpCode, VcpValue, inputs, vcp};
use crate::worker::{Command, MonitorState};

/// One colour temperature preset a monitor offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preset {
    /// The MCCS value written to [`vcp::COLOR_PRESET`].
    pub value: u16,
    /// Human-readable name, e.g. `Normal` or `Custom`.
    pub label: String,
    /// The detail shown under the name, e.g. `6500K` or `R/G/B`.
    pub detail: String,
}

/// One input source a monitor offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputSource {
    /// The MCCS value written to [`vcp::INPUT_SOURCE`].
    pub value: u16,
    /// The name the backend shows, e.g. `HDMI-1`.
    pub name: String,
}

/// Everything the flyout needs to draw one monitor card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub id: MonitorId,
    pub name: String,
    pub badge: &'static str,
    pub brightness: Option<VcpValue>,
    pub contrast: Option<VcpValue>,
    /// Presets from the monitor's capabilities, in the order it declared them.
    pub presets: Vec<Preset>,
    /// The current [`vcp::COLOR_PRESET`] value, when the monitor reports one.
    pub preset: Option<u16>,
    /// Red, green and blue gain, when the monitor reports all three.
    pub gains: Option<[VcpValue; 3]>,
    /// Whether the RGB gains apply: only in the Custom preset.
    pub gains_enabled: bool,
    /// Input sources from the monitor's capabilities, in the order it declared
    /// them. Empty when the monitor has no input control.
    pub inputs: Vec<InputSource>,
    /// The current [`vcp::INPUT_SOURCE`] value, when the monitor reports one.
    pub input: Option<u16>,
    /// Whether the monitor lists DPM off, so it can be turned off.
    pub can_power_off: bool,
    /// Short note shown under the controls: a connection limitation or tip.
    pub note: String,
    /// Whether the card should offer the "Report this monitor" link.
    pub report_problem: bool,
    /// Whether the card should offer the hub links ("Hubs that work" and
    /// "Report my hub") instead of "Report this monitor".
    pub hub_links: bool,
    /// Windows HDR state and SDR content brightness for this screen.
    pub hdr: HdrState,
    /// Whether this is a built-in panel, where Windows uses the normal
    /// brightness slider and Lumenix never shows the SDR brightness control.
    pub internal: bool,
    /// Picture controls the monitor offers, in card order.
    pub picture_controls: Vec<PictureControl>,
}

impl Card {
    /// The HDR section appears only while Windows HDR is on, and never on
    /// built-in laptop panels.
    pub fn hdr_section_visible(&self) -> bool {
        self.hdr.enabled && !self.internal
    }

    /// The SDR brightness slider appears only while writes work.
    pub fn hdr_slider_visible(&self) -> bool {
        self.hdr_section_visible() && self.hdr.writable
    }

    /// The read-only note and Windows HDR settings link appear when HDR is on
    /// but Windows refuses SDR brightness writes.
    pub fn hdr_settings_link_visible(&self) -> bool {
        self.hdr_section_visible() && !self.hdr.writable
    }
}

/// Build a card from the worker's view of a monitor.
pub fn card(state: &MonitorState) -> Card {
    let presets = state
        .caps
        .as_ref()
        .and_then(|caps| caps.allowed_values(vcp::COLOR_PRESET))
        .map(|values| {
            values
                .iter()
                .map(|&value| Preset {
                    value,
                    label: state
                        .value_name(vcp::COLOR_PRESET, value)
                        .map(str::to_owned)
                        .unwrap_or_else(|| preset_label(value)),
                    detail: preset_detail(value),
                })
                .collect()
        })
        .unwrap_or_default();
    let preset = state
        .values
        .get(&vcp::COLOR_PRESET)
        .map(|value| value.current);
    let gains = match (
        state.values.get(&vcp::RED_GAIN),
        state.values.get(&vcp::GREEN_GAIN),
        state.values.get(&vcp::BLUE_GAIN),
    ) {
        (Some(&red), Some(&green), Some(&blue)) => Some([red, green, blue]),
        _ => None,
    };
    let sources = inputs::inputs(state.caps.as_ref())
        .iter()
        .map(|&value| InputSource {
            value,
            name: state
                .value_name(vcp::INPUT_SOURCE, value)
                .map(str::to_owned)
                .unwrap_or_else(|| inputs::name(value)),
        })
        .collect();
    let input = state
        .values
        .get(&vcp::INPUT_SOURCE)
        .map(|value| value.current);
    let internal = state.info.kind == BackendKind::Laptop
        || state.connection.connection == Connection::Internal;
    let hub_links = state.connection.connection == Connection::DisplayLink
        || state.note == crate::worker::DDC_TIP;

    Card {
        id: state.info.id.clone(),
        name: state.info.name.clone(),
        badge: state.info.kind.badge(),
        brightness: state.brightness,
        contrast: state.values.get(&vcp::CONTRAST).copied(),
        presets,
        preset,
        gains,
        gains_enabled: preset == Some(vcp::PRESET_USER_1),
        inputs: sources,
        input,
        can_power_off: inputs::power_off_value(state.caps.as_ref()).is_some(),
        note: state.note.clone(),
        report_problem: crate::monitors_page::has_problem(state),
        hub_links,
        hdr: state.hdr,
        internal,
        picture_controls: crate::monitors::vendor::state_picture_controls(state),
    }
}

/// The label shown for a colour preset value.
fn preset_label(value: u16) -> String {
    match value {
        0x01 => "sRGB".to_owned(),
        0x04 => "Warm".to_owned(),
        0x05 => "Normal".to_owned(),
        0x06 => "Neutral".to_owned(),
        0x08 => "Cool".to_owned(),
        0x0B => "Custom".to_owned(),
        other => format!("Preset 0x{other:02X}"),
    }
}

/// The detail shown under a colour preset label.
fn preset_detail(value: u16) -> String {
    match value {
        0x01 => "standard".to_owned(),
        0x04 => "5000K".to_owned(),
        0x05 => "6500K".to_owned(),
        0x06 => "7500K".to_owned(),
        0x08 => "9300K".to_owned(),
        0x0B => "R/G/B".to_owned(),
        _ => String::new(),
    }
}

/// The commands that write one RGB gain.
///
/// Gains only apply in the Custom preset, so when another preset is active and
/// the monitor offers Custom, the preset is switched first. The worker's write
/// queue already writes `0x14` before `0x16`–`0x1A`.
pub fn gain_commands(card: &Card, code: VcpCode, value: u16) -> Vec<Command> {
    let mut commands = Vec::with_capacity(2);
    if card.preset != Some(vcp::PRESET_USER_1) && offers_user(card) {
        commands.push(Command::SetVcp {
            id: card.id.clone(),
            code: vcp::COLOR_PRESET,
            value: vcp::PRESET_USER_1,
        });
    }
    commands.push(Command::SetVcp {
        id: card.id.clone(),
        code,
        value,
    });
    commands
}

fn offers_user(card: &Card) -> bool {
    card.presets
        .iter()
        .any(|preset| preset.value == vcp::PRESET_USER_1)
}

/// Update a card from a value the worker reported.
///
/// Values for controls the card doesn't show are ignored, so a stale event
/// can't add a control the monitor doesn't support.
pub fn apply(card: &mut Card, code: VcpCode, value: VcpValue) {
    match code {
        vcp::BRIGHTNESS => card.brightness = Some(value),
        vcp::CONTRAST => card.contrast = Some(value),
        vcp::COLOR_PRESET => {
            card.preset = Some(value.current);
            card.gains_enabled = value.current == vcp::PRESET_USER_1;
        }
        vcp::RED_GAIN => set_gain(card, 0, value),
        vcp::GREEN_GAIN => set_gain(card, 1, value),
        vcp::BLUE_GAIN => set_gain(card, 2, value),
        vcp::INPUT_SOURCE => card.input = Some(value.current),
        _ => {
            if let Some(control) = card
                .picture_controls
                .iter_mut()
                .find(|control| control.covers(code))
            {
                control.current = value.current;
            }
        }
    }
}

/// Replace one channel of the gains, when the card has all three.
fn set_gain(card: &mut Card, channel: usize, value: VcpValue) {
    let Some(gains) = &mut card.gains else {
        return;
    };
    if let Some(slot) = gains.get_mut(channel) {
        *slot = value;
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::error::Error as StdError;

    use super::*;
    use crate::monitors::Backend;
    use crate::monitors::caps;
    use crate::monitors::fake::{FakeBackend, FakeMonitor};
    use crate::monitors::vendor::{PictureControl, PictureKind, PictureValue};

    type TestResult<T = ()> = std::result::Result<T, Box<dyn StdError + Send + Sync>>;

    /// The values the worker reads for a card.
    const CARD_CODES: [VcpCode; 6] = [
        vcp::CONTRAST,
        vcp::COLOR_PRESET,
        vcp::RED_GAIN,
        vcp::GREEN_GAIN,
        vcp::BLUE_GAIN,
        vcp::INPUT_SOURCE,
    ];

    /// Read a monitor from the fake backend the way the worker's refresh does.
    fn read_state(backend: &mut FakeBackend, id: &MonitorId) -> TestResult<MonitorState> {
        let info = backend
            .enumerate()?
            .into_iter()
            .find(|monitor| &monitor.id == id)
            .ok_or("the fake monitor is missing")?;
        let brightness = backend.get_brightness(id).ok();
        let caps_text = backend.capabilities(id)?;
        let caps = caps_text.as_deref().and_then(|text| caps::parse(text).ok());
        let mut values = BTreeMap::new();
        if let Some(caps) = &caps {
            for code in CARD_CODES {
                if !caps.supports(code) {
                    continue;
                }
                if let Ok(value) = backend.get_vcp(id, code) {
                    values.insert(code, value);
                }
            }
        }
        Ok(MonitorState {
            info,
            brightness,
            caps_text,
            caps,
            values,
            value_maps: BTreeMap::new(),
            picture_controls: Vec::new(),
            note: String::new(),
            connection: crate::monitors::connection::ConnectionInfo::direct(),
            quirk: None,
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

    fn value(current: u16, max: u16) -> VcpValue {
        VcpValue { current, max }
    }

    #[test]
    fn msi_card_has_brightness_contrast_presets_and_gains() -> TestResult {
        let state = msi_state()?;

        let card = card(&state);

        assert_eq!(card.id, state.info.id);
        assert_eq!(card.name, "MSI PRO MP251");
        assert_eq!(card.badge, "Fake");
        assert_eq!(card.brightness, Some(value(50, 100)));
        assert_eq!(card.contrast, Some(value(70, 100)));
        assert_eq!(
            card.presets
                .iter()
                .map(|preset| preset.value)
                .collect::<Vec<_>>(),
            [0x04, 0x05, 0x08, 0x0B]
        );
        assert_eq!(
            card.presets
                .iter()
                .map(|preset| preset.label.as_str())
                .collect::<Vec<_>>(),
            ["Warm", "Normal", "Cool", "Custom"]
        );
        assert_eq!(
            card.presets
                .iter()
                .map(|preset| preset.detail.as_str())
                .collect::<Vec<_>>(),
            ["5000K", "6500K", "9300K", "R/G/B"]
        );
        assert_eq!(card.preset, Some(0x05));
        assert_eq!(
            card.gains,
            Some([value(50, 100), value(50, 100), value(50, 100)])
        );
        assert!(!card.gains_enabled);
        assert_eq!(
            card.inputs,
            [
                InputSource {
                    value: 0x01,
                    name: "VGA-1".into(),
                },
                InputSource {
                    value: 0x11,
                    name: "HDMI-1".into(),
                },
            ]
        );
        assert_eq!(card.input, Some(0x11));
        assert!(card.can_power_off);
        Ok(())
    }

    #[test]
    fn laptop_card_has_brightness_only() -> TestResult {
        let state = laptop_state()?;

        let mut card = card(&state);

        assert_eq!(card.brightness, Some(value(80, 100)));
        assert_eq!(card.contrast, None);
        assert!(card.presets.is_empty());
        assert_eq!(card.preset, None);
        assert_eq!(card.gains, None);
        assert!(!card.gains_enabled);
        assert!(card.inputs.is_empty());
        assert_eq!(card.input, None);
        assert!(!card.can_power_off);

        // A gain event can't add controls the laptop doesn't have.
        apply(&mut card, vcp::RED_GAIN, value(10, 100));
        assert_eq!(card.gains, None);
        Ok(())
    }

    #[test]
    fn gain_commands_switch_to_user_first() -> TestResult {
        let state = msi_state()?;
        let card = card(&state);
        assert_eq!(card.preset, Some(0x05));

        let commands = gain_commands(&card, vcp::RED_GAIN, 60);

        assert_eq!(
            commands,
            vec![
                Command::SetVcp {
                    id: card.id.clone(),
                    code: vcp::COLOR_PRESET,
                    value: vcp::PRESET_USER_1,
                },
                Command::SetVcp {
                    id: card.id.clone(),
                    code: vcp::RED_GAIN,
                    value: 60,
                },
            ]
        );
        Ok(())
    }

    #[test]
    fn gain_commands_do_not_switch_when_already_user() -> TestResult {
        let state = msi_state()?;
        let mut card = card(&state);
        apply(
            &mut card,
            vcp::COLOR_PRESET,
            value(vcp::PRESET_USER_1, 0x0B),
        );
        assert!(card.gains_enabled);

        let commands = gain_commands(&card, vcp::BLUE_GAIN, 40);

        assert_eq!(
            commands,
            vec![Command::SetVcp {
                id: card.id.clone(),
                code: vcp::BLUE_GAIN,
                value: 40,
            }]
        );
        Ok(())
    }

    #[test]
    fn gain_commands_do_not_switch_when_user_is_not_offered() -> TestResult {
        let state = laptop_state()?;
        let card = card(&state);

        let commands = gain_commands(&card, vcp::RED_GAIN, 10);

        assert_eq!(
            commands,
            vec![Command::SetVcp {
                id: card.id.clone(),
                code: vcp::RED_GAIN,
                value: 10,
            }]
        );
        Ok(())
    }

    #[test]
    fn apply_of_user_preset_enables_gains() -> TestResult {
        let state = msi_state()?;
        let mut card = card(&state);
        assert!(!card.gains_enabled);

        apply(
            &mut card,
            vcp::COLOR_PRESET,
            value(vcp::PRESET_USER_1, 0x0B),
        );
        assert_eq!(card.preset, Some(vcp::PRESET_USER_1));
        assert!(card.gains_enabled);

        apply(&mut card, vcp::COLOR_PRESET, value(0x05, 0x0B));
        assert_eq!(card.preset, Some(0x05));
        assert!(!card.gains_enabled);
        Ok(())
    }

    #[test]
    fn apply_updates_the_card_controls() -> TestResult {
        let state = msi_state()?;
        let mut card = card(&state);

        apply(&mut card, vcp::BRIGHTNESS, value(35, 100));
        apply(&mut card, vcp::CONTRAST, value(80, 100));
        apply(&mut card, vcp::GREEN_GAIN, value(65, 100));
        apply(&mut card, vcp::INPUT_SOURCE, value(0x01, 0x11));

        assert_eq!(card.brightness, Some(value(35, 100)));
        assert_eq!(card.contrast, Some(value(80, 100)));
        assert_eq!(
            card.gains,
            Some([value(50, 100), value(65, 100), value(50, 100)])
        );
        assert_eq!(card.input, Some(0x01));
        Ok(())
    }

    #[test]
    fn preset_labels_follow_the_mccs_values() {
        assert_eq!(preset_label(0x01), "sRGB");
        assert_eq!(preset_label(0x04), "Warm");
        assert_eq!(preset_label(0x05), "Normal");
        assert_eq!(preset_label(0x06), "Neutral");
        assert_eq!(preset_label(0x08), "Cool");
        assert_eq!(preset_label(0x0B), "Custom");
        assert_eq!(preset_label(0x0E), "Preset 0x0E");
    }

    #[test]
    fn card_carries_picture_controls_and_apply_tracks_them() -> TestResult {
        let mut state = msi_state()?;
        state.picture_controls = vec![PictureControl {
            code: vcp::DISPLAY_MODE,
            label: "Display mode".into(),
            kind: PictureKind::List(vec![
                PictureValue {
                    value: 0x01,
                    label: "Productivity".into(),
                },
                PictureValue {
                    value: 0x05,
                    label: "Games".into(),
                },
            ]),
            current: 0x01,
        }];

        let mut card = card(&state);

        assert_eq!(card.picture_controls, state.picture_controls);
        assert_eq!(
            card.picture_controls
                .first()
                .map(|control| control.current_label()),
            Some("Productivity".to_owned())
        );

        apply(&mut card, vcp::DISPLAY_MODE, value(0x05, 0x0F));
        assert_eq!(
            card.picture_controls
                .first()
                .map(|control| control.current_label()),
            Some("Games".to_owned())
        );

        // A code the card doesn't show can't add or change a control.
        apply(&mut card, vcp::GAMMA, value(2, 5));
        assert_eq!(card.picture_controls.len(), 1);
        Ok(())
    }

    #[test]
    fn apply_updates_combined_black_level_from_any_channel() -> TestResult {
        let mut state = msi_state()?;
        state.picture_controls = vec![PictureControl {
            code: vcp::RED_BLACK_LEVEL,
            label: "Black level".into(),
            kind: PictureKind::Range { min: 0, max: 100 },
            current: 50,
        }];
        let mut card = card(&state);

        apply(&mut card, vcp::GREEN_BLACK_LEVEL, value(70, 100));

        assert_eq!(card.picture_controls[0].current, 70);
        Ok(())
    }

    #[test]
    fn preset_details_follow_the_mccs_values() {
        assert_eq!(preset_detail(0x01), "standard");
        assert_eq!(preset_detail(0x04), "5000K");
        assert_eq!(preset_detail(0x05), "6500K");
        assert_eq!(preset_detail(0x06), "7500K");
        assert_eq!(preset_detail(0x08), "9300K");
        assert_eq!(preset_detail(0x0B), "R/G/B");
        assert_eq!(preset_detail(0x0E), "");
    }

    #[test]
    fn hdr_slider_shows_only_with_hdr_on_and_writable() -> TestResult {
        let mut state = msi_state()?;

        // No HDR: no slider and no settings link.
        let plain = card(&state);
        assert!(!plain.hdr_section_visible());
        assert!(!plain.hdr_slider_visible());
        assert!(!plain.hdr_settings_link_visible());

        // HDR on and writable: slider only.
        state.hdr = HdrState {
            supported: true,
            enabled: true,
            sdr_level: Some(50),
            writable: true,
        };
        let writable = card(&state);
        assert!(writable.hdr_section_visible());
        assert!(writable.hdr_slider_visible());
        assert!(!writable.hdr_settings_link_visible());
        assert_eq!(writable.hdr.sdr_level, Some(50));
        assert!(writable.hdr.writable);

        // HDR on but Windows refuses writes: no slider, just the note and link.
        state.hdr.writable = false;
        let read_only = card(&state);
        assert!(read_only.hdr_section_visible());
        assert!(!read_only.hdr_slider_visible());
        assert!(read_only.hdr_settings_link_visible());
        assert!(!read_only.hdr.writable);
        assert_eq!(read_only.hdr.sdr_level, Some(50));
        Ok(())
    }

    #[test]
    fn hdr_controls_are_hidden_on_built_in_laptop_panels() -> TestResult {
        let hdr = HdrState {
            supported: true,
            enabled: true,
            sdr_level: Some(50),
            writable: true,
        };

        // A laptop backend never shows the SDR slider or read-only note.
        let mut laptop = laptop_state()?;
        laptop.info.kind = BackendKind::Laptop;
        laptop.hdr = hdr;
        let card_value = card(&laptop);
        assert!(card_value.internal);
        assert!(!card_value.hdr_section_visible());
        assert!(!card_value.hdr_slider_visible());
        assert!(!card_value.hdr_settings_link_visible());

        // An internal connection is treated the same even if the backend says
        // otherwise.
        let mut internal = msi_state()?;
        internal.connection.connection = Connection::Internal;
        internal.hdr = HdrState {
            writable: false,
            ..hdr
        };
        let card_value = card(&internal);
        assert!(card_value.internal);
        assert!(!card_value.hdr_section_visible());
        assert!(!card_value.hdr_slider_visible());
        assert!(!card_value.hdr_settings_link_visible());
        Ok(())
    }
}
