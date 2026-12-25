//! The update check: is there a newer, signed Lumenix release?
//!
//! This module holds the app's only network call. It makes a normal HTTPS GET
//! to GitHub Releases (no user data and no custom headers), at startup and
//! then every 24 hours, or when the user asks from the tray. Installing only
//! happens after the user clicks Install in the flyout or the tray menu.
//!
//! Every download is checked against [`PUBLIC_KEY`] before it is installed, so
//! a tampered or unsigned release is an error, never an install. The private
//! key lives only in the repository's GitHub `release` environment.
//!
//! The check and the install run on their own threads and report through a
//! [`Receiver`], so the UI thread never waits on the network. See
//! [`check_in_background`], [`install_in_background`] and [`is_due`].

use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cargo_packager_updater::semver::Version;
use cargo_packager_updater::url::Url;
use cargo_packager_updater::{
    Config, Update, WindowsConfig, WindowsUpdateInstallMode, check_update,
};
use serde::{Deserialize, Serialize};

/// How often Lumenix looks for an update while it is running.
pub const CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// The release signing public key.
///
/// `cargo-packager` signs every release bundle with the matching private key,
/// which only the GitHub `release` environment holds, so a download that
/// doesn't match this key is refused by the updater crate.
pub const PUBLIC_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEU2MjFFQjRCOTBFRDk0RDUKUldUVmxPMlFTK3NoNWs0eUlnZTJYRTJjK2U0VWJNVTQ0VHRVZXRMYXlQRG4wVWVHbTlkQUU5aVYK";

/// Where a stable Lumenix release publishes its update manifest.
///
/// The manifest is a small JSON file made by `cargo packager` at release time
/// and uploaded next to the installers; it is not the GitHub API.
pub const DEFAULT_ENDPOINT: &str =
    "https://github.com/Dannyz15/lumenix/releases/latest/download/latest.json";

/// The page that lists every Lumenix release.
const RELEASES_URL: &str = "https://github.com/Dannyz15/lumenix/releases";

/// The address of one release's page, used by the "What's new" link.
///
/// The version comes from the signed update manifest, but it is parsed again
/// before being put in a URL. An invalid version falls back to the release
/// list, so a damaged manifest can never send the browser somewhere else.
pub fn release_url(version: &str) -> String {
    match parse_version(version) {
        Ok(version) => format!("{RELEASES_URL}/tag/v{version}"),
        Err(_) => RELEASES_URL.to_owned(),
    }
}

/// The line shown when an update action is reached in the Store build.
const STORE_UPDATES_NOTE: &str = "Updates come from the Microsoft Store";

/// The `[updates]` settings in the config file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdatesConfig {
    /// Check for a new version at startup and every [`CHECK_INTERVAL`].
    ///
    /// On by default. Turning it off makes no network request at all.
    pub check_automatically: bool,
    /// Where to read the update manifest from.
    ///
    /// `None` uses [`DEFAULT_ENDPOINT`]. A hidden override let the maintainer
    /// test pre-release manifests without changing the app.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// When the last check started, in Unix seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_check: Option<u64>,
    /// A version the user chose to skip; a later check still offers newer ones.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped_version: Option<String>,
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self {
            check_automatically: true,
            endpoint: None,
            last_check: None,
            skipped_version: None,
        }
    }
}

/// Whether this is a good moment to check for an update.
///
/// A check is due at startup (no recorded check yet) and then every
/// [`CHECK_INTERVAL`] after the last one. Turning automatic checks off makes
/// this always `false`, and the Microsoft Store build never checks because
/// the Store handles updates. `now` is Unix seconds, so the caller decides the
/// clock and the function stays pure.
pub fn is_due(config: &UpdatesConfig, now: u64) -> bool {
    if crate::STORE_BUILD || !config.check_automatically {
        return false;
    }
    match config.last_check {
        None => true,
        Some(last) => now.saturating_sub(last) >= CHECK_INTERVAL.as_secs(),
    }
}

/// The current time as Unix seconds.
pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// A newer Lumenix release that the user can install.
#[derive(Debug, Clone)]
pub struct AvailableUpdate {
    /// The release version, for example `0.2.0`.
    pub version: String,
    /// The release notes from the update manifest, when it has any.
    pub notes: Option<String>,
    /// When the release was published, as shown in the manifest.
    pub date: Option<String>,
    /// The download, signature and install details, kept for
    /// [`install_in_background`].
    update: Update,
}

impl AvailableUpdate {
    /// Turn a crate update into the small summary the app keeps.
    fn from_update(update: Update) -> Self {
        Self {
            version: update.version.clone(),
            notes: update.body.clone(),
            date: update.date.map(|date| date.to_string()),
            update,
        }
    }
}

/// What one background update check found.
///
/// `Ok(None)` means there is no newer release (or the user skipped it); `Err`
/// is a network, manifest or version error with text that can be logged.
pub type CheckResult = Result<Option<AvailableUpdate>, String>;

/// Check GitHub Releases for a newer Lumenix on a background thread.
///
/// `current` is the running version, `endpoint` the manifest URL and `skipped`
/// the version the user chose to skip, if any. Only versions newer than
/// `current` are reported, and the skipped version is reported as `None`.
/// The network call runs on its own thread; the UI polls the returned
/// [`Receiver`] and is never blocked.
pub fn check_in_background(
    current: &str,
    endpoint: &str,
    skipped: Option<&str>,
) -> Receiver<CheckResult> {
    if crate::STORE_BUILD {
        let (sender, receiver) = mpsc::channel();
        let _ = sender.send(Err(STORE_UPDATES_NOTE.to_owned()));
        return receiver;
    }
    let current = current.to_owned();
    let endpoint = endpoint.to_owned();
    let skipped = skipped.map(str::to_owned);

    let (sender, receiver) = mpsc::channel();
    let worker = sender.clone();
    let spawned = thread::Builder::new()
        .name("lumenix-update-check".into())
        .spawn(move || {
            let result = check_now(&current, &endpoint, skipped.as_deref());
            let _ = worker.send(result);
        });
    if let Err(error) = spawned {
        let _ = sender.send(Err(format!("cannot start the update check: {error}")));
    }
    receiver
}

/// What a background install is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallEvent {
    /// The download started.
    Downloading,
    /// The download is verified and the installer is starting.
    Installing,
    /// The install stopped. `Ok` means it finished without the app exiting.
    Finished(Result<(), String>),
}

/// Download and install `update` on a background thread.
///
/// The receiver reports [`InstallEvent::Downloading`], then
/// [`InstallEvent::Installing`] once the download has passed its signature
/// check, and finally [`InstallEvent::Finished`] if the install stops early.
/// The Windows installer runs in **Passive** mode (`/P`): a small progress
/// window, a per-user install and no admin prompt. On success the updater
/// crate starts the installer with `/R` (relaunch) and calls
/// `std::process::exit(0)` itself, so the installer can replace the files and
/// start Lumenix again; on Windows the receiver therefore usually never sees
/// a successful finish. An error, including a signature that doesn't match
/// [`PUBLIC_KEY`], is sent back and installs nothing.
pub fn install_in_background(update: AvailableUpdate) -> Receiver<InstallEvent> {
    if crate::STORE_BUILD {
        let (sender, receiver) = mpsc::channel();
        let _ = sender.send(InstallEvent::Finished(Err(STORE_UPDATES_NOTE.to_owned())));
        return receiver;
    }
    let (sender, receiver) = mpsc::channel();
    let worker = sender.clone();
    let spawned = thread::Builder::new()
        .name("lumenix-update-install".into())
        .spawn(move || {
            let _ = worker.send(InstallEvent::Downloading);
            let result = update
                .update
                .download()
                .and_then(|bytes| {
                    let _ = worker.send(InstallEvent::Installing);
                    update.update.install(bytes)
                })
                .map_err(|error| error.to_string());
            let _ = worker.send(InstallEvent::Finished(result));
        });
    if let Err(error) = spawned {
        let _ = sender.send(InstallEvent::Finished(Err(format!(
            "cannot start the update: {error}"
        ))));
    }
    receiver
}

/// The blocking part of [`check_in_background`].
fn check_now(current: &str, endpoint: &str, skipped: Option<&str>) -> CheckResult {
    let version = parse_version(current)?;
    let endpoint = endpoint
        .parse::<Url>()
        .map_err(|error| format!("invalid update endpoint: {error}"))?;
    let config = Config {
        endpoints: vec![endpoint],
        pubkey: PUBLIC_KEY.to_owned(),
        windows: Some(WindowsConfig {
            installer_args: None,
            install_mode: Some(WindowsUpdateInstallMode::Passive),
        }),
    };

    let update = check_update(version, config).map_err(|error| error.to_string())?;
    let Some(update) = update else {
        return Ok(None);
    };
    if !should_offer(current, &update.version, skipped)? {
        return Ok(None);
    }
    Ok(Some(AvailableUpdate::from_update(update)))
}

/// Parse a version string, allowing the `v` prefix GitHub uses in tags.
fn parse_version(text: &str) -> Result<Version, String> {
    let text = text.trim();
    let text = text.strip_prefix('v').unwrap_or(text);
    Version::parse(text).map_err(|error| format!("{text} is not a valid version: {error}"))
}

/// Whether `candidate` is newer than `current`, in semver order.
///
/// A pre-release sorts before its release, so `0.2.0-rc1` is newer than
/// `0.1.0` and older than `0.2.0`.
fn is_newer(current: &str, candidate: &str) -> Result<bool, String> {
    let current = parse_version(current)?;
    let candidate = parse_version(candidate)?;
    Ok(candidate > current)
}

/// Whether two version strings name the same release, `v` prefix or not.
fn same_version(left: &str, right: &str) -> bool {
    match (parse_version(left), parse_version(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => left.trim_start_matches('v') == right.trim_start_matches('v'),
    }
}

/// Whether a release version should be offered to the user.
///
/// Only versions newer than the running one are offered, and a version the
/// user chose to skip is hidden.
fn should_offer(current: &str, version: &str, skipped: Option<&str>) -> Result<bool, String> {
    if skipped.is_some_and(|skipped| same_version(skipped, version)) {
        return Ok(false);
    }
    is_newer(current, version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(feature = "store"))]
    #[test]
    fn a_check_is_due_at_startup_and_every_24_hours() {
        let now = 1_800_000_000;
        let mut config = UpdatesConfig::default();

        assert!(is_due(&config, now));

        config.last_check = Some(now);
        assert!(!is_due(&config, now));
        assert!(!is_due(&config, now + CHECK_INTERVAL.as_secs() - 1));
        assert!(is_due(&config, now + CHECK_INTERVAL.as_secs()));
        assert!(is_due(&config, now + CHECK_INTERVAL.as_secs() + 60));
    }

    #[cfg(feature = "store")]
    #[test]
    fn the_store_build_never_checks_for_updates() {
        let now = 1_800_000_000;
        let configs = [
            UpdatesConfig::default(),
            UpdatesConfig {
                last_check: Some(0),
                ..UpdatesConfig::default()
            },
            UpdatesConfig {
                last_check: Some(now),
                ..UpdatesConfig::default()
            },
        ];

        for config in configs {
            assert!(!is_due(&config, now));
            assert!(!is_due(&config, now + CHECK_INTERVAL.as_secs() + 1));
        }
    }

    #[test]
    fn a_clock_that_moved_backwards_does_not_check_in_a_loop() {
        let config = UpdatesConfig {
            last_check: Some(200),
            ..UpdatesConfig::default()
        };

        assert!(!is_due(&config, 100));
    }

    #[test]
    fn turning_automatic_checks_off_stops_every_check() {
        let config = UpdatesConfig {
            check_automatically: false,
            ..UpdatesConfig::default()
        };
        assert!(!is_due(&config, 0));
        assert!(!is_due(&config, 10_000_000));

        let old = UpdatesConfig {
            last_check: Some(10),
            ..config
        };
        assert!(!is_due(&old, 20));
    }

    #[test]
    fn versions_compare_in_semver_order() {
        assert_eq!(is_newer("0.1.0", "0.2.0-rc1"), Ok(true));
        assert_eq!(is_newer("0.2.0-rc1", "0.2.0-rc2"), Ok(true));
        assert_eq!(is_newer("0.2.0-rc1", "0.2.0"), Ok(true));
        assert_eq!(is_newer("v0.1.0", "v0.2.0"), Ok(true));
        assert_eq!(is_newer("0.2.0", "0.2.0"), Ok(false));
        assert_eq!(is_newer("0.3.0", "0.2.0"), Ok(false));
        assert_eq!(is_newer("0.2.0", "0.2.0-rc1"), Ok(false));
        assert!(is_newer("0.1.0", "not a version").is_err());
        assert!(is_newer("not a version", "0.2.0").is_err());
    }

    #[test]
    fn a_skipped_version_is_not_offered() {
        assert_eq!(should_offer("0.1.0", "0.2.0", None), Ok(true));
        assert_eq!(should_offer("0.1.0", "0.2.0", Some("0.1.9")), Ok(true));
        assert_eq!(should_offer("0.1.0", "0.2.0", Some("0.2.0")), Ok(false));
        assert_eq!(should_offer("0.1.0", "0.2.0", Some("v0.2.0")), Ok(false));
        assert_eq!(should_offer("0.1.0", "0.1.0", None), Ok(false));
    }

    #[test]
    fn the_defaults_check_automatically_at_the_public_release_manifest() {
        let config = UpdatesConfig::default();

        assert!(config.check_automatically);
        assert_eq!(config.endpoint, None);
        assert_eq!(config.last_check, None);
        assert_eq!(config.skipped_version, None);
        assert!(DEFAULT_ENDPOINT.starts_with("https://github.com/Dannyz15/lumenix/releases/"));
        assert!(!PUBLIC_KEY.is_empty());
    }

    #[test]
    fn the_whats_new_link_opens_the_release_page() {
        assert_eq!(
            release_url("0.2.0-rc2"),
            "https://github.com/Dannyz15/lumenix/releases/tag/v0.2.0-rc2"
        );
        assert_eq!(
            release_url("v0.2.0"),
            "https://github.com/Dannyz15/lumenix/releases/tag/v0.2.0"
        );
        assert_eq!(
            release_url("not a version"),
            "https://github.com/Dannyz15/lumenix/releases"
        );
    }

    #[test]
    fn now_is_reported_in_unix_seconds() {
        // The build clock is after 2020 and before 2100, which is enough to
        // catch a unit mix-up (milliseconds, or a duration since boot).
        let now = now_unix();
        assert!(now > 1_577_836_800);
        assert!(now < 4_102_444_800);
    }
}
