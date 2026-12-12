//! The notification-area icon and its menu.
//!
//! The icon lives on the UI thread. `tray-icon` queues clicks and menu events,
//! and `app.rs` drains that queue from a `slint::Timer`, so no other thread
//! touches Slint. On other systems this module compiles to a no-op.

#[cfg(windows)]
pub use imp::{Action, Tray};

#[cfg(not(windows))]
pub use stub::{Action, Tray};

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::io::{self, Cursor};
    use std::mem::size_of;

    use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    };
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::HSTRING;

    use crate::window_style::Rect;

    /// The light-glyph icon, for a dark taskbar.
    const TRAY_DARK: &[u8] = include_bytes!("../branding/generated/tray-dark.ico");

    /// The dark-glyph icon, for a light taskbar.
    const TRAY_LIGHT: &[u8] = include_bytes!("../branding/generated/tray-light.ico");

    const MENU_OPEN: &str = "open";
    const MENU_AUTOSTART: &str = "autostart";
    const MENU_QUIT: &str = "quit";

    /// What the user asked for by clicking the tray icon or its menu.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Action {
        /// Left-click: show the flyout if it is hidden, hide it if it is open.
        Toggle,
        /// "Open Lumenix" in the right-click menu.
        Open,
        /// "Start with Windows" was toggled; the flag is the new check state.
        SetAutostart(bool),
        /// "Quit" in the right-click menu.
        Quit,
    }

    /// The notification-area icon and its menu.
    pub struct Tray {
        icon: TrayIcon,
        autostart: CheckMenuItem,
    }

    impl Tray {
        /// Create the tray icon with the glyph that matches the taskbar.
        ///
        /// `autostart` is the real registry state at startup.
        pub fn new(autostart: bool) -> io::Result<Self> {
            let bytes = if system_uses_light_theme() {
                TRAY_LIGHT
            } else {
                TRAY_DARK
            };
            let image = load_icon(bytes)?;

            let menu = Menu::new();
            let open = MenuItem::with_id(MENU_OPEN, "Open Lumenix", true, None);
            let autostart_item =
                CheckMenuItem::with_id(MENU_AUTOSTART, "Start with Windows", true, autostart, None);
            let separator = PredefinedMenuItem::separator();
            let quit = MenuItem::with_id(MENU_QUIT, "Quit", true, None);
            menu.append_items(&[&open, &autostart_item, &separator, &quit])
                .map_err(|error| io::Error::other(error.to_string()))?;

            let icon = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_tooltip("Lumenix")
                .with_icon(image)
                // Left-click toggles the flyout; the menu belongs to right-click.
                .with_menu_on_left_click(false)
                .build()
                .map_err(|error| io::Error::other(error.to_string()))?;

            Ok(Self {
                icon,
                autostart: autostart_item,
            })
        }

        /// Show the real autostart state in the menu, e.g. after a failed change.
        pub fn set_autostart(&self, enabled: bool) {
            self.autostart.set_checked(enabled);
        }

        /// Return the next click or menu action, if one is waiting.
        pub fn poll(&self) -> Option<Action> {
            while let Ok(event) = TrayIconEvent::receiver().try_recv() {
                if event.id() != self.icon.id() {
                    continue;
                }
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
                {
                    return Some(Action::Toggle);
                }
            }

            while let Ok(event) = MenuEvent::receiver().try_recv() {
                match event.id.0.as_str() {
                    MENU_OPEN => return Some(Action::Open),
                    // Muda flips the check mark before it sends the event.
                    MENU_AUTOSTART => {
                        return Some(Action::SetAutostart(self.autostart.is_checked()));
                    }
                    MENU_QUIT => return Some(Action::Quit),
                    _ => {}
                }
            }

            None
        }

        /// The icon's screen rectangle, if Windows can locate it.
        ///
        /// Hidden icons in the overflow area may not have one; the flyout then
        /// falls back to its usual taskbar corner.
        pub fn rect(&self) -> Option<Rect> {
            let rect = self.icon.rect()?;
            let left = rect.position.x.round() as i32;
            let top = rect.position.y.round() as i32;
            Some(Rect {
                left,
                top,
                right: left + rect.size.width as i32,
                bottom: top + rect.size.height as i32,
            })
        }
    }

    /// Whether the taskbar uses its light theme, read from Windows settings.
    ///
    /// Missing keys mean the default dark taskbar, which is what Windows 11
    /// uses out of the box.
    fn system_uses_light_theme() -> bool {
        let subkey = HSTRING::from(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
        let value_name = HSTRING::from("SystemUsesLightTheme");
        let mut value = 0u32;
        let mut size = size_of::<u32>() as u32;

        // SAFETY: `subkey` and `value_name` are valid null-terminated strings,
        // `value` points to a live u32, and `size` says how many bytes it has.
        // RegGetValueW only writes into that buffer.
        let result = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &subkey,
                &value_name,
                RRF_RT_REG_DWORD,
                None,
                Some(&mut value as *mut u32 as *mut c_void),
                Some(&mut size),
            )
        };

        result == ERROR_SUCCESS && value != 0
    }

    /// Decode the largest image in an embedded `.ico` for `tray-icon`.
    fn load_icon(bytes: &[u8]) -> io::Result<Icon> {
        let icon_dir = ico::IconDir::read(Cursor::new(bytes))
            .map_err(|error| io::Error::other(error.to_string()))?;
        let entry = icon_dir
            .entries()
            .iter()
            .max_by_key(|entry| entry.width() * entry.height())
            .ok_or_else(|| io::Error::other("the tray icon has no images"))?;
        let image = entry
            .decode()
            .map_err(|error| io::Error::other(error.to_string()))?;
        let width = image.width();
        let height = image.height();

        Icon::from_rgba(image.into_rgba_data(), width, height)
            .map_err(|error| io::Error::other(error.to_string()))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn both_embedded_tray_icons_contain_a_32_pixel_image() {
            for bytes in [TRAY_DARK, TRAY_LIGHT] {
                let icon_dir = ico::IconDir::read(Cursor::new(bytes))
                    .unwrap_or_else(|error| panic!("embedded tray icon should parse: {error}"));
                assert!(
                    icon_dir.entries().iter().any(|entry| entry.width() == 32),
                    "the tray icon should include a 32 px image"
                );
            }
        }
    }
}

#[cfg(not(windows))]
mod stub {
    use std::io;

    use crate::window_style::Rect;

    /// What the user asked for by clicking the tray icon or its menu.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Action {
        Toggle,
        Open,
        SetAutostart(bool),
        Quit,
    }

    /// A tray icon is not available outside Windows.
    pub struct Tray;

    impl Tray {
        /// There is no tray icon to create.
        pub fn new(_autostart: bool) -> io::Result<Self> {
            Ok(Self)
        }

        /// There is no menu to update.
        pub fn set_autostart(&self, _enabled: bool) {}

        /// There are no tray events to poll.
        pub fn poll(&self) -> Option<Action> {
            None
        }

        /// There is no tray icon rectangle.
        pub fn rect(&self) -> Option<Rect> {
            None
        }
    }
}
