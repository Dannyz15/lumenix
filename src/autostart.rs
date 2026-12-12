//! The "Start with Windows" entry.
//!
//! Lumenix starts itself through the per-user Run key
//! (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`), so no admin rights
//! are needed. The stored command line ends in `--tray`, which keeps autostart
//! silent in the notification area. Other systems have no registry to write.

use std::path::Path;

/// Name of the value in the Run key.
const VALUE_NAME: &str = "Lumenix";

/// The Run key, relative to `HKEY_CURRENT_USER`.
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// Build the command line stored in the Run value.
///
/// The executable path is quoted, so it works from folders with spaces, and
/// `--tray` tells Lumenix to start with only the notification-area icon.
pub fn command_line(exe: &Path) -> String {
    format!("\"{}\" --tray", exe.display())
}

#[cfg(windows)]
pub use imp::{is_enabled, set_enabled};

#[cfg(windows)]
mod imp {
    use std::io;
    use std::path::Path;

    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
    };
    use windows::core::HSTRING;

    use super::{RUN_KEY, VALUE_NAME, command_line};

    /// Whether the Run value exists, i.e. Lumenix starts with Windows.
    pub fn is_enabled() -> bool {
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
    pub fn set_enabled(enabled: bool, exe: &Path) -> io::Result<()> {
        if enabled {
            write_value(&command_line(exe))
        } else {
            remove_value()
        }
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

#[cfg(not(windows))]
pub use stub::{is_enabled, set_enabled};

#[cfg(not(windows))]
mod stub {
    use std::io;
    use std::path::Path;

    /// There is no Run key outside Windows.
    pub fn is_enabled() -> bool {
        false
    }

    /// There is no Run key to change outside Windows.
    pub fn set_enabled(_enabled: bool, _exe: &Path) -> io::Result<()> {
        Ok(())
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
}
