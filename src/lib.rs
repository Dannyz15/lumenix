//! Lumenix: one app to control all your displays.
//!
//! The library holds all logic so it can be unit-tested; `main.rs` only wires
//! up the UI. See `docs/architecture.md` (coming later) and `AGENTS.md`.

/// Whether this is the Microsoft Store build (`--features store`).
///
/// The Store updates the app and runs through the MSIX StartupTask, so the
/// built-in updater is off and Start with Windows does not use the Run key.
pub const STORE_BUILD: bool = cfg!(feature = "store");

pub mod app;
pub mod app_watch;
pub mod arbiter;
pub mod autostart;
pub mod changelog;
pub mod cli;
pub mod config;
pub mod controls;
pub mod features;
pub mod hotkeys;
pub mod idle;
pub mod input_power;
pub mod linked;
pub mod location;
pub mod monitor_report;
pub mod monitors;
pub mod monitors_page;
pub mod osd;
pub mod profiles;
pub mod schedule;
pub mod settings_window;
pub mod store_version;
pub mod system_events;
pub mod theme;
pub mod tray;
pub mod tray_scroll;
pub mod updater;
pub mod window_style;
pub mod worker;
