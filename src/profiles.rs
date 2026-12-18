//! Named profiles: saved monitor values that can be applied again later.
//!
//! A profile stores the values the worker last reported for each monitor,
//! keyed by [`MonitorId`] text. Applying a profile only writes values that are
//! safe and supported: brightness through [`Command::SetBrightness`], contrast,
//! colour preset, RGB gains and present picture controls only when the monitor
//! lists them in its capabilities, with picture controls applied after colour
//! settings. A monitor that is not connected now is skipped.
//!
//! This module is logic and storage only. The flyout and tray UI that saves and
//! applies profiles lives in [`crate::app`] and [`crate::tray`].

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::config::MonitorValues;
use crate::monitors::vendor::{self, PictureControl};
use crate::monitors::{MonitorId, VcpCode, VcpValue, vcp};
use crate::worker::{Command, MonitorState};

/// Longest allowed profile name, in characters.
pub const MAX_NAME_LEN: usize = 40;

/// Maximum used when a monitor didn't report one.
const FALLBACK_MAX: u16 = 100;

/// A named set of monitor values the user saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    /// Name shown to the user. Unique, ignoring case.
    pub name: String,
    /// Whether contrast, colour preset and the RGB gains were saved too.
    #[serde(default)]
    pub include_colour: bool,
    /// Saved values, keyed by [`MonitorId`] text like `Config::monitors`.
    #[serde(default)]
    pub monitors: BTreeMap<String, MonitorValues>,
}

/// Why a profile name can't be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameError {
    /// The name is empty after trimming.
    Empty,
    /// The name is longer than [`MAX_NAME_LEN`] characters.
    TooLong,
    /// Another profile already uses this name, ignoring case.
    Duplicate,
    /// No profile with this name exists.
    NotFound,
}

impl fmt::Display for NameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("a profile name can't be empty"),
            Self::TooLong => {
                write!(
                    f,
                    "a profile name can't be longer than {MAX_NAME_LEN} characters"
                )
            }
            Self::Duplicate => f.write_str("a profile with this name already exists"),
            Self::NotFound => f.write_str("profile not found"),
        }
    }
}

impl std::error::Error for NameError {}

/// Build a profile from the worker's current monitor states.
///
/// Brightness is always saved when the monitor reports it. Colour values and
/// the monitor's present picture controls are saved only when `include_colour`
/// is set; values the monitor didn't report stay `None`.
pub fn capture(
    name: impl Into<String>,
    include_colour: bool,
    monitors: &[MonitorState],
) -> Profile {
    let monitors = monitors
        .iter()
        .map(|state| {
            let mut values = MonitorValues {
                brightness: state.brightness.map(|value| value.current),
                ..MonitorValues::default()
            };
            if include_colour {
                values.contrast = current(&state.values, vcp::CONTRAST);
                values.preset = current(&state.values, vcp::COLOR_PRESET);
                values.red = current(&state.values, vcp::RED_GAIN);
                values.green = current(&state.values, vcp::GREEN_GAIN);
                values.blue = current(&state.values, vcp::BLUE_GAIN);
                for control in present_picture_controls(state) {
                    for code in control.codes() {
                        let value = state
                            .values
                            .get(&code)
                            .map(|value| value.current)
                            .unwrap_or(control.current);
                        values.picture_controls.insert(code.to_string(), value);
                    }
                }
            }
            (state.info.id.0.clone(), values)
        })
        .collect();
    Profile {
        name: name.into(),
        include_colour,
        monitors,
    }
}

/// The picture controls a monitor state currently offers.
fn present_picture_controls(state: &MonitorState) -> Vec<PictureControl> {
    vendor::state_picture_controls(state)
}

fn current(values: &BTreeMap<VcpCode, VcpValue>, code: VcpCode) -> Option<u16> {
    values.get(&code).map(|value| value.current)
}

/// The writes that apply `profile` to the monitors connected now.
///
/// Monitors saved in the profile that are not connected are skipped, as are
/// connected monitors that the profile doesn't contain. Brightness is written
/// first, then the colour settings in the order preset, contrast and RGB gains,
/// and finally the present picture controls. Gains are only written when the
/// saved preset is User ([`vcp::PRESET_USER_1`]), because they have no effect
/// in another preset. Picture list controls only accept listed values and
/// continuous controls are clamped to their maximum.
pub fn commands(profile: &Profile, monitors: &[MonitorState]) -> Vec<Command> {
    let mut commands = Vec::new();

    for state in monitors {
        let Some(saved) = profile.monitors.get(&state.info.id.0) else {
            continue;
        };
        let id = state.info.id.clone();

        if let Some(value) = saved.brightness {
            let max = max_for(state, vcp::BRIGHTNESS);
            commands.push(Command::SetBrightness {
                id: id.clone(),
                value: value.min(max),
            });
        }

        if !profile.include_colour {
            continue;
        }

        // Gains only work in User mode. Without a saved User preset the
        // preset alone defines the colour, so the gains are not applied.
        let apply_gains = saved.preset == Some(vcp::PRESET_USER_1);

        if let Some(value) = saved.preset {
            push_vcp(&mut commands, state, &id, vcp::COLOR_PRESET, value);
        }
        if let Some(value) = saved.contrast {
            push_vcp(&mut commands, state, &id, vcp::CONTRAST, value);
        }
        if apply_gains {
            for (code, value) in [
                (vcp::RED_GAIN, saved.red),
                (vcp::GREEN_GAIN, saved.green),
                (vcp::BLUE_GAIN, saved.blue),
            ] {
                if let Some(value) = value {
                    push_vcp(&mut commands, state, &id, code, value);
                }
            }
        }

        // Picture controls are applied after the colour settings.
        let controls = present_picture_controls(state);
        for (code_text, value) in &saved.picture_controls {
            let Some(code) = vendor::parse_code_key(code_text) else {
                continue;
            };
            let Some(control) = controls.iter().find(|control| control.covers(code)) else {
                continue;
            };
            let Ok(value) = vendor::checked_write(control, *value) else {
                continue;
            };
            commands.push(Command::SetVcp {
                id: id.clone(),
                code,
                value,
            });
        }
    }

    commands
}

/// Queue one colour write, but only when the monitor lists the code.
fn push_vcp(
    commands: &mut Vec<Command>,
    state: &MonitorState,
    id: &MonitorId,
    code: VcpCode,
    value: u16,
) {
    let Some(caps) = state.caps.as_ref() else {
        return;
    };
    if !caps.supports(code) {
        return;
    }
    let max = max_for(state, code);
    commands.push(Command::SetVcp {
        id: id.clone(),
        code,
        value: value.min(max),
    });
}

/// The monitor's maximum for a code, or [`FALLBACK_MAX`] when it didn't report one.
fn max_for(state: &MonitorState, code: VcpCode) -> u16 {
    let value = if code == vcp::BRIGHTNESS {
        state.brightness
    } else {
        state.values.get(&code).copied()
    };
    value.map_or(FALLBACK_MAX, |value| value.max)
}

/// The profile with this name, ignoring surrounding space and case.
pub fn find<'a>(profiles: &'a [Profile], name: &str) -> Option<&'a Profile> {
    profiles
        .iter()
        .find(|profile| same_name(&profile.name, name))
}

/// The profile after `active` in list order, wrapping around.
///
/// The first profile is returned when nothing is active or the active name is
/// unknown. An empty list has no next profile.
pub fn next<'a>(profiles: &'a [Profile], active: Option<&str>) -> Option<&'a Profile> {
    let first = profiles.first()?;
    let Some(active) = active else {
        return Some(first);
    };
    match profiles
        .iter()
        .position(|profile| same_name(&profile.name, active))
    {
        Some(index) => profiles.get((index + 1) % profiles.len()),
        None => Some(first),
    }
}

/// Check a new profile name and return it trimmed.
///
/// A name must be 1 to [`MAX_NAME_LEN`] characters and unique among `existing`,
/// ignoring case. Saving over an existing name is the UI's choice, so use
/// [`upsert`] once the user has confirmed an overwrite.
pub fn validate_name(name: &str, existing: &[Profile]) -> Result<String, NameError> {
    validate_name_except(name, existing, None)
}

/// Like [`validate_name`], but allows the profile at `except` to keep its name.
fn validate_name_except(
    name: &str,
    existing: &[Profile],
    except: Option<usize>,
) -> Result<String, NameError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(NameError::Empty);
    }
    if name.chars().count() > MAX_NAME_LEN {
        return Err(NameError::TooLong);
    }
    let duplicate = existing
        .iter()
        .enumerate()
        .any(|(index, profile)| Some(index) != except && same_name(&profile.name, name));
    if duplicate {
        return Err(NameError::Duplicate);
    }
    Ok(name.to_owned())
}

/// Add `profile`, or replace the profile with the same name ignoring case.
pub fn upsert(profiles: &mut Vec<Profile>, profile: Profile) {
    match profiles
        .iter()
        .position(|existing| same_name(&existing.name, &profile.name))
    {
        Some(index) => profiles[index] = profile,
        None => profiles.push(profile),
    }
}

/// Rename a profile, keeping its place in the list.
pub fn rename(profiles: &mut [Profile], old_name: &str, new_name: &str) -> Result<(), NameError> {
    let Some(index) = profiles
        .iter()
        .position(|profile| same_name(&profile.name, old_name))
    else {
        return Err(NameError::NotFound);
    };
    rename_at(profiles, index, new_name)
}

/// Rename the profile at `index`, keeping its place in the list.
pub fn rename_at(profiles: &mut [Profile], index: usize, new_name: &str) -> Result<(), NameError> {
    if index >= profiles.len() {
        return Err(NameError::NotFound);
    }
    let new_name = validate_name_except(new_name, profiles, Some(index))?;
    profiles[index].name = new_name;
    Ok(())
}

/// Remove the profile with this name, ignoring case.
///
/// Returns whether a profile was removed.
pub fn remove(profiles: &mut Vec<Profile>, name: &str) -> bool {
    let Some(index) = profiles
        .iter()
        .position(|profile| same_name(&profile.name, name))
    else {
        return false;
    };
    remove_at(profiles, index).is_some()
}

/// Remove and return the profile at `index`.
pub fn remove_at(profiles: &mut Vec<Profile>, index: usize) -> Option<Profile> {
    (index < profiles.len()).then(|| profiles.remove(index))
}

/// Move the profile at `index` one place up (`delta` below zero) or down
/// (`delta` above zero).
///
/// Returns its new index, or `None` when the index is gone or already at the
/// end it would move to. The order is the order the next-profile hotkey uses.
pub fn move_profile(profiles: &mut [Profile], index: usize, delta: i32) -> Option<usize> {
    if index >= profiles.len() {
        return None;
    }
    let target = if delta < 0 {
        index.checked_sub(1)?
    } else if delta > 0 {
        let next = index.checked_add(1)?;
        (next < profiles.len()).then_some(next)?
    } else {
        return Some(index);
    };
    profiles.swap(index, target);
    Some(target)
}

/// Whether two profile names are the same, ignoring surrounding space and case.
fn same_name(left: &str, right: &str) -> bool {
    left.trim().to_lowercase() == right.trim().to_lowercase()
}

#[cfg(test)]
mod tests {
    use std::error::Error as StdError;

    use super::*;
    use crate::monitors::vendor::{PictureControl, PictureKind, PictureValue};
    use crate::monitors::{
        caps::{self, Capabilities},
        fake::{FakeMonitor, MSI_MP251_CAPS},
    };

    type TestResult = std::result::Result<(), Box<dyn StdError>>;

    fn msi_id() -> MonitorId {
        FakeMonitor::msi_mp251().info.id
    }

    fn laptop_id() -> MonitorId {
        FakeMonitor::laptop_panel().info.id
    }

    fn value(current: u16, max: u16) -> VcpValue {
        VcpValue { current, max }
    }

    fn msi_caps() -> Capabilities {
        match caps::parse(MSI_MP251_CAPS) {
            Ok(caps) => caps,
            Err(error) => panic!("the MSI capabilities fixture should parse: {error}"),
        }
    }

    fn msi_state() -> MonitorState {
        MonitorState {
            info: FakeMonitor::msi_mp251().info,
            brightness: Some(value(50, 100)),
            caps_text: Some(crate::monitors::fake::MSI_MP251_CAPS.into()),
            caps: Some(msi_caps()),
            values: BTreeMap::from([
                (vcp::CONTRAST, value(70, 100)),
                (vcp::COLOR_PRESET, value(0x05, 0x0B)),
                (vcp::RED_GAIN, value(50, 100)),
                (vcp::GREEN_GAIN, value(50, 100)),
                (vcp::BLUE_GAIN, value(50, 100)),
            ]),
            value_maps: BTreeMap::new(),
            picture_controls: Vec::new(),
            note: String::new(),
            connection: crate::monitors::connection::ConnectionInfo::direct(),
            quirk: None,
            probe: None,
            software_brightness: false,
            hdr: Default::default(),
        }
    }

    fn laptop_state() -> MonitorState {
        MonitorState {
            info: FakeMonitor::laptop_panel().info,
            brightness: Some(value(80, 100)),
            caps_text: None,
            caps: None,
            values: BTreeMap::new(),
            value_maps: BTreeMap::new(),
            picture_controls: Vec::new(),
            note: String::new(),
            connection: crate::monitors::connection::ConnectionInfo::direct(),
            quirk: None,
            probe: None,
            software_brightness: false,
            hdr: Default::default(),
        }
    }

    fn profile(name: &str, include_colour: bool, values: MonitorValues) -> Profile {
        Profile {
            name: name.into(),
            include_colour,
            monitors: BTreeMap::from([(msi_id().0, values)]),
        }
    }

    #[test]
    fn capture_without_colour_keeps_only_brightness() -> TestResult {
        let profile = capture("Evening", false, &[msi_state(), laptop_state()]);

        assert_eq!(profile.name, "Evening");
        assert!(!profile.include_colour);
        assert_eq!(profile.monitors.len(), 2);

        let msi = profile
            .monitors
            .get(&msi_id().0)
            .ok_or("the MSI values are missing")?;
        assert_eq!(
            msi,
            &MonitorValues {
                brightness: Some(50),
                ..MonitorValues::default()
            }
        );

        let laptop = profile
            .monitors
            .get(&laptop_id().0)
            .ok_or("the laptop values are missing")?;
        assert_eq!(
            laptop,
            &MonitorValues {
                brightness: Some(80),
                ..MonitorValues::default()
            }
        );
        Ok(())
    }

    #[test]
    fn capture_with_colour_keeps_the_reported_values() -> TestResult {
        let profile = capture("Colour", true, &[msi_state(), laptop_state()]);

        assert!(profile.include_colour);
        let msi = profile
            .monitors
            .get(&msi_id().0)
            .ok_or("the MSI values are missing")?;
        assert_eq!(
            msi,
            &MonitorValues {
                brightness: Some(50),
                contrast: Some(70),
                preset: Some(0x05),
                red: Some(50),
                green: Some(50),
                blue: Some(50),
                ..MonitorValues::default()
            }
        );

        // The laptop reports no colour controls, so only brightness is saved.
        let laptop = profile
            .monitors
            .get(&laptop_id().0)
            .ok_or("the laptop values are missing")?;
        assert_eq!(
            laptop,
            &MonitorValues {
                brightness: Some(80),
                ..MonitorValues::default()
            }
        );
        Ok(())
    }

    #[test]
    fn capture_leaves_values_the_monitor_did_not_report_out() -> TestResult {
        let mut state = msi_state();
        state.brightness = None;
        state.values.remove(&vcp::CONTRAST);
        state.values.remove(&vcp::BLUE_GAIN);

        let profile = capture("Sparse", true, &[state]);

        let values = profile
            .monitors
            .get(&msi_id().0)
            .ok_or("the MSI values are missing")?;
        assert_eq!(values.brightness, None);
        assert_eq!(values.contrast, None);
        assert_eq!(values.preset, Some(0x05));
        assert_eq!(values.red, Some(50));
        assert_eq!(values.green, Some(50));
        assert_eq!(values.blue, None);
        Ok(())
    }

    fn picture_state() -> MonitorState {
        let mut state = msi_state();
        let mut caps = msi_caps();
        for code in [vcp::DISPLAY_MODE, vcp::SHARPNESS, vcp::GAMMA] {
            caps.vcp.insert(code, Vec::new());
        }
        caps.vcp.insert(vcp::DISPLAY_MODE, vec![0x01, 0x03, 0x05]);
        state.caps = Some(caps);
        state.values.insert(vcp::DISPLAY_MODE, value(0x05, 0x0F));
        state.values.insert(vcp::SHARPNESS, value(60, 100));
        state.values.insert(vcp::GAMMA, value(2, 5));
        state.picture_controls = vec![
            PictureControl {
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
                    PictureValue {
                        value: 0x05,
                        label: "Games".into(),
                    },
                ]),
                current: 0x05,
            },
            PictureControl {
                code: vcp::SHARPNESS,
                label: "Sharpness".into(),
                kind: PictureKind::Range { min: 0, max: 100 },
                current: 60,
            },
            PictureControl {
                code: vcp::GAMMA,
                label: "Gamma".into(),
                kind: PictureKind::Range { min: 0, max: 5 },
                current: 2,
            },
        ];
        state
    }

    #[test]
    fn capture_with_colour_saves_present_picture_controls() -> TestResult {
        let state = picture_state();
        let profile = capture("Pictures", true, std::slice::from_ref(&state));

        let values = profile
            .monitors
            .get(&msi_id().0)
            .ok_or("the MSI values are missing")?;
        assert_eq!(
            values.picture_controls,
            BTreeMap::from([
                ("0x72".to_owned(), 2),
                ("0x87".to_owned(), 60),
                ("0xDC".to_owned(), 0x05),
            ])
        );

        let without_colour = capture("Brightness only", false, &[state]);
        let values = without_colour
            .monitors
            .get(&msi_id().0)
            .ok_or("the MSI values are missing")?;
        assert!(values.picture_controls.is_empty());
        Ok(())
    }

    #[test]
    fn commands_apply_picture_controls_after_colour_and_check_values() -> TestResult {
        let state = picture_state();
        let profile = profile(
            "Picture profile",
            true,
            MonitorValues {
                brightness: Some(40),
                contrast: Some(60),
                preset: Some(0x05),
                picture_controls: BTreeMap::from([
                    ("0x72".to_owned(), 9),
                    ("0x87".to_owned(), 500),
                    ("0xDC".to_owned(), 0x03),
                    ("0xE3".to_owned(), 1),
                ]),
                ..MonitorValues::default()
            },
        );
        let id = msi_id();

        assert_eq!(
            commands(&profile, &[state]),
            vec![
                Command::SetBrightness {
                    id: id.clone(),
                    value: 40,
                },
                Command::SetVcp {
                    id: id.clone(),
                    code: vcp::COLOR_PRESET,
                    value: 0x05,
                },
                Command::SetVcp {
                    id: id.clone(),
                    code: vcp::CONTRAST,
                    value: 60,
                },
                // Gamma is clamped to its max 5.
                Command::SetVcp {
                    id: id.clone(),
                    code: vcp::GAMMA,
                    value: 5,
                },
                // Sharpness is clamped to its max 100.
                Command::SetVcp {
                    id: id.clone(),
                    code: vcp::SHARPNESS,
                    value: 100,
                },
                Command::SetVcp {
                    id: id.clone(),
                    code: vcp::DISPLAY_MODE,
                    value: 0x03,
                },
                // 0xE3 is not present on this monitor, so it is skipped.
            ]
        );
        Ok(())
    }

    #[test]
    fn commands_refuse_unlisted_picture_list_values() -> TestResult {
        let state = picture_state();
        let profile = profile(
            "Unlisted",
            true,
            MonitorValues {
                picture_controls: BTreeMap::from([("0xDC".to_owned(), 0x02)]),
                ..MonitorValues::default()
            },
        );

        assert!(commands(&profile, &[state]).is_empty());
        Ok(())
    }

    #[test]
    fn capture_and_apply_new_picture_controls_with_colour() -> TestResult {
        let caps_text = "vcp(0C 6C 6E 70 86(01 02) 8A 90 DB(01 02) DC(01 03))";
        let caps = caps::parse(caps_text)?;
        let probe_codes = [
            vcp::COLOR_TEMPERATURE,
            vcp::RED_BLACK_LEVEL,
            vcp::GREEN_BLACK_LEVEL,
            vcp::BLUE_BLACK_LEVEL,
            vcp::SCALING,
            vcp::SATURATION,
            vcp::HUE,
            vcp::IMAGE_MODE,
            vcp::DISPLAY_MODE,
        ];
        let probe = crate::monitors::probe::ProbeResult {
            working: probe_codes.into_iter().collect(),
            probed_at: 1,
            version: crate::monitors::probe::PROBE_VERSION,
        };
        let values = BTreeMap::from([
            (vcp::COLOR_TEMPERATURE, value(6500, 9300)),
            (vcp::RED_BLACK_LEVEL, value(40, 100)),
            (vcp::GREEN_BLACK_LEVEL, value(42, 100)),
            (vcp::BLUE_BLACK_LEVEL, value(44, 100)),
            (vcp::SCALING, value(1, 5)),
            (vcp::SATURATION, value(55, 100)),
            (vcp::HUE, value(45, 100)),
            (vcp::IMAGE_MODE, value(1, 2)),
            (vcp::DISPLAY_MODE, value(3, 15)),
        ]);
        let mut state = msi_state();
        state.caps = Some(caps.clone());
        state.values = values.clone();
        state.quirk = None;
        state.probe = Some(probe.clone());
        state.picture_controls =
            vendor::controls_from_parts(&caps, None, &BTreeMap::new(), Some(&probe), &values);
        assert_eq!(state.picture_controls.len(), 7);

        let mut captured = capture("New pictures", true, std::slice::from_ref(&state));
        let saved = captured
            .monitors
            .get_mut(&state.info.id.0)
            .ok_or("the saved values are missing")?;
        assert_eq!(
            saved.picture_controls,
            BTreeMap::from([
                ("0x0C".to_owned(), 6500),
                ("0x6C".to_owned(), 40),
                ("0x6E".to_owned(), 42),
                ("0x70".to_owned(), 44),
                ("0x86".to_owned(), 1),
                ("0x8A".to_owned(), 55),
                ("0x90".to_owned(), 45),
                ("0xDB".to_owned(), 1),
                ("0xDC".to_owned(), 3),
            ])
        );

        saved.brightness = Some(40);
        saved.picture_controls.insert("0x0C".to_owned(), 20_000);
        saved.picture_controls.insert("0x6C".to_owned(), 500);
        saved.picture_controls.insert("0x6E".to_owned(), 80);
        saved.picture_controls.insert("0x70".to_owned(), 70);
        saved.picture_controls.insert("0x86".to_owned(), 9);
        saved.picture_controls.insert("0x8A".to_owned(), 500);
        saved.picture_controls.insert("0xDB".to_owned(), 2);
        let id = state.info.id.clone();

        assert_eq!(
            commands(&captured, &[state]),
            vec![
                Command::SetBrightness {
                    id: id.clone(),
                    value: 40,
                },
                Command::SetVcp {
                    id: id.clone(),
                    code: vcp::COLOR_TEMPERATURE,
                    value: 9300,
                },
                Command::SetVcp {
                    id: id.clone(),
                    code: vcp::RED_BLACK_LEVEL,
                    value: 100,
                },
                Command::SetVcp {
                    id: id.clone(),
                    code: vcp::GREEN_BLACK_LEVEL,
                    value: 80,
                },
                Command::SetVcp {
                    id: id.clone(),
                    code: vcp::BLUE_BLACK_LEVEL,
                    value: 70,
                },
                // 0x86 value 9 is not listed by the monitor, so it is skipped.
                Command::SetVcp {
                    id: id.clone(),
                    code: vcp::SATURATION,
                    value: 100,
                },
                Command::SetVcp {
                    id: id.clone(),
                    code: vcp::HUE,
                    value: 45,
                },
                Command::SetVcp {
                    id: id.clone(),
                    code: vcp::IMAGE_MODE,
                    value: 2,
                },
                Command::SetVcp {
                    id,
                    code: vcp::DISPLAY_MODE,
                    value: 3,
                },
            ]
        );
        Ok(())
    }

    #[test]
    fn commands_write_brightness_then_preset_contrast_and_gains() -> TestResult {
        let profile = profile(
            "Gaming",
            true,
            MonitorValues {
                brightness: Some(40),
                contrast: Some(60),
                preset: Some(vcp::PRESET_USER_1),
                red: Some(10),
                green: Some(20),
                blue: Some(30),
                ..MonitorValues::default()
            },
        );
        let id = msi_id();

        assert_eq!(
            commands(&profile, &[msi_state()]),
            vec![
                Command::SetBrightness {
                    id: id.clone(),
                    value: 40,
                },
                Command::SetVcp {
                    id: id.clone(),
                    code: vcp::COLOR_PRESET,
                    value: vcp::PRESET_USER_1,
                },
                Command::SetVcp {
                    id: id.clone(),
                    code: vcp::CONTRAST,
                    value: 60,
                },
                Command::SetVcp {
                    id: id.clone(),
                    code: vcp::RED_GAIN,
                    value: 10,
                },
                Command::SetVcp {
                    id: id.clone(),
                    code: vcp::GREEN_GAIN,
                    value: 20,
                },
                Command::SetVcp {
                    id,
                    code: vcp::BLUE_GAIN,
                    value: 30,
                },
            ]
        );
        Ok(())
    }

    #[test]
    fn commands_drop_gains_when_the_saved_preset_is_not_user() -> TestResult {
        let profile = profile(
            "Native",
            true,
            MonitorValues {
                contrast: Some(60),
                preset: Some(0x05),
                red: Some(10),
                green: Some(20),
                blue: Some(30),
                ..MonitorValues::default()
            },
        );
        let id = msi_id();

        assert_eq!(
            commands(&profile, &[msi_state()]),
            vec![
                Command::SetVcp {
                    id: id.clone(),
                    code: vcp::COLOR_PRESET,
                    value: 0x05,
                },
                Command::SetVcp {
                    id,
                    code: vcp::CONTRAST,
                    value: 60,
                },
            ]
        );
        Ok(())
    }

    #[test]
    fn commands_drop_gains_when_no_preset_was_saved() -> TestResult {
        let profile = profile(
            "Gains only",
            true,
            MonitorValues {
                contrast: Some(60),
                red: Some(10),
                green: Some(20),
                blue: Some(30),
                ..MonitorValues::default()
            },
        );
        let id = msi_id();

        assert_eq!(
            commands(&profile, &[msi_state()]),
            vec![Command::SetVcp {
                id,
                code: vcp::CONTRAST,
                value: 60,
            }]
        );
        Ok(())
    }

    #[test]
    fn commands_for_a_laptop_only_set_brightness() -> TestResult {
        let profile = Profile {
            name: "Laptop".into(),
            include_colour: true,
            monitors: BTreeMap::from([(
                laptop_id().0,
                MonitorValues {
                    brightness: Some(55),
                    contrast: Some(60),
                    preset: Some(vcp::PRESET_USER_1),
                    red: Some(10),
                    green: Some(20),
                    blue: Some(30),
                    ..MonitorValues::default()
                },
            )]),
        };

        assert_eq!(
            commands(&profile, &[laptop_state()]),
            vec![Command::SetBrightness {
                id: laptop_id(),
                value: 55,
            }]
        );
        Ok(())
    }

    #[test]
    fn commands_skip_monitors_that_are_not_connected_or_not_saved() -> TestResult {
        let missing = MonitorId(r"DISPLAY\GONE\FAKE".into());
        let profile = Profile {
            name: "Mixed".into(),
            include_colour: false,
            monitors: BTreeMap::from([
                (
                    msi_id().0,
                    MonitorValues {
                        brightness: Some(40),
                        ..MonitorValues::default()
                    },
                ),
                (
                    missing.0,
                    MonitorValues {
                        brightness: Some(99),
                        ..MonitorValues::default()
                    },
                ),
            ]),
        };

        // The laptop is connected but not in the profile; the missing monitor
        // is in the profile but not connected.
        assert_eq!(
            commands(&profile, &[msi_state(), laptop_state()]),
            vec![Command::SetBrightness {
                id: msi_id(),
                value: 40,
            }]
        );
        Ok(())
    }

    #[test]
    fn commands_only_send_codes_the_monitor_lists() -> TestResult {
        let mut state = msi_state();
        let mut caps = msi_caps();
        caps.vcp.remove(&vcp::CONTRAST);
        caps.vcp.remove(&vcp::BLUE_GAIN);
        state.caps = Some(caps);
        let profile = profile(
            "Limited",
            true,
            MonitorValues {
                contrast: Some(60),
                preset: Some(vcp::PRESET_USER_1),
                red: Some(10),
                green: Some(20),
                blue: Some(30),
                ..MonitorValues::default()
            },
        );
        let id = msi_id();

        assert_eq!(
            commands(&profile, &[state]),
            vec![
                Command::SetVcp {
                    id: id.clone(),
                    code: vcp::COLOR_PRESET,
                    value: vcp::PRESET_USER_1,
                },
                Command::SetVcp {
                    id: id.clone(),
                    code: vcp::RED_GAIN,
                    value: 10,
                },
                Command::SetVcp {
                    id,
                    code: vcp::GREEN_GAIN,
                    value: 20,
                },
            ]
        );
        Ok(())
    }

    #[test]
    fn commands_clamp_values_to_the_monitor_maximum() -> TestResult {
        let mut state = msi_state();
        state.brightness = Some(value(50, 90));
        state.values.insert(vcp::CONTRAST, value(70, 60));
        state.values.insert(vcp::RED_GAIN, value(50, 70));
        state.values.insert(vcp::GREEN_GAIN, value(50, 70));
        state.values.insert(vcp::BLUE_GAIN, value(50, 70));
        let profile = profile(
            "Bright",
            true,
            MonitorValues {
                brightness: Some(500),
                contrast: Some(500),
                preset: Some(vcp::PRESET_USER_1),
                red: Some(500),
                green: Some(500),
                blue: Some(500),
                ..MonitorValues::default()
            },
        );
        let id = msi_id();

        assert_eq!(
            commands(&profile, &[state]),
            vec![
                Command::SetBrightness {
                    id: id.clone(),
                    value: 90
                },
                Command::SetVcp {
                    id: id.clone(),
                    code: vcp::COLOR_PRESET,
                    value: vcp::PRESET_USER_1,
                },
                Command::SetVcp {
                    id: id.clone(),
                    code: vcp::CONTRAST,
                    value: 60,
                },
                Command::SetVcp {
                    id: id.clone(),
                    code: vcp::RED_GAIN,
                    value: 70,
                },
                Command::SetVcp {
                    id: id.clone(),
                    code: vcp::GREEN_GAIN,
                    value: 70,
                },
                Command::SetVcp {
                    id,
                    code: vcp::BLUE_GAIN,
                    value: 70,
                },
            ]
        );
        Ok(())
    }

    #[test]
    fn commands_fall_back_to_a_maximum_of_100() -> TestResult {
        let mut state = msi_state();
        state.brightness = None;
        state.values.remove(&vcp::CONTRAST);
        let profile = profile(
            "Fallback",
            true,
            MonitorValues {
                brightness: Some(500),
                contrast: Some(500),
                ..MonitorValues::default()
            },
        );
        let id = msi_id();

        assert_eq!(
            commands(&profile, &[state]),
            vec![
                Command::SetBrightness {
                    id: id.clone(),
                    value: 100,
                },
                Command::SetVcp {
                    id,
                    code: vcp::CONTRAST,
                    value: 100,
                },
            ]
        );
        Ok(())
    }

    #[test]
    fn commands_never_write_other_codes() {
        let profile = profile(
            "Everything",
            true,
            MonitorValues {
                brightness: Some(40),
                contrast: Some(60),
                preset: Some(vcp::PRESET_USER_1),
                red: Some(10),
                green: Some(20),
                blue: Some(30),
                ..MonitorValues::default()
            },
        );

        let writes = commands(&profile, &[msi_state(), laptop_state()]);
        assert!(!writes.is_empty());
        for command in writes {
            match command {
                Command::SetBrightness { .. } => {}
                Command::SetVcp { code, .. } => assert!(matches!(
                    code,
                    vcp::CONTRAST
                        | vcp::COLOR_PRESET
                        | vcp::RED_GAIN
                        | vcp::GREEN_GAIN
                        | vcp::BLUE_GAIN
                )),
                other => panic!("unexpected command from a profile: {other:?}"),
            }
        }
    }

    #[test]
    fn next_cycles_in_list_order_and_wraps() {
        let profiles = vec![
            profile("Day", false, MonitorValues::default()),
            profile("Evening", false, MonitorValues::default()),
            profile("Night", false, MonitorValues::default()),
        ];

        assert_eq!(
            next(&profiles, None).map(|profile| profile.name.as_str()),
            Some("Day")
        );
        assert_eq!(
            next(&profiles, Some("unknown")).map(|profile| profile.name.as_str()),
            Some("Day")
        );
        assert_eq!(
            next(&profiles, Some("Day")).map(|profile| profile.name.as_str()),
            Some("Evening")
        );
        assert_eq!(
            next(&profiles, Some("evening")).map(|profile| profile.name.as_str()),
            Some("Night")
        );
        assert_eq!(
            next(&profiles, Some("Night")).map(|profile| profile.name.as_str()),
            Some("Day")
        );

        let empty: Vec<Profile> = Vec::new();
        assert!(next(&empty, None).is_none());
    }

    #[test]
    fn validate_name_trims_limits_and_rejects_duplicates() -> TestResult {
        let profiles = vec![profile("Day", false, MonitorValues::default())];

        assert_eq!(validate_name("  Evening  ", &profiles)?, "Evening");
        assert_eq!(
            validate_name(&"x".repeat(MAX_NAME_LEN), &profiles)?,
            "x".repeat(MAX_NAME_LEN)
        );
        assert_eq!(validate_name("   ", &profiles), Err(NameError::Empty));
        assert_eq!(
            validate_name(&"x".repeat(MAX_NAME_LEN + 1), &profiles),
            Err(NameError::TooLong)
        );
        assert_eq!(validate_name("day", &profiles), Err(NameError::Duplicate));
        Ok(())
    }

    #[test]
    fn upsert_replaces_by_name_ignoring_case_or_appends() -> TestResult {
        let mut profiles = vec![profile(
            "Day",
            false,
            MonitorValues {
                brightness: Some(10),
                ..MonitorValues::default()
            },
        )];

        upsert(
            &mut profiles,
            profile(
                "day",
                true,
                MonitorValues {
                    brightness: Some(80),
                    ..MonitorValues::default()
                },
            ),
        );

        assert_eq!(profiles.len(), 1);
        let first = profiles.first().ok_or("the replaced profile is missing")?;
        assert_eq!(first.name, "day");
        assert!(first.include_colour);
        assert_eq!(
            first
                .monitors
                .get(&msi_id().0)
                .and_then(|values| values.brightness),
            Some(80)
        );

        upsert(
            &mut profiles,
            profile("Night", false, MonitorValues::default()),
        );
        assert_eq!(profiles.len(), 2);
        assert_eq!(
            profiles.get(1).map(|profile| profile.name.as_str()),
            Some("Night")
        );
        Ok(())
    }

    #[test]
    fn rename_keeps_the_position_and_checks_the_new_name() -> TestResult {
        let mut profiles = vec![
            profile("Day", false, MonitorValues::default()),
            profile("Night", false, MonitorValues::default()),
        ];

        rename(&mut profiles, "day", "  Evening ")?;
        assert_eq!(
            profiles.first().map(|profile| profile.name.as_str()),
            Some("Evening")
        );

        // Renaming only the case is fine, because it doesn't clash with itself.
        rename(&mut profiles, "evening", "EVENING")?;
        assert_eq!(
            profiles.first().map(|profile| profile.name.as_str()),
            Some("EVENING")
        );

        assert_eq!(
            rename(&mut profiles, "EVENING", "night"),
            Err(NameError::Duplicate)
        );
        assert_eq!(
            rename(&mut profiles, "EVENING", "  "),
            Err(NameError::Empty)
        );
        assert_eq!(
            rename(&mut profiles, "missing", "New"),
            Err(NameError::NotFound)
        );
        assert_eq!(
            profiles.get(1).map(|profile| profile.name.as_str()),
            Some("Night")
        );
        Ok(())
    }

    #[test]
    fn remove_deletes_by_name_ignoring_case() {
        let mut profiles = vec![
            profile("Day", false, MonitorValues::default()),
            profile("Night", false, MonitorValues::default()),
        ];

        assert!(remove(&mut profiles, "night"));
        assert_eq!(profiles.len(), 1);
        assert_eq!(
            profiles.first().map(|profile| profile.name.as_str()),
            Some("Day")
        );
        assert!(!remove(&mut profiles, "night"));
    }

    #[test]
    fn rename_at_keeps_the_position_and_checks_the_name() -> TestResult {
        let mut profiles = vec![
            profile("Day", false, MonitorValues::default()),
            profile("Night", false, MonitorValues::default()),
        ];

        rename_at(&mut profiles, 1, "  Evening ")?;
        assert_eq!(
            profiles
                .iter()
                .map(|profile| profile.name.as_str())
                .collect::<Vec<_>>(),
            ["Day", "Evening"]
        );

        // Only the case changes: it does not clash with itself.
        rename_at(&mut profiles, 1, "EVENING")?;
        assert_eq!(profiles[1].name, "EVENING");

        assert_eq!(
            rename_at(&mut profiles, 1, "day"),
            Err(NameError::Duplicate)
        );
        assert_eq!(rename_at(&mut profiles, 1, "  "), Err(NameError::Empty));
        assert_eq!(rename_at(&mut profiles, 9, "New"), Err(NameError::NotFound));
        assert_eq!(profiles[1].name, "EVENING");
        Ok(())
    }

    #[test]
    fn remove_at_deletes_by_index() {
        let mut profiles = vec![
            profile("Day", false, MonitorValues::default()),
            profile("Night", false, MonitorValues::default()),
        ];

        let removed = remove_at(&mut profiles, 0);
        assert_eq!(removed.map(|profile| profile.name), Some("Day".to_owned()));
        assert_eq!(
            profiles
                .iter()
                .map(|profile| profile.name.as_str())
                .collect::<Vec<_>>(),
            ["Night"]
        );
        assert!(remove_at(&mut profiles, 1).is_none());
    }

    #[test]
    fn move_profile_swaps_neighbours_and_stops_at_the_ends() {
        let mut profiles = vec![
            profile("Day", false, MonitorValues::default()),
            profile("Evening", false, MonitorValues::default()),
            profile("Night", false, MonitorValues::default()),
        ];

        assert_eq!(move_profile(&mut profiles, 0, 1), Some(1));
        assert_eq!(
            profiles
                .iter()
                .map(|profile| profile.name.as_str())
                .collect::<Vec<_>>(),
            ["Evening", "Day", "Night"]
        );

        assert_eq!(move_profile(&mut profiles, 1, -1), Some(0));
        assert_eq!(
            profiles
                .iter()
                .map(|profile| profile.name.as_str())
                .collect::<Vec<_>>(),
            ["Day", "Evening", "Night"]
        );

        assert_eq!(move_profile(&mut profiles, 2, 1), None);
        assert_eq!(move_profile(&mut profiles, 0, -1), None);
        assert_eq!(move_profile(&mut profiles, 9, 1), None);
        assert_eq!(move_profile(&mut profiles, 1, 0), Some(1));

        // The order is what the next-profile hotkey follows.
        assert_eq!(
            next(&profiles, Some("Day")).map(|profile| profile.name.as_str()),
            Some("Evening")
        );
    }
}
