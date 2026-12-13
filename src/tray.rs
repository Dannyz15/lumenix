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
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::io::{self, Cursor};
    use std::mem::size_of;

    use tray_icon::menu::{
        CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu,
    };
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    };
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::HSTRING;

    use crate::profiles::Profile;

    /// The light-glyph icon, for a dark taskbar.
    const TRAY_DARK: &[u8] = include_bytes!("../branding/generated/tray-dark.ico");

    /// The dark-glyph icon, for a light taskbar.
    const TRAY_LIGHT: &[u8] = include_bytes!("../branding/generated/tray-light.ico");

    const MENU_OPEN: &str = "open";
    const MENU_PROFILES: &str = "profiles";
    const MENU_NO_PROFILES: &str = "profiles-empty";
    const MENU_CHECK_UPDATES: &str = "check-updates";
    const MENU_INSTALL_UPDATE: &str = "install-update";
    const MENU_SETTINGS: &str = "settings";
    const MENU_AUTOSTART: &str = "autostart";
    const MENU_QUIT: &str = "quit";

    /// Position of the update item, after Open, Profiles and Check for updates.
    const INSTALL_POSITION: usize = 3;

    /// What the user asked for by clicking the tray icon or its menu.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum Action {
        /// Left-click: show the flyout if it is hidden, hide it if it is open.
        Toggle,
        /// "Open Lumenix" in the right-click menu.
        Open,
        /// A profile in the "Profiles" submenu was chosen.
        ApplyProfile(String),
        /// "Check for updates" in the right-click menu.
        CheckForUpdates,
        /// "Install update v0.x.y" in the right-click menu.
        InstallUpdate,
        /// "Settings…" in the right-click menu.
        Settings,
        /// "Start with Windows" was toggled; the flag is the new check state.
        SetAutostart(bool),
        /// "Quit" in the right-click menu.
        Quit,
    }

    /// The notification-area icon and its menu.
    pub struct Tray {
        icon: TrayIcon,
        menu: Menu,
        autostart: CheckMenuItem,
        profiles_menu: Submenu,
        install_update: MenuItem,
        /// The version in the install item, or `None` while it is not in the menu.
        install_version: RefCell<Option<String>>,
        /// The generated menu IDs and profile names, rebuilt with the menu.
        profile_items: RefCell<Vec<(MenuId, String)>>,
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
            let profiles_menu = Submenu::with_id(MENU_PROFILES, "Profiles", true);
            let check_updates =
                MenuItem::with_id(MENU_CHECK_UPDATES, "Check for updates", true, None);
            let settings = MenuItem::with_id(MENU_SETTINGS, "Settings…", true, None);
            let autostart_item =
                CheckMenuItem::with_id(MENU_AUTOSTART, "Start with Windows", true, autostart, None);
            let separator = PredefinedMenuItem::separator();
            let quit = MenuItem::with_id(MENU_QUIT, "Quit", true, None);
            menu.append_items(&[
                &open,
                &profiles_menu,
                &check_updates,
                &settings,
                &autostart_item,
                &separator,
                &quit,
            ])
            .map_err(|error| io::Error::other(error.to_string()))?;

            // The install item is added only while an update is available.
            let install_update =
                MenuItem::with_id(MENU_INSTALL_UPDATE, "Install update", true, None);

            let icon = TrayIconBuilder::new()
                .with_menu(Box::new(menu.clone()))
                .with_tooltip("Lumenix")
                .with_icon(image)
                // Left-click toggles the flyout; the menu belongs to right-click.
                .with_menu_on_left_click(false)
                .build()
                .map_err(|error| io::Error::other(error.to_string()))?;

            Ok(Self {
                icon,
                menu,
                autostart: autostart_item,
                profiles_menu,
                install_update,
                install_version: RefCell::new(None),
                profile_items: RefCell::new(Vec::new()),
            })
        }

        /// Show the real autostart state in the menu, e.g. after a failed change.
        pub fn set_autostart(&self, enabled: bool) {
            self.autostart.set_checked(enabled);
        }

        /// Rebuild the "Profiles" submenu with one check item per profile.
        ///
        /// The active profile is checked. An empty list shows a disabled
        /// placeholder instead of an empty submenu.
        pub fn set_profiles(&self, profiles: &[Profile], active: Option<&str>) -> io::Result<()> {
            while self.profiles_menu.remove_at(0).is_some() {}

            let mut items = self.profile_items.borrow_mut();
            items.clear();

            if profiles.is_empty() {
                let empty = MenuItem::with_id(MENU_NO_PROFILES, "No profiles yet", false, None);
                self.profiles_menu
                    .append(&empty)
                    .map_err(|error| io::Error::other(error.to_string()))?;
                return Ok(());
            }

            for profile in profiles {
                let checked = active.is_some_and(|name| same_name(name, &profile.name));
                let item = CheckMenuItem::new(menu_label(&profile.name), true, checked, None);
                items.push((item.id().clone(), profile.name.clone()));
                self.profiles_menu
                    .append(&item)
                    .map_err(|error| io::Error::other(error.to_string()))?;
            }

            Ok(())
        }

        /// Show or remove the "Install update v0.x.y" item.
        ///
        /// `version` is `None` when there is nothing to install, for example
        /// after the user skipped the version or a newer check found nothing.
        pub fn set_update(&self, version: Option<&str>) -> io::Result<()> {
            let label = version.map(install_update_label);
            let current = self.install_version.borrow().clone();
            if current == label {
                return Ok(());
            }

            match &label {
                Some(label) => {
                    self.install_update.set_text(label);
                    if current.is_none() {
                        self.menu
                            .insert(&self.install_update, INSTALL_POSITION)
                            .map_err(|error| io::Error::other(error.to_string()))?;
                    }
                }
                None => {
                    self.menu
                        .remove(&self.install_update)
                        .map_err(|error| io::Error::other(error.to_string()))?;
                }
            }
            *self.install_version.borrow_mut() = label;
            Ok(())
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
                if let Some((_, name)) = self
                    .profile_items
                    .borrow()
                    .iter()
                    .find(|(id, _)| id == &event.id)
                {
                    return Some(Action::ApplyProfile(name.clone()));
                }

                match event.id.0.as_str() {
                    MENU_OPEN => return Some(Action::Open),
                    MENU_CHECK_UPDATES => return Some(Action::CheckForUpdates),
                    MENU_INSTALL_UPDATE => return Some(Action::InstallUpdate),
                    MENU_SETTINGS => return Some(Action::Settings),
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
    }

    /// Whether two profile names are the same, ignoring space and case.
    fn same_name(left: &str, right: &str) -> bool {
        left.trim().to_lowercase() == right.trim().to_lowercase()
    }

    /// Escape `&`, which the menu would otherwise treat as a mnemonic.
    fn menu_label(name: &str) -> String {
        name.replace('&', "&&")
    }

    /// The text of the tray item that starts an install.
    fn install_update_label(version: &str) -> String {
        format!("Install update v{}", version.trim().trim_start_matches('v'))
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
        fn profile_names_keep_their_ampersands() {
            assert_eq!(menu_label("Day & Night"), "Day && Night");
            assert_eq!(menu_label("Evening"), "Evening");
        }

        #[test]
        fn the_install_item_names_the_version_once() {
            assert_eq!(
                install_update_label("0.2.0-rc2"),
                "Install update v0.2.0-rc2"
            );
            assert_eq!(install_update_label("v0.2.0"), "Install update v0.2.0");
        }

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

    use crate::profiles::Profile;

    /// What the user asked for by clicking the tray icon or its menu.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum Action {
        Toggle,
        Open,
        ApplyProfile(String),
        CheckForUpdates,
        InstallUpdate,
        Settings,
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

        /// There is no profiles submenu to rebuild.
        pub fn set_profiles(&self, _profiles: &[Profile], _active: Option<&str>) -> io::Result<()> {
            Ok(())
        }

        /// There is no update item to show or remove.
        pub fn set_update(&self, _version: Option<&str>) -> io::Result<()> {
            Ok(())
        }

        /// There are no tray events to poll.
        pub fn poll(&self) -> Option<Action> {
            None
        }
    }
}
