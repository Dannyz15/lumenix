//! Monitor model and the [`Backend`] trait.
//!
//! Every way of controlling a screen (DDC/CI, WMI for laptop panels, USB HID,
//! software dimming, and the in-memory [`fake::FakeBackend`] used by tests)
//! implements [`Backend`]. The rest of the app only talks to this trait, so it
//! never needs to know which brand or connection a monitor uses.

pub mod caps;
pub mod connection;
pub mod ddc;
pub mod details;
pub mod fake;
pub mod hdr;
pub mod identity;
pub mod inputs;
pub mod probe;
pub mod quirks;
pub mod software_dim;
pub mod usb_hid;
pub mod vendor;
pub mod wmi;

use std::fmt;

use serde::{Deserialize, Serialize};

/// Stable identifier of a physical monitor, e.g. `DISPLAY\CND60D2\5&249ec5&0&UID4352`.
///
/// Monitors are always matched by this ID, never by their position in a list.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MonitorId(pub String);

impl fmt::Display for MonitorId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Which backend controls a monitor. Shown as a badge on the monitor card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BackendKind {
    /// Standard MCCS monitor answering DDC/CI.
    Ddc,
    /// Internal laptop panel, brightness through WMI.
    Laptop,
    /// USB-controlled monitor (Apple Studio Display, LG UltraFine).
    Usb,
    /// No hardware control: software dimming (gamma ramp or overlay).
    Software,
    /// In-memory test backend.
    Fake,
}

impl BackendKind {
    /// Short badge label for the UI.
    pub fn badge(self) -> &'static str {
        match self {
            BackendKind::Ddc => "DDC",
            BackendKind::Laptop => "Laptop",
            BackendKind::Usb => "USB",
            BackendKind::Software => "Software",
            BackendKind::Fake => "Fake",
        }
    }
}

/// Basic facts about a monitor, gathered when monitors are enumerated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorInfo {
    pub id: MonitorId,
    /// Human-readable name, e.g. "MSI PRO MP251" or "Laptop screen".
    pub name: String,
    pub kind: BackendKind,
    /// The backend found the monitor but couldn't get an answer from it, so
    /// it needs software dimming instead of hardware controls.
    pub silent: bool,
}

/// A VCP (MCCS) feature code, e.g. `0x10` for brightness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct VcpCode(pub u8);

impl fmt::Display for VcpCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "0x{:02X}", self.0)
    }
}

/// Well-known MCCS VCP codes used by Lumenix.
pub mod vcp {
    use super::VcpCode;

    pub const FACTORY_RESET: VcpCode = VcpCode(0x04);
    pub const COLOR_TEMPERATURE: VcpCode = VcpCode(0x0C);
    pub const BRIGHTNESS: VcpCode = VcpCode(0x10);
    pub const CONTRAST: VcpCode = VcpCode(0x12);
    pub const COLOR_PRESET: VcpCode = VcpCode(0x14);
    pub const RED_GAIN: VcpCode = VcpCode(0x16);
    pub const GREEN_GAIN: VcpCode = VcpCode(0x18);
    pub const BLUE_GAIN: VcpCode = VcpCode(0x1A);
    pub const INPUT_SOURCE: VcpCode = VcpCode(0x60);
    pub const RED_BLACK_LEVEL: VcpCode = VcpCode(0x6C);
    pub const GREEN_BLACK_LEVEL: VcpCode = VcpCode(0x6E);
    pub const BLUE_BLACK_LEVEL: VcpCode = VcpCode(0x70);
    pub const GAMMA: VcpCode = VcpCode(0x72);
    pub const SCALING: VcpCode = VcpCode(0x86);
    pub const SHARPNESS: VcpCode = VcpCode(0x87);
    pub const SATURATION: VcpCode = VcpCode(0x8A);
    pub const HUE: VcpCode = VcpCode(0x90);
    pub const POWER_MODE: VcpCode = VcpCode(0xD6);
    pub const IMAGE_MODE: VcpCode = VcpCode(0xDB);
    pub const DISPLAY_MODE: VcpCode = VcpCode(0xDC);

    /// Colour preset value meaning "User" mode (shown as "Custom"), where RGB
    /// gains apply (MCCS standard).
    pub const PRESET_USER_1: u16 = 0x0B;
}

/// A VCP value read from a monitor: current value and the maximum it allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VcpValue {
    pub current: u16,
    pub max: u16,
}

/// A brightness change a backend noticed that Lumenix didn't make itself.
///
/// Windows can change a laptop panel's brightness from Quick Settings, the
/// brightness keys or adaptive brightness. Backends report it to the worker,
/// which passes it to the UI without writing it back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrightnessChange {
    pub id: MonitorId,
    pub value: VcpValue,
}

/// Errors from monitor backends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// No monitor with this ID (it may have been unplugged).
    NotFound(MonitorId),
    /// The monitor doesn't support this VCP code.
    Unsupported(VcpCode),
    /// A value outside the allowed range was requested.
    OutOfRange { code: VcpCode, value: u16, max: u16 },
    /// The monitor doesn't list this value as one it accepts.
    NotAllowed { code: VcpCode, value: u16 },
    /// The monitor didn't answer (DDC/CI timeouts are common; callers may retry).
    NoResponse(MonitorId),
    /// The backend refused for safety (e.g. factory reset without confirmation).
    Refused(&'static str),
    /// The setting can only be read, never changed (Windows refused the write).
    ReadOnly(&'static str),
    /// The feature isn't implemented yet in this backend.
    NotImplemented(&'static str),
    /// Any other OS / driver error.
    Os(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotFound(id) => write!(f, "monitor not found: {id}"),
            Error::Unsupported(code) => write!(f, "VCP code {code} is not supported"),
            Error::OutOfRange { code, value, max } => {
                write!(f, "value {value} out of range for {code} (max {max})")
            }
            Error::NotAllowed { code, value } => {
                write!(f, "value {value} is not allowed for {code}")
            }
            Error::NoResponse(id) => write!(f, "monitor did not respond: {id}"),
            Error::Refused(why) => write!(f, "refused: {why}"),
            Error::ReadOnly(why) => write!(f, "read-only: {why}"),
            Error::NotImplemented(what) => write!(f, "not implemented yet: {what}"),
            Error::Os(msg) => write!(f, "OS error: {msg}"),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// One way of controlling monitors.
///
/// Implementations are used from the single worker thread, so they only need
/// to be `Send`. Calls may be slow (DDC/CI takes tens of milliseconds) and must
/// never be made from the UI thread.
pub trait Backend: Send {
    /// Which kind of backend this is.
    fn kind(&self) -> BackendKind;

    /// List the monitors this backend can control right now.
    fn enumerate(&mut self) -> Result<Vec<MonitorInfo>>;

    /// Raw MCCS capabilities string, if the monitor provides one.
    fn capabilities(&mut self, id: &MonitorId) -> Result<Option<String>>;

    /// Read a VCP feature.
    fn get_vcp(&mut self, id: &MonitorId, code: VcpCode) -> Result<VcpValue>;

    /// Write a VCP feature. Implementations must reject values above the
    /// monitor's maximum and must refuse [`vcp::FACTORY_RESET`].
    fn set_vcp(&mut self, id: &MonitorId, code: VcpCode, value: u16) -> Result<()>;

    /// Brightness as `current/max`. Defaults to VCP `0x10`; backends without
    /// VCP (e.g. WMI) override this.
    fn get_brightness(&mut self, id: &MonitorId) -> Result<VcpValue> {
        self.get_vcp(id, vcp::BRIGHTNESS)
    }

    /// Set brightness. Defaults to VCP `0x10`.
    fn set_brightness(&mut self, id: &MonitorId, value: u16) -> Result<()> {
        self.set_vcp(id, vcp::BRIGHTNESS, value)
    }

    /// Whether this backend can notice brightness changes made outside
    /// Lumenix, such as Windows' own brightness slider.
    fn watches_brightness(&self) -> bool {
        false
    }

    /// Take brightness changes made outside Lumenix since the last call.
    ///
    /// The worker reports these to the UI and never writes them back.
    fn take_external_brightness(&mut self) -> Vec<BrightnessChange> {
        Vec::new()
    }
}

/// Shared safety check every backend applies before writing a VCP value.
pub fn check_write(code: VcpCode, value: u16, max: u16) -> Result<()> {
    if code == vcp::FACTORY_RESET {
        return Err(Error::Refused(
            "factory reset needs explicit user confirmation",
        ));
    }
    if value > max {
        return Err(Error::OutOfRange { code, value, max });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_write_refuses_factory_reset() {
        assert!(matches!(
            check_write(vcp::FACTORY_RESET, 1, 1),
            Err(Error::Refused(_))
        ));
    }

    #[test]
    fn check_write_rejects_out_of_range() {
        assert_eq!(
            check_write(vcp::BRIGHTNESS, 101, 100),
            Err(Error::OutOfRange {
                code: vcp::BRIGHTNESS,
                value: 101,
                max: 100
            })
        );
        assert_eq!(check_write(vcp::BRIGHTNESS, 100, 100), Ok(()));
    }

    #[test]
    fn not_allowed_displays_like_the_other_errors() {
        assert_eq!(
            Error::NotAllowed {
                code: vcp::INPUT_SOURCE,
                value: 0x09
            }
            .to_string(),
            "value 9 is not allowed for 0x60"
        );
    }

    #[test]
    fn vcp_code_displays_as_hex() {
        assert_eq!(vcp::BLUE_GAIN.to_string(), "0x1A");
    }
}
