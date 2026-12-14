//! Idle dimming: fade the screens after a while without input.
//!
//! The state machine is pure and tested without hardware. It moves from
//! [`Phase::Active`] to [`Phase::Dimming`] once the configured number of
//! minutes has passed without keyboard or mouse input, then to
//! [`Phase::Dimmed`] when every screen reached the chosen level. Any input, a
//! full-screen app in front or turning the feature off puts the exact levels
//! from before the dim back.
//!
//! Only the two small Windows calls at the bottom of this file touch the
//! system: `GetLastInputInfo` (a timestamp, never the input itself) and the
//! foreground-window check that keeps video and games from being dimmed.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};

use crate::monitors::MonitorId;

/// Shortest wait the user can choose, in minutes.
pub const MIN_MINUTES: u16 = 1;

/// Longest wait the user can choose, in minutes.
pub const MAX_MINUTES: u16 = 60;

/// Highest brightness level, as a percentage.
pub const MAX_LEVEL: u8 = 100;

/// Default wait before dimming, in minutes.
pub const DEFAULT_MINUTES: u16 = 5;

/// Default level to dim to, as a percentage.
pub const DEFAULT_LEVEL: u8 = 10;

/// The `[idle]` table of the settings file.
///
/// `minutes` is the wait of 1-60 minutes and `level` the brightness of 0-100 %.
/// A hand-edited value outside either range is clamped when the file is read,
/// so an old or edited file always gives a usable setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct IdleConfig {
    /// Minutes without input before dimming starts.
    pub minutes: u16,
    /// Brightness level while idle, 0-100.
    pub level: u8,
}

impl Default for IdleConfig {
    fn default() -> Self {
        Self {
            minutes: DEFAULT_MINUTES,
            level: DEFAULT_LEVEL,
        }
    }
}

impl IdleConfig {
    /// Seconds without input before dimming starts.
    pub fn wait_seconds(self) -> u64 {
        u64::from(self.minutes.clamp(MIN_MINUTES, MAX_MINUTES)) * 60
    }

    /// The level to dim to, clamped to 0-100.
    pub fn dim_level(self) -> u8 {
        self.level.min(MAX_LEVEL)
    }

    /// Set the wait, clamped to 1-60 minutes.
    pub fn set_minutes(&mut self, minutes: u16) {
        self.minutes = minutes.clamp(MIN_MINUTES, MAX_MINUTES);
    }

    /// Set the level, clamped to 0-100.
    pub fn set_level(&mut self, level: u8) {
        self.level = level.min(MAX_LEVEL);
    }
}

/// The same fields with serde defaults, so a missing key keeps its default and
/// both values can be clamped before they are stored.
#[derive(Deserialize)]
#[serde(default)]
struct RawIdleConfig {
    minutes: u16,
    level: u16,
}

impl Default for RawIdleConfig {
    fn default() -> Self {
        Self {
            minutes: DEFAULT_MINUTES,
            level: u16::from(DEFAULT_LEVEL),
        }
    }
}

impl<'de> Deserialize<'de> for IdleConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = RawIdleConfig::deserialize(deserializer)?;
        let level = raw.level.min(u16::from(MAX_LEVEL));
        Ok(Self {
            minutes: raw.minutes.clamp(MIN_MINUTES, MAX_MINUTES),
            level: u8::try_from(level).unwrap_or(MAX_LEVEL),
        })
    }
}

/// Where the idle dimming state machine is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Phase {
    /// The screens are at the user's own levels.
    #[default]
    Active,
    /// Fading down towards the idle level.
    Dimming,
    /// Every screen reached the idle level.
    Dimmed,
}

/// What one idle tick tells the app to do.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum IdleAction {
    /// Nothing to change.
    #[default]
    None,
    /// Move every saved screen one step towards `level`.
    Dim {
        /// The idle level from the settings, 0-100.
        level: u8,
    },
    /// Input returned: put these exact 0-100 levels back.
    Restore(Vec<(MonitorId, u8)>),
}

/// The system facts one tick is driven by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdleInput {
    /// Whole seconds since the last keyboard or mouse input.
    pub idle_seconds: u64,
    /// Whether a full-screen app that is not the shell is in front.
    pub fullscreen: bool,
}

/// Active → Dimming → Dimmed → Active, with the levels from before the dim.
///
/// The app calls [`IdleDimming::tick`] about once a second. The state machine
/// never writes to a monitor: it reports what to do and the app sends the
/// values through the worker thread like any other change.
#[derive(Debug, Default)]
pub struct IdleDimming {
    phase: Phase,
    saved: BTreeMap<MonitorId, u8>,
}

impl IdleDimming {
    /// The current phase, for the app and the tests.
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// The levels saved when the dim started, keyed by monitor.
    pub fn saved(&self) -> &BTreeMap<MonitorId, u8> {
        &self.saved
    }

    /// Whether the screens are dimmed or fading down.
    pub fn is_active(&self) -> bool {
        self.phase != Phase::Active
    }

    /// Feed one tick and report what the app should do.
    ///
    /// `levels` is the current 0-100 brightness of every screen that reports
    /// one. A screen that appears while the others are dimmed is saved at its
    /// own level until input returns, so it is never left dimmed by accident.
    pub fn tick(
        &mut self,
        input: IdleInput,
        config: &IdleConfig,
        levels: &[(MonitorId, u8)],
    ) -> IdleAction {
        let wait_seconds = config.wait_seconds();
        let level = config.dim_level();

        if self.phase == Phase::Active {
            if input.fullscreen || input.idle_seconds < wait_seconds || levels.is_empty() {
                return IdleAction::None;
            }
            self.saved = levels
                .iter()
                .map(|(id, level)| (id.clone(), *level))
                .collect();
            self.phase = Phase::Dimming;
            return IdleAction::Dim { level };
        }

        // Input came back, or something that must not be dimmed is in front.
        if input.fullscreen || input.idle_seconds < wait_seconds {
            self.phase = Phase::Active;
            let saved = std::mem::take(&mut self.saved);
            return IdleAction::Restore(saved.into_iter().collect());
        }

        for (id, level) in levels {
            self.saved.entry(id.clone()).or_insert(*level);
        }
        self.phase = if self.all_reached(levels, level) {
            Phase::Dimmed
        } else {
            Phase::Dimming
        };
        IdleAction::Dim { level }
    }

    /// Stop dimming and return the levels from before the dim, exactly once.
    ///
    /// The app calls this when the feature is turned off. An active phase gives
    /// the saved levels; an idle one gives an empty list.
    pub fn cancel(&mut self) -> Vec<(MonitorId, u8)> {
        self.phase = Phase::Active;
        std::mem::take(&mut self.saved).into_iter().collect()
    }

    /// Whether every saved screen has reached the idle level.
    fn all_reached(&self, levels: &[(MonitorId, u8)], target: u8) -> bool {
        self.saved.keys().all(|id| {
            levels
                .iter()
                .find(|(other, _)| other == id)
                .is_none_or(|(_, level)| *level <= target)
        })
    }
}

/// The last-input and current tick counts, in milliseconds.
///
/// `GetLastInputInfo` reports the tick of the last keyboard or mouse input and
/// `GetTickCount` the current tick. Both use the same clock behind
/// [`seconds_since_last_input`] and wrap about every 50 days.
#[cfg(windows)]
pub fn input_ticks() -> Option<(u32, u32)> {
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

    let mut info = LASTINPUTINFO {
        cbSize: u32::try_from(std::mem::size_of::<LASTINPUTINFO>()).ok()?,
        dwTime: 0,
    };
    // SAFETY: `info` is a live LASTINPUTINFO on the stack with `cbSize` set as
    // the call requires. No pointer leaves this function.
    if !unsafe { GetLastInputInfo(&mut info) }.as_bool() {
        return None;
    }
    // SAFETY: no pointer arguments; the tick count is a plain value.
    let now = unsafe { GetTickCount() };
    Some((info.dwTime, now))
}

/// There is no input timestamp on systems without the Windows call.
#[cfg(not(windows))]
pub fn input_ticks() -> Option<(u32, u32)> {
    None
}

/// Whole seconds since the last keyboard or mouse input.
///
/// Only the time of the last input is read, never the key or the pointer. On
/// systems without the Windows call this returns `None`, and the app then
/// never dims on a guess.
#[cfg(windows)]
pub fn seconds_since_last_input() -> Option<u64> {
    let (last_input, now) = input_ticks()?;
    // Both ticks wrap about every 50 days, so the subtraction must wrap too.
    Some(u64::from(now.wrapping_sub(last_input)) / 1000)
}

/// Whole seconds since the last input on systems without the Windows call.
#[cfg(not(windows))]
pub fn seconds_since_last_input() -> Option<u64> {
    None
}

/// Whether a full-screen app that is not the desktop or the shell is in front.
///
/// This is what keeps video, games and presentations from being dimmed. A
/// maximised window is not full-screen: Windows reports a maximised window
/// slightly larger than its monitor, so it would otherwise match. The desktop
/// (`Progman`, `WorkerW`) and the shell (`Shell_TrayWnd`) are ignored too.
#[cfg(windows)]
pub fn fullscreen_app_in_front() -> bool {
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetForegroundWindow, GetWindowRect, IsWindowVisible, IsZoomed,
    };

    // SAFETY: no pointer arguments; the returned handle is only read below.
    let window = unsafe { GetForegroundWindow() };
    if window.is_invalid() {
        return false;
    }
    // SAFETY: the handle came from Windows; the call only reads its state.
    if !unsafe { IsWindowVisible(window) }.as_bool() {
        return false;
    }
    // A maximised window covers the screen minus the taskbar, but Windows
    // reports its rectangle a few pixels larger than the monitor.
    // SAFETY: the handle came from Windows; the call only reads its state.
    if unsafe { IsZoomed(window) }.as_bool() {
        return false;
    }

    // SAFETY: `class` is a stack buffer of 64 UTF-16 units and the call writes
    // at most that many. The slice covers exactly the buffer.
    let mut class = [0u16; 64];
    let length = unsafe { GetClassNameW(window, &mut class) };
    if length <= 0 {
        return false;
    }
    let length = usize::try_from(length).unwrap_or(0);
    let name = String::from_utf16_lossy(&class[..length.min(class.len())]);
    if matches!(
        name.as_str(),
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
    ) {
        return false;
    }

    let mut rect = windows::Win32::Foundation::RECT::default();
    // SAFETY: `rect` is a live RECT on the stack and the call only writes it.
    if unsafe { GetWindowRect(window, &mut rect) }.is_err() {
        return false;
    }

    // SAFETY: the handle came from Windows; the call only reads its monitor.
    let monitor = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) };
    if monitor.is_invalid() {
        return false;
    }
    let mut info = MONITORINFO {
        cbSize: match u32::try_from(std::mem::size_of::<MONITORINFO>()) {
            Ok(size) => size,
            Err(_) => return false,
        },
        ..MONITORINFO::default()
    };
    // SAFETY: `info` is a live MONITORINFO on the stack with `cbSize` set as
    // the call requires, and `monitor` came from Windows.
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return false;
    }

    let screen = info.rcMonitor;
    rect.left <= screen.left
        && rect.top <= screen.top
        && rect.right >= screen.right
        && rect.bottom >= screen.bottom
}

/// Never reports a full-screen app on systems without the Windows call.
#[cfg(not(windows))]
pub fn fullscreen_app_in_front() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(name: &str) -> MonitorId {
        MonitorId(name.into())
    }

    fn levels(pairs: &[(&str, u8)]) -> Vec<(MonitorId, u8)> {
        pairs
            .iter()
            .map(|(name, level)| (monitor(name), *level))
            .collect()
    }

    fn input(idle_seconds: u64, fullscreen: bool) -> IdleInput {
        IdleInput {
            idle_seconds,
            fullscreen,
        }
    }

    /// A restore action with its monitors in ID order, like the state machine.
    fn restored(pairs: &[(&str, u8)]) -> IdleAction {
        let mut pairs = pairs.to_vec();
        pairs.sort_by(|left, right| left.0.cmp(right.0));
        IdleAction::Restore(
            pairs
                .into_iter()
                .map(|(name, level)| (monitor(name), level))
                .collect(),
        )
    }

    fn opened(config: &IdleConfig, screens: &[(&str, u8)]) -> IdleDimming {
        let mut idle = IdleDimming::default();
        let action = idle.tick(
            input(config.wait_seconds(), false),
            config,
            &levels(screens),
        );
        assert_eq!(
            action,
            IdleAction::Dim {
                level: config.dim_level()
            }
        );
        idle
    }

    #[test]
    fn the_defaults_are_five_minutes_and_ten_percent() {
        let config = IdleConfig::default();

        assert_eq!(config.minutes, 5);
        assert_eq!(config.level, 10);
        assert_eq!(config.wait_seconds(), 300);
        assert_eq!(config.dim_level(), 10);
    }

    #[test]
    fn the_settings_are_clamped_to_their_ranges() {
        let mut config = IdleConfig::default();

        config.set_minutes(0);
        assert_eq!(config.minutes, MIN_MINUTES);
        config.set_minutes(999);
        assert_eq!(config.minutes, MAX_MINUTES);
        config.set_level(0);
        assert_eq!(config.level, 0);
        config.set_level(250);
        assert_eq!(config.level, MAX_LEVEL);

        // A hand-built value is safe too: the engine reads the clamped views.
        let out_of_range = IdleConfig {
            minutes: 0,
            level: 250,
        };
        assert_eq!(out_of_range.wait_seconds(), 60);
        assert_eq!(out_of_range.dim_level(), MAX_LEVEL);
    }

    #[test]
    fn nothing_happens_before_the_wait() {
        let config = IdleConfig::default();
        let screens = levels(&[("MSI", 80), ("LAPTOP", 60)]);
        let mut idle = IdleDimming::default();

        assert_eq!(
            idle.tick(input(299, false), &config, &screens),
            IdleAction::None
        );
        assert_eq!(idle.phase(), Phase::Active);
        assert!(idle.saved().is_empty());
    }

    #[test]
    fn the_screens_dim_after_the_wait_and_settle_when_they_arrive() {
        let config = IdleConfig::default();
        let screens = levels(&[("MSI", 80), ("LAPTOP", 60)]);
        let mut idle = IdleDimming::default();

        assert_eq!(
            idle.tick(input(300, false), &config, &screens),
            IdleAction::Dim { level: 10 }
        );
        assert_eq!(idle.phase(), Phase::Dimming);
        assert_eq!(
            idle.saved(),
            &BTreeMap::from([(monitor("MSI"), 80), (monitor("LAPTOP"), 60)])
        );

        // Still fading.
        assert_eq!(
            idle.tick(
                input(320, false),
                &config,
                &levels(&[("MSI", 70), ("LAPTOP", 10)])
            ),
            IdleAction::Dim { level: 10 }
        );
        assert_eq!(idle.phase(), Phase::Dimming);

        // Every screen reached the level.
        assert_eq!(
            idle.tick(
                input(340, false),
                &config,
                &levels(&[("MSI", 10), ("LAPTOP", 10)])
            ),
            IdleAction::Dim { level: 10 }
        );
        assert_eq!(idle.phase(), Phase::Dimmed);
    }

    #[test]
    fn input_restores_the_exact_previous_levels() {
        let config = IdleConfig::default();
        let mut idle = opened(&config, &[("MSI", 80), ("LAPTOP", 60)]);
        let _ = idle.tick(
            input(330, false),
            &config,
            &levels(&[("MSI", 10), ("LAPTOP", 10)]),
        );

        assert_eq!(
            idle.tick(
                input(1, false),
                &config,
                &levels(&[("MSI", 10), ("LAPTOP", 10)])
            ),
            restored(&[("MSI", 80), ("LAPTOP", 60)])
        );
        assert_eq!(idle.phase(), Phase::Active);
        assert!(idle.saved().is_empty());

        // Once restored, nothing is left to put back.
        assert_eq!(
            idle.tick(
                input(2, false),
                &config,
                &levels(&[("MSI", 80), ("LAPTOP", 60)])
            ),
            IdleAction::None
        );
    }

    #[test]
    fn a_fullscreen_app_blocks_and_undoes_the_dim() {
        let config = IdleConfig::default();
        let screens = levels(&[("MSI", 80), ("LAPTOP", 60)]);
        let mut idle = IdleDimming::default();

        assert_eq!(
            idle.tick(input(900, true), &config, &screens),
            IdleAction::None
        );
        assert_eq!(idle.phase(), Phase::Active);

        let mut idle = opened(&config, &[("MSI", 80), ("LAPTOP", 60)]);
        assert_eq!(
            idle.tick(
                input(900, true),
                &config,
                &levels(&[("MSI", 10), ("LAPTOP", 10)])
            ),
            restored(&[("MSI", 80), ("LAPTOP", 60)])
        );
        assert_eq!(idle.phase(), Phase::Active);
    }

    #[test]
    fn turning_the_feature_off_cancels_and_restores_once() {
        let config = IdleConfig::default();
        let mut idle = opened(&config, &[("MSI", 80), ("LAPTOP", 60)]);

        assert_eq!(
            idle.cancel(),
            vec![(monitor("LAPTOP"), 60), (monitor("MSI"), 80)]
        );
        assert_eq!(idle.phase(), Phase::Active);
        assert!(idle.cancel().is_empty());
    }

    #[test]
    fn a_manual_change_while_dimmed_keeps_its_own_level() {
        let config = IdleConfig::default();
        let mut idle = opened(&config, &[("MSI", 80), ("LAPTOP", 60)]);

        // The user raises one screen while the fade runs. Its saved level is
        // still the one from before the dim, and input puts both back.
        let action = idle.tick(
            input(310, false),
            &config,
            &levels(&[("MSI", 100), ("LAPTOP", 5)]),
        );
        assert_eq!(action, IdleAction::Dim { level: 10 });
        assert_eq!(idle.saved().get(&monitor("MSI")), Some(&80));

        assert_eq!(
            idle.tick(
                input(0, false),
                &config,
                &levels(&[("MSI", 100), ("LAPTOP", 5)])
            ),
            restored(&[("MSI", 80), ("LAPTOP", 60)])
        );
    }

    #[test]
    fn a_screen_that_appears_while_dimmed_is_saved_at_its_own_level() {
        let config = IdleConfig::default();
        let mut idle = opened(&config, &[("MSI", 80)]);

        let _ = idle.tick(
            input(320, false),
            &config,
            &levels(&[("MSI", 10), ("ADDED", 45)]),
        );
        assert_eq!(idle.saved().get(&monitor("ADDED")), Some(&45));

        assert_eq!(
            idle.tick(
                input(0, false),
                &config,
                &levels(&[("MSI", 10), ("ADDED", 45)])
            ),
            restored(&[("ADDED", 45), ("MSI", 80)])
        );
    }

    #[test]
    fn no_screens_means_no_dim() {
        let config = IdleConfig::default();
        let mut idle = IdleDimming::default();

        assert_eq!(idle.tick(input(900, false), &config, &[]), IdleAction::None);
        assert_eq!(idle.phase(), Phase::Active);
    }
}
