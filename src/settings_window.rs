//! Helpers for the Settings window.
//!
//! The window itself is declared in `ui/settings.slint`. This module keeps the
//! small, pure decisions about what Settings → About says about updates and
//! how Settings → Auto brightness writes the location date, so they can be
//! tested without a window or a network.

use std::rc::Rc;

use slint::{ModelRc, SharedString, VecModel};

use crate::app::ui::{ChangelogLineData, SettingsWindow};
use crate::changelog::ChangelogView;
use crate::schedule::LocalDateTime;

/// The Lumenix version shown on Settings → About.
///
/// Cargo sets `CARGO_PKG_VERSION` from `Cargo.toml`, so About always shows the
/// version that was built.
pub const ABOUT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Send the compiled-in release notes to Settings → About.
pub fn sync_changelog(window: &SettingsWindow) {
    show_changelog(window, &ChangelogView::new(ABOUT_VERSION));
}

/// Show the version chosen in Settings → About's What's new dropdown.
pub fn select_changelog_version(window: &SettingsWindow, index: i32) {
    show_changelog(window, &ChangelogView::new(ABOUT_VERSION).select(index));
}

/// Put one What's new view into the window's Slint models.
fn show_changelog(window: &SettingsWindow, view: &ChangelogView) {
    let versions = view
        .versions()
        .iter()
        .map(|title| SharedString::from(title.as_str()))
        .collect::<Vec<_>>();
    let lines = view
        .lines()
        .iter()
        .map(|line| ChangelogLineData {
            kind: line.kind.index(),
            text: SharedString::from(line.text.as_str()),
        })
        .collect::<Vec<_>>();
    window.set_changelog_versions(ModelRc::from(Rc::new(VecModel::from(versions))));
    window.set_changelog_selected(view.selected());
    window.set_changelog_date(view.release_date_text().unwrap_or_default().into());
    window.set_changelog_lines(ModelRc::from(Rc::new(VecModel::from(lines))));
}

/// The line under the update setting in Settings → About.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateSummary {
    /// The text shown on the row.
    pub text: String,
    /// Whether the text is an error and should be red.
    pub error: bool,
    /// Whether the Install button should be shown.
    pub available: bool,
    /// Whether a download or install is running.
    pub busy: bool,
}

/// The inputs for [`update_summary`].
#[derive(Debug, Clone, Copy)]
pub struct UpdateState<'a> {
    /// The version offered by the last check, if any.
    pub available_version: Option<&'a str>,
    /// "Downloading…" or "Installing…" while an install is running.
    pub install_status: Option<&'a str>,
    /// A failed download or install.
    pub error: Option<&'a str>,
    /// A manual check is still waiting for its result.
    pub checking: bool,
    /// The result of the last manual check, when it found nothing new.
    pub last_result: Option<&'a str>,
    /// Whether [`Self::last_result`] is an error.
    pub last_result_error: bool,
    /// When the last check started, in Unix seconds.
    pub last_check: Option<u64>,
    /// The current time, in Unix seconds.
    pub now: u64,
}

/// Pick the most useful line for the update row.
///
/// A running install wins over everything, then an error, then a check in
/// progress. A found version is next, followed by the last manual result and
/// finally the time of the last check.
pub fn update_summary(state: UpdateState<'_>) -> UpdateSummary {
    if let Some(status) = state.install_status {
        return UpdateSummary {
            text: status.to_owned(),
            error: false,
            available: false,
            busy: true,
        };
    }
    if let Some(error) = state.error {
        return UpdateSummary {
            text: format!("Update failed: {error}"),
            error: true,
            available: false,
            busy: false,
        };
    }
    if state.checking {
        return UpdateSummary {
            text: "Checking for updates…".to_owned(),
            error: false,
            available: false,
            busy: false,
        };
    }
    if let Some(version) = state.available_version {
        return UpdateSummary {
            text: format!(
                "Version {} is available",
                version.trim().trim_start_matches('v')
            ),
            error: false,
            available: true,
            busy: false,
        };
    }
    if let Some(result) = state.last_result {
        return UpdateSummary {
            text: result.to_owned(),
            error: state.last_result_error,
            available: false,
            busy: false,
        };
    }
    UpdateSummary {
        text: last_check_text(state.last_check, state.now),
        error: false,
        available: false,
        busy: false,
    }
}

/// Describe when the last update check ran, without needing a calendar.
pub fn last_check_text(last_check: Option<u64>, now: u64) -> String {
    let Some(last_check) = last_check else {
        return "Not checked yet".to_owned();
    };
    let elapsed = now.saturating_sub(last_check);
    if elapsed < 60 {
        return "Last checked just now".to_owned();
    }
    if elapsed < 60 * 60 {
        return format!(
            "Last checked {} ago",
            plural(elapsed / 60, "minute", "minutes")
        );
    }
    if elapsed < 24 * 60 * 60 {
        return format!(
            "Last checked {} ago",
            plural(elapsed / 3600, "hour", "hours")
        );
    }
    format!(
        "Last checked {} ago",
        plural(elapsed / (24 * 60 * 60), "day", "days")
    )
}

/// "1 minute" or "2 minutes", with the number included.
fn plural(value: u64, singular: &str, plural: &str) -> String {
    if value == 1 {
        format!("1 {singular}")
    } else {
        format!("{value} {plural}")
    }
}

/// The local date a stored location was updated, for the Auto page.
///
/// The stored value is Unix seconds. Subtracting the elapsed minutes from the
/// local clock keeps the answer right across midnight without a calendar crate.
pub fn updated_date_text(updated: u64, now: LocalDateTime, now_unix: u64) -> String {
    let minutes_ago = now_unix.saturating_sub(updated) / 60;
    let minutes_ago = i32::try_from(minutes_ago).unwrap_or(i32::MAX);
    let date = now
        .checked_add_minutes(-minutes_ago)
        .map_or_else(|| now.date(), |then| then.date());
    format!(
        "{} {} {}",
        date.day(),
        month_name(date.month()),
        date.year()
    )
}

/// The short English month name, as Windows writes it in en-GB/en-US.
fn month_name(month: u32) -> &'static str {
    match month {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        12 => "Dec",
        _ => "?",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> UpdateState<'static> {
        UpdateState {
            available_version: None,
            install_status: None,
            error: None,
            checking: false,
            last_result: None,
            last_result_error: false,
            last_check: None,
            now: 1_800_000_000,
        }
    }

    #[test]
    fn about_version_matches_cargo_toml() -> Result<(), Box<dyn std::error::Error>> {
        let cargo = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"))?;
        let manifest: toml::Value = toml::from_str(&cargo)?;
        let version = manifest
            .get("package")
            .and_then(|package| package.get("version"))
            .and_then(toml::Value::as_str)
            .ok_or("Cargo.toml has no package version")?;

        assert_eq!(ABOUT_VERSION, version);
        assert!(!ABOUT_VERSION.is_empty());
        Ok(())
    }

    #[test]
    fn the_about_changelog_starts_on_the_running_version() {
        let view = ChangelogView::new(ABOUT_VERSION);
        let selected = usize::try_from(view.selected()).unwrap_or(usize::MAX);
        let label = view
            .versions()
            .get(selected)
            .map(String::as_str)
            .unwrap_or("");

        assert!(
            label == ABOUT_VERSION,
            "expected {ABOUT_VERSION}, got {label:?}"
        );
    }

    #[test]
    fn last_check_text_uses_friendly_units() {
        let now = 1_800_000_000;

        assert_eq!(last_check_text(None, now), "Not checked yet");
        assert_eq!(last_check_text(Some(now - 5), now), "Last checked just now");
        assert_eq!(
            last_check_text(Some(now - 60), now),
            "Last checked 1 minute ago"
        );
        assert_eq!(
            last_check_text(Some(now - 2 * 60), now),
            "Last checked 2 minutes ago"
        );
        assert_eq!(
            last_check_text(Some(now - 60 * 60), now),
            "Last checked 1 hour ago"
        );
        assert_eq!(
            last_check_text(Some(now - 3 * 60 * 60), now),
            "Last checked 3 hours ago"
        );
        assert_eq!(
            last_check_text(Some(now - 24 * 60 * 60), now),
            "Last checked 1 day ago"
        );
        assert_eq!(
            last_check_text(Some(now - 4 * 24 * 60 * 60), now),
            "Last checked 4 days ago"
        );
        // A clock that moved backwards must not claim a time in the future.
        assert_eq!(
            last_check_text(Some(now + 100), now),
            "Last checked just now"
        );
    }

    #[test]
    fn updated_date_text_uses_the_local_calendar_date() {
        let now = LocalDateTime::new(2026, 12, 13, 0, 30, 60).unwrap_or_else(|| {
            panic!("the test time should be valid");
        });
        let now_unix = 1_800_000_000;

        assert_eq!(updated_date_text(now_unix, now, now_unix), "13 Dec 2026");
        assert_eq!(
            updated_date_text(now_unix - 2 * 60 * 60, now, now_unix),
            "12 Dec 2026"
        );
        // A clock that moved backwards must not claim a future date.
        assert_eq!(
            updated_date_text(now_unix + 100, now, now_unix),
            "13 Dec 2026"
        );
    }

    #[test]
    fn a_running_install_is_shown_first() {
        let summary = update_summary(UpdateState {
            install_status: Some("Downloading…"),
            available_version: Some("0.3.0"),
            error: Some("ignored"),
            ..state()
        });

        assert_eq!(summary.text, "Downloading…");
        assert!(summary.busy);
        assert!(!summary.available);
        assert!(!summary.error);
    }

    #[test]
    fn a_failed_update_is_an_error() {
        let summary = update_summary(UpdateState {
            error: Some("the signature does not match"),
            ..state()
        });

        assert_eq!(summary.text, "Update failed: the signature does not match");
        assert!(summary.error);
        assert!(!summary.busy);
    }

    #[test]
    fn a_manual_check_shows_progress_and_its_result() {
        let checking = update_summary(UpdateState {
            checking: true,
            ..state()
        });
        assert_eq!(checking.text, "Checking for updates…");

        let up_to_date = update_summary(UpdateState {
            last_result: Some("Lumenix is up to date"),
            ..state()
        });
        assert_eq!(up_to_date.text, "Lumenix is up to date");
        assert!(!up_to_date.available);
        assert!(!up_to_date.error);

        let failed = update_summary(UpdateState {
            last_result: Some("Couldn't check for updates"),
            last_result_error: true,
            ..state()
        });
        assert_eq!(failed.text, "Couldn't check for updates");
        assert!(failed.error);
    }

    #[test]
    fn an_available_version_offers_an_install() {
        let summary = update_summary(UpdateState {
            available_version: Some("v0.3.0"),
            ..state()
        });

        assert_eq!(summary.text, "Version 0.3.0 is available");
        assert!(summary.available);
        assert!(!summary.busy);
        assert!(!summary.error);
    }

    #[test]
    fn the_last_check_time_is_the_fallback() {
        let now = 1_800_000_000;
        let summary = update_summary(UpdateState {
            last_check: Some(now - 90),
            now,
            ..state()
        });

        assert_eq!(summary.text, "Last checked 1 minute ago");
        assert!(!summary.available);
        assert!(!summary.error);
    }
}
