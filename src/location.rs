//! Approximate location from Windows, for sunrise/sunset auto brightness.
//!
//! Lumenix asks Windows for a one-shot position and keeps only a rounded copy:
//! two decimal places are about 1 km, which is enough to know when the sun
//! rises and sets without recording a precise address. Nothing is sent over
//! the network.
//!
//! [`request`] blocks, so the UI must use [`request_in_background`] instead.

use std::fmt;
use std::sync::mpsc::{self, Receiver};

/// How long Windows may take to return a position.
pub const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// A place on Earth, rounded to two decimal places (about 1 km).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Coordinates {
    /// Degrees north of the equator; negative is south.
    pub latitude: f64,
    /// Degrees east of the prime meridian; negative is west.
    pub longitude: f64,
}

impl Coordinates {
    /// Round a position before it leaves this module.
    pub fn new(latitude: f64, longitude: f64) -> Self {
        Self {
            latitude: round_to_two(latitude),
            longitude: round_to_two(longitude),
        }
    }
}

/// Why Windows could not provide a location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocationError {
    /// Location is turned off, or access was denied in Windows settings.
    Disabled,
    /// Windows could not determine a position right now.
    Unavailable,
    /// Windows did not answer within [`REQUEST_TIMEOUT`].
    Timeout,
    /// Any other failure, with the system message.
    Other(String),
}

impl fmt::Display for LocationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disabled => f.write_str(
                "Windows location is turned off. Turn it on in Settings → Privacy & security → Location, or use the time schedule instead.",
            ),
            Self::Unavailable => f.write_str(
                "Windows didn't return a location. Check that location is on in Settings → Privacy & security → Location, or use the time schedule instead.",
            ),
            Self::Timeout => f.write_str(
                "Windows took too long to find a location. Try again, or use the time schedule instead.",
            ),
            Self::Other(message) => write!(
                f,
                "Windows location failed ({message}). Try again, or use the time schedule instead."
            ),
        }
    }
}

impl std::error::Error for LocationError {}

/// Ask Windows for an approximate position. This call blocks, so run it on a
/// background thread; the app should use [`request_in_background`].
pub fn request_in_background() -> Receiver<Result<Coordinates, LocationError>> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        // The receiver may have been dropped while Windows was answering.
        let _ = sender.send(request());
    });
    receiver
}

/// Ask Windows for an approximate position. This call blocks for up to about
/// [`REQUEST_TIMEOUT`], so never call it on the UI thread.
#[cfg(windows)]
pub fn request() -> Result<Coordinates, LocationError> {
    use windows::Devices::Geolocation::{GeolocationAccessStatus, Geolocator, PositionAccuracy};
    use windows::Foundation::TimeSpan;

    let access = Geolocator::RequestAccessAsync()
        .map_err(map_windows_error)?
        .join()
        .map_err(map_windows_error)?;
    if access != GeolocationAccessStatus::Allowed {
        return Err(LocationError::Disabled);
    }

    let locator = Geolocator::new().map_err(map_windows_error)?;
    locator
        .SetDesiredAccuracy(PositionAccuracy::Default)
        .map_err(map_windows_error)?;

    // A zero maximum age asks for a fresh fix. The other overload of
    // `GetGeopositionAsync` has no timeout, so use the one that does.
    let maximum_age = TimeSpan { Duration: 0 };
    let timeout = TimeSpan {
        Duration: i64::try_from(REQUEST_TIMEOUT.as_nanos() / 100).unwrap_or(i64::MAX),
    };
    let position = locator
        .GetGeopositionAsyncWithAgeAndTimeout(maximum_age, timeout)
        .map_err(map_windows_error)?
        .join()
        .map_err(map_windows_error)?;

    let coordinate = position.Coordinate().map_err(map_windows_error)?;
    let latitude = coordinate.Latitude().map_err(map_windows_error)?;
    let longitude = coordinate.Longitude().map_err(map_windows_error)?;
    Ok(Coordinates::new(latitude, longitude))
}

/// Windows is not available, so there is no place to ask.
#[cfg(not(windows))]
pub fn request() -> Result<Coordinates, LocationError> {
    Err(LocationError::Unavailable)
}

/// Turn a WinRT error into a message the user can act on.
#[cfg(windows)]
fn map_windows_error(error: windows::core::Error) -> LocationError {
    // `HRESULT_FROM_WIN32(ERROR_TIMEOUT)` and `RPC_E_TIMEOUT`.
    const HRESULT_TIMEOUT: i32 = 0x8007_05B4u32 as i32;
    const RPC_E_TIMEOUT: i32 = 0x8001_011Fu32 as i32;

    match error.code().0 {
        HRESULT_TIMEOUT | RPC_E_TIMEOUT => LocationError::Timeout,
        _ => LocationError::Other(error.message()),
    }
}

/// Round to hundredths, with halves going away from zero.
///
/// The value is first rounded to millionths so a binary float that is a hair
/// below a half (for example `1.005`) still rounds the way a decimal reader
/// expects; the result is then rounded to two decimals.
fn round_to_two(value: f64) -> f64 {
    if !value.is_finite() {
        return 0.0;
    }
    let millionths = (value * 1_000_000.0).round();
    let hundredths = (millionths.abs() + 5_000.0) / 10_000.0;
    let rounded = hundredths.floor() / 100.0;
    if millionths < 0.0 { -rounded } else { rounded }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coordinates_round_to_two_decimals() {
        assert_eq!(
            Coordinates::new(52.3676, 4.9041),
            Coordinates {
                latitude: 52.37,
                longitude: 4.9,
            }
        );
        assert_eq!(
            Coordinates::new(-33.8688, -151.2093),
            Coordinates {
                latitude: -33.87,
                longitude: -151.21,
            }
        );
    }

    #[test]
    fn rounding_handles_half_edges_away_from_zero() {
        assert_eq!(round_to_two(1.005), 1.01);
        assert_eq!(round_to_two(-1.005), -1.01);
        assert_eq!(round_to_two(2.675), 2.68);
        assert_eq!(round_to_two(-2.675), -2.68);
        assert_eq!(round_to_two(56.005), 56.01);
        assert_eq!(round_to_two(-56.005), -56.01);
    }

    #[test]
    fn rounding_keeps_values_just_below_a_half_down() {
        assert_eq!(round_to_two(1.0049), 1.0);
        assert_eq!(round_to_two(-1.0049), -1.0);
        assert_eq!(round_to_two(1.0051), 1.01);
        assert_eq!(round_to_two(-1.0051), -1.01);
    }

    #[test]
    fn rounding_keeps_whole_and_zero_values() {
        assert_eq!(round_to_two(0.0), 0.0);
        assert_eq!(round_to_two(-0.0), 0.0);
        assert_eq!(round_to_two(90.0), 90.0);
        assert_eq!(round_to_two(-180.0), -180.0);
        assert_eq!(round_to_two(f64::NAN), 0.0);
        assert_eq!(round_to_two(f64::INFINITY), 0.0);
    }

    #[test]
    fn disabled_message_suggests_the_time_schedule() {
        let message = LocationError::Disabled.to_string();

        assert!(message.contains("Windows location is turned off"));
        assert!(message.contains("Privacy & security → Location"));
        assert!(message.contains("time schedule"));
    }

    #[test]
    fn every_error_has_plain_english_text() {
        assert!(
            LocationError::Unavailable
                .to_string()
                .contains("didn't return a location")
        );
        assert!(
            LocationError::Timeout
                .to_string()
                .contains("too long to find a location")
        );
        assert_eq!(
            LocationError::Other("access denied".into()).to_string(),
            "Windows location failed (access denied). Try again, or use the time schedule instead."
        );
    }
}
