//! On-screen brightness popup (OSD).
//!
//! A small pill appears at the bottom of every screen whose brightness changed
//! by a hotkey, a profile or a tray scroll. It fades out after about 1.5 s and
//! a new change on the same screen updates the pill and restarts the timer, so
//! pills never stack.
//!
//! The window is borderless, always on top, click-through and never takes
//! focus, so typing in another app is not interrupted. Placement maths is pure
//! and tested; the Win32 part maps a [`MonitorId`] to its monitor rectangle and
//! DPI scale.
//!
//! Slint creates the native window on a later event-loop pass than `show()`,
//! and Windows resizes a window that first lands on a screen with another DPI
//! scale. The pill's physical rectangle is therefore applied again once the
//! native window exists (see `PLACE_RETRY`), otherwise it would be too big and
//! off-centre on a scaled screen.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use slint::{
    ComponentHandle, Global, PhysicalPosition, PhysicalSize, PlatformError, Timer, TimerMode,
    WindowPosition,
};

use crate::app::ui::{Osd as OsdWindow, Palette as UiPalette, Theme as UiTheme};
use crate::monitors::{MonitorId, MonitorInfo};
use crate::theme;
use crate::window_style::{self, Rect, Size};

/// How long the pill stays fully visible, in milliseconds.
pub const VISIBLE_MILLIS: u64 = 1500;

/// The fade-out time after [`VISIBLE_MILLIS`].
const FADE: Duration = Duration::from_millis(180);

/// How often the fade timer checks the deadline.
const TICK: Duration = Duration::from_millis(40);

/// How often to retry placing a pill until its native window exists.
///
/// Slint creates the native window after `show()` returns. When that window
/// first lands on a screen with another DPI scale, Windows sends
/// `WM_DPICHANGED` and winit applies the rectangle Windows suggests: it takes
/// the physical size asked for as if it were logical and scales it again, so
/// at 125 % the pill comes out 25 % too big, anchored at its left edge. The
/// centre then sits right of the screen's centre. Placing the pill again once
/// the HWND exists fixes the size and the centre; this only has to happen for
/// the first show.
const PLACE_RETRY: Duration = Duration::from_millis(10);

/// The pill's size in logical pixels. Keep in step with `ui/osd.slint`.
pub const PILL_SIZE: Size = Size {
    width: 336,
    height: 76,
};

/// The gap between the pill and the bottom of the work area, in logical pixels.
pub const BOTTOM_MARGIN: i32 = 32;

/// What asked for a brightness change. Only some sources show the popup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OsdSource {
    /// A brightness hotkey.
    Hotkey,
    /// A profile applied from the flyout, the tray or a hotkey.
    Profile,
    /// A scroll over the tray icon (the tray scroll feature arrives later).
    TrayScroll,
    /// The auto brightness ramp.
    Auto,
    /// A slider in the flyout or Settings.
    Slider,
}

impl OsdSource {
    /// Whether this source should show the popup.
    ///
    /// Auto brightness and slider drags change brightness continuously, so a
    /// pill for every step would be noise. Hotkeys, profiles and tray scrolls
    /// are deliberate single changes and do show it.
    pub const fn shows_osd(self) -> bool {
        matches!(self, Self::Hotkey | Self::Profile | Self::TrayScroll)
    }
}

/// Whether a change shows the popup at all.
///
/// The feature switch is checked here, so a disabled popup never creates or
/// shows a window.
pub fn should_show(enabled: bool, source: OsdSource, changes: &[(MonitorId, u8)]) -> bool {
    enabled && source.shows_osd() && !changes.is_empty()
}

/// The device path of the monitor that holds the primary taskbar and tray.
///
/// `None` outside Windows, or when Windows reports no physical path for the
/// primary screen. Tray scroll falls back to every screen in that case.
pub fn primary_monitor_id() -> Option<MonitorId> {
    platform::displays()
        .into_iter()
        .find(|display| display.primary)
        .and_then(|display| display.id)
        .map(MonitorId)
}

/// The device path of the monitor that contains the mouse cursor.
///
/// `None` outside Windows, or when the cursor is not over a monitor.
pub fn monitor_at_cursor_id() -> Option<MonitorId> {
    platform::monitor_at_cursor().map(MonitorId)
}

/// Where to place the pill on a monitor.
///
/// `work_area` is the monitor's work area in physical pixels (without the
/// taskbar), `scale` is its DPI scale and the result is the pill's physical
/// rectangle: bottom centre and never outside the work area.
///
/// Every length is used in one unit: the work area is physical, while the
/// pill's size and margin are logical and are scaled exactly once. The centre
/// therefore does not depend on the DPI scale.
pub fn pill_rect(work_area: Rect, scale: f32) -> Rect {
    pill_rect_for(work_area, scale, PILL_SIZE, BOTTOM_MARGIN)
}

/// The same placement for a given logical size and margin, for the tests.
pub fn pill_rect_for(work_area: Rect, scale: f32, size: Size, margin: i32) -> Rect {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let width = scaled_length(size.width, scale);
    let height = scaled_length(size.height, scale);
    let margin = scaled_length(margin, scale);

    let left = work_area.left + (work_area.right - work_area.left - width) / 2;
    let top = work_area.bottom - margin - height;
    let max_left = (work_area.right - width).max(work_area.left);
    let max_top = (work_area.bottom - height).max(work_area.top);
    let left = left.clamp(work_area.left, max_left);
    let top = top.clamp(work_area.top, max_top);

    Rect {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

/// A logical length in physical pixels, at least one pixel.
fn scaled_length(value: i32, scale: f32) -> i32 {
    let scaled = (value as f32 * scale).round();
    if scaled.is_finite() {
        scaled.clamp(1.0, i32::MAX as f32) as i32
    } else {
        value.max(1)
    }
}

/// What an incoming change does to a pill that may already be showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShowMode {
    /// A pill is already showing and not fading: update its value only, so
    /// the fade-in does not replay on every wheel notch.
    Update,
    /// Create or reveal the pill and play the fade-in.
    Reveal,
}

/// Decide whether a change just updates a showing pill or reveals it.
fn show_mode(shown: bool, fading: bool) -> ShowMode {
    if shown && !fading {
        ShowMode::Update
    } else {
        ShowMode::Reveal
    }
}

/// Placement and visibility state of one pill.
///
/// Kept apart from the Slint window so the show and placement rules can be
/// tested without creating a native window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct PillState {
    /// Whether the native window is mapped.
    visible: bool,
    /// Whether the native window exists and has its final physical rect.
    placed: bool,
    /// Whether the Slint `shown` property is true, so the pill draws and fades in.
    shown: bool,
    /// Whether the pill is currently fading out.
    fading: bool,
}

impl PillState {
    /// Whether a change updates this pill without replaying the fade-in.
    fn show_mode(self) -> ShowMode {
        show_mode(self.shown, self.fading)
    }

    /// Mark the native window mapped for a reveal.
    fn map(&mut self) {
        self.visible = true;
        self.shown = false;
        self.fading = false;
    }

    /// Record whether the native window has its final rect. Returns whether
    /// the pill should now be revealed with `set_shown(true)`.
    fn on_placement(&mut self, placed: bool) -> bool {
        self.placed = placed;
        let reveal = self.visible && self.placed && !self.shown && !self.fading;
        if reveal {
            self.shown = true;
        }
        reveal
    }

    /// Whether the fade timer has anything to do for this pill.
    fn is_active(self) -> bool {
        self.shown || self.fading
    }

    /// Start fading a showing pill. Returns whether it was showing.
    fn begin_fade(&mut self) -> bool {
        if !self.shown {
            return false;
        }
        self.shown = false;
        self.fading = true;
        true
    }

    /// Mark the native window hidden; the native window is kept for reuse.
    fn hide(&mut self) {
        self.visible = false;
        self.shown = false;
        self.fading = false;
    }
}

/// One on-screen pill, one per monitor.
struct Entry {
    id: MonitorId,
    window: OsdWindow,
    /// The physical rectangle the pill should occupy.
    rect: Rect,
    /// Placement and visibility of this pill.
    pill: PillState,
    /// When the visible time ends and the fade starts.
    deadline: Instant,
}

/// Everything the popup keeps between changes.
#[derive(Default)]
struct State {
    windows: Vec<Entry>,
    names: BTreeMap<MonitorId, String>,
}

/// The on-screen popup manager. Lives on the UI thread with the other windows.
pub struct Osd {
    enabled: Cell<bool>,
    theme: Cell<Option<theme::ResolvedTheme>>,
    state: Rc<RefCell<State>>,
    timer: Rc<Timer>,
    placer: Rc<Timer>,
}

impl Osd {
    /// Create the manager. With `enabled` off, no window is ever created.
    pub fn new(enabled: bool, resolved: theme::ResolvedTheme) -> Self {
        Self {
            enabled: Cell::new(enabled),
            theme: Cell::new(Some(resolved)),
            state: Rc::new(RefCell::new(State::default())),
            timer: Rc::new(Timer::default()),
            placer: Rc::new(Timer::default()),
        }
    }

    /// Turn the popup on or off live from the Features page.
    pub fn set_enabled(&self, enabled: bool) {
        if self.enabled.replace(enabled) == enabled {
            return;
        }
        if enabled {
            self.prepare_known_monitors();
        } else {
            self.hide_all();
        }
    }

    /// Remember the monitor names shown in the pill.
    ///
    /// When the popup is on, this also creates the hidden native windows ahead
    /// of the first change, so a hotkey never has to show a brand-new window
    /// (and can never take focus from the app in front).
    pub fn set_monitors<'a>(&self, monitors: impl IntoIterator<Item = &'a MonitorInfo>) {
        {
            let mut state = self.state.borrow_mut();
            state.names.clear();
            for monitor in monitors {
                state.names.insert(monitor.id.clone(), monitor.name.clone());
            }
        }
        if self.enabled.get() {
            self.prepare_known_monitors();
        }
    }

    /// Copy a theme change into every pill that already has a window.
    pub fn set_theme(&self, resolved: theme::ResolvedTheme) {
        self.theme.set(Some(resolved));
        let state = self.state.borrow();
        for entry in &state.windows {
            apply_theme(&entry.window, resolved);
        }
    }

    /// Show or update a pill for every changed screen.
    ///
    /// This only updates Slint properties and Win32 window placement; it never
    /// waits for a monitor. One pill per screen is reused, so a second change
    /// while it is visible just updates it and restarts the timer.
    pub fn show(
        &self,
        source: OsdSource,
        changes: &[(MonitorId, u8)],
    ) -> Result<(), PlatformError> {
        if !should_show(self.enabled.get(), source, changes) {
            return Ok(());
        }

        let now = Instant::now();
        let mut state = self.state.borrow_mut();
        let mut needs_place = false;
        let mut displays: Option<Vec<platform::Display>> = None;

        for (id, level) in changes {
            let level = (*level).min(100);
            let name = state.names.get(id).cloned().unwrap_or_default();
            let existing = state.windows.iter().position(|entry| &entry.id == id);
            if let Some(index) = existing {
                let entry = &mut state.windows[index];
                if entry.pill.show_mode() == ShowMode::Update {
                    // Already showing: only update the bar and restart the
                    // hide timer. Do not touch `shown`, so Slint does not
                    // replay the fade-in on every wheel notch.
                    entry.window.set_monitor_name(name.into());
                    entry.window.set_brightness(i32::from(level));
                    entry.deadline = now + Duration::from_millis(VISIBLE_MILLIS);
                    continue;
                }
            }

            let displays = displays.get_or_insert_with(platform::displays);
            let display = display_for(displays, id);
            let rect = pill_rect(display.work_area, display.scale);
            let index = match existing {
                Some(index) => index,
                None => {
                    let window = OsdWindow::new()?;
                    prepare_window(&window, self.theme.get());
                    let entry = Entry {
                        id: id.clone(),
                        window,
                        rect,
                        pill: PillState::default(),
                        deadline: now,
                    };
                    state.windows.push(entry);
                    state.windows.len() - 1
                }
            };

            let entry = &mut state.windows[index];
            entry.window.set_monitor_name(name.into());
            entry.window.set_brightness(i32::from(level));
            entry.rect = rect;
            set_window_rect(&entry.window, rect);

            // Put the no-activate bits on the hidden native window before it is
            // shown; winit may have rewritten the extended style on its hide.
            window_style::apply_osd(entry.window.window());
            let foreground = window_style::foreground_window();
            if !entry.pill.visible {
                entry.window.show()?;
            }
            entry.pill.map();
            // Set the physical rectangle again now that the window exists, so a
            // different DPI scale on another screen cannot resize or move the
            // pill. Slint may only create the window on a later event-loop
            // pass; the placer below finishes the job when it does. Keep the
            // pill transparent until then so no small window flashes first.
            let placed = place(&entry.window, rect);
            let revealed = entry.pill.on_placement(placed);
            needs_place |= !placed;
            window_style::restore_foreground(foreground);
            if revealed {
                entry.window.set_shown(true);
                entry.deadline = now + Duration::from_millis(VISIBLE_MILLIS);
            }
        }

        drop(state);
        if needs_place {
            self.start_place_timer();
        }
        self.start_timer();
        Ok(())
    }

    /// Hide every pill, for example when the feature is switched off.
    pub fn hide_all(&self) {
        let mut state = self.state.borrow_mut();
        for entry in &mut state.windows {
            entry.window.set_shown(false);
            if entry.pill.visible {
                if let Err(error) = entry.window.hide() {
                    eprintln!("lumenix: cannot hide the on-screen popup: {error}");
                }
                // winit rewrites the extended style on a hide; put the
                // no-activate and click-through bits back.
                window_style::apply_osd(entry.window.window());
            }
            entry.pill.hide();
        }
    }

    /// Create hidden windows for every monitor already listed.
    fn prepare_known_monitors(&self) {
        let displays = platform::displays();
        let pending = {
            let state = self.state.borrow();
            state
                .names
                .iter()
                .filter(|(id, _)| !state.windows.iter().any(|entry| &entry.id == *id))
                .map(|(id, name)| (id.to_owned(), name.to_owned()))
                .collect::<Vec<_>>()
        };

        for (id, name) in pending {
            let Ok(window) = OsdWindow::new() else {
                continue;
            };
            prepare_window(&window, self.theme.get());
            let display = display_for(&displays, &id);
            let rect = pill_rect(display.work_area, display.scale);
            set_window_rect(&window, rect);
            window.set_monitor_name(name.into());
            window.set_brightness(0);

            // Create the native window and its style now, while no one is
            // waiting for the popup, then hide it again before it draws.
            let foreground = window_style::foreground_window();
            if let Err(error) = window.show() {
                eprintln!("lumenix: cannot prepare the on-screen popup: {error}");
                continue;
            }
            window_style::apply_osd(window.window());
            window_style::restore_foreground(foreground);
            // The window now exists; fix its physical size for this monitor's
            // DPI before it is hidden again.
            set_window_rect(&window, rect);
            if let Err(error) = window.hide() {
                eprintln!("lumenix: cannot hide the on-screen popup: {error}");
            }
            window_style::apply_osd(window.window());

            self.state.borrow_mut().windows.push(Entry {
                id,
                window,
                rect,
                pill: PillState::default(),
                deadline: Instant::now(),
            });
        }
    }

    /// Start the fade timer, restarting it when a pill is updated.
    fn start_timer(&self) {
        start_fade_timer(Rc::downgrade(&self.state), Rc::clone(&self.timer));
    }

    /// Keep placing pills until Slint has created their native windows.
    fn start_place_timer(&self) {
        let state = Rc::downgrade(&self.state);
        let timer = Rc::clone(&self.placer);
        let fade_timer = Rc::clone(&self.timer);
        self.placer
            .start(TimerMode::Repeated, PLACE_RETRY, move || {
                let Some(state) = state.upgrade() else {
                    timer.stop();
                    return;
                };
                let now = Instant::now();
                let mut pending = false;
                let mut revealed = false;
                {
                    let mut state = state.borrow_mut();
                    for entry in &mut state.windows {
                        if entry.pill.placed || !entry.pill.visible {
                            continue;
                        }
                        let placed = place(&entry.window, entry.rect);
                        if entry.pill.on_placement(placed) {
                            entry.window.set_shown(true);
                            entry.deadline = now + Duration::from_millis(VISIBLE_MILLIS);
                            revealed = true;
                        }
                        pending |= !placed;
                    }
                }
                if !pending {
                    timer.stop();
                }
                if revealed {
                    start_fade_timer(Rc::downgrade(&state), Rc::clone(&fade_timer));
                }
            });
    }
}

/// Start the fade timer, restarting it when a pill is updated or revealed.
fn start_fade_timer(state: Weak<RefCell<State>>, timer: Rc<Timer>) {
    let owned = Rc::clone(&timer);
    timer.start(TimerMode::Repeated, TICK, move || {
        let Some(state) = state.upgrade() else {
            owned.stop();
            return;
        };
        if !tick(&mut state.borrow_mut()) {
            owned.stop();
        }
    });
}

/// One fade timer tick. Returns `true` while any pill is still active.
fn tick(state: &mut State) -> bool {
    let now = Instant::now();
    let mut active = false;

    for entry in &mut state.windows {
        if !entry.pill.is_active() {
            continue;
        }
        if entry.deadline > now {
            active = true;
            continue;
        }
        if entry.pill.begin_fade() {
            entry.window.set_shown(false);
        }
        if now.saturating_duration_since(entry.deadline) >= FADE {
            if let Err(error) = entry.window.hide() {
                eprintln!("lumenix: cannot hide the on-screen popup: {error}");
            }
            // winit rewrites the extended style on a hide; put the
            // no-activate and click-through bits back before the next show.
            window_style::apply_osd(entry.window.window());
            entry.pill.hide();
        } else {
            active = true;
        }
    }

    active
}

/// Apply a theme and the Fluent palette to one pill.
fn apply_theme(window: &OsdWindow, resolved: theme::ResolvedTheme) {
    crate::app::set_theme_global(UiTheme::get(window), resolved);
    let scheme = if resolved.dark {
        slint::language::ColorScheme::Dark
    } else {
        slint::language::ColorScheme::Light
    };
    UiPalette::get(window).set_color_scheme(scheme);
}

/// Create a pill and give it the current theme before it is shown.
fn prepare_window(window: &OsdWindow, resolved: Option<theme::ResolvedTheme>) {
    if let Some(resolved) = resolved {
        apply_theme(window, resolved);
    }
}

/// Size and place the native window of a pill.
fn set_window_rect(window: &OsdWindow, rect: Rect) {
    let width = u32::try_from(rect.right - rect.left).unwrap_or(1).max(1);
    let height = u32::try_from(rect.bottom - rect.top).unwrap_or(1).max(1);
    window.window().set_size(PhysicalSize::new(width, height));
    window
        .window()
        .set_position(WindowPosition::Physical(PhysicalPosition::new(
            rect.left, rect.top,
        )));
}

/// Move a pill to its physical rectangle now that its native window exists.
///
/// Returns whether the window existed. Slint shows a window on a later
/// event-loop pass, so the first call can be too early; the caller retries
/// until this returns `true`.
fn place(window: &OsdWindow, rect: Rect) -> bool {
    if !window_style::has_native_window(window.window()) {
        return false;
    }
    set_window_rect(window, rect);
    // winit rewrites the extended style around a show; put the popup's own
    // style and topmost position back while the handle is known to exist.
    window_style::apply_osd(window.window());
    true
}

/// The monitor a pill belongs to, or the primary monitor when its device path
/// is not in the display list (for example a simulated monitor).
fn display_for(displays: &[platform::Display], id: &MonitorId) -> platform::Display {
    displays
        .iter()
        .find(|display| {
            display
                .id
                .as_deref()
                .is_some_and(|path| path.eq_ignore_ascii_case(&id.0))
        })
        .or_else(|| displays.iter().find(|display| display.primary))
        .or_else(|| displays.first())
        .cloned()
        .unwrap_or(platform::Display {
            id: None,
            work_area: Rect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            scale: 1.0,
            primary: true,
        })
}

/// Windows display helpers. Other systems have no OSD window style.
#[cfg(windows)]
mod platform {
    use std::mem::size_of;
    use std::ptr;

    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        DISPLAY_DEVICEW, EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR,
        MONITORINFOEXW,
    };
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
    use windows::core::{BOOL, PCWSTR};

    use crate::window_style::Rect;

    /// `EDD_GET_DEVICE_INTERFACE_NAME`: report the monitor's device path.
    const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 1;

    /// One display as Windows describes it.
    #[derive(Debug, Clone)]
    pub struct Display {
        /// The monitor's device path, when Windows reports one.
        pub id: Option<String>,
        /// Work area in physical pixels, without the taskbar.
        pub work_area: Rect,
        /// DPI scale, where 1.0 is 96 DPI.
        pub scale: f32,
        /// Whether this is the primary monitor.
        pub primary: bool,
    }

    /// Every monitor currently attached to the desktop.
    pub fn displays() -> Vec<Display> {
        hmonitors()
            .into_iter()
            .filter_map(display)
            .collect::<Vec<_>>()
    }

    /// Read one monitor's work area, device path and DPI scale.
    fn display(hmonitor: HMONITOR) -> Option<Display> {
        let info = monitor_info(hmonitor)?;
        let rect = info.monitorInfo.rcWork;
        let primary = info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0;
        Some(Display {
            id: device_path(&info),
            work_area: Rect {
                left: rect.left,
                top: rect.top,
                right: rect.right,
                bottom: rect.bottom,
            },
            scale: dpi_scale(hmonitor),
            primary,
        })
    }

    /// The device path of the monitor that contains the cursor, if any.
    pub fn monitor_at_cursor() -> Option<String> {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromPoint};
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

        let mut point = POINT::default();
        // SAFETY: `point` is a live POINT on the stack and the call only writes it.
        if unsafe { GetCursorPos(&mut point) }.is_err() {
            return None;
        }
        // SAFETY: no pointer arguments; the returned handle is only read below.
        let hmonitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONULL) };
        if hmonitor.is_invalid() {
            return None;
        }
        device_path(&monitor_info(hmonitor)?)
    }

    /// The extended information Windows keeps for a monitor handle.
    fn monitor_info(hmonitor: HMONITOR) -> Option<MONITORINFOEXW> {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: `info` is a zeroed MONITORINFOEXW with `cbSize` set, and
        // GetMonitorInfoW only writes into it.
        unsafe { GetMonitorInfoW(hmonitor, &mut info.monitorInfo) }
            .ok()
            .ok()?;
        Some(info)
    }

    /// Every monitor attached to the desktop (`EnumDisplayMonitors`).
    fn hmonitors() -> Vec<HMONITOR> {
        unsafe extern "system" fn collect(
            hmonitor: HMONITOR,
            _hdc: HDC,
            _rect: *mut RECT,
            data: LPARAM,
        ) -> BOOL {
            // SAFETY: `data` is the pointer to the caller's list passed below.
            // The list outlives the call and is not used anywhere else meanwhile.
            let monitors = unsafe { &mut *(data.0 as *mut Vec<HMONITOR>) };
            monitors.push(hmonitor);
            BOOL(1)
        }

        let mut monitors = Vec::new();
        // SAFETY: no device context and no clip rectangle select every monitor,
        // and `collect` only writes into `monitors`.
        let found = unsafe {
            EnumDisplayMonitors(
                None,
                None,
                Some(collect),
                LPARAM(ptr::from_mut(&mut monitors) as isize),
            )
        };
        if found.as_bool() {
            monitors
        } else {
            Vec::new()
        }
    }

    /// The device interface path of the display behind a monitor handle.
    fn device_path(info: &MONITORINFOEXW) -> Option<String> {
        let mut device = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        // SAFETY: `device` is a zeroed DISPLAY_DEVICEW with `cb` set, and the
        // device name is the NUL-terminated string Windows just returned.
        let found = unsafe {
            EnumDisplayDevicesW(
                PCWSTR(info.szDevice.as_ptr()),
                0,
                &mut device,
                EDD_GET_DEVICE_INTERFACE_NAME,
            )
        };
        if !found.as_bool() {
            return None;
        }
        let path = utf16(&device.DeviceID);
        (!path.is_empty()).then_some(path)
    }

    /// The monitor's effective DPI scale, falling back to 100 %.
    fn dpi_scale(hmonitor: HMONITOR) -> f32 {
        let mut x = 0u32;
        let mut y = 0u32;
        // SAFETY: `hmonitor` is live and both out-pointers are valid u32s.
        let result = unsafe { GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) };
        if result.is_ok() && x > 0 {
            x as f32 / 96.0
        } else {
            1.0
        }
    }

    /// Decode a NUL-terminated UTF-16 string from Windows.
    fn utf16(text: &[u16]) -> String {
        let end = text
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(text.len());
        String::from_utf16_lossy(&text[..end]).trim().to_string()
    }
}

/// Other systems have no monitor list; the pill uses a default screen.
#[cfg(not(windows))]
mod platform {
    use crate::window_style::Rect;

    /// One display as Windows would describe it.
    #[derive(Debug, Clone)]
    pub struct Display {
        /// The monitor's device path, when the system reports one.
        pub id: Option<String>,
        /// Work area in physical pixels, without the taskbar.
        pub work_area: Rect,
        /// DPI scale, where 1.0 is 96 DPI.
        pub scale: f32,
        /// Whether this is the primary monitor.
        pub primary: bool,
    }

    /// No display API outside Windows, so the popup falls back to one screen.
    pub fn displays() -> Vec<Display> {
        Vec::new()
    }

    /// There is no monitor under the cursor outside Windows.
    pub fn monitor_at_cursor() -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id() -> MonitorId {
        MonitorId(r"\\?\DISPLAY#CND60D2#5&249ec5&0&UID4352#{e6f07b5f}".into())
    }

    fn work_area() -> Rect {
        Rect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        }
    }

    #[test]
    fn the_pill_sits_bottom_centre_of_the_work_area() {
        assert_eq!(
            pill_rect(work_area(), 1.0),
            Rect {
                left: 792,
                top: 932,
                right: 1128,
                bottom: 1008,
            }
        );
    }

    #[test]
    fn the_pill_scales_with_the_monitor_dpi() {
        assert_eq!(
            pill_rect(work_area(), 1.5),
            Rect {
                left: 708,
                top: 878,
                right: 1212,
                bottom: 992,
            }
        );
    }

    #[test]
    fn the_pill_follows_a_monitor_left_of_the_primary_one() {
        let area = Rect {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
        };

        assert_eq!(
            pill_rect(area, 1.0),
            Rect {
                left: -1128,
                top: 932,
                right: -792,
                bottom: 1008,
            }
        );
    }

    #[test]
    fn the_pill_is_centred_on_a_scaled_screen_right_of_the_primary_one() {
        // The setup from the issue, as Windows lays it out: an MSI 1920x1080
        // at 100 % at the origin, and the laptop panel at 125 % to its right,
        // starting above y = 0. Windows reports the laptop's physical work
        // area as 1920, -120, 1920x1140; the pill belongs at 2670, 885.
        let area = Rect {
            left: 1920,
            top: -120,
            right: 3840,
            bottom: 1020,
        };

        let rect = pill_rect(area, 1.25);

        assert_eq!(
            rect,
            Rect {
                left: 2670,
                top: 885,
                right: 3090,
                bottom: 980,
            }
        );

        // Centre and gap are the same in logical pixels: 768 of the screen's
        // 1536, and 32 above the work area's bottom.
        let centre = ((rect.left + rect.right) / 2 - area.left) as f32 / 1.25;
        let above_bottom = (area.bottom - rect.bottom) as f32 / 1.25;
        assert_eq!(centre, 768.0);
        assert_eq!(above_bottom, BOTTOM_MARGIN as f32);
    }

    #[test]
    fn a_small_work_area_keeps_the_pill_inside() {
        let area = Rect {
            left: 100,
            top: 50,
            right: 500,
            bottom: 350,
        };
        let rect = pill_rect(area, 1.0);

        assert_eq!(rect.left, 132);
        assert_eq!(rect.top, 242);
        assert!(rect.right <= area.right);
        assert!(rect.bottom <= area.bottom);
    }

    #[test]
    fn a_work_area_smaller_than_the_pill_still_gets_a_valid_rect() {
        let area = Rect {
            left: 0,
            top: 0,
            right: 200,
            bottom: 100,
        };

        assert_eq!(
            pill_rect(area, 1.0),
            Rect {
                left: 0,
                top: 0,
                right: 336,
                bottom: 76,
            }
        );
    }

    #[test]
    fn a_broken_dpi_scale_is_treated_as_100_percent() {
        assert_eq!(pill_rect(work_area(), 0.0), pill_rect(work_area(), 1.0));
        assert_eq!(
            pill_rect(work_area(), f32::NAN),
            pill_rect(work_area(), 1.0)
        );
        assert_eq!(
            pill_rect(work_area(), f32::INFINITY),
            pill_rect(work_area(), 1.0)
        );
    }

    #[test]
    fn placement_accepts_a_logical_size_and_margin() {
        let size = Size {
            width: 100,
            height: 50,
        };

        assert_eq!(
            pill_rect_for(work_area(), 1.0, size, 10),
            Rect {
                left: 910,
                top: 980,
                right: 1010,
                bottom: 1030,
            }
        );
    }

    #[test]
    fn hotkeys_profiles_and_tray_scroll_show_the_popup() {
        assert!(OsdSource::Hotkey.shows_osd());
        assert!(OsdSource::Profile.shows_osd());
        assert!(OsdSource::TrayScroll.shows_osd());
    }

    #[test]
    fn auto_brightness_and_sliders_do_not_show_the_popup() {
        assert!(!OsdSource::Auto.shows_osd());
        assert!(!OsdSource::Slider.shows_osd());

        let changes = [(id(), 40)];
        assert!(!should_show(true, OsdSource::Auto, &changes));
        assert!(!should_show(true, OsdSource::Slider, &changes));
        assert!(should_show(true, OsdSource::Hotkey, &changes));
        assert!(should_show(true, OsdSource::Profile, &changes));
        assert!(should_show(true, OsdSource::TrayScroll, &changes));
    }

    #[test]
    fn the_feature_switch_turns_every_popup_off() {
        let changes = [(id(), 40)];

        assert!(!should_show(false, OsdSource::Hotkey, &changes));
        assert!(!should_show(false, OsdSource::Profile, &changes));
        assert!(!should_show(false, OsdSource::TrayScroll, &changes));
        assert!(!should_show(true, OsdSource::Hotkey, &[]));
    }

    #[test]
    fn a_visible_pill_updates_without_replaying_the_fade_in() {
        assert_eq!(show_mode(true, false), ShowMode::Update);
        assert_eq!(show_mode(false, false), ShowMode::Reveal);
        assert_eq!(show_mode(true, true), ShowMode::Reveal);
    }

    #[test]
    fn a_first_show_stays_hidden_until_the_pill_is_placed() {
        let mut pill = PillState::default();
        pill.map();

        assert!(!pill.on_placement(false));
        assert!(pill.visible);
        assert!(!pill.placed);
        assert!(!pill.shown);
        assert_eq!(pill.show_mode(), ShowMode::Reveal);

        assert!(pill.on_placement(true));
        assert!(pill.placed);
        assert!(pill.shown);
        assert_eq!(pill.show_mode(), ShowMode::Update);
    }

    #[test]
    fn a_pending_pill_is_not_faded_before_it_is_shown() {
        let mut pill = PillState::default();
        pill.map();
        assert!(!pill.is_active());

        assert!(pill.on_placement(true));
        assert!(pill.is_active());
        assert!(pill.begin_fade());
        assert!(!pill.shown);
        assert!(pill.fading);
        assert!(pill.is_active());

        pill.hide();
        assert!(!pill.visible);
        assert!(!pill.is_active());
    }

    #[test]
    fn a_disabled_popup_never_creates_a_window() {
        let resolved = theme::resolve(
            crate::config::ThemeMode::Light,
            crate::config::AccentChoice::Lumenix,
            theme::SystemTheme::default(),
        );
        let osd = Osd::new(false, resolved);

        assert!(osd.show(OsdSource::Hotkey, &[(id(), 40)]).is_ok());
        assert!(osd.state.borrow().windows.is_empty());
    }
}
