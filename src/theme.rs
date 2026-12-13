//! The effective light/dark theme and accent colour.
//!
//! Windows stores both choices in the registry: `AppsUseLightTheme` under
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize` and the
//! accent colour under `HKCU\Software\Microsoft\Windows\DWM`. Windows Settings
//! writes those keys, so reading them follows the user's choice without a
//! WinRT/COM setup. The UI polls the keys through [`SystemWatcher`] on its
//! existing timer, which keeps the workspace small and never blocks on a
//! monitor call.
//!
//! The colour maths is pure and tested: text on the accent is black or white
//! (whichever has the better WCAG contrast), and accent-coloured text is
//! adjusted until it reaches WCAG AA on the current background.

use std::time::{Duration, Instant};

use crate::config::{AccentChoice, ThemeMode};

/// How often the registry is checked for a Windows theme change.
pub const SYSTEM_POLL_INTERVAL: Duration = Duration::from_secs(1);

/// WCAG AA contrast for normal-sized text.
const MIN_CONTRAST: f64 = 4.5;

/// An sRGB colour with 8-bit channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
}

impl Rgb {
    /// White, used for text on dark accents.
    pub const WHITE: Self = Self::new(255, 255, 255);
    /// Black, used for text on light accents.
    pub const BLACK: Self = Self::new(0, 0, 0);
    /// The Lumenix violet from the logo.
    pub const LUMENIX: Self = Self::new(0x7C, 0x3A, 0xED);

    /// The default Fluent dark background, used to check text contrast.
    const DARK_BACKGROUND: Self = Self::new(0x1C, 0x1C, 0x1C);
    /// The default Fluent light background, used to check text contrast.
    const LIGHT_BACKGROUND: Self = Self::new(0xFA, 0xFA, 0xFA);

    /// Make a colour from its red, green and blue channels.
    pub const fn new(red: u8, green: u8, blue: u8) -> Self {
        Self { red, green, blue }
    }

    /// Read a Windows `AccentColor` DWORD.
    ///
    /// Windows stores it as `0xAABBGGRR`, so red is the low byte.
    pub const fn from_windows_dword(value: u32) -> Self {
        Self {
            red: (value & 0xFF) as u8,
            green: ((value >> 8) & 0xFF) as u8,
            blue: ((value >> 16) & 0xFF) as u8,
        }
    }

    /// WCAG relative luminance, from 0 (black) to 1 (white).
    pub fn relative_luminance(self) -> f64 {
        fn linear(channel: u8) -> f64 {
            let value = f64::from(channel) / 255.0;
            if value <= 0.040_45 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        }

        0.2126 * linear(self.red) + 0.7152 * linear(self.green) + 0.0722 * linear(self.blue)
    }

    /// The WCAG contrast ratio between two colours, from 1 to 21.
    pub fn contrast_ratio(self, other: Self) -> f64 {
        let first = self.relative_luminance();
        let second = other.relative_luminance();
        let (lighter, darker) = if first >= second {
            (first, second)
        } else {
            (second, first)
        };
        (lighter + 0.05) / (darker + 0.05)
    }

    /// Whether this colour is dark enough that light text reads best on it.
    fn is_dark(self) -> bool {
        self.relative_luminance() < 0.179
    }

    /// Black or white text for this accent colour, whichever contrasts more.
    pub fn on_accent(self) -> Self {
        if self.contrast_ratio(Self::WHITE) >= self.contrast_ratio(Self::BLACK) {
            Self::WHITE
        } else {
            Self::BLACK
        }
    }

    /// Move this colour towards white or black until it reaches WCAG AA on
    /// `background`, so accent-coloured labels stay readable with any accent.
    pub fn readable_on(self, background: Self) -> Self {
        if self.contrast_ratio(background) >= MIN_CONTRAST {
            return self;
        }

        let target = if background.is_dark() {
            Self::WHITE
        } else {
            Self::BLACK
        };
        let mut best = target;
        let mut low = 0.0;
        let mut high = 1.0;
        for _ in 0..20 {
            let amount = (low + high) / 2.0;
            let candidate = self.mix(target, amount);
            if candidate.contrast_ratio(background) >= MIN_CONTRAST {
                best = candidate;
                high = amount;
            } else {
                low = amount;
            }
        }
        best
    }

    /// Blend from this colour towards `other`; 0 is this colour, 1 is `other`.
    fn mix(self, other: Self, amount: f64) -> Self {
        fn channel(start: u8, end: u8, amount: f64) -> u8 {
            let value = f64::from(start) + (f64::from(end) - f64::from(start)) * amount;
            value.round().clamp(0.0, 255.0) as u8
        }

        Self {
            red: channel(self.red, other.red, amount),
            green: channel(self.green, other.green, amount),
            blue: channel(self.blue, other.blue, amount),
        }
    }

    /// A Slint colour with the same channels.
    pub fn to_slint(self) -> slint::Color {
        slint::Color::from_rgb_u8(self.red, self.green, self.blue)
    }
}

/// What Windows currently uses for apps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemTheme {
    /// Whether the Windows app theme is dark.
    pub dark: bool,
    /// The Windows accent colour, or the Lumenix violet when it is unavailable.
    pub accent: Rgb,
}

impl Default for SystemTheme {
    fn default() -> Self {
        Self {
            dark: false,
            accent: Rgb::LUMENIX,
        }
    }
}

/// The colours the UI should use after applying the user's choices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedTheme {
    pub dark: bool,
    pub accent: Rgb,
    /// Accent-coloured text that stays readable on the window background.
    pub accent_text: Rgb,
    /// Black or white text that stays readable on the accent itself.
    pub on_accent: Rgb,
    /// The Windows accent, shown as a swatch even when Lumenix violet is used.
    pub windows_accent: Rgb,
}

/// Combine the settings and the current Windows theme into the colours to use.
pub fn resolve(mode: ThemeMode, accent: AccentChoice, system: SystemTheme) -> ResolvedTheme {
    let dark = match mode {
        ThemeMode::System => system.dark,
        ThemeMode::Light => false,
        ThemeMode::Dark => true,
    };
    let accent = match accent {
        AccentChoice::Lumenix => Rgb::LUMENIX,
        AccentChoice::Windows => system.accent,
    };
    let background = if dark {
        Rgb::DARK_BACKGROUND
    } else {
        Rgb::LIGHT_BACKGROUND
    };

    ResolvedTheme {
        dark,
        accent,
        accent_text: accent.readable_on(background),
        on_accent: accent.on_accent(),
        windows_accent: system.accent,
    }
}

/// Read the current Windows app mode and accent colour.
///
/// Missing values fall back to the light theme and the Lumenix violet, so an
/// older Windows build still gets a usable UI.
pub fn system_theme() -> SystemTheme {
    #[cfg(windows)]
    {
        const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
        const DWM: &str = r"Software\Microsoft\Windows\DWM";

        let dark = read_dword(PERSONALIZE, "AppsUseLightTheme").is_some_and(|light| light == 0);
        let accent = read_dword(DWM, "AccentColor")
            .map(Rgb::from_windows_dword)
            .unwrap_or(Rgb::LUMENIX);
        SystemTheme { dark, accent }
    }

    #[cfg(not(windows))]
    {
        SystemTheme::default()
    }
}

/// Read one DWORD from `HKEY_CURRENT_USER`, or `None` when it is missing.
#[cfg(windows)]
fn read_dword(subkey: &str, value_name: &str) -> Option<u32> {
    use std::ffi::c_void;
    use std::mem::size_of;

    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::HSTRING;

    let subkey = HSTRING::from(subkey);
    let value_name = HSTRING::from(value_name);
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;

    // SAFETY: both names are valid null-terminated strings, `value` points to
    // a live u32 and `size` says how many bytes it has. RegGetValueW only
    // writes into that buffer.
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

    (result == ERROR_SUCCESS).then_some(value)
}

/// Polls Windows for theme changes at a quiet interval.
#[derive(Debug, Clone, Copy)]
pub struct SystemWatcher {
    current: SystemTheme,
    last_check: Instant,
}

impl SystemWatcher {
    /// Start watching from a theme read just before this call.
    pub fn new(current: SystemTheme, now: Instant) -> Self {
        Self {
            current,
            last_check: now,
        }
    }

    /// The last theme read from Windows.
    pub fn current(&self) -> SystemTheme {
        self.current
    }

    /// Ask Windows whether its theme changed, at most once per
    /// [`SYSTEM_POLL_INTERVAL`]. Returns the new theme when it did.
    pub fn poll(&mut self, now: Instant) -> Option<SystemTheme> {
        // Check the interval before reading the registry, so the 30 ms UI
        // timer doesn't open registry keys on every tick.
        if now.saturating_duration_since(self.last_check) < SYSTEM_POLL_INTERVAL {
            return None;
        }
        self.observe(system_theme(), now)
    }

    /// Apply a theme read outside this watcher, at most once per
    /// [`SYSTEM_POLL_INTERVAL`], for tests and for code that already has the
    /// current values.
    pub fn observe(&mut self, system: SystemTheme, now: Instant) -> Option<SystemTheme> {
        if now.saturating_duration_since(self.last_check) < SYSTEM_POLL_INTERVAL {
            return None;
        }
        self.last_check = now;
        if system == self.current {
            return None;
        }
        self.current = system;
        Some(system)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_accent_dword_is_abgr() {
        // Windows' default blue #0078D7 is stored as 0xFFD77800.
        assert_eq!(
            Rgb::from_windows_dword(0xFFD7_7800),
            Rgb::new(0x00, 0x78, 0xD7)
        );
        assert_eq!(Rgb::from_windows_dword(0x0000_0000), Rgb::BLACK);
        assert_eq!(Rgb::from_windows_dword(0xFFFF_FFFF), Rgb::WHITE);
    }

    #[test]
    fn lumenix_violet_uses_white_text() {
        assert_eq!(Rgb::LUMENIX.on_accent(), Rgb::WHITE);
        assert!(Rgb::LUMENIX.contrast_ratio(Rgb::WHITE) >= MIN_CONTRAST);
    }

    #[test]
    fn a_light_accent_uses_black_text() {
        let yellow = Rgb::new(0xFF, 0xE0, 0x00);

        assert_eq!(yellow.on_accent(), Rgb::BLACK);
        assert!(yellow.contrast_ratio(Rgb::BLACK) > yellow.contrast_ratio(Rgb::WHITE));
    }

    #[test]
    fn accent_text_reaches_wcag_aa_on_both_backgrounds() {
        let dark = resolve(
            ThemeMode::Dark,
            AccentChoice::Lumenix,
            SystemTheme::default(),
        );
        let light = resolve(
            ThemeMode::Light,
            AccentChoice::Lumenix,
            SystemTheme::default(),
        );

        assert!(dark.accent_text.contrast_ratio(Rgb::DARK_BACKGROUND) >= MIN_CONTRAST);
        assert!(light.accent_text.contrast_ratio(Rgb::LIGHT_BACKGROUND) >= MIN_CONTRAST);
        assert_ne!(dark.accent_text, light.accent_text);
    }

    #[test]
    fn a_light_windows_accent_keeps_both_texts_readable() {
        let system = SystemTheme {
            dark: false,
            accent: Rgb::new(0xFF, 0xD7, 0x00),
        };
        let theme = resolve(ThemeMode::Light, AccentChoice::Windows, system);

        assert_eq!(theme.accent, system.accent);
        assert_eq!(theme.on_accent, Rgb::BLACK);
        assert!(theme.accent_text.contrast_ratio(Rgb::LIGHT_BACKGROUND) >= MIN_CONTRAST);
    }

    #[test]
    fn follow_windows_uses_the_windows_mode() {
        let system = SystemTheme {
            dark: true,
            accent: Rgb::new(0x00, 0x78, 0xD7),
        };

        let theme = resolve(ThemeMode::System, AccentChoice::Windows, system);

        assert!(theme.dark);
        assert_eq!(theme.accent, Rgb::new(0x00, 0x78, 0xD7));
        assert_eq!(theme.windows_accent, theme.accent);
    }

    #[test]
    fn explicit_modes_ignore_the_windows_mode() {
        let system = SystemTheme {
            dark: true,
            accent: Rgb::LUMENIX,
        };

        assert!(!resolve(ThemeMode::Light, AccentChoice::Lumenix, system).dark);
        assert!(resolve(ThemeMode::Dark, AccentChoice::Lumenix, system).dark);
    }

    #[test]
    fn lumenix_accent_ignores_the_windows_accent() {
        let system = SystemTheme {
            dark: false,
            accent: Rgb::new(0x00, 0x78, 0xD7),
        };

        let theme = resolve(ThemeMode::Light, AccentChoice::Lumenix, system);

        assert_eq!(theme.accent, Rgb::LUMENIX);
        // The swatch still shows what Windows would use.
        assert_eq!(theme.windows_accent, Rgb::new(0x00, 0x78, 0xD7));
    }

    #[test]
    fn watcher_only_reads_at_its_interval() {
        let first = SystemTheme {
            dark: false,
            accent: Rgb::LUMENIX,
        };
        let second = SystemTheme {
            dark: true,
            accent: Rgb::new(0x00, 0x78, 0xD7),
        };
        let start = Instant::now();
        let mut watcher = SystemWatcher::new(first, start);

        // A change before the interval is ignored, then picked up when due.
        assert_eq!(
            watcher.observe(second, start + SYSTEM_POLL_INTERVAL / 2),
            None
        );
        assert_eq!(watcher.current(), first);
        assert_eq!(
            watcher.observe(second, start + SYSTEM_POLL_INTERVAL),
            Some(second)
        );
        assert_eq!(watcher.current(), second);
        assert_eq!(
            watcher.observe(first, start + SYSTEM_POLL_INTERVAL * 2),
            Some(first)
        );
    }
}
