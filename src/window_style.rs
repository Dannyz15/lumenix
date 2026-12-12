//! Windows 11 styling for the flyout window.
//!
//! Slint creates the native window; [`apply`] then turns it into a Windows 11
//! flyout: rounded corners, an Acrylic backdrop, dark mode when the UI is dark,
//! no taskbar or Alt+Tab entry, and a spot above the tray icon.
//!
//! The positioning maths in [`position`] and [`position_at_tray`] is pure and
//! tested for every taskbar edge. On other systems the module compiles to
//! no-ops.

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

impl Rect {
    fn width(self) -> i32 {
        self.right - self.left
    }

    fn height(self) -> i32 {
        self.bottom - self.top
    }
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

/// Where to place a flyout of `size` next to the tray icon at `tray`.
///
/// The flyout sits on the side of the icon that faces the work area, with
/// `margin` pixels between them. Along the taskbar it is centred on the icon
/// and clamped to the work area, so an icon near a screen edge cannot push the
/// flyout off screen.
pub fn position_at_tray(
    work_area: Rect,
    edge: TaskbarEdge,
    tray: Rect,
    size: Size,
    margin: i32,
) -> Position {
    let left = work_area.left + margin;
    let top = work_area.top + margin;
    let right = (work_area.right - margin - size.width).max(left);
    let bottom = (work_area.bottom - margin - size.height).max(top);

    match edge {
        TaskbarEdge::Bottom => Position {
            x: clamp(tray.left + (tray.width() - size.width) / 2, left, right),
            y: clamp(tray.top - margin - size.height, top, bottom),
        },
        TaskbarEdge::Top => Position {
            x: clamp(tray.left + (tray.width() - size.width) / 2, left, right),
            y: clamp(tray.bottom + margin, top, bottom),
        },
        TaskbarEdge::Left => Position {
            x: clamp(tray.right + margin, left, right),
            y: clamp(tray.top + (tray.height() - size.height) / 2, top, bottom),
        },
        TaskbarEdge::Right => Position {
            x: clamp(tray.left - margin - size.width, left, right),
            y: clamp(tray.top + (tray.height() - size.height) / 2, top, bottom),
        },
    }
}

fn clamp(value: i32, min: i32, max: i32) -> i32 {
    value.max(min).min(max)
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

/// Style the flyout and place it next to the taskbar and tray icon.
///
/// `tray` is the icon's screen rectangle when Windows reports one. Returns the
/// native window handle for [`is_foreground`], or `None` when the window has no
/// Win32 handle yet.
#[cfg(windows)]
pub fn apply(window: &Window, dark: bool, tray: Option<Rect>) -> Option<isize> {
    platform::apply(window, dark, tray)
}

/// Style the flyout and place it next to the taskbar and tray icon.
///
/// This is a no-op on other systems and always returns `None`.
#[cfg(not(windows))]
pub fn apply(_window: &Window, _dark: bool, _tray: Option<Rect>) -> Option<isize> {
    None
}

/// Move `hwnd` back next to the tray icon, for example after the flyout grew.
#[cfg(windows)]
pub fn reposition(hwnd: isize, tray: Option<Rect>) {
    platform::reposition(hwnd, tray);
}

/// Move `hwnd` back next to the tray icon, for example after the flyout grew.
///
/// This is a no-op on other systems, where [`apply`] returns `None`.
#[cfg(not(windows))]
pub fn reposition(_hwnd: isize, _tray: Option<Rect>) {}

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
        GWL_EXSTYLE, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, SPI_GETWORKAREA,
        SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
        SystemParametersInfoW,
    };
    use windows::core::BOOL;

    use super::{MARGIN, Rect, Size, TaskbarEdge, position, position_at_tray, taskbar_style};

    /// Apply the Windows 11 look to the Slint window and return its HWND.
    ///
    /// Every call is best effort: older Windows versions don't know some DWM
    /// attributes and simply keep the default look.
    pub fn apply(window: &Window, dark: bool, tray: Option<Rect>) -> Option<isize> {
        let handle = window.window_handle();
        let handle = handle.window_handle().ok()?;
        let RawWindowHandle::Win32(raw) = handle.as_raw() else {
            return None;
        };
        let hwnd = HWND(raw.hwnd.get() as *mut c_void);

        // `hwnd` is the live top-level window owned by `window`, which
        // outlives this call. Each function below only reads or changes that
        // window's own style and position.
        hide_from_taskbar(hwnd);
        set_rounded_corners(hwnd);
        set_backdrop(hwnd);
        set_dark_mode(hwnd, dark);
        place_at_taskbar(hwnd, tray);

        // SAFETY: `hwnd` is our own visible window. Windows may refuse to
        // change the foreground window, in which case the flyout stays open
        // until the user clicks it and then clicks elsewhere.
        let _ = unsafe { SetForegroundWindow(hwnd) };

        Some(raw.hwnd.get())
    }

    /// Move an existing window back next to the tray icon.
    pub fn reposition(hwnd: isize, tray: Option<Rect>) {
        // SAFETY: the caller passes a handle returned by `apply`, for a window
        // that is still alive. Only the position changes.
        place_at_taskbar(HWND(hwnd as *mut c_void), tray);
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
        // SAFETY: `hwnd` is a valid window handle for the rest of this call.
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
        let style = taskbar_style(style);

        // SAFETY: same handle; the extended style is valid for any top-level
        // window. Returning the previous style is not needed.
        unsafe {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style);
        }

        // SAFETY: ask Windows to recalculate the frame so the new extended
        // style takes effect. No size or position changes.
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

    /// Move the window next to the tray icon, or to a taskbar corner when the
    /// icon's rectangle is unknown.
    fn place_at_taskbar(hwnd: HWND, tray: Option<Rect>) {
        let Some(work_area) = work_area() else {
            return;
        };
        let Some(size) = window_size(hwnd) else {
            return;
        };
        let edge = taskbar_edge();
        let target = match tray {
            Some(tray) => position_at_tray(work_area, edge, tray, size, MARGIN),
            None => position(work_area, edge, size, MARGIN),
        };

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
    fn bottom_taskbar_places_the_flyout_centred_above_the_tray_icon() {
        let tray = Rect {
            left: 800,
            top: 1040,
            right: 816,
            bottom: 1056,
        };

        assert_eq!(
            position_at_tray(work_area(), TaskbarEdge::Bottom, tray, SIZE, MARGIN),
            Position { x: 628, y: 428 }
        );
    }

    #[test]
    fn bottom_taskbar_clamps_icons_near_both_edges() {
        let left_icon = Rect {
            left: 20,
            top: 1040,
            right: 36,
            bottom: 1056,
        };
        let right_icon = Rect {
            left: 1800,
            top: 1040,
            right: 1816,
            bottom: 1056,
        };

        assert_eq!(
            position_at_tray(work_area(), TaskbarEdge::Bottom, left_icon, SIZE, MARGIN),
            Position { x: 12, y: 428 }
        );
        assert_eq!(
            position_at_tray(work_area(), TaskbarEdge::Bottom, right_icon, SIZE, MARGIN),
            Position { x: 1548, y: 428 }
        );
    }

    #[test]
    fn top_taskbar_places_the_flyout_below_the_tray_icon() {
        let tray = Rect {
            left: 800,
            top: 0,
            right: 816,
            bottom: 16,
        };

        assert_eq!(
            position_at_tray(work_area(), TaskbarEdge::Top, tray, SIZE, MARGIN),
            Position { x: 628, y: 28 }
        );
    }

    #[test]
    fn top_taskbar_clamps_icons_near_both_edges() {
        let left_icon = Rect {
            left: 20,
            top: 0,
            right: 36,
            bottom: 16,
        };
        let right_icon = Rect {
            left: 1800,
            top: 0,
            right: 1816,
            bottom: 16,
        };

        assert_eq!(
            position_at_tray(work_area(), TaskbarEdge::Top, left_icon, SIZE, MARGIN),
            Position { x: 12, y: 28 }
        );
        assert_eq!(
            position_at_tray(work_area(), TaskbarEdge::Top, right_icon, SIZE, MARGIN),
            Position { x: 1548, y: 28 }
        );
    }

    #[test]
    fn left_taskbar_places_the_flyout_right_of_the_tray_icon() {
        let tray = Rect {
            left: 0,
            top: 500,
            right: 16,
            bottom: 516,
        };

        assert_eq!(
            position_at_tray(work_area(), TaskbarEdge::Left, tray, SIZE, MARGIN),
            Position { x: 28, y: 208 }
        );
    }

    #[test]
    fn right_taskbar_places_the_flyout_left_of_the_tray_icon() {
        let tray = Rect {
            left: 1904,
            top: 500,
            right: 1920,
            bottom: 516,
        };

        assert_eq!(
            position_at_tray(work_area(), TaskbarEdge::Right, tray, SIZE, MARGIN),
            Position { x: 1532, y: 208 }
        );
    }

    #[test]
    fn side_taskbars_clamp_icons_near_the_top_and_bottom() {
        let top_icon = Rect {
            left: 0,
            top: 0,
            right: 16,
            bottom: 16,
        };
        let bottom_icon = Rect {
            left: 0,
            top: 1024,
            right: 16,
            bottom: 1040,
        };

        assert_eq!(
            position_at_tray(work_area(), TaskbarEdge::Left, top_icon, SIZE, MARGIN),
            Position { x: 28, y: 12 }
        );
        assert_eq!(
            position_at_tray(work_area(), TaskbarEdge::Left, bottom_icon, SIZE, MARGIN),
            Position { x: 28, y: 428 }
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
