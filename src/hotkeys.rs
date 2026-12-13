//! Global hotkeys: brightness up/down and the next profile.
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
}

impl HotkeyAction {
    /// A short name for problem reports.
    fn label(self) -> &'static str {
        match self {
            Self::BrightnessUp => "brightness up",
            Self::BrightnessDown => "brightness down",
            Self::NextProfile => "next profile",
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
    for (action, text) in [
        (HotkeyAction::BrightnessUp, config.brightness_up.as_str()),
        (
            HotkeyAction::BrightnessDown,
            config.brightness_down.as_str(),
        ),
        (HotkeyAction::NextProfile, config.next_profile.as_str()),
    ] {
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
