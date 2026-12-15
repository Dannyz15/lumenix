//! Tray scroll: the mouse wheel over the tray icon changes brightness.
//!
//! `tray-icon` reports when the cursor enters, moves over and leaves the icon.
//! While the cursor is over the icon, [`crate::tray`] keeps a `WH_MOUSE_LL`
//! hook installed that forwards only `WM_MOUSEWHEEL` deltas to the UI thread;
//! the hook is removed the moment the cursor leaves. The hook callback is tiny
//! and never touches a monitor, a window or Slint.
//!
//! Everything except the hook itself is pure and tested without hardware:
//! the settings in [`TrayScrollConfig`], delta accumulation for precision
//! touchpads, the 0-100 stepping and the choice of screens. On other systems
//! the hook is not built.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::monitors::MonitorId;
use crate::worker::MonitorState;

/// One notch of a classic mouse wheel, as `WM_MOUSEWHEEL` reports it.
///
/// Precision touchpads send smaller deltas, so callers keep the remainder.
pub const WHEEL_DELTA: i32 = 120;

/// Which screens a scroll over the tray icon changes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScrollTarget {
    /// Every connected screen.
    #[default]
    All,
    /// Only the screen that holds the primary taskbar and the tray.
    Taskbar,
}

impl ScrollTarget {
    /// The value shown to the Settings page: 0 = all screens, 1 = the taskbar's.
    pub const fn index(self) -> i32 {
        match self {
            Self::All => 0,
            Self::Taskbar => 1,
        }
    }

    /// Read a value from the Settings page. Unknown values keep the current
    /// choice.
    pub const fn from_index(index: i32) -> Option<Self> {
        match index {
            0 => Some(Self::All),
            1 => Some(Self::Taskbar),
            _ => None,
        }
    }
}

/// How much one wheel notch changes brightness, in percent.
///
/// The settings file stores the number, so a hand-written `step = 10` and the
/// Settings page write the same value. Any other number loads as 5, the
/// default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ScrollStep {
    /// 5 % per notch.
    #[default]
    Five,
    /// 10 % per notch.
    Ten,
}

impl ScrollStep {
    /// The change for one notch, in percent.
    pub const fn percent(self) -> u8 {
        match self {
            Self::Five => 5,
            Self::Ten => 10,
        }
    }

    /// Read a step from its percentage. Values other than 10 mean 5 %.
    pub const fn from_percent(percent: u8) -> Self {
        if percent == 10 { Self::Ten } else { Self::Five }
    }

    /// The value shown to the Settings page: 0 = 5 %, 1 = 10 %.
    pub const fn index(self) -> i32 {
        match self {
            Self::Five => 0,
            Self::Ten => 1,
        }
    }

    /// Read a value from the Settings page. Unknown values keep the current
    /// choice.
    pub const fn from_index(index: i32) -> Option<Self> {
        match index {
            0 => Some(Self::Five),
            1 => Some(Self::Ten),
            _ => None,
        }
    }
}

impl Serialize for ScrollStep {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u8(self.percent())
    }
}

impl<'de> Deserialize<'de> for ScrollStep {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        Ok(Self::from_percent(u8::deserialize(deserializer)?))
    }
}

/// The `[tray_scroll]` table of the settings file.
///
/// `target` is `"all"` or `"taskbar"` and `step` is 5 or 10. A file that
/// predates the table gets these defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrayScrollConfig {
    /// Which screens one scroll changes.
    pub target: ScrollTarget,
    /// How much one wheel notch changes brightness.
    pub step: ScrollStep,
}

impl Default for TrayScrollConfig {
    fn default() -> Self {
        Self {
            target: ScrollTarget::All,
            step: ScrollStep::Five,
        }
    }
}

/// Adds up wheel deltas and turns whole notches into steps.
///
/// A classic wheel sends [`WHEEL_DELTA`] per notch. A precision touchpad sends
/// smaller deltas, so the leftover stays here until it makes a whole notch.
/// The remainder is dropped when the cursor leaves the icon, so a partial
/// flick cannot combine with a later scroll.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScrollAccumulator {
    remainder: i32,
}

impl ScrollAccumulator {
    /// Add one wheel delta and return the whole notches it completed.
    ///
    /// Positive deltas turn the wheel up and give positive steps.
    pub fn push(&mut self, delta: i32) -> i32 {
        self.remainder = self.remainder.saturating_add(delta);
        let steps = self.remainder / WHEEL_DELTA;
        self.remainder -= steps * WHEEL_DELTA;
        steps
    }

    /// Forget a partial notch, e.g. when the cursor leaves the icon.
    pub fn reset(&mut self) {
        self.remainder = 0;
    }

    /// The part of a notch collected so far, between -119 and 119.
    pub fn remainder(self) -> i32 {
        self.remainder
    }
}

/// The 0-100 brightness after `steps` wheel notches, clamped to 0-100.
///
/// `step_percent` is 5 or 10; positive steps raise the brightness.
pub fn stepped_level(current: u8, steps: i32, step_percent: u8) -> u8 {
    let change = i32::from(step_percent).saturating_mul(steps);
    i32::from(current).saturating_add(change).clamp(0, 100) as u8
}

/// The IDs of the screens a scroll should change.
///
/// For [`ScrollTarget::Taskbar`] this is the primary screen. When Windows does
/// not name a primary screen at all, every screen is returned so the wheel
/// still does something useful. When a primary screen is known but Lumenix
/// cannot control it, the list is empty: the wheel never changes a different
/// screen than the one the user chose.
pub fn target_monitors(
    target: ScrollTarget,
    monitors: &[MonitorState],
    primary: Option<&MonitorId>,
) -> Vec<MonitorId> {
    let all = || monitors.iter().map(|state| state.info.id.clone());
    match target {
        ScrollTarget::All => all().collect(),
        ScrollTarget::Taskbar => match primary {
            Some(primary) if monitors.iter().any(|state| &state.info.id == primary) => {
                vec![primary.clone()]
            }
            Some(_) => Vec::new(),
            None => all().collect(),
        },
    }
}

/// The tray icon's screen rectangle, in physical pixels.
///
/// `tray-icon` reports the icon's top-left position and size, which change
/// when the icon moves between the taskbar and the hidden-icons flyout. A
/// zero-sized rectangle (Windows could not find the icon) contains nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IconRect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl IconRect {
    /// Build a rectangle from a top-left position and a size.
    pub fn new(left: f64, top: f64, width: f64, height: f64) -> Self {
        let left = left.round() as i32;
        let top = top.round() as i32;
        Self {
            left,
            top,
            right: left.saturating_add(width.round() as i32),
            bottom: top.saturating_add(height.round() as i32),
        }
    }

    /// Whether a physical cursor position is over the icon.
    pub fn contains(self, x: f64, y: f64) -> bool {
        x >= f64::from(self.left)
            && x < f64::from(self.right)
            && y >= f64::from(self.top)
            && y < f64::from(self.bottom)
    }
}

#[cfg(windows)]
pub use hook::MouseHook;

/// The low-level mouse hook that forwards wheel deltas.
#[cfg(windows)]
mod hook {
    use std::io;
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::sync::{Mutex, OnceLock};

    use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, HHOOK, MSLLHOOKSTRUCT, SetWindowsHookExW, UnhookWindowsHookEx, WH_MOUSE_LL,
        WM_MOUSEWHEEL,
    };

    /// The hook callback has no user data, so the sender lives here.
    static SENDER: OnceLock<Mutex<Option<Sender<i16>>>> = OnceLock::new();

    /// A `WH_MOUSE_LL` hook that only reports wheel deltas.
    ///
    /// It must be created and dropped on the thread that pumps the UI message
    /// loop, because low-level hooks are delivered through that thread's
    /// message loop. Dropping it always removes the hook.
    pub struct MouseHook {
        hook: HHOOK,
    }

    impl MouseHook {
        /// Install the hook and return the wheel deltas it collects.
        ///
        /// Only call this while the cursor is over the tray icon. The returned
        /// receiver gets a signed delta for every wheel event, which may be
        /// smaller than one notch on a precision touchpad.
        pub fn install() -> io::Result<(Self, Receiver<i16>)> {
            let (sender, receiver) = mpsc::channel();
            {
                let mut slot = sender_slot()
                    .lock()
                    .map_err(|_| io::Error::other("the tray scroll wheel sender is poisoned"))?;
                *slot = Some(sender);
            }

            // SAFETY: no pointer arguments; the returned module handle stays
            // valid for the lifetime of the process.
            let module = match unsafe { GetModuleHandleW(None) } {
                Ok(module) => module,
                Err(error) => {
                    clear_sender();
                    return Err(io::Error::other(format!(
                        "cannot get the app module: {error}"
                    )));
                }
            };

            // SAFETY: `mouse_proc` lives in this executable and stays valid for
            // the whole run; `module` is this process. Thread ID 0 installs a
            // global low-level hook, whose callbacks come back to this thread's
            // message loop.
            let hook = match unsafe {
                SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), Some(HINSTANCE(module.0)), 0)
            } {
                Ok(hook) => hook,
                Err(error) => {
                    clear_sender();
                    return Err(io::Error::other(format!(
                        "cannot install the mouse wheel hook: {error}"
                    )));
                }
            };

            Ok((Self { hook }, receiver))
        }
    }

    impl Drop for MouseHook {
        fn drop(&mut self) {
            // SAFETY: `hook` was returned by `SetWindowsHookExW` and is removed
            // exactly once, here. Same thread as installation, as Windows asks.
            let _ = unsafe { UnhookWindowsHookEx(self.hook) };
            clear_sender();
        }
    }

    /// The low-level mouse hook: forward one wheel delta, else do nothing.
    ///
    /// This runs on the UI thread inside the Win32 message loop. It must stay
    /// tiny and non-blocking: it reads the event, posts the delta to the UI
    /// timer and passes every event on. No monitor, window or Slint call.
    unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 && wparam.0 as u32 == WM_MOUSEWHEEL {
            // SAFETY: for WM_MOUSEWHEEL Windows passes a live MSLLHOOKSTRUCT in
            // `lparam`; this only reads it until the callback returns.
            let data = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
            let delta = ((data.mouseData >> 16) & 0xFFFF) as u16 as i16;
            if let Ok(slot) = sender_slot().lock()
                && let Some(sender) = slot.as_ref()
            {
                let _ = sender.send(delta);
            }
        }

        // SAFETY: every event must be passed on; this only forwards the
        // arguments Windows supplied.
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }

    /// The static sender slot, created on first use.
    fn sender_slot() -> &'static Mutex<Option<Sender<i16>>> {
        SENDER.get_or_init(|| Mutex::new(None))
    }

    /// Forget the sender so no delta can arrive after the hook is gone.
    fn clear_sender() {
        if let Ok(mut slot) = sender_slot().lock() {
            *slot = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::monitors::Backend;
    use crate::monitors::fake::{FakeBackend, FakeMonitor};

    fn states() -> Vec<MonitorState> {
        let mut backend = FakeBackend::user_setup();
        let infos = backend
            .enumerate()
            .unwrap_or_else(|error| panic!("the fake backend should list monitors: {error}"));
        infos
            .into_iter()
            .map(|info| {
                let brightness = backend.get_brightness(&info.id).ok();
                MonitorState {
                    info,
                    brightness,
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
            })
            .collect()
    }

    fn msi_id() -> MonitorId {
        FakeMonitor::msi_mp251().info.id
    }

    fn laptop_id() -> MonitorId {
        FakeMonitor::laptop_panel().info.id
    }

    fn usb_id() -> MonitorId {
        FakeMonitor::usb_monitor().info.id
    }

    fn picture_id() -> MonitorId {
        FakeMonitor::picture_monitor().info.id
    }

    #[test]
    fn the_defaults_are_all_screens_and_five_percent() {
        let config = TrayScrollConfig::default();

        assert_eq!(config.target, ScrollTarget::All);
        assert_eq!(config.step, ScrollStep::Five);
        assert_eq!(config.step.percent(), 5);
        assert_eq!(ScrollStep::Ten.percent(), 10);
    }

    #[test]
    fn page_indexes_map_both_ways() {
        assert_eq!(ScrollTarget::from_index(0), Some(ScrollTarget::All));
        assert_eq!(ScrollTarget::from_index(1), Some(ScrollTarget::Taskbar));
        assert_eq!(ScrollTarget::from_index(2), None);
        assert_eq!(ScrollTarget::All.index(), 0);
        assert_eq!(ScrollTarget::Taskbar.index(), 1);

        assert_eq!(ScrollStep::from_index(0), Some(ScrollStep::Five));
        assert_eq!(ScrollStep::from_index(1), Some(ScrollStep::Ten));
        assert_eq!(ScrollStep::from_index(-1), None);
        assert_eq!(ScrollStep::Five.index(), 0);
        assert_eq!(ScrollStep::Ten.index(), 1);
    }

    #[test]
    fn partial_wheel_deltas_accumulate_into_whole_notches() {
        let mut accumulator = ScrollAccumulator::default();

        assert_eq!(accumulator.push(40), 0);
        assert_eq!(accumulator.push(40), 0);
        assert_eq!(accumulator.push(40), 1);
        assert_eq!(accumulator.remainder(), 0);

        assert_eq!(accumulator.push(WHEEL_DELTA + 30), 1);
        assert_eq!(accumulator.remainder(), 30);
        assert_eq!(accumulator.push(90), 1);
        assert_eq!(accumulator.remainder(), 0);
    }

    #[test]
    fn wheel_up_is_positive_and_down_is_negative() {
        let mut accumulator = ScrollAccumulator::default();

        assert_eq!(accumulator.push(WHEEL_DELTA), 1);
        assert_eq!(accumulator.push(2 * WHEEL_DELTA), 2);
        assert_eq!(accumulator.push(-WHEEL_DELTA), -1);
        assert_eq!(accumulator.push(-2 * WHEEL_DELTA), -2);
        assert_eq!(accumulator.remainder(), 0);
    }

    #[test]
    fn a_partial_notch_in_each_direction_cancels_out() {
        let mut accumulator = ScrollAccumulator::default();

        assert_eq!(accumulator.push(60), 0);
        assert_eq!(accumulator.push(-60), 0);
        assert_eq!(accumulator.remainder(), 0);

        // One and a bit notches down, then a bit up: still one whole notch.
        assert_eq!(accumulator.push(-WHEEL_DELTA - 20), -1);
        assert_eq!(accumulator.push(20), 0);
        assert_eq!(accumulator.remainder(), 0);
    }

    #[test]
    fn reset_drops_a_partial_notch() {
        let mut accumulator = ScrollAccumulator::default();

        assert_eq!(accumulator.push(100), 0);
        assert_eq!(accumulator.remainder(), 100);

        accumulator.reset();
        assert_eq!(accumulator.remainder(), 0);
        assert_eq!(accumulator.push(20), 0);
    }

    #[test]
    fn one_notch_changes_brightness_by_the_chosen_step() {
        assert_eq!(stepped_level(50, 1, 5), 55);
        assert_eq!(stepped_level(50, -1, 5), 45);
        assert_eq!(stepped_level(50, 1, 10), 60);
        assert_eq!(stepped_level(50, -1, 10), 40);
        assert_eq!(stepped_level(50, 2, 5), 60);
    }

    #[test]
    fn brightness_is_clamped_to_zero_and_one_hundred() {
        assert_eq!(stepped_level(98, 1, 5), 100);
        assert_eq!(stepped_level(2, -1, 5), 0);
        assert_eq!(stepped_level(0, -1, 10), 0);
        assert_eq!(stepped_level(100, 1, 10), 100);
        assert_eq!(stepped_level(50, 100, 10), 100);
        assert_eq!(stepped_level(50, -100, 10), 0);
        assert_eq!(stepped_level(50, i32::MAX, 10), 100);
        assert_eq!(stepped_level(50, i32::MIN, 10), 0);
    }

    #[test]
    fn all_screens_changes_every_fake_monitor() {
        let monitors = states();

        assert_eq!(
            target_monitors(ScrollTarget::All, &monitors, None),
            vec![msi_id(), laptop_id(), picture_id(), usb_id()]
        );
        assert_eq!(
            target_monitors(ScrollTarget::All, &monitors, Some(&laptop_id())),
            vec![msi_id(), laptop_id(), picture_id(), usb_id()]
        );
    }

    #[test]
    fn taskbar_target_changes_only_the_primary_screen() {
        let monitors = states();
        let primary = msi_id();

        assert_eq!(
            target_monitors(ScrollTarget::Taskbar, &monitors, Some(&primary)),
            vec![primary]
        );
    }

    #[test]
    fn taskbar_target_without_a_known_primary_changes_every_screen() {
        let monitors = states();

        assert_eq!(
            target_monitors(ScrollTarget::Taskbar, &monitors, None),
            vec![msi_id(), laptop_id(), picture_id(), usb_id()]
        );
    }

    #[test]
    fn taskbar_target_never_changes_another_screen() {
        let monitors = states();
        let unknown = MonitorId(r"DISPLAY\GONE\FAKE".into());

        assert!(target_monitors(ScrollTarget::Taskbar, &monitors, Some(&unknown)).is_empty());
    }

    #[test]
    fn the_icon_rect_contains_only_points_on_the_icon() {
        let rect = IconRect::new(100.0, 200.0, 16.0, 16.0);

        assert!(rect.contains(100.0, 200.0));
        assert!(rect.contains(115.9, 215.9));
        assert!(!rect.contains(116.0, 200.0));
        assert!(!rect.contains(99.0, 200.0));
        assert!(!rect.contains(100.0, 216.0));
    }

    #[test]
    fn a_zero_sized_icon_rect_contains_nothing() {
        let rect = IconRect::new(0.0, 0.0, 0.0, 0.0);

        assert!(!rect.contains(0.0, 0.0));
    }
}
