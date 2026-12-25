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
    use std::cell::{Cell, RefCell};
    use std::io::{self, Cursor};
    use std::sync::mpsc::Receiver;
    use std::time::Instant;

    use tray_icon::menu::{
        CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu,
    };
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, Rect as TrayRect, TrayIcon, TrayIconBuilder,
        TrayIconEvent,
    };

    use crate::profiles::Profile;
    use crate::tray_scroll::{self, HookMessage, IconRect, ScrollSession};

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

    /// The wheel hook and the messages it collected, while the pointer is over
    /// the icon and the Tray scroll feature is on.
    struct WheelInput {
        /// Dropping this removes the hook. Its rectangle also follows the icon.
        hook: tray_scroll::MouseHook,
        /// Every message the hook sent, in arrival order.
        messages: Receiver<HookMessage>,
        /// Turns partial touchpad deltas into whole notches and tracks leaving.
        session: ScrollSession,
        /// When the hook last saw activity over the icon, for the idle backstop.
        last_activity: Instant,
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
        /// The glyph currently shown, or `None` while it is being changed.
        icon_dark: Cell<Option<bool>>,
        /// Whether the cursor is over the icon right now.
        hovered: Cell<bool>,
        /// The last known tray icon rectangle, in physical pixels.
        icon_rect: Cell<Option<IconRect>>,
        /// Whether the Tray scroll feature is switched on.
        scroll_enabled: Cell<bool>,
        /// The wheel hook, present only while both of the above are true.
        wheel: RefCell<Option<WheelInput>>,
    }

    impl Tray {
        /// Create the tray icon with the glyph that matches the effective theme.
        ///
        /// `autostart` is the real registry state at startup.
        pub fn new(autostart: bool, dark: bool) -> io::Result<Self> {
            let image = load_icon(icon_bytes(dark))?;

            let menu = Menu::new();
            let open = MenuItem::with_id(MENU_OPEN, "Open Lumenix", true, None);
            let profiles_menu = Submenu::with_id(MENU_PROFILES, "Profiles", true);
            let settings = MenuItem::with_id(MENU_SETTINGS, "Settings…", true, None);
            let autostart_item =
                CheckMenuItem::with_id(MENU_AUTOSTART, "Start with Windows", true, autostart, None);
            let separator = PredefinedMenuItem::separator();
            let quit = MenuItem::with_id(MENU_QUIT, "Quit", true, None);
            if crate::STORE_BUILD {
                // The Store keeps the app updated, so there is no update item.
                menu.append_items(&[
                    &open,
                    &profiles_menu,
                    &settings,
                    &autostart_item,
                    &separator,
                    &quit,
                ])
                .map_err(|error| io::Error::other(error.to_string()))?;
            } else {
                let check_updates =
                    MenuItem::with_id(MENU_CHECK_UPDATES, "Check for updates", true, None);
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
            }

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
                icon_dark: Cell::new(Some(dark)),
                hovered: Cell::new(false),
                icon_rect: Cell::new(None),
                scroll_enabled: Cell::new(false),
                wheel: RefCell::new(None),
            })
        }

        /// Keep the tray glyph legible on the chosen light or dark theme.
        pub fn set_dark(&self, dark: bool) -> io::Result<()> {
            if self.icon_dark.get() == Some(dark) {
                return Ok(());
            }
            let image = load_icon(icon_bytes(dark))?;
            self.icon
                .set_icon(Some(image))
                .map_err(|error| io::Error::other(error.to_string()))?;
            self.icon_dark.set(Some(dark));
            Ok(())
        }

        /// Show the real autostart state in the menu, e.g. after a failed change.
        pub fn set_autostart(&self, enabled: bool) {
            self.autostart.set_checked(enabled);
        }

        /// Turn the Tray scroll feature on or off at once.
        ///
        /// Turning it off removes the mouse hook even if the pointer is still
        /// over the icon. Turning it on while the pointer rests on the icon
        /// installs the hook straight away.
        pub fn set_scroll_enabled(&self, enabled: bool) {
            if self.scroll_enabled.replace(enabled) == enabled {
                return;
            }
            self.sync_wheel_hook();
        }

        /// The wheel notches over the icon since the last call.
        ///
        /// Positive is wheel up. Partial notches from a precision touchpad
        /// stay in the accumulator until they make a whole notch. A message
        /// showing the pointer left the icon, or a long silence, removes the
        /// hook and drops any partial notch.
        pub fn poll_scroll(&self) -> Option<i32> {
            let mut steps = 0;
            let mut left = false;
            {
                let mut wheel = self.wheel.borrow_mut();
                if let Some(input) = wheel.as_mut() {
                    while let Ok(message) = input.messages.try_recv() {
                        steps += input.session.apply(message);
                        if !input.session.is_active() {
                            left = true;
                            break;
                        }
                        input.last_activity = Instant::now();
                    }
                    if !left && tray_scroll::hook_timed_out(input.last_activity, Instant::now()) {
                        input.session.stop();
                        left = true;
                    }
                    if left {
                        *wheel = None;
                    }
                }
            }
            if left {
                self.hovered.set(false);
            }
            (steps != 0).then_some(steps)
        }

        /// Remember whether the cursor is over the icon and keep the hook in step.
        fn update_hover(&self, position: tray_icon::dpi::PhysicalPosition<f64>, rect: TrayRect) {
            let icon = IconRect::new(
                rect.position.x,
                rect.position.y,
                f64::from(rect.size.width),
                f64::from(rect.size.height),
            );
            self.icon_rect.set(Some(icon));
            {
                let mut wheel = self.wheel.borrow_mut();
                if let Some(input) = wheel.as_mut() {
                    input.hook.set_rect(icon);
                    input.last_activity = Instant::now();
                }
            }
            let over = icon.contains(position.x, position.y);
            if self.hovered.replace(over) == over {
                return;
            }
            self.sync_wheel_hook();
        }

        /// Install the wheel hook only while both the cursor and the feature
        /// allow it, and remove it at every other time.
        fn sync_wheel_hook(&self) {
            let wanted = self.hovered.get() && self.scroll_enabled.get();
            let mut wheel = self.wheel.borrow_mut();
            if !wanted {
                *wheel = None;
                return;
            }
            if wheel.is_some() {
                return;
            }
            let Some(icon) = self.icon_rect.get() else {
                return;
            };
            match tray_scroll::MouseHook::install(icon) {
                Ok((hook, messages)) => {
                    *wheel = Some(WheelInput {
                        hook,
                        messages,
                        session: ScrollSession::new(),
                        last_activity: Instant::now(),
                    });
                }
                Err(error) => {
                    eprintln!("lumenix: cannot watch the mouse wheel over the tray icon: {error}");
                }
            }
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
            if crate::STORE_BUILD {
                return Ok(());
            }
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
                match event {
                    TrayIconEvent::Enter { position, rect, .. }
                    | TrayIconEvent::Move { position, rect, .. } => {
                        self.update_hover(position, rect);
                    }
                    TrayIconEvent::Leave { .. } => {
                        self.icon_rect.set(None);
                        if self.hovered.replace(false) {
                            self.sync_wheel_hook();
                        }
                    }
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } => return Some(Action::Toggle),
                    _ => {}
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

    /// The glyph for a dark theme (light) or a light theme (dark).
    fn icon_bytes(dark: bool) -> &'static [u8] {
        if dark { TRAY_DARK } else { TRAY_LIGHT }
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
        fn the_glyph_contrasts_with_the_chosen_theme() {
            assert_eq!(icon_bytes(true), TRAY_DARK);
            assert_eq!(icon_bytes(false), TRAY_LIGHT);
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
        pub fn new(_autostart: bool, _dark: bool) -> io::Result<Self> {
            Ok(Self)
        }

        /// There is no glyph to change.
        pub fn set_dark(&self, _dark: bool) -> io::Result<()> {
            Ok(())
        }

        /// There is no menu to update.
        pub fn set_autostart(&self, _enabled: bool) {}

        /// There is no tray icon to watch for the wheel.
        pub fn set_scroll_enabled(&self, _enabled: bool) {}

        /// There are no wheel events to poll.
        pub fn poll_scroll(&self) -> Option<i32> {
            None
        }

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
