//! The "Start with Windows" entry.
//!
//! The normal build starts itself through the per-user Run key
//! (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`), so no admin rights
//! are needed. The stored command line ends in `--tray`, which keeps autostart
//! silent in the notification area. Other systems have no registry to write.
//!
//! The Microsoft Store build (`--features store`) never touches the Run key:
//! it uses the MSIX `StartupTask` named [`TASK_ID`] instead. A StartupTask
//! launch has no `--tray` argument, so it is detected from the activation
//! arguments. The WinRT calls block, so the app runs them in the background
//! through [`status_in_background`] and [`set_enabled_in_background`].

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};

/// Name of the value in the Run key.
const VALUE_NAME: &str = "Lumenix";

/// The Run key, relative to `HKEY_CURRENT_USER`.
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// The StartupTask id that the Store package's manifest declares.
pub const TASK_ID: &str = "LumenixStartup";

/// Shown when Windows Settings has turned the startup task off.
pub const DISABLED_BY_USER_NOTE: &str =
    "Turned off in Windows Settings → Apps → Startup. Turn it on there.";

/// Shown when group policy has turned the startup task off.
pub const DISABLED_BY_POLICY_NOTE: &str = "Turned off by your organisation.";

/// The Store StartupTask state, separated from WinRT so it can be tested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartupState {
    Disabled,
    DisabledByUser,
    Enabled,
    DisabledByPolicy,
    EnabledByPolicy,
}

/// Map a StartupTask state to the General page switch value and note text.
///
/// Enabled and EnabledByPolicy are on with no note. Disabled is off with no
/// note. DisabledByUser and DisabledByPolicy are off and show why Windows
/// will not let the switch turn them back on.
pub fn startup_task_status(state: StartupState) -> (bool, &'static str) {
    match state {
        StartupState::Enabled | StartupState::EnabledByPolicy => (true, ""),
        StartupState::Disabled => (false, ""),
        StartupState::DisabledByUser => (false, DISABLED_BY_USER_NOTE),
        StartupState::DisabledByPolicy => (false, DISABLED_BY_POLICY_NOTE),
    }
}

/// How Windows started the packaged app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivationKind {
    StartupTask,
    Other,
}

/// Whether an activation kind starts in the tray only, like `--tray`.
pub fn activation_trays_only(kind: Option<ActivationKind>) -> bool {
    kind == Some(ActivationKind::StartupTask)
}

/// The switch value and note for "Start with Windows".
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AutostartStatus {
    pub enabled: bool,
    pub note: &'static str,
}

impl AutostartStatus {
    /// Build the status from a Store StartupTask state.
    pub fn from_startup_state(state: StartupState) -> Self {
        let (enabled, note) = startup_task_status(state);
        Self { enabled, note }
    }
}

/// Build the command line stored in the Run value.
///
/// The executable path is quoted, so it works from folders with spaces, and
/// `--tray` tells Lumenix to start with only the notification-area icon.
pub fn command_line(exe: &Path) -> String {
    format!("\"{}\" --tray", exe.display())
}

/// Whether Start with Windows is currently on.
///
/// The normal build reads the Run key; the Store build reads the StartupTask.
/// This call blocks, so the UI should use [`status_in_background`] in the
/// Store build.
pub fn is_enabled() -> bool {
    status().is_ok_and(|status| status.enabled)
}

/// Turn Start with Windows on or off.
///
/// The normal build writes or removes the Run value; the Store build calls
/// `RequestEnableAsync` or `Disable`. This call blocks, so the UI should use
/// [`set_enabled_in_background`] in the Store build.
pub fn set_enabled(enabled: bool, exe: &Path) -> io::Result<()> {
    set_status(enabled, exe).map(|_| ())
}

/// Read the switch value and note, without blocking the UI thread in the
/// Store build.
pub fn status_in_background() -> Receiver<io::Result<AutostartStatus>> {
    spawn_autostart(status)
}

/// Change Start with Windows and report the resulting switch value and note,
/// without blocking the UI thread in the Store build.
pub fn set_enabled_in_background(
    enabled: bool,
    exe: PathBuf,
) -> Receiver<io::Result<AutostartStatus>> {
    spawn_autostart(move || set_status(enabled, &exe))
}

fn spawn_autostart(
    job: impl FnOnce() -> io::Result<AutostartStatus> + Send + 'static,
) -> Receiver<io::Result<AutostartStatus>> {
    let (sender, receiver) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("lumenix-autostart".into())
        .spawn(move || {
            let _ = sender.send(job());
        });
    if let Err(error) = spawned {
        eprintln!("lumenix: cannot start the autostart worker: {error}");
    }
    receiver
}

/// Whether Windows launched the packaged app from its startup task.
///
/// Outside the Store build this is always `false`; any Windows error also
/// means a normal start.
#[cfg(windows)]
pub fn started_from_startup_task() -> bool {
    crate::STORE_BUILD && activation_trays_only(imp::launch_kind())
}

#[cfg(not(windows))]
pub fn started_from_startup_task() -> bool {
    false
}

/// Read the current Start with Windows status.
#[cfg(windows)]
pub fn status() -> io::Result<AutostartStatus> {
    if crate::STORE_BUILD {
        imp::startup_status()
    } else {
        Ok(AutostartStatus {
            enabled: imp::run_key_enabled(),
            note: "",
        })
    }
}

/// Change Start with Windows and read the resulting status.
#[cfg(windows)]
pub fn set_status(enabled: bool, exe: &Path) -> io::Result<AutostartStatus> {
    if crate::STORE_BUILD {
        imp::set_startup_enabled(enabled)
    } else {
        imp::set_run_key(enabled, exe)?;
        Ok(AutostartStatus { enabled, note: "" })
    }
}

#[cfg(not(windows))]
pub fn status() -> io::Result<AutostartStatus> {
    Ok(AutostartStatus::default())
}

#[cfg(not(windows))]
pub fn set_status(enabled: bool, _exe: &Path) -> io::Result<AutostartStatus> {
    Ok(AutostartStatus { enabled, note: "" })
}

#[cfg(windows)]
mod imp {
    use std::io;
    use std::path::Path;

    use windows::ApplicationModel::{AppInstance, StartupTask, StartupTaskState};
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
    };
    use windows::core::HSTRING;

    use super::{
        ActivationKind, AutostartStatus, RUN_KEY, StartupState, TASK_ID, VALUE_NAME, command_line,
    };

    /// Whether the Run value exists, i.e. Lumenix starts with Windows.
    pub fn run_key_enabled() -> bool {
        let subkey = HSTRING::from(RUN_KEY);
        let value = HSTRING::from(VALUE_NAME);
        let mut size = 0u32;

        // SAFETY: `subkey` and `value` are valid null-terminated strings and
        // `size` is a live u32. With no data buffer, RegGetValueW only reports
        // whether the value exists (and how large it is) in `size`.
        let result = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &subkey,
                &value,
                RRF_RT_REG_SZ,
                None,
                None,
                Some(&mut size),
            )
        };

        result == ERROR_SUCCESS
    }

    /// Write the Run value (enabled) or delete it (disabled).
    pub fn set_run_key(enabled: bool, exe: &Path) -> io::Result<()> {
        if enabled {
            write_value(&command_line(exe))
        } else {
            remove_value()
        }
    }

    /// Read the Store StartupTask state.
    pub fn startup_status() -> io::Result<AutostartStatus> {
        let task = startup_task()?;
        let state = task.State().map_err(windows_io_error)?;
        Ok(AutostartStatus::from_startup_state(map_startup_state(
            state,
        )))
    }

    /// Enable or disable the Store StartupTask.
    pub fn set_startup_enabled(enabled: bool) -> io::Result<AutostartStatus> {
        let task = startup_task()?;
        let state = if enabled {
            task.RequestEnableAsync()
                .map_err(windows_io_error)?
                .join()
                .map_err(windows_io_error)?
        } else {
            task.Disable().map_err(windows_io_error)?;
            task.State().map_err(windows_io_error)?
        };
        Ok(AutostartStatus::from_startup_state(map_startup_state(
            state,
        )))
    }

    /// How Windows activated this packaged instance, if it knows.
    pub fn launch_kind() -> Option<ActivationKind> {
        use windows::ApplicationModel::Activation::ActivationKind as WindowsActivationKind;

        let args = AppInstance::GetActivatedEventArgs().ok()?;
        let kind = args.Kind().ok()?;
        Some(if kind == WindowsActivationKind::StartupTask {
            ActivationKind::StartupTask
        } else {
            ActivationKind::Other
        })
    }

    fn startup_task() -> io::Result<StartupTask> {
        let task_id = HSTRING::from(TASK_ID);
        StartupTask::GetAsync(&task_id)
            .map_err(windows_io_error)?
            .join()
            .map_err(windows_io_error)
    }

    fn map_startup_state(state: StartupTaskState) -> StartupState {
        if state == StartupTaskState::Enabled {
            StartupState::Enabled
        } else if state == StartupTaskState::EnabledByPolicy {
            StartupState::EnabledByPolicy
        } else if state == StartupTaskState::DisabledByUser {
            StartupState::DisabledByUser
        } else if state == StartupTaskState::DisabledByPolicy {
            StartupState::DisabledByPolicy
        } else {
            StartupState::Disabled
        }
    }

    fn windows_io_error(error: windows::core::Error) -> io::Error {
        io::Error::other(error.to_string())
    }

    fn write_value(command: &str) -> io::Result<()> {
        let subkey = HSTRING::from(RUN_KEY);
        let name = HSTRING::from(VALUE_NAME);
        // REG_SZ is UTF-16 with a trailing null, so keep both here.
        let data: Vec<u16> = command.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = std::mem::size_of_val(data.as_slice());
        let bytes = u32::try_from(bytes)
            .map_err(|_| io::Error::other("the autostart command line is too long"))?;

        // SAFETY: `subkey` and `name` are valid null-terminated strings.
        // `data` is a live UTF-16 buffer with its trailing null, and `bytes`
        // is exactly its size. RegSetKeyValueW creates the Run key if needed.
        let result = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &subkey,
                &name,
                REG_SZ.0,
                Some(data.as_ptr().cast()),
                bytes,
            )
        };

        if result == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(result.0 as i32))
        }
    }

    fn remove_value() -> io::Result<()> {
        let subkey = HSTRING::from(RUN_KEY);
        let name = HSTRING::from(VALUE_NAME);

        // SAFETY: `subkey` and `name` are valid null-terminated strings.
        // Deleting a value that isn't there is fine: that is already the
        // wanted state.
        let result = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &subkey, &name) };

        if result == ERROR_SUCCESS
            || result == ERROR_FILE_NOT_FOUND
            || result == ERROR_PATH_NOT_FOUND
        {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(result.0 as i32))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_line_quotes_the_exe_and_adds_tray() {
        assert_eq!(
            command_line(Path::new(r"C:\Program Files\Lumenix\lumenix.exe")),
            r#""C:\Program Files\Lumenix\lumenix.exe" --tray"#
        );
        assert_eq!(
            command_line(Path::new(r"C:\Tools\lumenix.exe")),
            r#""C:\Tools\lumenix.exe" --tray"#
        );
    }

    #[test]
    fn the_startup_task_id_matches_the_package_manifest() {
        assert_eq!(TASK_ID, "LumenixStartup");
    }

    #[test]
    fn startup_task_states_map_to_the_switch_and_note() {
        assert_eq!(startup_task_status(StartupState::Enabled), (true, ""));
        assert_eq!(
            startup_task_status(StartupState::EnabledByPolicy),
            (true, "")
        );
        assert_eq!(startup_task_status(StartupState::Disabled), (false, ""));
        assert_eq!(
            startup_task_status(StartupState::DisabledByUser),
            (
                false,
                "Turned off in Windows Settings → Apps → Startup. Turn it on there."
            )
        );
        assert_eq!(
            startup_task_status(StartupState::DisabledByPolicy),
            (false, "Turned off by your organisation.")
        );
    }

    #[test]
    fn only_a_startup_task_activation_starts_in_the_tray() {
        assert!(activation_trays_only(Some(ActivationKind::StartupTask)));
        assert!(!activation_trays_only(Some(ActivationKind::Other)));
        assert!(!activation_trays_only(None));
    }
}
