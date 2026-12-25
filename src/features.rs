//! Feature switches: one on/off flag for every optional feature.
//!
//! The Features page (a later milestone) lists every planned feature, including
//! the ones that are not built yet, so [`Feature`] describes the whole list.
//! A flag is never stored twice: features that already have a setting read and
//! write that setting, and only flags with no other home live in the
//! `[features]` table of the settings file.

use serde::{Deserialize, Serialize};

use crate::config::Config;

/// Every switchable feature, built or planned.
///
/// The order is the order the Features page will list them in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Feature {
    /// Global brightness and next-profile hotkeys.
    Hotkeys,
    /// Sunrise, sunset and schedule brightness.
    AutoBrightness,
    /// The automatic update check.
    UpdateCheck,
    /// The per-user Run key entry.
    StartWithWindows,
    /// Put brightness back after sleep or a replug.
    RestoreOnWake,
    /// A small popup when a value changes.
    Osd,
    /// Scroll over the tray icon to change brightness.
    TrayScroll,
    /// Move every screen from one slider.
    LinkedBrightness,
    /// Dim after a while without activity.
    IdleDimming,
    /// Switch profiles when an app opens.
    PerAppProfiles,
    /// Switch inputs and monitor power.
    InputPower,
    /// Dim screens that can't change brightness themselves.
    SoftwareDimming,
    /// Adjust SDR content brightness while HDR is on.
    HdrSdrBrightness,
    /// Control USB monitors such as Apple Studio Display.
    UsbMonitors,
    /// Use the monitor's own picture modes.
    PictureModes,
    /// Find monitors and their controls automatically.
    AutoDetect,
}

/// The four groups on the Features page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FeatureGroup {
    /// Controls that change what the screen shows.
    BrightnessAndDisplay,
    /// Features that react to time, sleep or the app in front.
    Automation,
    /// Hardware discovery and input switching.
    Monitors,
    /// The app itself: hotkeys, updates and startup.
    App,
}

impl FeatureGroup {
    /// Every group, in the order the Features page lists them.
    pub const ALL: [Self; 4] = [
        Self::BrightnessAndDisplay,
        Self::Automation,
        Self::Monitors,
        Self::App,
    ];

    /// The heading above this group.
    pub const fn title(self) -> &'static str {
        match self {
            Self::BrightnessAndDisplay => "Brightness & display",
            Self::Automation => "Automation",
            Self::Monitors => "Monitors",
            Self::App => "App",
        }
    }
}

impl Feature {
    /// Every feature, in the order the Features page lists them.
    pub const ALL: [Self; 16] = [
        Self::Hotkeys,
        Self::AutoBrightness,
        Self::UpdateCheck,
        Self::StartWithWindows,
        Self::RestoreOnWake,
        Self::Osd,
        Self::TrayScroll,
        Self::LinkedBrightness,
        Self::IdleDimming,
        Self::PerAppProfiles,
        Self::InputPower,
        Self::SoftwareDimming,
        Self::HdrSdrBrightness,
        Self::UsbMonitors,
        Self::PictureModes,
        Self::AutoDetect,
    ];

    /// The stable key used in the settings file and by the Settings pages.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Hotkeys => "hotkeys",
            Self::AutoBrightness => "auto_brightness",
            Self::UpdateCheck => "update_check",
            Self::StartWithWindows => "start_with_windows",
            Self::RestoreOnWake => "restore_on_wake",
            Self::Osd => "osd",
            Self::TrayScroll => "tray_scroll",
            Self::LinkedBrightness => "linked_brightness",
            Self::IdleDimming => "idle_dimming",
            Self::PerAppProfiles => "per_app_profiles",
            Self::InputPower => "input_power",
            Self::SoftwareDimming => "software_dimming",
            Self::HdrSdrBrightness => "hdr_sdr_brightness",
            Self::UsbMonitors => "usb_monitors",
            Self::PictureModes => "picture_modes",
            Self::AutoDetect => "auto_detect",
        }
    }

    /// The display name on the Features page.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Hotkeys => "Global hotkeys",
            Self::AutoBrightness => "Auto brightness",
            Self::UpdateCheck => "Update check",
            Self::StartWithWindows => "Start with Windows",
            Self::RestoreOnWake => "Restore after sleep",
            Self::Osd => "On-screen popup",
            Self::TrayScroll => "Tray scroll",
            Self::LinkedBrightness => "Linked brightness",
            Self::IdleDimming => "Idle dimming",
            Self::PerAppProfiles => "Per-app profiles",
            Self::InputPower => "Input & power",
            Self::SoftwareDimming => "Software dimming",
            Self::HdrSdrBrightness => "HDR SDR brightness",
            Self::UsbMonitors => "USB monitors",
            Self::PictureModes => "Picture modes",
            Self::AutoDetect => "Auto-detect",
        }
    }

    /// One plain-English line for the Features page.
    pub const fn description(self) -> &'static str {
        match self {
            Self::Hotkeys => "Change brightness and switch profiles with keys from anywhere.",
            Self::AutoBrightness => "Follow sunrise, sunset or a time schedule.",
            Self::UpdateCheck => "Look for a new Lumenix version at startup and every day.",
            Self::StartWithWindows => "Open Lumenix in the tray when you sign in.",
            Self::RestoreOnWake => {
                "Put brightness back after sleep or when a monitor is plugged in."
            }
            Self::Osd => "Show a small popup when brightness or a profile changes.",
            Self::TrayScroll => "Change brightness by scrolling over the tray icon.",
            Self::LinkedBrightness => "Move every screen together from one slider.",
            Self::IdleDimming => "Lower the screen after a while without activity.",
            Self::PerAppProfiles => "Switch to a profile when a chosen app opens.",
            Self::InputPower => "Switch inputs and turn monitors off.",
            Self::SoftwareDimming => "Dim screens that can't change brightness themselves.",
            Self::HdrSdrBrightness => "Adjust SDR content brightness while HDR is on.",
            Self::UsbMonitors => "Control Apple Studio Display and LG UltraFine screens.",
            Self::PictureModes => "Use the monitor's own modes, such as Game or Movie.",
            Self::AutoDetect => "Find monitors and the controls they support automatically.",
        }
    }

    /// The group this feature appears under on the Features page.
    pub const fn group(self) -> FeatureGroup {
        match self {
            Self::LinkedBrightness | Self::SoftwareDimming | Self::HdrSdrBrightness => {
                FeatureGroup::BrightnessAndDisplay
            }
            Self::AutoBrightness
            | Self::RestoreOnWake
            | Self::IdleDimming
            | Self::PerAppProfiles => FeatureGroup::Automation,
            Self::InputPower | Self::UsbMonitors | Self::PictureModes | Self::AutoDetect => {
                FeatureGroup::Monitors
            }
            Self::Hotkeys
            | Self::UpdateCheck
            | Self::StartWithWindows
            | Self::Osd
            | Self::TrayScroll => FeatureGroup::App,
        }
    }

    /// Whether the feature is built and can be switched on now.
    ///
    /// The Features page shows the others as "Coming soon".
    pub const fn available(self) -> bool {
        matches!(
            self,
            Self::Hotkeys
                | Self::AutoBrightness
                | Self::UpdateCheck
                | Self::StartWithWindows
                | Self::Osd
                | Self::RestoreOnWake
                | Self::LinkedBrightness
                | Self::TrayScroll
                | Self::IdleDimming
                | Self::PerAppProfiles
                | Self::InputPower
                | Self::SoftwareDimming
                | Self::HdrSdrBrightness
                | Self::UsbMonitors
                | Self::PictureModes
                | Self::AutoDetect
        )
    }

    /// Whether the feature is on with default settings.
    ///
    /// The three features that follow an existing setting use that setting's
    /// default; the rest come from the plan for the Features page.
    pub const fn default_enabled(self) -> bool {
        match self {
            Self::AutoBrightness => false,
            Self::UpdateCheck => true,
            Self::StartWithWindows => false,
            Self::Hotkeys => true,
            Self::RestoreOnWake => true,
            Self::Osd => true,
            Self::TrayScroll => true,
            Self::LinkedBrightness => false,
            Self::IdleDimming => false,
            Self::PerAppProfiles => false,
            Self::InputPower => false,
            Self::SoftwareDimming => true,
            Self::HdrSdrBrightness => true,
            Self::UsbMonitors => true,
            Self::PictureModes => true,
            Self::AutoDetect => true,
        }
    }
}

/// The `[features]` table of the settings file.
///
/// Only flags with no other setting live here. Auto brightness, the update
/// check and Start with Windows keep their existing settings, so their values
/// are never written twice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FeatureFlags {
    /// Global hotkeys.
    pub hotkeys: bool,
    /// Put brightness back after sleep or a replug.
    pub restore_on_wake: bool,
    /// A small popup when a value changes.
    pub osd: bool,
    /// Scroll over the tray icon to change brightness.
    pub tray_scroll: bool,
    /// Move every screen from one slider.
    pub linked_brightness: bool,
    /// Dim after a while without activity.
    pub idle_dimming: bool,
    /// Switch profiles when an app opens.
    pub per_app_profiles: bool,
    /// Switch inputs and monitor power.
    pub input_power: bool,
    /// Dim screens that can't change brightness themselves.
    pub software_dimming: bool,
    /// Adjust SDR content brightness while HDR is on.
    pub hdr_sdr_brightness: bool,
    /// Control USB monitors.
    pub usb_monitors: bool,
    /// Use the monitor's own picture modes.
    pub picture_modes: bool,
    /// Find monitors and their controls automatically.
    pub auto_detect: bool,
}

impl Default for FeatureFlags {
    fn default() -> Self {
        Self {
            hotkeys: true,
            restore_on_wake: true,
            osd: true,
            tray_scroll: true,
            linked_brightness: false,
            idle_dimming: false,
            per_app_profiles: false,
            input_power: false,
            software_dimming: true,
            hdr_sdr_brightness: true,
            usb_monitors: true,
            picture_modes: true,
            auto_detect: true,
        }
    }
}

impl FeatureFlags {
    /// Read a flag that lives in the `[features]` table.
    fn get(&self, feature: Feature) -> bool {
        match feature {
            Feature::Hotkeys => self.hotkeys,
            Feature::RestoreOnWake => self.restore_on_wake,
            Feature::Osd => self.osd,
            Feature::TrayScroll => self.tray_scroll,
            Feature::LinkedBrightness => self.linked_brightness,
            Feature::IdleDimming => self.idle_dimming,
            Feature::PerAppProfiles => self.per_app_profiles,
            Feature::InputPower => self.input_power,
            Feature::SoftwareDimming => self.software_dimming,
            Feature::HdrSdrBrightness => self.hdr_sdr_brightness,
            Feature::UsbMonitors => self.usb_monitors,
            Feature::PictureModes => self.picture_modes,
            Feature::AutoDetect => self.auto_detect,
            // These three are stored in their own settings.
            Feature::AutoBrightness | Feature::UpdateCheck | Feature::StartWithWindows => false,
        }
    }

    /// Write a flag that lives in the `[features]` table.
    fn set(&mut self, feature: Feature, enabled: bool) {
        match feature {
            Feature::Hotkeys => self.hotkeys = enabled,
            Feature::RestoreOnWake => self.restore_on_wake = enabled,
            Feature::Osd => self.osd = enabled,
            Feature::TrayScroll => self.tray_scroll = enabled,
            Feature::LinkedBrightness => self.linked_brightness = enabled,
            Feature::IdleDimming => self.idle_dimming = enabled,
            Feature::PerAppProfiles => self.per_app_profiles = enabled,
            Feature::InputPower => self.input_power = enabled,
            Feature::SoftwareDimming => self.software_dimming = enabled,
            Feature::HdrSdrBrightness => self.hdr_sdr_brightness = enabled,
            Feature::UsbMonitors => self.usb_monitors = enabled,
            Feature::PictureModes => self.picture_modes = enabled,
            Feature::AutoDetect => self.auto_detect = enabled,
            Feature::AutoBrightness | Feature::UpdateCheck | Feature::StartWithWindows => {}
        }
    }
}

/// Every feature shown on the Features page, in page order.
///
/// The Microsoft Store build has no built-in update check, so its row is left
/// out. Both the row builder and the click handler use this list, so adding
/// or hiding a row never shifts another row's feature.
pub fn page_features() -> impl Iterator<Item = Feature> {
    Feature::ALL
        .into_iter()
        .filter(|feature| !(crate::STORE_BUILD && *feature == Feature::UpdateCheck))
}

/// Whether a feature is on.
///
/// Auto brightness reads `auto.enabled`, the update check reads
/// `updates.check_automatically`, and Start with Windows reads
/// `settings.autostart`. Every other flag comes from `[features]`.
pub fn is_enabled(config: &Config, feature: Feature) -> bool {
    match feature {
        Feature::AutoBrightness => config.auto.enabled,
        Feature::UpdateCheck => config.updates.check_automatically,
        Feature::StartWithWindows => config.settings.autostart,
        _ => config.features.get(feature),
    }
}

/// Turn a feature on or off in the config.
///
/// This only changes the config. Applying the change to the running app (the
/// Run key, the registered hotkeys, a running ramp) is [`crate::app`]'s job.
pub fn set_enabled(config: &mut Config, feature: Feature, enabled: bool) {
    match feature {
        Feature::AutoBrightness => config.auto.enabled = enabled,
        Feature::UpdateCheck => config.updates.check_automatically = enabled,
        Feature::StartWithWindows => config.settings.autostart = enabled,
        _ => config.features.set(feature, enabled),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::config::Config;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn every_feature_has_a_unique_key_name_and_description() {
        let mut keys = BTreeSet::new();
        let mut names = BTreeSet::new();
        let mut descriptions = BTreeSet::new();

        for feature in Feature::ALL {
            assert!(!feature.key().is_empty(), "{feature:?} has an empty key");
            assert!(!feature.name().is_empty(), "{feature:?} has an empty name");
            assert!(
                !feature.description().is_empty(),
                "{feature:?} has an empty description"
            );
            assert!(keys.insert(feature.key()), "duplicate key in {feature:?}");
            assert!(
                names.insert(feature.name()),
                "duplicate name in {feature:?}"
            );
            assert!(
                descriptions.insert(feature.description()),
                "duplicate description in {feature:?}"
            );
        }

        assert_eq!(keys.len(), Feature::ALL.len());
        assert_eq!(names.len(), Feature::ALL.len());
        assert_eq!(descriptions.len(), Feature::ALL.len());
    }

    #[test]
    fn every_feature_has_one_group_and_every_group_is_used() {
        let mut counts = [0usize; FeatureGroup::ALL.len()];

        for feature in Feature::ALL {
            let index = FeatureGroup::ALL
                .iter()
                .position(|group| *group == feature.group())
                .unwrap_or_else(|| panic!("{feature:?} has no group"));
            counts[index] += 1;
        }

        for (index, group) in FeatureGroup::ALL.into_iter().enumerate() {
            assert!(counts[index] > 0, "{} has no features", group.title());
        }

        assert_eq!(counts.iter().sum::<usize>(), Feature::ALL.len());
    }

    #[test]
    fn only_the_built_features_are_available() {
        for feature in Feature::ALL {
            let built = matches!(
                feature,
                Feature::Hotkeys
                    | Feature::AutoBrightness
                    | Feature::UpdateCheck
                    | Feature::StartWithWindows
                    | Feature::Osd
                    | Feature::RestoreOnWake
                    | Feature::LinkedBrightness
                    | Feature::TrayScroll
                    | Feature::IdleDimming
                    | Feature::PerAppProfiles
                    | Feature::InputPower
                    | Feature::SoftwareDimming
                    | Feature::HdrSdrBrightness
                    | Feature::UsbMonitors
                    | Feature::PictureModes
                    | Feature::AutoDetect
            );
            assert_eq!(
                feature.available(),
                built,
                "{feature:?} availability is wrong"
            );
        }
    }

    #[test]
    fn defaults_match_the_plan_and_the_default_config() {
        let config = Config::default();

        for feature in Feature::ALL {
            assert_eq!(
                is_enabled(&config, feature),
                feature.default_enabled(),
                "{feature:?} does not match its default"
            );
        }

        assert!(is_enabled(&config, Feature::Hotkeys));
        assert!(!is_enabled(&config, Feature::AutoBrightness));
        assert!(is_enabled(&config, Feature::UpdateCheck));
        assert!(!is_enabled(&config, Feature::StartWithWindows));
        assert!(is_enabled(&config, Feature::RestoreOnWake));
        assert!(is_enabled(&config, Feature::Osd));
        assert!(is_enabled(&config, Feature::TrayScroll));
        assert!(!is_enabled(&config, Feature::LinkedBrightness));
        assert!(!is_enabled(&config, Feature::IdleDimming));
        assert!(!is_enabled(&config, Feature::PerAppProfiles));
        assert!(!is_enabled(&config, Feature::InputPower));
        assert!(is_enabled(&config, Feature::SoftwareDimming));
        assert!(is_enabled(&config, Feature::HdrSdrBrightness));
        assert!(is_enabled(&config, Feature::UsbMonitors));
        assert!(is_enabled(&config, Feature::PictureModes));
        assert!(is_enabled(&config, Feature::AutoDetect));
    }

    #[test]
    fn each_flag_can_be_switched_on_and_off_again() {
        let mut config = Config::default();

        for feature in Feature::ALL {
            let before = is_enabled(&config, feature);
            set_enabled(&mut config, feature, !before);
            assert_eq!(is_enabled(&config, feature), !before, "{feature:?}");
            set_enabled(&mut config, feature, before);
            assert_eq!(is_enabled(&config, feature), before, "{feature:?}");
        }
    }

    #[test]
    fn mapped_flags_read_and_write_their_existing_settings() {
        let mut config = Config::default();

        set_enabled(&mut config, Feature::AutoBrightness, true);
        assert!(config.auto.enabled);

        set_enabled(&mut config, Feature::UpdateCheck, false);
        assert!(!config.updates.check_automatically);

        set_enabled(&mut config, Feature::StartWithWindows, true);
        assert!(config.settings.autostart);

        // And the other way: changing the existing setting changes the flag.
        config.auto.enabled = false;
        assert!(!is_enabled(&config, Feature::AutoBrightness));
        config.updates.check_automatically = true;
        assert!(is_enabled(&config, Feature::UpdateCheck));
        config.settings.autostart = false;
        assert!(!is_enabled(&config, Feature::StartWithWindows));
    }

    #[test]
    fn mapped_flags_are_not_written_to_the_features_table() -> TestResult {
        let text = toml::to_string(&Config::default())?;

        assert!(text.contains("[features]"));
        assert!(text.contains("hotkeys = true"));
        assert!(!text.contains("auto_brightness"));
        assert!(!text.contains("update_check"));
        assert!(!text.contains("start_with_windows"));
        Ok(())
    }

    #[test]
    fn the_features_table_round_trips() -> TestResult {
        let mut config = Config::default();
        for feature in Feature::ALL {
            set_enabled(&mut config, feature, !feature.default_enabled());
        }

        let text = toml::to_string(&config)?;
        let loaded: Config = toml::from_str(&text)?;

        assert_eq!(loaded, config);
        for feature in Feature::ALL {
            assert_eq!(
                is_enabled(&loaded, feature),
                !feature.default_enabled(),
                "{feature:?} was not kept"
            );
        }
        Ok(())
    }

    #[test]
    fn an_old_file_without_the_features_table_gets_the_defaults() -> TestResult {
        let loaded: Config = toml::from_str(
            r#"
version = 1

[settings]
autostart = true
"#,
        )?;

        assert!(loaded.settings.autostart);
        assert_eq!(loaded.features, FeatureFlags::default());
        for feature in Feature::ALL {
            // Start with Windows keeps following its existing setting.
            let expected = if feature == Feature::StartWithWindows {
                true
            } else {
                feature.default_enabled()
            };
            assert_eq!(
                is_enabled(&loaded, feature),
                expected,
                "{feature:?} did not get its default"
            );
        }
        Ok(())
    }
}
