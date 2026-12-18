//! Windows 11 styling for the flyout window.
//!
//! Slint creates the native window; [`apply`] then turns it into a Windows 11
//! flyout: rounded corners, an Acrylic backdrop, dark mode when the UI is dark,
//! no taskbar or Alt+Tab entry, and a spot in the taskbar corner, where
//! Windows shows its own notifications and Quick Settings.
//!
//! The positioning maths in [`position`] is pure and tested for every taskbar
//! edge. On other systems the module compiles to no-ops.

use slint::Window;

/// Distance between the flyout and the work-area edges, in physical pixels.
pub const MARGIN: i32 = 12;

/// The screen edge that the taskbar occupies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskbarEdge {
    Left,
    Top,
    Right,
    Bottom,
}

/// A rectangle in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// The size of the flyout in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub width: i32,
    pub height: i32,
}

/// The top-left corner of the flyout in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    pub x: i32,
    pub y: i32,
}

/// Largest height a flyout can have inside `work_area`, keeping `margin` from
/// both the top and the bottom edge.
pub fn max_height(work_area: Rect, margin: i32) -> i32 {
    (work_area.bottom - work_area.top - 2 * margin).max(0)
}

/// Where to place a flyout of `size` inside `work_area`, next to the taskbar.
///
/// The flyout sits at the end of the taskbar: bottom-right for a bottom
/// taskbar, top-right for a top one, bottom-left for a left one and
/// bottom-right for a right one. It keeps `margin` pixels from the work-area
/// edges, and never leaves the work area, even when the flyout is larger than
/// it.
pub fn position(work_area: Rect, edge: TaskbarEdge, size: Size, margin: i32) -> Position {
    let left = work_area.left + margin;
    let top = work_area.top + margin;
    let right = (work_area.right - margin - size.width).max(left);
    let bottom = (work_area.bottom - margin - size.height).max(top);

    match edge {
        TaskbarEdge::Left => Position { x: left, y: bottom },
        TaskbarEdge::Top => Position { x: right, y: top },
        TaskbarEdge::Right | TaskbarEdge::Bottom => Position {
            x: right,
            y: bottom,
        },
    }
}

/// The extended style that keeps the flyout out of the taskbar and Alt+Tab.
///
/// Windows lets `WS_EX_APPWINDOW` override `WS_EX_TOOLWINDOW`, so both matter:
/// set the tool-window bit and clear the app-window bit. winit adds the latter
/// again when a hidden window is shown, which is why this runs on every show.
#[cfg(windows)]
fn taskbar_style(style: isize) -> isize {
    use windows::Win32::UI::WindowsAndMessaging::{WS_EX_APPWINDOW, WS_EX_TOOLWINDOW};

    (style | WS_EX_TOOLWINDOW.0 as isize) & !(WS_EX_APPWINDOW.0 as isize)
}

/// The extended style of the on-screen popup.
///
/// It must never take focus, must be click-through, must draw over every
/// window and must not get a taskbar button or an Alt+Tab entry. As with the
/// flyout, `WS_EX_APPWINDOW` has to be cleared as well as setting the tool
/// window bit.
#[cfg(windows)]
fn osd_style(style: isize) -> isize {
    use windows::Win32::UI::WindowsAndMessaging::{
        WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
    };

    (style
        | WS_EX_NOACTIVATE.0 as isize
        | WS_EX_TRANSPARENT.0 as isize
        | WS_EX_LAYERED.0 as isize
        | WS_EX_TOOLWINDOW.0 as isize)
        & !(WS_EX_APPWINDOW.0 as isize)
}

/// Style the flyout and place it in the taskbar corner.
///
/// Returns the native window handle for [`is_foreground`], or `None` when the window has no
/// Win32 handle yet.
#[cfg(windows)]
pub fn apply(window: &Window, dark: bool) -> Option<isize> {
    platform::apply(window, dark)
}

/// Style the flyout and place it in the taskbar corner.
///
/// This is a no-op on other systems and always returns `None`.
#[cfg(not(windows))]
pub fn apply(_window: &Window, _dark: bool) -> Option<isize> {
    None
}

/// Switch an open window between the light and dark title bar.
///
/// This only changes the DWM dark-mode attribute, so a live theme change does
/// not move the flyout or grab the foreground again.
#[cfg(windows)]
pub fn apply_dark_mode(window: &Window, dark: bool) {
    platform::apply_dark_mode(window, dark);
}

/// Switch an open window between the light and dark title bar.
///
/// This is a no-op on other systems.
#[cfg(not(windows))]
pub fn apply_dark_mode(_window: &Window, _dark: bool) {}

/// Style the Settings window: rounded corners and a matching title bar.
///
/// Unlike the flyout, the Settings window keeps its normal frame and taskbar
/// button. Returns the native handle for [`bring_to_front`].
#[cfg(windows)]
pub fn apply_settings(window: &Window, dark: bool) -> Option<isize> {
    platform::apply_settings(window, dark)
}

/// Style the Settings window.
///
/// This is a no-op on other systems and always returns `None`.
#[cfg(not(windows))]
pub fn apply_settings(_window: &Window, _dark: bool) -> Option<isize> {
    None
}

/// Style the on-screen popup: always on top, click-through and never focused.
///
/// Call this once per native window, when its handle first exists and before
/// the popup content is revealed. Calling it again while the pill is mapped
/// would make Windows redraw the frame and can flash a default window frame.
#[cfg(windows)]
pub fn apply_osd(window: &Window) -> Option<isize> {
    platform::apply_osd(window)
}

/// Style the on-screen popup.
///
/// This is a no-op on other systems and always returns `None`.
#[cfg(not(windows))]
pub fn apply_osd(_window: &Window) -> Option<isize> {
    None
}

/// Show a hidden on-screen popup without activating it.
///
/// Slint's `Window::show()` calls winit's `set_visible(true)`, which shows a
/// hidden window with `SW_SHOW` and can take the foreground. Showing the
/// native window with `SW_SHOWNOACTIVATE` first means the later `SW_SHOW`
/// finds it already visible and does not activate it, so the popup never
/// takes focus from the app in front. Returns `false` when Slint has not
/// created the native window yet.
#[cfg(windows)]
pub fn show_osd_no_activate(window: &Window) -> bool {
    platform::show_osd_no_activate(window)
}

/// Outside Windows there is no native activation to avoid.
#[cfg(not(windows))]
pub fn show_osd_no_activate(_window: &Window) -> bool {
    true
}

/// Whether Slint has created the native window behind `window`.
///
/// Slint creates the native window on a later event-loop pass than `show()`,
/// so code that has to act on the real HWND (moving a window to another
/// monitor) must retry until this returns `true`.
#[cfg(windows)]
pub fn has_native_window(window: &Window) -> bool {
    platform::has_native_window(window)
}

/// Windows only: other systems have no behaviour to wait for.
#[cfg(not(windows))]
pub fn has_native_window(_window: &Window) -> bool {
    true
}

/// The foreground window, so a newly created popup can give focus back.
#[cfg(windows)]
pub fn foreground_window() -> Option<isize> {
    platform::foreground_window()
}

/// There is no foreground window to remember outside Windows.
#[cfg(not(windows))]
pub fn foreground_window() -> Option<isize> {
    None
}

/// Give focus back to the window that had it before a popup appeared.
#[cfg(windows)]
pub fn restore_foreground(hwnd: Option<isize>) {
    platform::restore_foreground(hwnd);
}

/// There is no foreground window to restore outside Windows.
#[cfg(not(windows))]
pub fn restore_foreground(_hwnd: Option<isize>) {}

/// Bring the Settings window to the foreground when it is opened again.
#[cfg(windows)]
pub fn bring_to_front(hwnd: isize) {
    platform::bring_to_front(hwnd);
}

/// Bring the Settings window to the foreground.
///
/// This is a no-op on other systems, where [`apply_settings`] returns `None`.
#[cfg(not(windows))]
pub fn bring_to_front(_hwnd: isize) {}

/// The maximum flyout height in physical pixels for the taskbar's screen.
///
/// Uses the same work area as [`reposition`], minus [`MARGIN`] above and below.
#[cfg(windows)]
pub fn max_flyout_height() -> Option<i32> {
    platform::max_flyout_height()
}

/// The maximum flyout height, when the platform can report a work area.
#[cfg(not(windows))]
pub fn max_flyout_height() -> Option<i32> {
    None
}

/// Move `hwnd` back to the taskbar corner, for example after the flyout grew.
#[cfg(windows)]
pub fn reposition(hwnd: isize) {
    platform::reposition(hwnd);
}

/// Move `hwnd` back to the taskbar corner, for example after the flyout grew.
///
/// This is a no-op on other systems, where [`apply`] returns `None`.
#[cfg(not(windows))]
pub fn reposition(_hwnd: isize) {}

/// Whether `hwnd` (returned by [`apply`]) is the foreground window.
#[cfg(windows)]
pub fn is_foreground(hwnd: isize) -> bool {
    platform::is_foreground(hwnd)
}

/// Whether `hwnd` (returned by [`apply`]) is the foreground window.
///
/// Always false on other systems, where [`apply`] returns `None`.
#[cfg(not(windows))]
pub fn is_foreground(_hwnd: isize) -> bool {
    false
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;
    use std::mem::size_of;

    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use slint::Window;
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Dwm::{
        DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
    };
    use windows::Win32::UI::Shell::{
        ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_GETTASKBARPOS, APPBARDATA, SHAppBarMessage,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, HWND_TOPMOST,
        SPI_GETWORKAREA, SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
        SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
        SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, SystemParametersInfoW,
    };
    use windows::core::BOOL;

    use super::{MARGIN, Rect, Size, TaskbarEdge, max_height, osd_style, position, taskbar_style};

    /// Apply the Windows 11 look to the Slint window and return its HWND.
    ///
    /// Every call is best effort: older Windows versions don't know some DWM
    /// attributes and simply keep the default look.
    pub fn apply(window: &Window, dark: bool) -> Option<isize> {
        let (hwnd, native) = native_hwnd(window)?;

        // `hwnd` is the live top-level window owned by `window`, which
        // outlives this call. Each function below only reads or changes that
        // window's own style and position.
        hide_from_taskbar(hwnd);
        set_rounded_corners(hwnd);
        set_backdrop(hwnd);
        set_dark_mode(hwnd, dark);
        place_at_taskbar(hwnd);

        // SAFETY: `hwnd` is our own visible window. Windows may refuse to
        // change the foreground window, in which case the flyout stays open
        // until the user clicks it and then clicks elsewhere.
        let _ = unsafe { SetForegroundWindow(hwnd) };

        Some(native)
    }

    /// Style the Settings window without hiding it from the taskbar.
    pub fn apply_settings(window: &Window, dark: bool) -> Option<isize> {
        let (hwnd, native) = native_hwnd(window)?;
        set_rounded_corners(hwnd);
        set_dark_mode(hwnd, dark);
        Some(native)
    }

    /// Style the on-screen popup once and raise it above other windows.
    pub fn apply_osd(window: &Window) -> Option<isize> {
        let (hwnd, native) = native_hwnd(window)?;
        style_osd(hwnd);
        raise_above_other_windows(hwnd);
        Some(native)
    }

    /// Show a hidden on-screen popup without giving it the foreground.
    pub fn show_osd_no_activate(window: &Window) -> bool {
        let Some((hwnd, _)) = native_hwnd(window) else {
            return false;
        };
        // SAFETY: `hwnd` is our own hidden popup window. `SW_SHOWNOACTIVATE`
        // maps it without activating it or moving the foreground window.
        let _ = unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
        true
    }

    /// Whether Slint has created the native window yet.
    pub fn has_native_window(window: &Window) -> bool {
        native_hwnd(window).is_some()
    }

    /// The current foreground window, if there is one.
    pub fn foreground_window() -> Option<isize> {
        // SAFETY: GetForegroundWindow only reads the foreground window.
        let hwnd = unsafe { GetForegroundWindow() };
        (!hwnd.0.is_null()).then_some(hwnd.0 as isize)
    }

    /// Give focus back after a new popup created its window.
    pub fn restore_foreground(hwnd: Option<isize>) {
        let Some(hwnd) = hwnd else {
            return;
        };
        // SAFETY: the caller passes the foreground window it just read. If that
        // app has closed in the meantime, Windows ignores the request.
        let _ = unsafe { SetForegroundWindow(HWND(hwnd as *mut c_void)) };
    }

    /// Change only the title-bar theme of an already styled window.
    pub fn apply_dark_mode(window: &Window, dark: bool) {
        if let Some((hwnd, _)) = native_hwnd(window) {
            set_dark_mode(hwnd, dark);
        }
    }

    /// Bring the Settings window to the foreground.
    pub fn bring_to_front(hwnd: isize) {
        // SAFETY: the caller passes a handle returned by `apply_settings`,
        // for a window that is still alive.
        let _ = unsafe { SetForegroundWindow(HWND(hwnd as *mut c_void)) };
    }

    /// The native handle of a Slint window, if it has one yet.
    fn native_hwnd(window: &Window) -> Option<(HWND, isize)> {
        let handle = window.window_handle();
        let handle = handle.window_handle().ok()?;
        let RawWindowHandle::Win32(raw) = handle.as_raw() else {
            return None;
        };
        let native = raw.hwnd.get();
        Some((HWND(native as *mut c_void), native))
    }

    /// Move an existing window back to the taskbar corner.
    pub fn reposition(hwnd: isize) {
        // SAFETY: the caller passes a handle returned by `apply`, for a window
        // that is still alive. Only the position changes.
        place_at_taskbar(HWND(hwnd as *mut c_void));
    }

    /// The largest flyout height that fits in the taskbar screen's work area.
    pub fn max_flyout_height() -> Option<i32> {
        work_area().map(|area| max_height(area, MARGIN))
    }

    /// Whether the window still has the foreground, used to close the flyout
    /// when the user clicks elsewhere.
    pub fn is_foreground(hwnd: isize) -> bool {
        // SAFETY: comparing window handles is safe. A stale handle simply
        // never matches the foreground window.
        unsafe { GetForegroundWindow() == HWND(hwnd as *mut c_void) }
    }

    /// Remove the window from the taskbar and from Alt+Tab.
    fn hide_from_taskbar(hwnd: HWND) {
        let style = extended_style(hwnd);
        apply_extended_style(hwnd, taskbar_style(style));
    }

    /// Add the no-activate, click-through and tool-window bits to the popup.
    fn style_osd(hwnd: HWND) {
        let style = extended_style(hwnd);
        apply_extended_style(hwnd, osd_style(style));
    }

    /// Read a window's extended style.
    fn extended_style(hwnd: HWND) -> isize {
        // SAFETY: `hwnd` is a live window handle; reading GWL_EXSTYLE has no
        // side effects.
        unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) }
    }

    /// Write an extended style and make Windows apply it at once.
    fn apply_extended_style(hwnd: HWND, style: isize) {
        // SAFETY: same handle; the extended style is valid for any top-level
        // window. Returning the previous style is not needed.
        unsafe {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style);
        }

        // SAFETY: ask Windows to recalculate the frame so the new extended
        // style takes effect. No size, position or z-order changes.
        let _ = unsafe {
            SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
            )
        };
    }

    /// Put the popup on top without activating it.
    fn raise_above_other_windows(hwnd: HWND) {
        // SAFETY: `hwnd` is live. HWND_TOPMOST only changes the z-order, and
        // SWP_NOACTIVATE keeps the user's app focused.
        let _ = unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOOWNERZORDER | SWP_NOSIZE,
            )
        };
    }

    /// Round the window corners like every Windows 11 top-level window.
    fn set_rounded_corners(hwnd: HWND) {
        set_dwm_attribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &DWMWCP_ROUND);
    }

    /// Give the window an Acrylic backdrop, as Windows 11 flyouts have.
    fn set_backdrop(hwnd: HWND) {
        set_dwm_attribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &DWMSBT_TRANSIENTWINDOW);
    }

    /// Tell DWM whether the window is dark, to match the UI's palette.
    fn set_dark_mode(hwnd: HWND, dark: bool) {
        set_dwm_attribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &BOOL::from(dark));
    }

    /// Set one DWM window attribute, ignoring unsupported attributes.
    fn set_dwm_attribute<T>(hwnd: HWND, attribute: DWMWINDOWATTRIBUTE, value: &T) {
        // SAFETY: `value` points to a live value of the type the attribute
        // expects; DWM copies `size_of::<T>()` bytes from it before returning.
        let _ = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                attribute,
                value as *const T as *const c_void,
                size_of::<T>() as u32,
            )
        };
    }

    /// Move the window to the taskbar corner, like a Windows notification.
    ///
    /// The corner doesn't depend on where the tray icon is, so the flyout
    /// opens in the same place when the icon sits in the overflow area.
    fn place_at_taskbar(hwnd: HWND) {
        let Some(work_area) = work_area() else {
            return;
        };
        let Some(size) = window_size(hwnd) else {
            return;
        };
        let edge = taskbar_edge();
        let target = position(work_area, edge, size, MARGIN);

        // SAFETY: `hwnd` is valid and `target` is a plain screen position.
        let _ = unsafe {
            SetWindowPos(
                hwnd,
                None,
                target.x,
                target.y,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
            )
        };
    }

    /// The physical size of the window, including any frame.
    fn window_size(hwnd: HWND) -> Option<Size> {
        let mut rect = RECT::default();
        // SAFETY: `GetWindowRect` writes the window's screen rectangle into the
        // RECT we pass by pointer.
        unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
        Some(Size {
            width: rect.right - rect.left,
            height: rect.bottom - rect.top,
        })
    }

    /// The work area of the primary monitor, without the taskbar.
    fn work_area() -> Option<Rect> {
        let mut rect = RECT::default();
        // SAFETY: SPI_GETWORKAREA writes one RECT through the pointer we pass.
        unsafe {
            SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some(&mut rect as *mut RECT as *mut c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        }
        .ok()?;
        Some(Rect {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        })
    }

    /// The edge of the primary monitor that the taskbar occupies.
    fn taskbar_edge() -> TaskbarEdge {
        let mut data = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            ..Default::default()
        };
        // SAFETY: `ABM_GETTASKBARPOS` reads `cbSize` and writes the taskbar
        // rectangle and edge into `data`.
        let found = unsafe { SHAppBarMessage(ABM_GETTASKBARPOS, &mut data) } != 0;
        if !found {
            return TaskbarEdge::Bottom;
        }

        match data.uEdge {
            ABE_TOP => TaskbarEdge::Top,
            ABE_LEFT => TaskbarEdge::Left,
            ABE_RIGHT => TaskbarEdge::Right,
            _ => TaskbarEdge::Bottom,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Size = Size {
        width: 360,
        height: 600,
    };

    fn work_area() -> Rect {
        Rect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        }
    }

    #[cfg(windows)]
    #[test]
    fn taskbar_style_sets_toolwindow_and_clears_appwindow() {
        // The real flyout had both WS_EX_TOOLWINDOW (0x80) and
        // WS_EX_APPWINDOW (0x40000); the latter forces a taskbar button.
        assert_eq!(taskbar_style(0x40190), 0x190);
        assert_eq!(taskbar_style(0), 0x80);
        // Unrelated extended-style bits are preserved.
        assert_eq!(taskbar_style(0x40100), 0x180);
    }

    #[cfg(windows)]
    #[test]
    fn osd_style_sets_noactivate_layered_transparent_and_toolwindow() {
        // WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT |
        // WS_EX_TOOLWINDOW, with the app-window bit cleared.
        assert_eq!(osd_style(0x40000), 0x0808_00A0);
        assert_eq!(osd_style(0), 0x0808_00A0);
        // Unrelated extended-style bits are preserved.
        assert_eq!(osd_style(0x40100), 0x0808_01A0);
    }

    #[test]
    fn max_height_keeps_the_usual_margin_inside_the_work_area() {
        assert_eq!(max_height(work_area(), MARGIN), 1016);
        let tiny = Rect {
            left: 0,
            top: 0,
            right: 100,
            bottom: 20,
        };
        assert_eq!(max_height(tiny, MARGIN), 0);
    }

    #[test]
    fn bottom_taskbar_places_the_flyout_bottom_right() {
        assert_eq!(
            position(work_area(), TaskbarEdge::Bottom, SIZE, MARGIN),
            Position { x: 1548, y: 428 }
        );
    }

    #[test]
    fn top_taskbar_places_the_flyout_top_right() {
        assert_eq!(
            position(work_area(), TaskbarEdge::Top, SIZE, MARGIN),
            Position { x: 1548, y: 12 }
        );
    }

    #[test]
    fn left_taskbar_places_the_flyout_bottom_left() {
        assert_eq!(
            position(work_area(), TaskbarEdge::Left, SIZE, MARGIN),
            Position { x: 12, y: 428 }
        );
    }

    #[test]
    fn right_taskbar_places_the_flyout_bottom_right() {
        assert_eq!(
            position(work_area(), TaskbarEdge::Right, SIZE, MARGIN),
            Position { x: 1548, y: 428 }
        );
    }

    #[test]
    fn position_follows_a_work_area_with_a_negative_origin() {
        // A monitor left of the primary one has a negative x origin, and one
        // above it a negative y origin.
        let area = Rect {
            left: -1920,
            top: -200,
            right: 0,
            bottom: 840,
        };

        assert_eq!(
            position(area, TaskbarEdge::Left, SIZE, MARGIN),
            Position { x: -1908, y: 228 }
        );
        assert_eq!(
            position(area, TaskbarEdge::Right, SIZE, MARGIN),
            Position { x: -372, y: 228 }
        );
        assert_eq!(
            position(area, TaskbarEdge::Top, SIZE, MARGIN),
            Position { x: -372, y: -188 }
        );
    }

    #[test]
    fn oversized_flyout_stays_inside_the_work_area() {
        let area = Rect {
            left: 0,
            top: 0,
            right: 400,
            bottom: 300,
        };
        let size = Size {
            width: 500,
            height: 400,
        };

        assert_eq!(
            position(area, TaskbarEdge::Bottom, size, MARGIN),
            Position { x: 12, y: 12 }
        );
        assert_eq!(
            position(area, TaskbarEdge::Top, size, MARGIN),
            Position { x: 12, y: 12 }
        );
    }
}
