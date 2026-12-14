//! Global hotkeys: brightness, profiles, input and power.
//!
//! Hotkeys keep working while Lumenix is in the tray. Their key strings live in
//! the settings file and look like `Ctrl+Alt+Up`; parsing and formatting them
//! are pure functions so they can be tested on every platform.
//!
//! On Windows the keys are registered through `global-hotkey`, which uses
//! `RegisterHotKey`: Lumenix never installs a keyboard hook and never reads or
//! logs keystrokes. Other systems compile a stub that registers nothing, just
//! like [`crate::tray`].

use std::fmt;

use crate::config::HotkeyConfig;
use crate::monitors::VcpValue;

/// How much one brightness hotkey changes a screen.
pub const BRIGHTNESS_STEP: i16 = 10;

/// One action a hotkey can trigger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyAction {
    /// Raise the brightness of every screen by [`BRIGHTNESS_STEP`].
    BrightnessUp,
    /// Lower the brightness of every screen by [`BRIGHTNESS_STEP`].
    BrightnessDown,
    /// Apply the next saved profile.
    NextProfile,
    /// Turn off every screen that lists DPM off.
    PowerOffAll,
    /// Switch the monitor under the mouse to its next input.
    NextInput,
}

impl HotkeyAction {
    /// Every action, in the order Settings → Hotkeys lists them.
    pub const ALL: [Self; 5] = [
        Self::BrightnessUp,
        Self::BrightnessDown,
        Self::NextProfile,
        Self::PowerOffAll,
        Self::NextInput,
    ];

    /// The action at an index from the Settings window.
    pub fn from_index(index: i32) -> Option<Self> {
        Self::ALL.get(usize::try_from(index).ok()?).copied()
    }

    /// A short name for problem reports.
    pub const fn label(self) -> &'static str {
        match self {
            Self::BrightnessUp => "brightness up",
            Self::BrightnessDown => "brightness down",
            Self::NextProfile => "next profile",
            Self::PowerOffAll => "turn off all screens",
            Self::NextInput => "next input",
        }
    }

    /// The title shown in Settings → Hotkeys.
    pub const fn title(self) -> &'static str {
        match self {
            Self::BrightnessUp => "Brightness up",
            Self::BrightnessDown => "Brightness down",
            Self::NextProfile => "Next profile",
            Self::PowerOffAll => "Turn off all screens",
            Self::NextInput => "Next input (screen under the mouse)",
        }
    }

    /// The key string for this action in the settings file.
    pub fn text(self, config: &HotkeyConfig) -> &str {
        match self {
            Self::BrightnessUp => &config.brightness_up,
            Self::BrightnessDown => &config.brightness_down,
            Self::NextProfile => &config.next_profile,
            Self::PowerOffAll => &config.power_off_all,
            Self::NextInput => &config.next_input,
        }
    }

    /// Store a key string for this action. An empty string turns it off.
    pub fn set_text(self, config: &mut HotkeyConfig, text: &str) {
        let slot = match self {
            Self::BrightnessUp => &mut config.brightness_up,
            Self::BrightnessDown => &mut config.brightness_down,
            Self::NextProfile => &mut config.next_profile,
            Self::PowerOffAll => &mut config.power_off_all,
            Self::NextInput => &mut config.next_input,
        };
        *slot = text.to_owned();
    }

    /// The key this action uses with default settings.
    ///
    /// The input and power actions start with no key: they change a screen in
    /// a way that is easy to notice, so the user opts in.
    pub const fn default_text(self) -> &'static str {
        match self {
            Self::BrightnessUp => "Ctrl+Alt+Up",
            Self::BrightnessDown => "Ctrl+Alt+Down",
            Self::NextProfile => "Ctrl+Alt+P",
            Self::PowerOffAll | Self::NextInput => "",
        }
    }
}

/// The keys a config asks for, parsed, plus the problems to report.
///
/// An empty key string is off and an invalid one is reported. The feature
/// switch is applied here too: a disabled feature registers no keys at all.
fn plan(config: &HotkeyConfig, enabled: bool) -> (Vec<(KeyChord, HotkeyAction)>, Vec<String>) {
    if !enabled {
        return (Vec::new(), Vec::new());
    }

    let mut keys = Vec::new();
    let mut problems = Vec::new();
    for action in HotkeyAction::ALL {
        let text = action.text(config);
        match KeyChord::parse(text) {
            Ok(Some(chord)) => keys.push((chord, action)),
            Ok(None) => {}
            Err(error) => {
                problems.push(format!("hotkey {}: `{text}`: {error}", action.label()));
            }
        }
    }
    (keys, problems)
}

/// Add `step` to a brightness value, clamped to `0..=max`.
///
/// `None` means the monitor has no known brightness, so it is left alone.
pub fn stepped_brightness(value: Option<VcpValue>, step: i16) -> Option<VcpValue> {
    let value = value?;
    let current = i32::from(value.current).saturating_add(i32::from(step));
    let current = current.clamp(0, i32::from(value.max));
    Some(VcpValue {
        current: u16::try_from(current).ok()?,
        max: value.max,
    })
}

/// A hotkey parsed from a settings string.
///
/// Modifiers are stored as flags, so `Ctrl+Alt+Up` and `alt+ctrl+up` are the
/// same hotkey. [`Display`](fmt::Display) writes them back in the stable order
/// `Ctrl+Shift+Win+Alt`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyChord {
    ctrl: bool,
    shift: bool,
    win: bool,
    alt: bool,
    key: Key,
}

impl KeyChord {
    /// Parse a settings string. `Ok(None)` means the hotkey is turned off.
    ///
    /// Modifier names (`Ctrl`, `Alt`, `Shift`, `Win`) and key names are
    /// case-insensitive. Supported keys are A-Z, 0-9, F1-F24, the arrow keys,
    /// PageUp and PageDown. Every modifier must come before the key.
    pub fn parse(text: &str) -> Result<Option<Self>, String> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(None);
        }

        let mut tokens = text.split('+');
        let Some(key_text) = tokens.next_back() else {
            return Err("missing a key".to_owned());
        };
        let key_text = key_text.trim();
        if key_text.is_empty() {
            return Err("missing a key after the last `+`".to_owned());
        }

        let mut chord = Self {
            ctrl: false,
            shift: false,
            win: false,
            alt: false,
            key: Key::parse(key_text)?,
        };
        for token in tokens {
            chord.add_modifier(token.trim())?;
        }
        Ok(Some(chord))
    }

    /// Set one modifier flag, rejecting unknown or repeated names.
    fn add_modifier(&mut self, name: &str) -> Result<(), String> {
        let slot = if name.eq_ignore_ascii_case("ctrl") {
            &mut self.ctrl
        } else if name.eq_ignore_ascii_case("shift") {
            &mut self.shift
        } else if name.eq_ignore_ascii_case("win") {
            &mut self.win
        } else if name.eq_ignore_ascii_case("alt") {
            &mut self.alt
        } else if name.is_empty() {
            return Err("empty part between `+` signs".to_owned());
        } else {
            return Err(format!("unknown modifier `{name}`"));
        };

        if *slot {
            return Err(format!("duplicate modifier `{name}`"));
        }
        *slot = true;
        Ok(())
    }
}

impl fmt::Display for KeyChord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (enabled, name) in [
            (self.ctrl, "Ctrl"),
            (self.shift, "Shift"),
            (self.win, "Win"),
            (self.alt, "Alt"),
        ] {
            if enabled {
                write!(f, "{name}+")?;
            }
        }
        write!(f, "{}", self.key)
    }
}

/// A key that can be part of a hotkey.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
    /// A letter or digit, always uppercase.
    Character(char),
    /// F1-F24.
    Function(u8),
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
}

impl Key {
    /// Parse one key name, case-insensitively.
    fn parse(text: &str) -> Result<Self, String> {
        let upper = text.to_ascii_uppercase();
        match upper.as_str() {
            "UP" => return Ok(Self::Up),
            "DOWN" => return Ok(Self::Down),
            "LEFT" => return Ok(Self::Left),
            "RIGHT" => return Ok(Self::Right),
            "PAGEUP" => return Ok(Self::PageUp),
            "PAGEDOWN" => return Ok(Self::PageDown),
            _ => {}
        }

        if let Some(number) = upper.strip_prefix('F')
            && let Ok(number) = number.parse::<u8>()
            && (1..=24).contains(&number)
        {
            return Ok(Self::Function(number));
        }

        let mut characters = upper.chars();
        if let (Some(character), None) = (characters.next(), characters.next())
            && (character.is_ascii_alphabetic() || character.is_ascii_digit())
        {
            return Ok(Self::Character(character));
        }

        Err(format!("unknown key `{text}`"))
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Character(character) => write!(f, "{character}"),
            Self::Function(number) => write!(f, "F{number}"),
            Self::Up => f.write_str("Up"),
            Self::Down => f.write_str("Down"),
            Self::Left => f.write_str("Left"),
            Self::Right => f.write_str("Right"),
            Self::PageUp => f.write_str("PageUp"),
            Self::PageDown => f.write_str("PageDown"),
        }
    }
}

/// The modifiers reported with a key press in Settings → Hotkeys.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CaptureModifiers {
    /// Ctrl is held.
    pub ctrl: bool,
    /// Shift is held.
    pub shift: bool,
    /// Alt is held.
    pub alt: bool,
    /// Win is held.
    pub win: bool,
}

/// Turn a key press from Settings → Hotkeys into a saved chord.
///
/// `text` is what Slint reports for the key: a letter, a digit, or the
/// private-use character for a named key such as PageUp. The hotkey must
/// include Ctrl, Alt or Win, so a plain letter can't take over typing
/// everywhere. Keys outside the supported list are refused with a message the
/// page shows under the row.
pub fn capture_chord(text: &str, modifiers: CaptureModifiers) -> Result<KeyChord, String> {
    let text = capture_key_text(text, modifiers.ctrl)?;
    if !(modifiers.ctrl || modifiers.alt || modifiers.win) {
        return Err("A global hotkey must include Ctrl, Alt or Win".to_owned());
    }
    let key = Key::parse(&text).map_err(|_| unsupported_key())?;
    Ok(KeyChord {
        ctrl: modifiers.ctrl,
        shift: modifiers.shift,
        win: modifiers.win,
        alt: modifiers.alt,
        key,
    })
}

/// The text of the key in a Slint key event, with named keys spelled the way
/// [`KeyChord::parse`] understands them.
fn capture_key_text(text: &str, ctrl: bool) -> Result<String, String> {
    if let Some(name) = named_key(text) {
        return Ok(name);
    }

    let mut characters = text.chars();
    let (Some(character), None) = (characters.next(), characters.next()) else {
        // A name such as PageUp or F5 arrives as text in tests; `Key::parse`
        // checks whether it is one we support.
        return Ok(text.to_owned());
    };

    if character.is_ascii_control() {
        // Windows reports Ctrl+letter as the matching control character when
        // it can't provide the letter itself.
        if !ctrl {
            return Err(unsupported_key());
        }
        let code = character as u32;
        if (1..=26).contains(&code) && !matches!(code, 8 | 9 | 10 | 13) {
            let offset = u8::try_from(code - 1).map_err(|_| unsupported_key())?;
            let letter = char::from(b'A'.saturating_add(offset));
            return Ok(letter.to_string());
        }
        return Err(unsupported_key());
    }

    Ok(character.to_string())
}

/// The key name for one of Slint's private-use named-key characters.
fn named_key(text: &str) -> Option<String> {
    let mut characters = text.chars();
    let (Some(character), None) = (characters.next(), characters.next()) else {
        return None;
    };
    let name = match character {
        '\u{F700}' => "Up",
        '\u{F701}' => "Down",
        '\u{F702}' => "Left",
        '\u{F703}' => "Right",
        '\u{F72C}' => "PageUp",
        '\u{F72D}' => "PageDown",
        '\u{F704}'..='\u{F71B}' => {
            let number = character as u32 - 0xF704 + 1;
            return Some(format!("F{number}"));
        }
        _ => return None,
    };
    Some(name.to_owned())
}

/// The message shown under a row when its key can't be a global hotkey.
fn unsupported_key() -> String {
    "That key can't be used. Use A-Z, 0-9, F1-F24, the arrow keys, PageUp or PageDown.".to_owned()
}

/// The text shown for a configured key: canonical when valid, `Off` when empty.
pub fn display_text(text: &str) -> String {
    match KeyChord::parse(text) {
        Ok(Some(chord)) => chord.to_string(),
        Ok(None) => "Off".to_owned(),
        Err(_) => text.trim().to_owned(),
    }
}

/// The other action already using `chord`, if any.
///
/// Actions whose key is off or invalid don't conflict with anything.
pub fn conflict(
    config: &HotkeyConfig,
    action: HotkeyAction,
    chord: KeyChord,
) -> Option<HotkeyAction> {
    HotkeyAction::ALL.into_iter().find(|other| {
        *other != action && KeyChord::parse(other.text(config)).ok().flatten() == Some(chord)
    })
}

#[cfg(windows)]
pub use imp::Hotkeys;

#[cfg(not(windows))]
pub use stub::Hotkeys;

#[cfg(windows)]
mod imp {
    use global_hotkey::hotkey::{Code, HotKey, Modifiers};
    use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

    use super::{HotkeyAction, Key, KeyChord};
    use crate::config::HotkeyConfig;

    /// The registered hotkeys and the manager that owns them.
    ///
    /// Keep this alive for the whole run: dropping it unregisters the keys.
    /// The manager must stay on the UI thread, the same thread as the Slint
    /// event loop.
    pub struct Hotkeys {
        _manager: Option<GlobalHotKeyManager>,
        /// The keys to register again after the feature is turned back on.
        config: HotkeyConfig,
        bindings: Vec<(HotKey, HotkeyAction)>,
    }

    impl Hotkeys {
        /// Register the configured keys, skipping and reporting the ones that
        /// are invalid or already owned by another app.
        ///
        /// A disabled feature registers nothing. Registration never fails as a
        /// whole: the app still starts with the keys that did register.
        pub fn register(config: &HotkeyConfig, enabled: bool) -> (Self, Vec<String>) {
            let mut problems = Vec::new();
            let manager = match GlobalHotKeyManager::new() {
                Ok(manager) => Some(manager),
                Err(error) => {
                    problems.push(format!("cannot create the global hotkey manager: {error}"));
                    None
                }
            };
            let mut hotkeys = Self {
                _manager: manager,
                config: config.clone(),
                bindings: Vec::new(),
            };
            problems.extend(hotkeys.set_enabled(config, enabled));
            (hotkeys, problems)
        }

        /// Turn the global keys on or off, taking effect at once.
        ///
        /// Turning them off unregisters every key; turning them back on uses
        /// `config`. Problems with individual keys are returned for logging.
        pub fn set_enabled(&mut self, config: &HotkeyConfig, enabled: bool) -> Vec<String> {
            self.unregister_all();
            self.config = config.clone();
            if enabled { self.bind() } else { Vec::new() }
        }

        /// Change one action's keys and register the new key at once.
        ///
        /// The other actions keep their keys. When Windows refuses the new key,
        /// the old binding is put back and the reason is returned, so the
        /// Settings page can show it and keep the old key in the config.
        ///
        /// A disabled feature only records the new keys; they are registered
        /// when the feature is turned back on.
        pub fn set_action(
            &mut self,
            action: HotkeyAction,
            chord: Option<KeyChord>,
            enabled: bool,
        ) -> Result<(), String> {
            let mut config = self.config.clone();
            let text = chord.map(|chord| chord.to_string()).unwrap_or_default();
            action.set_text(&mut config, &text);

            if !enabled {
                self.config = config;
                return Ok(());
            }
            let Some(manager) = self._manager.as_ref() else {
                return Err("global hotkeys are not available".to_owned());
            };

            let previous = self
                .bindings
                .iter()
                .position(|(_, bound)| *bound == action)
                .map(|index| self.bindings.remove(index));
            if let Some((hotkey, _)) = previous {
                let _ = manager.unregister(hotkey);
            }

            let Some(chord) = chord else {
                self.config = config;
                return Ok(());
            };
            let Some(hotkey) = to_hotkey(chord) else {
                restore_binding(manager, &mut self.bindings, previous, action);
                return Err(format!("`{chord}` is not supported on this keyboard"));
            };
            match manager.register(hotkey) {
                Ok(()) => {
                    self.bindings.push((hotkey, action));
                    self.config = config;
                    Ok(())
                }
                Err(error) => {
                    restore_binding(manager, &mut self.bindings, previous, action);
                    Err(format!(
                        "Windows won't allow {chord}. Another app may already use it ({error})"
                    ))
                }
            }
        }

        /// Register every key in `self.config` and return the problems.
        fn bind(&mut self) -> Vec<String> {
            let Some(manager) = self._manager.as_ref() else {
                return Vec::new();
            };
            let (keys, mut problems) = super::plan(&self.config, true);
            for (chord, action) in keys {
                let Some(hotkey) = to_hotkey(chord) else {
                    problems.push(format!(
                        "hotkey {}: `{chord}` is not supported on this keyboard",
                        action.label()
                    ));
                    continue;
                };
                match manager.register(hotkey) {
                    Ok(()) => self.bindings.push((hotkey, action)),
                    Err(error) => problems.push(format!(
                        "hotkey {}: cannot register `{chord}`: {error}",
                        action.label()
                    )),
                }
            }
            problems
        }

        /// Unregister every binding this manager owns.
        fn unregister_all(&mut self) {
            if let Some(manager) = self._manager.as_ref() {
                for (hotkey, _) in self.bindings.drain(..) {
                    let _ = manager.unregister(hotkey);
                }
            } else {
                self.bindings.clear();
            }
        }

        /// Return the next pressed hotkey, if one is waiting.
        ///
        /// Events are queued by `global-hotkey` and polled from a UI timer;
        /// releases are ignored so one press runs the action once.
        pub fn poll(&self) -> Option<HotkeyAction> {
            while let Ok(event) = GlobalHotKeyEvent::receiver().try_recv() {
                if event.state() != HotKeyState::Pressed {
                    continue;
                }
                if let Some((_, action)) = self
                    .bindings
                    .iter()
                    .find(|(hotkey, _)| hotkey.id() == event.id())
                {
                    return Some(*action);
                }
            }
            None
        }
    }

    /// Convert our parsed chord into the crate's `HotKey`.
    fn to_hotkey(chord: KeyChord) -> Option<HotKey> {
        Some(HotKey::new(modifiers(chord), key_code(chord.key)?))
    }

    /// Put the binding that was removed before a refused change back.
    fn restore_binding(
        manager: &GlobalHotKeyManager,
        bindings: &mut Vec<(HotKey, HotkeyAction)>,
        previous: Option<(HotKey, HotkeyAction)>,
        action: HotkeyAction,
    ) {
        if let Some((hotkey, _)) = previous
            && manager.register(hotkey).is_ok()
        {
            bindings.push((hotkey, action));
        }
    }

    /// Convert the modifier flags into the crate's modifier bits.
    fn modifiers(chord: KeyChord) -> Option<Modifiers> {
        let mut modifiers = Modifiers::empty();
        if chord.ctrl {
            modifiers |= Modifiers::CONTROL;
        }
        if chord.alt {
            modifiers |= Modifiers::ALT;
        }
        if chord.shift {
            modifiers |= Modifiers::SHIFT;
        }
        if chord.win {
            modifiers |= Modifiers::META;
        }
        (!modifiers.is_empty()).then_some(modifiers)
    }

    /// Map a parsed key to the physical key codes `global-hotkey` registers.
    fn key_code(key: Key) -> Option<Code> {
        match key {
            Key::Character(character) if character.is_ascii_alphabetic() => {
                format!("Key{character}").parse().ok()
            }
            Key::Character(character) => format!("Digit{character}").parse().ok(),
            Key::Function(number) => format!("F{number}").parse().ok(),
            Key::Up => Some(Code::ArrowUp),
            Key::Down => Some(Code::ArrowDown),
            Key::Left => Some(Code::ArrowLeft),
            Key::Right => Some(Code::ArrowRight),
            Key::PageUp => Some(Code::PageUp),
            Key::PageDown => Some(Code::PageDown),
        }
    }
}

#[cfg(not(windows))]
mod stub {
    use super::HotkeyAction;
    use crate::config::HotkeyConfig;

    /// Hotkeys are not registered outside Windows.
    pub struct Hotkeys;

    impl Hotkeys {
        /// There is nothing to register.
        pub fn register(_config: &HotkeyConfig, _enabled: bool) -> (Self, Vec<String>) {
            (Self, Vec::new())
        }

        /// There is nothing to unregister or register again.
        pub fn set_enabled(&mut self, _config: &HotkeyConfig, _enabled: bool) -> Vec<String> {
            Vec::new()
        }

        /// Hotkeys are not registered outside Windows, so only the caller's
        /// config changes.
        pub fn set_action(
            &mut self,
            _action: super::HotkeyAction,
            _chord: Option<super::KeyChord>,
            _enabled: bool,
        ) -> Result<(), String> {
            Ok(())
        }

        /// There are no hotkey events to poll.
        pub fn poll(&self) -> Option<HotkeyAction> {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> KeyChord {
        match KeyChord::parse(text) {
            Ok(Some(chord)) => chord,
            Ok(None) => panic!("`{text}` should not be off"),
            Err(error) => panic!("`{text}` should parse: {error}"),
        }
    }

    fn value(current: u16, max: u16) -> VcpValue {
        VcpValue { current, max }
    }

    #[test]
    fn parses_and_formats_the_default_keys() {
        for text in ["Ctrl+Alt+Up", "Ctrl+Alt+Down", "Ctrl+Alt+P"] {
            assert_eq!(parse(text).to_string(), text);
        }
    }

    #[test]
    fn modifiers_and_keys_are_case_insensitive() {
        assert_eq!(parse("ctrl+ALT+up").to_string(), "Ctrl+Alt+Up");
        assert_eq!(parse("WIN+alt+b").to_string(), "Win+Alt+B");
        assert_eq!(parse("shift+Ctrl+F9").to_string(), "Ctrl+Shift+F9");
    }

    #[test]
    fn formats_modifiers_in_a_stable_order() {
        assert_eq!(
            parse("Alt+Win+Shift+Ctrl+A").to_string(),
            "Ctrl+Shift+Win+Alt+A"
        );
    }

    #[test]
    fn supports_letters_digits_function_and_named_keys() {
        for (text, expected) in [
            ("A", "A"),
            ("z", "Z"),
            ("0", "0"),
            ("9", "9"),
            ("F1", "F1"),
            ("f24", "F24"),
            ("Up", "Up"),
            ("down", "Down"),
            ("LEFT", "Left"),
            ("right", "Right"),
            ("PageUp", "PageUp"),
            ("pagedown", "PageDown"),
        ] {
            assert_eq!(parse(text).to_string(), expected);
            assert_eq!(
                parse(&format!("Ctrl+{text}")).to_string(),
                format!("Ctrl+{expected}")
            );
        }
    }

    #[test]
    fn an_empty_string_turns_the_hotkey_off() {
        for text in ["", "   ", "\t\n"] {
            assert_eq!(KeyChord::parse(text), Ok(None));
        }
    }

    #[test]
    fn invalid_key_strings_are_rejected() {
        for text in [
            "Ctrl+",
            "+A",
            "Ctrl++A",
            "Ctrl+F0",
            "Ctrl+F25",
            "Ctrl+Page",
            "Hyper+A",
            "Ctrl+Ctrl+A",
            "Ctrl+Shift+Alt",
            "Ctrl+Alt+Up+Shift",
            "Ctrl+Alt+Up*",
        ] {
            assert!(
                KeyChord::parse(text).is_err(),
                "`{text}` should be rejected"
            );
        }
    }

    #[test]
    fn actions_read_and_write_their_own_config_field() {
        let mut config = HotkeyConfig::default();

        for action in [
            HotkeyAction::BrightnessUp,
            HotkeyAction::BrightnessDown,
            HotkeyAction::NextProfile,
        ] {
            assert_eq!(action.text(&config), action.default_text());
            assert_eq!(
                KeyChord::parse(action.text(&config)),
                Ok(Some(parse(action.default_text())))
            );
        }

        for action in [HotkeyAction::PowerOffAll, HotkeyAction::NextInput] {
            assert_eq!(action.text(&config), "");
            assert_eq!(action.default_text(), "");
        }

        HotkeyAction::BrightnessUp.set_text(&mut config, "Ctrl+Shift+F9");
        assert_eq!(config.brightness_up, "Ctrl+Shift+F9");
        assert_eq!(config.brightness_down, "Ctrl+Alt+Down");
        assert_eq!(config.next_profile, "Ctrl+Alt+P");
        assert_eq!(config.power_off_all, "");
        assert_eq!(config.next_input, "");

        HotkeyAction::NextProfile.set_text(&mut config, "");
        assert_eq!(config.next_profile, "");

        HotkeyAction::PowerOffAll.set_text(&mut config, "Ctrl+Alt+O");
        HotkeyAction::NextInput.set_text(&mut config, "Ctrl+Alt+I");
        assert_eq!(config.power_off_all, "Ctrl+Alt+O");
        assert_eq!(config.next_input, "Ctrl+Alt+I");
    }

    #[test]
    fn input_and_power_hotkeys_have_no_default_keys() {
        let config = HotkeyConfig::default();

        for action in [HotkeyAction::PowerOffAll, HotkeyAction::NextInput] {
            assert_eq!(action.default_text(), "", "{action:?}");
            assert_eq!(KeyChord::parse(action.text(&config)), Ok(None));
        }
    }

    #[test]
    fn actions_convert_from_the_page_index() {
        assert_eq!(
            HotkeyAction::from_index(0),
            Some(HotkeyAction::BrightnessUp)
        );
        assert_eq!(
            HotkeyAction::from_index(1),
            Some(HotkeyAction::BrightnessDown)
        );
        assert_eq!(HotkeyAction::from_index(2), Some(HotkeyAction::NextProfile));
        assert_eq!(HotkeyAction::from_index(3), Some(HotkeyAction::PowerOffAll));
        assert_eq!(HotkeyAction::from_index(4), Some(HotkeyAction::NextInput));
        assert_eq!(HotkeyAction::from_index(-1), None);
        assert_eq!(HotkeyAction::from_index(5), None);
    }

    #[test]
    fn captures_letters_digits_and_named_keys() {
        let ctrl_alt = CaptureModifiers {
            ctrl: true,
            alt: true,
            ..CaptureModifiers::default()
        };

        assert_eq!(capture_chord("p", ctrl_alt), Ok(parse("Ctrl+Alt+P")));
        assert_eq!(capture_chord("P", ctrl_alt), Ok(parse("Ctrl+Alt+P")));
        assert_eq!(capture_chord("5", ctrl_alt), Ok(parse("Ctrl+Alt+5")));
        assert_eq!(
            capture_chord("\u{F72C}", ctrl_alt),
            Ok(parse("Ctrl+Alt+PageUp"))
        );
        assert_eq!(
            capture_chord("\u{F700}", ctrl_alt),
            Ok(parse("Ctrl+Alt+Up"))
        );
        assert_eq!(
            capture_chord("\u{F704}", ctrl_alt),
            Ok(parse("Ctrl+Alt+F1"))
        );
        assert_eq!(
            capture_chord(
                "\u{F71B}",
                CaptureModifiers {
                    ctrl: true,
                    ..CaptureModifiers::default()
                }
            ),
            Ok(parse("Ctrl+F24"))
        );
    }

    #[test]
    fn captures_keep_every_modifier_and_use_the_display_order() {
        let chord = parse("Alt+Win+Shift+Ctrl+A");

        assert_eq!(
            capture_chord(
                "a",
                CaptureModifiers {
                    ctrl: true,
                    shift: true,
                    alt: true,
                    win: true,
                }
            ),
            Ok(chord)
        );
        assert_eq!(chord.to_string(), "Ctrl+Shift+Win+Alt+A");
    }

    #[test]
    fn captures_need_ctrl_alt_or_win() {
        assert_eq!(
            capture_chord("a", CaptureModifiers::default()),
            Err("A global hotkey must include Ctrl, Alt or Win".to_owned())
        );
        assert_eq!(
            capture_chord(
                "a",
                CaptureModifiers {
                    shift: true,
                    ..CaptureModifiers::default()
                }
            ),
            Err("A global hotkey must include Ctrl, Alt or Win".to_owned())
        );

        assert!(
            capture_chord(
                "a",
                CaptureModifiers {
                    alt: true,
                    ..CaptureModifiers::default()
                }
            )
            .is_ok()
        );
        assert!(
            capture_chord(
                "a",
                CaptureModifiers {
                    win: true,
                    ..CaptureModifiers::default()
                }
            )
            .is_ok()
        );
    }

    #[test]
    fn captures_reject_keys_that_are_not_supported() {
        let ctrl = CaptureModifiers {
            ctrl: true,
            ..CaptureModifiers::default()
        };

        for text in [" ", "\u{1b}", "\u{8}", "\t", "\n", "\r", "é", "Player"] {
            assert!(
                capture_chord(text, ctrl).is_err(),
                "`{text}` should not be usable as a hotkey"
            );
        }
    }

    #[test]
    fn a_control_character_from_ctrl_letter_becomes_the_letter() {
        // Windows can report Ctrl+P as the control character U+0010.
        assert_eq!(
            capture_chord(
                "\u{10}",
                CaptureModifiers {
                    ctrl: true,
                    ..CaptureModifiers::default()
                }
            ),
            Ok(parse("Ctrl+P"))
        );
        assert_eq!(
            capture_chord("\u{10}", CaptureModifiers::default()),
            Err(unsupported_key())
        );
    }

    #[test]
    fn display_text_canonicalises_off_and_invalid_values() {
        assert_eq!(display_text("ctrl+alt+up"), "Ctrl+Alt+Up");
        assert_eq!(display_text(""), "Off");
        assert_eq!(display_text("   "), "Off");
        assert_eq!(display_text("Hyper+A"), "Hyper+A");
    }

    #[test]
    fn conflicts_name_the_other_action_using_the_same_keys() {
        let config = HotkeyConfig::default();
        let next = parse("Ctrl+Alt+P");

        assert_eq!(
            conflict(&config, HotkeyAction::BrightnessUp, next),
            Some(HotkeyAction::NextProfile)
        );
        assert_eq!(conflict(&config, HotkeyAction::NextProfile, next), None);

        let off = HotkeyConfig {
            brightness_up: String::new(),
            brightness_down: "Hyper+Down".to_owned(),
            next_profile: "Ctrl+Alt+P".to_owned(),
            ..HotkeyConfig::default()
        };
        assert_eq!(
            conflict(&off, HotkeyAction::BrightnessDown, next),
            Some(HotkeyAction::NextProfile)
        );
        assert_eq!(
            conflict(&off, HotkeyAction::BrightnessUp, next),
            Some(HotkeyAction::NextProfile)
        );
    }

    #[test]
    fn enabling_plans_every_configured_key() {
        let (keys, problems) = plan(&HotkeyConfig::default(), true);

        assert!(problems.is_empty());
        assert_eq!(
            keys.iter()
                .map(|(chord, action)| (chord.to_string(), *action))
                .collect::<Vec<_>>(),
            [
                ("Ctrl+Alt+Up".to_owned(), HotkeyAction::BrightnessUp),
                ("Ctrl+Alt+Down".to_owned(), HotkeyAction::BrightnessDown),
                ("Ctrl+Alt+P".to_owned(), HotkeyAction::NextProfile),
            ]
        );
    }

    #[test]
    fn disabling_plans_no_keys() {
        let (keys, problems) = plan(&HotkeyConfig::default(), false);

        assert!(keys.is_empty());
        assert!(problems.is_empty());
    }

    #[test]
    fn empty_keys_are_skipped_and_invalid_ones_are_reported() {
        let config = HotkeyConfig {
            brightness_up: String::new(),
            brightness_down: "Hyper+Down".to_owned(),
            next_profile: "Ctrl+Alt+P".to_owned(),
            ..HotkeyConfig::default()
        };

        let (keys, problems) = plan(&config, true);

        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].1, HotkeyAction::NextProfile);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("brightness down"));
        assert!(problems[0].contains("Hyper+Down"));
    }

    #[test]
    fn brightness_step_adds_and_subtracts_ten() {
        assert_eq!(
            stepped_brightness(Some(value(50, 100)), BRIGHTNESS_STEP),
            Some(value(60, 100))
        );
        assert_eq!(
            stepped_brightness(Some(value(50, 100)), -BRIGHTNESS_STEP),
            Some(value(40, 100))
        );
    }

    #[test]
    fn brightness_step_clamps_to_zero_and_the_monitor_maximum() {
        assert_eq!(
            stepped_brightness(Some(value(95, 100)), BRIGHTNESS_STEP),
            Some(value(100, 100))
        );
        assert_eq!(
            stepped_brightness(Some(value(5, 100)), -BRIGHTNESS_STEP),
            Some(value(0, 100))
        );
        assert_eq!(
            stepped_brightness(Some(value(100, 100)), BRIGHTNESS_STEP),
            Some(value(100, 100))
        );
        assert_eq!(
            stepped_brightness(Some(value(0, 100)), -BRIGHTNESS_STEP),
            Some(value(0, 100))
        );
    }

    #[test]
    fn brightness_step_skips_a_monitor_without_a_known_value() {
        assert_eq!(stepped_brightness(None, BRIGHTNESS_STEP), None);
        assert_eq!(stepped_brightness(None, -BRIGHTNESS_STEP), None);
    }
}
