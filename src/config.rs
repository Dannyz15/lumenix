//! The settings file: `%APPDATA%\Lumenix\config.toml`.
//!
//! Lumenix remembers a few app settings, the last display values, the named
//! profiles and the optional feature switches here. The file is only a record:
//! loading it never writes anything to a monitor.
//!
//! Loading is forgiving, so a damaged file can never stop the app from
//! starting. A missing file gives the defaults, and a file that can't be read
//! or parsed is moved aside as `config.toml.bad` before the defaults are used.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

use crate::app_watch::PerAppConfig;
use crate::features::FeatureFlags;
use crate::idle::IdleConfig;
use crate::linked::LinkedConfig;
use crate::monitors::probe::{PROBE_VERSION, ProbeResult};
use crate::monitors::{MonitorId, VcpCode, vcp};
use crate::profiles::Profile;
use crate::schedule::AutoConfig;
use crate::tray_scroll::TrayScrollConfig;
use crate::updater::UpdatesConfig;

/// Version of the settings file format written by this build.
pub const VERSION: u32 = 1;

/// How long a remembered value waits before the config is written.
///
/// Moving a slider produces a stream of values; writing only after the last
/// one keeps the disk quiet while still saving about a second after the user
/// stops.
pub const SAVE_DELAY: Duration = Duration::from_secs(1);

/// The settings file name inside the Lumenix config folder.
const FILE_NAME: &str = "config.toml";

/// The VCP codes [`Config::remember`] stores.
const REMEMBERED_CODES: [VcpCode; 6] = [
    vcp::BRIGHTNESS,
    vcp::CONTRAST,
    vcp::COLOR_PRESET,
    vcp::RED_GAIN,
    vcp::GREEN_GAIN,
    vcp::BLUE_GAIN,
];

/// Debounces config saves so a moving slider writes the file once, not per tick.
#[derive(Debug, Default)]
pub struct SaveDebounce {
    pending_since: Option<Instant>,
}

impl SaveDebounce {
    /// Record a change at `now`; another change restarts the waiting period.
    pub fn touch(&mut self, now: Instant) {
        self.pending_since = Some(now);
    }

    /// Whether a change is waiting and has been quiet for [`SAVE_DELAY`].
    pub fn is_due(&self, now: Instant) -> bool {
        self.pending_since
            .is_some_and(|since| now.saturating_duration_since(since) >= SAVE_DELAY)
    }

    /// Whether a change is still waiting to be written.
    pub fn is_pending(&self) -> bool {
        self.pending_since.is_some()
    }

    /// Clear the pending change and return `true` once it is due.
    pub fn take_due(&mut self, now: Instant) -> bool {
        if self.is_due(now) {
            self.pending_since = None;
            true
        } else {
            false
        }
    }
}

/// Everything Lumenix remembers between runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// Version of the file format; [`VERSION`] for files written by this build.
    #[serde(default = "default_version")]
    pub version: u32,
    /// App settings.
    #[serde(default)]
    pub settings: Settings,
    /// Global hotkey strings.
    #[serde(default)]
    pub hotkeys: HotkeyConfig,
    /// Auto brightness settings.
    #[serde(default)]
    pub auto: AutoConfig,
    /// Approximate place for sunrise/sunset mode, when one was requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<StoredLocation>,
    /// Remembered display values, keyed by [`MonitorId`] text.
    #[serde(default)]
    pub monitors: BTreeMap<String, MonitorValues>,
    /// Named profiles the user saved, in the order they are cycled.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<Profile>,
    /// Update check settings and the last check.
    #[serde(default)]
    pub updates: UpdatesConfig,
    /// Linked brightness master and per-monitor offsets.
    #[serde(default)]
    pub linked: LinkedConfig,
    /// Rules that switch profiles when an app is in front.
    #[serde(default)]
    pub per_app: PerAppConfig,
    /// Optional feature switches that have no setting of their own.
    ///
    /// Auto brightness, the update check and Start with Windows keep their
    /// existing settings; see [`crate::features`].
    #[serde(default)]
    pub features: FeatureFlags,
    /// Target and step for a scroll over the tray icon.
    #[serde(default)]
    pub tray_scroll: TrayScrollConfig,
    /// Idle dimming: the wait and the level.
    #[serde(default)]
    pub idle: IdleConfig,
    /// The one-time safety confirmations for input and power changes.
    #[serde(default)]
    pub input_power: InputPowerConfig,
    /// Cached auto-detect results, keyed by monitor model.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub probe: BTreeMap<String, ProbeResult>,
}

fn default_version() -> u32 {
    VERSION
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: VERSION,
            settings: Settings::default(),
            hotkeys: HotkeyConfig::default(),
            auto: AutoConfig::default(),
            location: None,
            monitors: BTreeMap::new(),
            profiles: Vec::new(),
            updates: UpdatesConfig::default(),
            linked: LinkedConfig::default(),
            per_app: PerAppConfig::default(),
            features: FeatureFlags::default(),
            tray_scroll: TrayScrollConfig::default(),
            idle: IdleConfig::default(),
            input_power: InputPowerConfig::default(),
            probe: BTreeMap::new(),
        }
    }
}

impl Config {
    /// Remember one display value for the monitor with this ID.
    ///
    /// Only brightness, contrast, colour preset and the RGB gains are stored;
    /// other VCP codes are ignored. This only records the value: it is never
    /// sent back to a monitor.
    pub fn remember(&mut self, id: &MonitorId, code: VcpCode, value: u16) {
        if !REMEMBERED_CODES.contains(&code) {
            return;
        }
        let values = self.monitors.entry(id.0.clone()).or_default();
        match code {
            vcp::BRIGHTNESS => values.brightness = Some(value),
            vcp::CONTRAST => values.contrast = Some(value),
            vcp::COLOR_PRESET => values.preset = Some(value),
            vcp::RED_GAIN => values.red = Some(value),
            vcp::GREEN_GAIN => values.green = Some(value),
            vcp::BLUE_GAIN => values.blue = Some(value),
            _ => {}
        }
    }

    /// The cached probe result for a model, if it is from the current probe
    /// version.
    pub fn cached_probe(&self, model_key: &str) -> Option<&ProbeResult> {
        self.probe
            .get(model_key)
            .filter(|result| result.version == PROBE_VERSION)
    }

    /// Whether a model still needs to be probed.
    pub fn needs_probe(&self, model_key: &str) -> bool {
        self.cached_probe(model_key).is_none()
    }

    /// Save a probe result for a model.
    pub fn store_probe(&mut self, model_key: impl Into<String>, result: ProbeResult) {
        self.probe.insert(model_key.into(), result);
    }

    /// Forget a model's cached probe result, so the next run probes it again.
    pub fn forget_probe(&mut self, model_key: &str) -> Option<ProbeResult> {
        self.probe.remove(model_key)
    }
}

/// An approximate place remembered for sunrise/sunset mode.
///
/// The coordinates are already rounded to two decimals (about 1 km) by
/// [`crate::location`], so the file never holds a precise position.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StoredLocation {
    /// Degrees north of the equator; negative is south.
    pub latitude: f64,
    /// Degrees east of the prime meridian; negative is west.
    pub longitude: f64,
    /// When it was saved, as Unix seconds.
    pub updated: u64,
}

/// Which light or dark theme the windows use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    /// Follow the Windows app light/dark setting.
    #[default]
    System,
    /// Always use the light theme.
    Light,
    /// Always use the dark theme.
    Dark,
}

impl ThemeMode {
    /// The value shown to the UI: 0 = Follow Windows, 1 = Light, 2 = Dark.
    pub const fn index(self) -> i32 {
        match self {
            Self::System => 0,
            Self::Light => 1,
            Self::Dark => 2,
        }
    }

    /// Read a value from the UI. Unknown values keep the current choice.
    pub const fn from_index(index: i32) -> Option<Self> {
        match index {
            0 => Some(Self::System),
            1 => Some(Self::Light),
            2 => Some(Self::Dark),
            _ => None,
        }
    }
}

/// Where the accent colour comes from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccentChoice {
    /// The Lumenix violet from the logo.
    #[default]
    Lumenix,
    /// The accent colour chosen in Windows Settings.
    Windows,
}

impl AccentChoice {
    /// The value shown to the UI: 0 = Lumenix violet, 1 = Windows accent.
    pub const fn index(self) -> i32 {
        match self {
            Self::Lumenix => 0,
            Self::Windows => 1,
        }
    }

    /// Read a value from the UI. Unknown values keep the current choice.
    pub const fn from_index(index: i32) -> Option<Self> {
        match index {
            0 => Some(Self::Lumenix),
            1 => Some(Self::Windows),
            _ => None,
        }
    }
}

/// App-level settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Start Lumenix when the user signs in.
    pub autostart: bool,
    /// Start with the flyout hidden in the tray.
    pub start_hidden: bool,
    /// Name of the profile to apply and show as active, when one is selected.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_profile: Option<String>,
    /// Light, dark or follow Windows.
    pub theme: ThemeMode,
    /// Lumenix violet or the Windows accent colour.
    pub accent: AccentChoice,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            autostart: false,
            start_hidden: true,
            active_profile: None,
            theme: ThemeMode::System,
            accent: AccentChoice::Lumenix,
        }
    }
}

/// Global hotkey strings. An empty string turns that hotkey off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeyConfig {
    /// Raise the brightness of every screen by 10.
    pub brightness_up: String,
    /// Lower the brightness of every screen by 10.
    pub brightness_down: String,
    /// Apply the next saved profile.
    pub next_profile: String,
    /// Turn off every screen that lists DPM off. No default key.
    pub power_off_all: String,
    /// Switch the monitor under the mouse to its next input. No default key.
    pub next_input: String,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            brightness_up: "Ctrl+Alt+Up".to_owned(),
            brightness_down: "Ctrl+Alt+Down".to_owned(),
            next_profile: "Ctrl+Alt+P".to_owned(),
            power_off_all: String::new(),
            next_input: String::new(),
        }
    }
}

/// The one-time safety confirmations before an input switch or power off.
///
/// Both actions are easy to undo, but a switched input can leave a monitor on
/// another port and a screen that is off shows nothing. Lumenix therefore asks
/// once, and "Don't ask again" remembers the answer here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InputPowerConfig {
    /// Skip the confirm before switching a monitor's input.
    pub skip_input_confirm: bool,
    /// Skip the confirm before turning a monitor off.
    pub skip_power_confirm: bool,
}

/// Display values remembered for one monitor.
///
/// Every value is optional, and values that were never set are left out of the
/// file instead of being written as `null`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MonitorValues {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub brightness: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contrast: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub red: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub green: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blue: Option<u16>,
    /// Picture controls saved with colour settings, keyed by VCP code text
    /// such as `"0xDC"`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub picture_controls: BTreeMap<String, u16>,
}

/// Path of the settings file, e.g. `%APPDATA%\Lumenix\config.toml`.
///
/// `None` when the OS doesn't provide a config folder.
pub fn path() -> Option<PathBuf> {
    let dirs = ProjectDirs::from("", "", "Lumenix")?;
    let config_dir = dirs.config_dir();
    // `directories` adds a `config` subfolder under the project folder on
    // Windows. Lumenix keeps its file directly in `%APPDATA%\Lumenix`, so use
    // the project folder there instead.
    let config_dir = if cfg!(windows) {
        config_dir.parent().unwrap_or(config_dir)
    } else {
        config_dir
    };
    Some(config_dir.join(FILE_NAME))
}

/// Read the settings from `path`.
///
/// A missing file gives the defaults. A file that can't be read or parsed is
/// moved aside as `config.toml.bad` and the defaults are returned instead.
pub fn load_from(path: impl AsRef<Path>) -> Config {
    let path = path.as_ref();
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Config::default(),
        Err(_) => {
            set_aside(path);
            return Config::default();
        }
    };
    match toml::from_str(&text) {
        Ok(config) => config,
        Err(_) => {
            set_aside(path);
            Config::default()
        }
    }
}

/// Read the settings from [`path`]. A missing or unusable file gives defaults.
pub fn load() -> Config {
    match path() {
        Some(path) => load_from(path),
        None => Config::default(),
    }
}

/// Write the settings to `path`, creating the folder if needed.
///
/// The file is replaced atomically: the new contents go to `config.toml.tmp`
/// first, then the temporary file is renamed over `config.toml`. A failed save
/// removes its temporary file.
pub fn save_to(config: &Config, path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        fs::create_dir_all(dir)?;
    }

    let text =
        toml::to_string_pretty(config).map_err(|error| io::Error::other(error.to_string()))?;
    let temp = path.with_extension("toml.tmp");
    if let Err(error) = fs::write(&temp, text) {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    Ok(())
}

/// Write the settings to [`path`].
pub fn save(config: &Config) -> io::Result<()> {
    let path = path().ok_or_else(|| {
        io::Error::new(io::ErrorKind::NotFound, "no settings folder for this user")
    })?;
    save_to(config, path)
}

/// Move an unusable settings file to `config.toml.bad`, replacing an older
/// backup. Failing to move it is not fatal: the caller still gets defaults.
fn set_aside(path: &Path) {
    let bad = path.with_extension("toml.bad");
    // Removing the old backup first also replaces it on platforms where
    // `rename` refuses an existing destination.
    let _ = fs::remove_file(&bad);
    let _ = fs::rename(path, bad);
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;
    use crate::app_watch::Rule as PerAppRule;
    use crate::schedule::{AutoMode, PausePolicy, SchedulePoint};
    use crate::tray_scroll::{ScrollStep, ScrollTarget};

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    fn point(hour: u16, minute: u16, level: u8) -> SchedulePoint {
        match SchedulePoint::new(hour, minute, level) {
            Some(point) => point,
            None => panic!("the test point should be valid"),
        }
    }

    /// A unique temporary folder for one test, removed when the test ends.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> io::Result<Self> {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "lumenix-config-{}-{}-{name}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path)?;
            Ok(Self(path))
        }

        fn config_path(&self) -> PathBuf {
            self.0.join(FILE_NAME)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn monitor_id() -> MonitorId {
        MonitorId(r"DISPLAY\CND60D2\TEST".into())
    }

    #[test]
    fn round_trip_keeps_settings_and_monitor_values() -> TestResult {
        let dir = TempDir::new("round-trip")?;
        let path = dir.config_path();
        let id = monitor_id();

        let mut config = Config::default();
        config.settings.autostart = true;
        config.settings.start_hidden = false;
        config.hotkeys.brightness_up = "Ctrl+Shift+F9".to_owned();
        config.hotkeys.next_profile = String::new();
        config.remember(&id, vcp::BRIGHTNESS, 45);
        config.remember(&id, vcp::CONTRAST, 80);
        config.remember(&id, vcp::COLOR_PRESET, 0x0B);
        config.remember(&id, vcp::RED_GAIN, 60);
        config.remember(&id, vcp::GREEN_GAIN, 61);
        config.remember(&id, vcp::BLUE_GAIN, 62);

        save_to(&config, &path)?;

        assert_eq!(load_from(&path), config);
        Ok(())
    }

    #[test]
    fn input_power_confirmations_and_hotkeys_round_trip() -> TestResult {
        let dir = TempDir::new("input-power")?;
        let path = dir.config_path();

        let mut config = Config::default();
        config.hotkeys.power_off_all = "Ctrl+Alt+O".to_owned();
        config.hotkeys.next_input = "Ctrl+Alt+I".to_owned();
        config.input_power.skip_input_confirm = true;
        config.input_power.skip_power_confirm = true;

        save_to(&config, &path)?;

        let text = fs::read_to_string(&path)?;
        assert!(text.contains("[input_power]"));
        assert!(text.contains("skip_input_confirm = true"));
        assert!(text.contains("skip_power_confirm = true"));
        assert_eq!(load_from(&path), config);
        Ok(())
    }

    #[test]
    fn profiles_round_trip_with_the_active_profile() -> TestResult {
        let dir = TempDir::new("profiles")?;
        let path = dir.config_path();
        let id = monitor_id();

        let mut config = Config::default();
        config.settings.active_profile = Some("Evening".into());
        config.profiles.push(Profile {
            name: "Evening".into(),
            include_colour: true,
            monitors: BTreeMap::from([(
                id.0.clone(),
                MonitorValues {
                    brightness: Some(30),
                    contrast: Some(70),
                    preset: Some(0x05),
                    red: Some(40),
                    green: Some(41),
                    blue: Some(42),
                    picture_controls: BTreeMap::from([
                        ("0x72".to_owned(), 2),
                        ("0xDC".to_owned(), 0x05),
                    ]),
                },
            )]),
        });
        config.profiles.push(Profile {
            name: "Bright".into(),
            include_colour: false,
            monitors: BTreeMap::from([(
                id.0.clone(),
                MonitorValues {
                    brightness: Some(100),
                    ..MonitorValues::default()
                },
            )]),
        });

        save_to(&config, &path)?;

        let text = fs::read_to_string(&path)?;
        assert!(text.contains("[[profiles]]"));
        assert!(text.contains("active_profile = \"Evening\""));
        assert_eq!(load_from(&path), config);
        Ok(())
    }

    #[test]
    fn config_from_before_profiles_still_loads() -> TestResult {
        let dir = TempDir::new("old-config")?;
        let path = dir.config_path();
        fs::write(
            &path,
            r#"
version = 1

[settings]
autostart = true
start_hidden = false

[monitors.'DISPLAY\CND60D2\TEST']
brightness = 45
contrast = 80
"#,
        )?;

        let config = load_from(&path);

        assert!(config.settings.autostart);
        assert!(!config.settings.start_hidden);
        assert_eq!(config.settings.active_profile, None);
        assert!(config.profiles.is_empty());
        assert_eq!(
            config.monitors.get(&monitor_id().0),
            Some(&MonitorValues {
                brightness: Some(45),
                contrast: Some(80),
                ..MonitorValues::default()
            })
        );
        Ok(())
    }

    #[test]
    fn config_from_before_picture_controls_still_loads_profiles() -> TestResult {
        let dir = TempDir::new("old-profile-pictures")?;
        let path = dir.config_path();
        fs::write(
            &path,
            r#"
version = 1

[[profiles]]
name = "Evening"
include_colour = true

[profiles.monitors.'DISPLAY\CND60D2\TEST']
brightness = 30
contrast = 70
preset = 5
"#,
        )?;

        let config = load_from(&path);
        let profile = config.profiles.first().ok_or("profile missing")?;
        assert!(profile.include_colour);
        let values = profile
            .monitors
            .get(&monitor_id().0)
            .ok_or("profile monitor missing")?;
        assert_eq!(values.brightness, Some(30));
        assert_eq!(values.contrast, Some(70));
        assert!(values.picture_controls.is_empty());
        Ok(())
    }

    #[test]
    fn updates_round_trip_with_the_last_check_and_skipped_version() -> TestResult {
        let dir = TempDir::new("updates")?;
        let path = dir.config_path();

        let mut config = Config::default();
        config.updates.check_automatically = false;
        config.updates.endpoint = Some("https://example.test/latest.json".into());
        config.updates.last_check = Some(1_700_000_000);
        config.updates.skipped_version = Some("0.2.0".into());

        save_to(&config, &path)?;

        let text = fs::read_to_string(&path)?;
        assert!(text.contains("[updates]"));
        assert!(text.contains("check_automatically = false"));
        assert_eq!(load_from(&path), config);
        Ok(())
    }

    #[test]
    fn config_from_before_updates_still_loads() -> TestResult {
        let dir = TempDir::new("old-updates")?;
        let path = dir.config_path();
        fs::write(
            &path,
            r#"
version = 1

[settings]
autostart = true
start_hidden = false
"#,
        )?;

        let config = load_from(&path);

        assert!(config.settings.autostart);
        assert_eq!(config.updates, UpdatesConfig::default());
        assert!(config.updates.check_automatically);
        assert_eq!(config.updates.endpoint, None);
        assert_eq!(config.updates.last_check, None);
        assert_eq!(config.updates.skipped_version, None);
        Ok(())
    }

    #[test]
    fn feature_flags_round_trip_in_their_own_table() -> TestResult {
        let dir = TempDir::new("features")?;
        let path = dir.config_path();

        let mut config = Config::default();
        config.features.osd = false;
        config.features.linked_brightness = true;
        config.features.software_dimming = false;

        save_to(&config, &path)?;

        let text = fs::read_to_string(&path)?;
        assert!(text.contains("[features]"));
        assert!(text.contains("osd = false"));
        assert!(text.contains("linked_brightness = true"));
        assert_eq!(load_from(&path), config);
        Ok(())
    }

    #[test]
    fn config_from_before_features_still_loads() -> TestResult {
        let dir = TempDir::new("old-features")?;
        let path = dir.config_path();
        fs::write(
            &path,
            r#"
version = 1

[settings]
autostart = true

[auto]
enabled = true
"#,
        )?;

        let config = load_from(&path);

        assert!(config.settings.autostart);
        assert!(config.auto.enabled);
        assert_eq!(config.features, FeatureFlags::default());
        Ok(())
    }

    #[test]
    fn tray_scroll_defaults_to_all_screens_and_five_percent() {
        let tray_scroll = Config::default().tray_scroll;

        assert_eq!(tray_scroll, TrayScrollConfig::default());
        assert_eq!(tray_scroll.target, ScrollTarget::All);
        assert_eq!(tray_scroll.step, ScrollStep::Five);
    }

    #[test]
    fn tray_scroll_settings_round_trip_in_their_own_table() -> TestResult {
        let dir = TempDir::new("tray-scroll")?;
        let path = dir.config_path();

        let mut config = Config::default();
        config.tray_scroll.target = ScrollTarget::Taskbar;
        config.tray_scroll.step = ScrollStep::Ten;

        save_to(&config, &path)?;

        let text = fs::read_to_string(&path)?;
        assert!(text.contains("[tray_scroll]"));
        assert!(text.contains("target = \"taskbar\""));
        assert!(text.contains("step = 10"));
        assert_eq!(load_from(&path), config);
        Ok(())
    }

    #[test]
    fn config_from_before_tray_scroll_still_loads() -> TestResult {
        let dir = TempDir::new("old-tray-scroll")?;
        let path = dir.config_path();
        fs::write(
            &path,
            r#"
version = 1

[settings]
autostart = true
"#,
        )?;

        let config = load_from(&path);

        assert!(config.settings.autostart);
        assert_eq!(config.tray_scroll, TrayScrollConfig::default());
        Ok(())
    }

    #[test]
    fn a_tray_scroll_step_other_than_ten_loads_as_five() -> TestResult {
        let dir = TempDir::new("odd-tray-step")?;
        let path = dir.config_path();
        fs::write(
            &path,
            r#"
version = 1

[tray_scroll]
target = "taskbar"
step = 7
"#,
        )?;

        let config = load_from(&path);

        assert_eq!(config.tray_scroll.target, ScrollTarget::Taskbar);
        assert_eq!(config.tray_scroll.step, ScrollStep::Five);
        Ok(())
    }

    #[test]
    fn idle_defaults_are_five_minutes_and_ten_percent() {
        let idle = Config::default().idle;

        assert_eq!(idle, IdleConfig::default());
        assert_eq!(idle.minutes, 5);
        assert_eq!(idle.level, 10);
    }

    #[test]
    fn idle_settings_round_trip_in_their_own_table() -> TestResult {
        let dir = TempDir::new("idle")?;
        let path = dir.config_path();

        let mut config = Config::default();
        config.idle.minutes = 15;
        config.idle.level = 25;

        save_to(&config, &path)?;

        let text = fs::read_to_string(&path)?;
        assert!(text.contains("[idle]"));
        assert!(text.contains("minutes = 15"));
        assert!(text.contains("level = 25"));
        assert_eq!(load_from(&path), config);
        Ok(())
    }

    #[test]
    fn config_from_before_idle_still_loads() -> TestResult {
        let dir = TempDir::new("old-idle")?;
        let path = dir.config_path();
        fs::write(
            &path,
            r#"
version = 1

[settings]
autostart = true
"#,
        )?;

        let config = load_from(&path);

        assert!(config.settings.autostart);
        assert_eq!(config.idle, IdleConfig::default());
        Ok(())
    }

    #[test]
    fn idle_values_are_clamped_when_the_file_is_read() -> TestResult {
        let dir = TempDir::new("idle-clamp")?;
        let path = dir.config_path();
        fs::write(
            &path,
            r#"
version = 1

[idle]
minutes = 0
level = 300
"#,
        )?;

        let config = load_from(&path);
        assert_eq!(config.idle.minutes, 1);
        assert_eq!(config.idle.level, 100);

        fs::write(
            &path,
            r#"
version = 1

[idle]
minutes = 600
level = 0
"#,
        )?;

        let config = load_from(&path);
        assert_eq!(config.idle.minutes, 60);
        assert_eq!(config.idle.level, 0);
        Ok(())
    }

    #[test]
    fn empty_profiles_are_left_out_of_the_file() -> TestResult {
        let dir = TempDir::new("no-profiles")?;
        let path = dir.config_path();

        save_to(&Config::default(), &path)?;

        let text = fs::read_to_string(&path)?;
        assert!(!text.contains("[[profiles]]"));
        assert!(!text.contains("active_profile"));
        Ok(())
    }

    #[test]
    fn location_round_trips() -> TestResult {
        let dir = TempDir::new("location")?;
        let path = dir.config_path();
        let config = Config {
            location: Some(StoredLocation {
                latitude: -33.87,
                longitude: 151.21,
                updated: 1_700_000_000,
            }),
            ..Config::default()
        };

        save_to(&config, &path)?;

        let text = fs::read_to_string(&path)?;
        assert!(text.contains("[location]"));
        assert_eq!(load_from(&path), config);
        Ok(())
    }

    #[test]
    fn an_old_file_without_location_has_none() -> TestResult {
        let dir = TempDir::new("old-file-location")?;
        let path = dir.config_path();
        fs::write(
            &path,
            r#"
version = 1

[settings]
autostart = true
"#,
        )?;

        let config = load_from(&path);

        assert!(config.settings.autostart);
        assert_eq!(config.location, None);
        Ok(())
    }

    #[test]
    fn no_location_is_left_out_of_the_file() -> TestResult {
        let dir = TempDir::new("no-location")?;
        let path = dir.config_path();

        save_to(&Config::default(), &path)?;

        let text = fs::read_to_string(&path)?;
        assert!(!text.contains("location"));
        Ok(())
    }

    #[test]
    fn profile_values_that_were_not_saved_are_left_out() -> TestResult {
        let dir = TempDir::new("profile-unset-values")?;
        let path = dir.config_path();
        let mut config = Config::default();
        config.profiles.push(Profile {
            name: "Bright".into(),
            include_colour: false,
            monitors: BTreeMap::from([(
                monitor_id().0,
                MonitorValues {
                    brightness: Some(50),
                    ..MonitorValues::default()
                },
            )]),
        });

        save_to(&config, &path)?;

        let text = fs::read_to_string(&path)?;
        assert!(text.contains("brightness = 50"));
        assert!(!text.contains("contrast"));
        assert!(!text.contains("red ="));
        Ok(())
    }

    #[test]
    fn path_points_at_the_lumenix_config_file() -> TestResult {
        let path = path().ok_or("this system has no config folder")?;

        assert!(path.ends_with(Path::new("Lumenix").join(FILE_NAME)));
        Ok(())
    }

    #[test]
    fn missing_file_gives_defaults() -> TestResult {
        let dir = TempDir::new("missing")?;
        let path = dir.config_path();

        let config = load_from(&path);

        assert_eq!(config, Config::default());
        assert_eq!(config.version, VERSION);
        assert!(!config.settings.autostart);
        assert!(config.settings.start_hidden);
        assert_eq!(config.hotkeys, HotkeyConfig::default());
        assert!(!path.with_extension("toml.bad").exists());
        Ok(())
    }

    #[test]
    fn hotkey_defaults_are_the_documented_keys() {
        let hotkeys = Config::default().hotkeys;

        assert_eq!(hotkeys.brightness_up, "Ctrl+Alt+Up");
        assert_eq!(hotkeys.brightness_down, "Ctrl+Alt+Down");
        assert_eq!(hotkeys.next_profile, "Ctrl+Alt+P");
    }

    #[test]
    fn theme_defaults_follow_windows_with_the_lumenix_accent() {
        let settings = Config::default().settings;

        assert_eq!(settings.theme, ThemeMode::System);
        assert_eq!(settings.accent, AccentChoice::Lumenix);
        assert_eq!(settings.theme.index(), 0);
        assert_eq!(settings.accent.index(), 0);
    }

    #[test]
    fn theme_choices_round_trip_through_the_file() -> TestResult {
        let dir = TempDir::new("theme")?;
        let path = dir.config_path();

        let mut config = Config::default();
        config.settings.theme = ThemeMode::Dark;
        config.settings.accent = AccentChoice::Windows;

        save_to(&config, &path)?;

        let text = fs::read_to_string(&path)?;
        assert!(text.contains("theme = \"dark\""));
        assert!(text.contains("accent = \"windows\""));
        assert_eq!(load_from(&path), config);
        Ok(())
    }

    #[test]
    fn config_from_before_the_theme_options_still_loads() -> TestResult {
        let dir = TempDir::new("old-theme")?;
        let path = dir.config_path();
        fs::write(
            &path,
            r#"
version = 1

[settings]
autostart = true
start_hidden = false
"#,
        )?;

        let config = load_from(&path);

        assert!(config.settings.autostart);
        assert!(!config.settings.start_hidden);
        assert_eq!(config.settings.theme, ThemeMode::System);
        assert_eq!(config.settings.accent, AccentChoice::Lumenix);
        Ok(())
    }

    #[test]
    fn theme_indexes_match_the_settings_window() {
        assert_eq!(ThemeMode::from_index(0), Some(ThemeMode::System));
        assert_eq!(ThemeMode::from_index(1), Some(ThemeMode::Light));
        assert_eq!(ThemeMode::from_index(2), Some(ThemeMode::Dark));
        assert_eq!(ThemeMode::from_index(3), None);

        assert_eq!(AccentChoice::from_index(0), Some(AccentChoice::Lumenix));
        assert_eq!(AccentChoice::from_index(1), Some(AccentChoice::Windows));
        assert_eq!(AccentChoice::from_index(-1), None);
    }

    #[test]
    fn auto_defaults_are_the_documented_ones() {
        let auto = Config::default().auto;

        assert!(!auto.enabled);
        assert_eq!(auto.mode, AutoMode::Sun);
        assert_eq!(auto.day_level, 80);
        assert_eq!(auto.night_level, 30);
        assert_eq!(auto.fade_minutes, 45);
        assert_eq!(auto.pause, PausePolicy::OneHour);
        assert_eq!(
            auto.points,
            vec![point(7, 0, 80), point(19, 0, 40), point(23, 0, 20)]
        );
        assert!(auto.validate().is_ok());
    }

    #[test]
    fn auto_settings_round_trip() -> TestResult {
        let dir = TempDir::new("auto")?;
        let path = dir.config_path();

        let mut config = Config::default();
        config.auto.enabled = true;
        config.auto.mode = AutoMode::Schedule;
        config.auto.day_level = 90;
        config.auto.night_level = 15;
        config.auto.fade_minutes = 30;
        config.auto.pause = PausePolicy::UntilNextChange;
        config.auto.points = vec![point(6, 30, 70), point(21, 45, 25)];

        save_to(&config, &path)?;

        let text = fs::read_to_string(&path)?;
        assert!(text.contains("[auto]"));
        assert!(text.contains("mode = \"schedule\""));
        assert!(text.contains("[[auto.points]]"));
        assert!(text.contains("time = \"06:30\""));
        assert_eq!(load_from(&path), config);
        Ok(())
    }

    #[test]
    fn config_from_before_auto_still_loads() -> TestResult {
        let dir = TempDir::new("old-auto")?;
        let path = dir.config_path();
        fs::write(
            &path,
            r#"
version = 1

[settings]
autostart = true

[hotkeys]
brightness_up = ""
"#,
        )?;

        let config = load_from(&path);

        assert_eq!(config.auto, AutoConfig::default());
        assert!(config.settings.autostart);
        assert_eq!(config.hotkeys.brightness_up, "");
        Ok(())
    }

    #[test]
    fn an_old_file_without_hotkeys_gets_the_defaults() -> TestResult {
        let dir = TempDir::new("old-file")?;
        let path = dir.config_path();
        fs::write(
            &path,
            r#"
version = 1

[settings]
autostart = true
start_hidden = false

[monitors.'DISPLAY\CND60D2\TEST']
brightness = 40
"#,
        )?;

        let config = load_from(&path);

        assert_eq!(config.hotkeys, HotkeyConfig::default());
        assert!(config.settings.autostart);
        assert!(!config.settings.start_hidden);
        Ok(())
    }

    #[test]
    fn a_partial_hotkey_table_uses_defaults_for_missing_keys() -> TestResult {
        let dir = TempDir::new("partial-hotkeys")?;
        let path = dir.config_path();
        fs::write(&path, "[hotkeys]\nbrightness_up = \"\"\n")?;

        let config = load_from(&path);

        assert_eq!(config.hotkeys.brightness_up, "");
        assert_eq!(
            config.hotkeys.brightness_down,
            HotkeyConfig::default().brightness_down
        );
        assert_eq!(
            config.hotkeys.next_profile,
            HotkeyConfig::default().next_profile
        );
        Ok(())
    }

    #[test]
    fn invalid_toml_is_moved_aside_and_gives_defaults() -> TestResult {
        let dir = TempDir::new("invalid")?;
        let path = dir.config_path();
        let bad = path.with_extension("toml.bad");
        fs::write(&path, "not = [valid")?;
        fs::write(&bad, "an older backup")?;

        let config = load_from(&path);

        assert_eq!(config, Config::default());
        assert!(!path.exists());
        assert_eq!(fs::read_to_string(&bad)?, "not = [valid");
        Ok(())
    }

    #[test]
    fn unknown_fields_are_ignored() -> TestResult {
        let dir = TempDir::new("unknown-fields")?;
        let path = dir.config_path();
        fs::write(
            &path,
            r#"
version = 1
future_setting = "ignored"

[settings]
autostart = true
future_toggle = true

[monitors.'DISPLAY\CND60D2\TEST']
brightness = 35
future_value = 99
"#,
        )?;

        let config = load_from(&path);

        assert!(config.settings.autostart);
        assert!(config.settings.start_hidden);
        assert_eq!(
            config
                .monitors
                .get(&monitor_id().0)
                .and_then(|values| values.brightness),
            Some(35)
        );
        Ok(())
    }

    #[test]
    fn missing_fields_get_defaults() -> TestResult {
        let dir = TempDir::new("missing-fields")?;
        let path = dir.config_path();
        fs::write(&path, "[settings]\nautostart = true\n")?;

        let config = load_from(&path);

        assert_eq!(config.version, VERSION);
        assert!(config.settings.autostart);
        assert!(config.settings.start_hidden);
        assert!(config.monitors.is_empty());

        // An empty file is valid TOML and also gives every default.
        fs::write(&path, "")?;
        assert_eq!(load_from(&path), Config::default());
        Ok(())
    }

    #[test]
    fn remember_stores_each_display_value() {
        let id = monitor_id();
        let mut config = Config::default();

        config.remember(&id, vcp::BRIGHTNESS, 10);
        config.remember(&id, vcp::CONTRAST, 20);
        config.remember(&id, vcp::COLOR_PRESET, 0x0B);
        config.remember(&id, vcp::RED_GAIN, 40);
        config.remember(&id, vcp::GREEN_GAIN, 50);
        config.remember(&id, vcp::BLUE_GAIN, 60);

        assert_eq!(
            config.monitors.get(&id.0),
            Some(&MonitorValues {
                brightness: Some(10),
                contrast: Some(20),
                preset: Some(0x0B),
                red: Some(40),
                green: Some(50),
                blue: Some(60),
                picture_controls: BTreeMap::new(),
            })
        );
    }

    #[test]
    fn remember_ignores_other_codes() {
        let id = monitor_id();
        let mut config = Config::default();

        config.remember(&id, vcp::INPUT_SOURCE, 1);
        config.remember(&id, vcp::FACTORY_RESET, 1);
        assert!(config.monitors.is_empty());

        config.remember(&id, vcp::BRIGHTNESS, 10);
        config.remember(&id, vcp::POWER_MODE, 1);
        assert_eq!(config.monitors.len(), 1);
        assert_eq!(
            config
                .monitors
                .get(&id.0)
                .and_then(|values| values.brightness),
            Some(10)
        );
    }

    #[test]
    fn save_is_atomic_and_leaves_no_temporary_file() -> TestResult {
        let dir = TempDir::new("atomic")?;
        let path = dir.config_path();
        let temp = path.with_extension("toml.tmp");

        let mut first = Config::default();
        first.remember(&MonitorId("MON-1".into()), vcp::BRIGHTNESS, 10);
        save_to(&first, &path)?;
        assert!(!temp.exists());

        let mut second = Config::default();
        second.settings.autostart = true;
        second.remember(&MonitorId("MON-2".into()), vcp::BRIGHTNESS, 20);
        save_to(&second, &path)?;

        assert!(!temp.exists());
        assert_eq!(load_from(&path), second);
        Ok(())
    }

    #[test]
    fn save_creates_the_folder() -> TestResult {
        let dir = TempDir::new("create-folder")?;
        let path = dir.0.join("nested").join("folder").join(FILE_NAME);

        save_to(&Config::default(), &path)?;

        assert!(path.exists());
        assert_eq!(load_from(&path), Config::default());
        Ok(())
    }

    #[test]
    fn unset_values_are_left_out_of_the_file() -> TestResult {
        let dir = TempDir::new("unset-values")?;
        let path = dir.config_path();
        let id = monitor_id();
        let mut config = Config::default();
        config.remember(&id, vcp::BRIGHTNESS, 50);

        save_to(&config, &path)?;

        let text = fs::read_to_string(&path)?;
        assert!(text.contains("brightness = 50"));
        assert!(!text.contains("contrast"));
        assert!(!text.contains("red ="));
        Ok(())
    }

    #[test]
    fn saves_wait_a_second_after_the_last_change() {
        let start = Instant::now();
        let mut debounce = SaveDebounce::default();

        // Nothing changed, so there is nothing to save.
        assert!(!debounce.is_pending());
        assert!(!debounce.take_due(start));

        debounce.touch(start);
        assert!(debounce.is_pending());
        assert!(!debounce.is_due(start + SAVE_DELAY - Duration::from_millis(1)));
        assert!(!debounce.take_due(start + SAVE_DELAY - Duration::from_millis(1)));

        // A new change while waiting restarts the quiet period.
        let later = start + Duration::from_millis(500);
        debounce.touch(later);
        assert!(!debounce.take_due(start + SAVE_DELAY));
        assert!(debounce.is_due(later + SAVE_DELAY));
        assert!(debounce.take_due(later + SAVE_DELAY));
        assert!(!debounce.is_pending());

        // A taken save doesn't fire again.
        assert!(!debounce.take_due(later + SAVE_DELAY + Duration::from_secs(1)));
    }

    #[test]
    fn linked_settings_round_trip_in_their_own_table() -> TestResult {
        let dir = TempDir::new("linked")?;
        let path = dir.config_path();

        let mut config = Config::default();
        config
            .linked
            .capture([(monitor_id(), 90), (MonitorId("MON-2".into()), 60)]);

        save_to(&config, &path)?;

        let text = fs::read_to_string(&path)?;
        assert!(text.contains("[linked]"));
        assert!(text.contains("master = 90"));
        assert!(text.contains("offsets"));
        assert_eq!(load_from(&path), config);
        assert_eq!(
            load_from(&path).linked.offset(&MonitorId("MON-2".into())),
            Some(-30)
        );
        Ok(())
    }

    #[test]
    fn config_from_before_linked_brightness_still_loads() -> TestResult {
        let dir = TempDir::new("old-linked")?;
        let path = dir.config_path();
        fs::write(
            &path,
            r#"
version = 1

[settings]
autostart = true
"#,
        )?;

        let config = load_from(&path);

        assert!(config.settings.autostart);
        assert_eq!(config.linked, LinkedConfig::default());
        assert_eq!(config.linked.master_level(), 50);
        assert!(config.linked.offsets.is_empty());
        Ok(())
    }

    #[test]
    fn per_app_rules_round_trip_in_their_own_table() -> TestResult {
        let dir = TempDir::new("per-app")?;
        let path = dir.config_path();

        let mut config = Config::default();
        config.profiles.push(Profile {
            name: "Gaming".into(),
            include_colour: false,
            monitors: BTreeMap::new(),
        });
        config.per_app.rules.push(PerAppRule {
            exe: "game.exe".into(),
            profile: "Gaming".into(),
        });

        save_to(&config, &path)?;

        let text = fs::read_to_string(&path)?;
        assert!(text.contains("[[per_app.rules]]"));
        assert!(text.contains("exe = \"game.exe\""));
        assert!(text.contains("profile = \"Gaming\""));
        assert_eq!(load_from(&path), config);
        Ok(())
    }

    #[test]
    fn config_from_before_per_app_rules_still_loads() -> TestResult {
        let dir = TempDir::new("old-per-app")?;
        let path = dir.config_path();
        fs::write(
            &path,
            r#"
version = 1

[settings]
autostart = true
"#,
        )?;

        let config = load_from(&path);

        assert!(config.settings.autostart);
        assert_eq!(config.per_app, PerAppConfig::default());
        assert!(config.per_app.rules.is_empty());
        Ok(())
    }

    #[test]
    fn probe_results_round_trip_in_their_own_tables() -> TestResult {
        let dir = TempDir::new("probe")?;
        let path = dir.config_path();

        let mut config = Config::default();
        config.store_probe(
            "CND60D2",
            ProbeResult {
                working: std::collections::BTreeSet::from([
                    vcp::BRIGHTNESS,
                    vcp::CONTRAST,
                    vcp::INPUT_SOURCE,
                ]),
                probed_at: 1_700_000_000,
                version: PROBE_VERSION,
            },
        );

        save_to(&config, &path)?;

        let text = fs::read_to_string(&path)?;
        assert!(text.contains("[probe.CND60D2]"));
        assert!(text.contains("working"));
        assert!(text.contains("probed_at = 1700000000"));
        assert!(text.contains(&format!("version = {PROBE_VERSION}")));
        assert_eq!(load_from(&path), config);
        assert!(load_from(&path).cached_probe("CND60D2").is_some());
        Ok(())
    }

    #[test]
    fn config_from_before_probe_results_still_loads() -> TestResult {
        let dir = TempDir::new("old-probe")?;
        let path = dir.config_path();
        fs::write(
            &path,
            r#"
version = 1

[settings]
autostart = true
"#,
        )?;

        let config = load_from(&path);

        assert!(config.settings.autostart);
        assert!(config.probe.is_empty());
        assert!(config.needs_probe("CND60D2"));
        Ok(())
    }

    #[test]
    fn partial_probe_results_get_serde_defaults() -> TestResult {
        let dir = TempDir::new("partial-probe")?;
        let path = dir.config_path();
        fs::write(
            &path,
            r#"
version = 1

[probe.DELL]
working = [16, 18]
"#,
        )?;

        let config = load_from(&path);
        let entry = config
            .probe
            .get("DELL")
            .ok_or("the probe entry is missing")?;
        assert_eq!(
            entry.working,
            std::collections::BTreeSet::from([vcp::BRIGHTNESS, vcp::CONTRAST])
        );
        assert_eq!(entry.probed_at, 0);
        assert_eq!(entry.version, PROBE_VERSION);
        Ok(())
    }

    #[test]
    fn forgetting_a_probe_makes_the_model_due_again() {
        let mut config = Config::default();
        let result = ProbeResult {
            working: std::collections::BTreeSet::from([vcp::BRIGHTNESS]),
            probed_at: 42,
            version: PROBE_VERSION,
        };
        config.store_probe("CND60D2", result.clone());
        assert!(!config.needs_probe("CND60D2"));

        assert_eq!(config.forget_probe("CND60D2"), Some(result));
        assert!(config.needs_probe("CND60D2"));
    }

    #[test]
    fn an_old_probe_version_is_not_treated_as_current() {
        let mut config = Config::default();
        config.store_probe(
            "CND60D2",
            ProbeResult {
                working: std::collections::BTreeSet::from([vcp::BRIGHTNESS]),
                probed_at: 42,
                version: PROBE_VERSION - 1,
            },
        );

        assert!(config.cached_probe("CND60D2").is_none());
        assert!(config.needs_probe("CND60D2"));
        assert!(config.probe.contains_key("CND60D2"));
    }
}
