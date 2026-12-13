//! Auto brightness: the level Lumenix should use at any moment.
//!
//! There are two modes. **Sun** follows sunrise and sunset for a latitude and
//! longitude, with a smooth fade around each event. **Schedule** fades linearly
//! between times the user picked, wrapping around midnight.
//!
//! This module is logic only. It never writes to a monitor; the flyout panel and
//! the timer that apply the level are separate.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Which kind of auto brightness the user picked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoMode {
    /// Follow sunrise and sunset.
    #[default]
    Sun,
    /// Follow the times in [`AutoConfig::points`].
    Schedule,
}

/// What a manual change does while auto brightness is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PausePolicy {
    /// Pause for 60 minutes, then resume.
    #[default]
    OneHour,
    /// Pause until the next sunrise/sunset or schedule point.
    UntilNextChange,
    /// Switch auto brightness off.
    TurnOff,
}

/// Auto brightness settings, stored in the settings file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoConfig {
    /// Whether auto brightness is on.
    pub enabled: bool,
    /// The mode that decides the level.
    pub mode: AutoMode,
    /// Level used during the day in [`AutoMode::Sun`], 0-100.
    pub day_level: u8,
    /// Level used at night in [`AutoMode::Sun`], 0-100.
    pub night_level: u8,
    /// Total width of the fade around sunrise and sunset, in minutes.
    pub fade_minutes: u16,
    /// Points used by [`AutoMode::Schedule`], sorted by time.
    pub points: Vec<SchedulePoint>,
    /// What a manual brightness change does.
    pub pause: PausePolicy,
}

impl Default for AutoConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: AutoMode::Sun,
            day_level: 80,
            night_level: 30,
            fade_minutes: 45,
            points: default_points(),
            pause: PausePolicy::OneHour,
        }
    }
}

impl AutoConfig {
    /// Check the levels and the schedule.
    ///
    /// Times must be strictly increasing, so duplicate or unsorted points are
    /// rejected. Every level must be 0-100.
    pub fn validate(&self) -> Result<(), ScheduleError> {
        if self.day_level > 100 {
            return Err(ScheduleError::DayLevel(self.day_level));
        }
        if self.night_level > 100 {
            return Err(ScheduleError::NightLevel(self.night_level));
        }
        for (index, point) in self.points.iter().enumerate() {
            if point.level > 100 {
                return Err(ScheduleError::PointLevel {
                    index,
                    level: point.level,
                });
            }
        }
        for (index, pair) in self.points.windows(2).enumerate() {
            if pair[0].time == pair[1].time {
                return Err(ScheduleError::DuplicateTime { index: index + 1 });
            }
            if pair[1].time < pair[0].time {
                return Err(ScheduleError::Unsorted { index: index + 1 });
            }
        }
        Ok(())
    }
}

/// The three default points: morning, evening and late night.
fn default_points() -> Vec<SchedulePoint> {
    [
        SchedulePoint::new(7, 0, 80),
        SchedulePoint::new(19, 0, 40),
        SchedulePoint::new(23, 0, 20),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Why an auto brightness configuration can't be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleError {
    /// The day level is above 100.
    DayLevel(u8),
    /// The night level is above 100.
    NightLevel(u8),
    /// The level of the point at this index is above 100.
    PointLevel { index: usize, level: u8 },
    /// The point at this index is earlier than the point before it.
    Unsorted { index: usize },
    /// The point at this index repeats the time of the point before it.
    DuplicateTime { index: usize },
}

impl fmt::Display for ScheduleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DayLevel(level) => {
                write!(f, "the day level must be 0-100, not {level}")
            }
            Self::NightLevel(level) => {
                write!(f, "the night level must be 0-100, not {level}")
            }
            Self::PointLevel { index, level } => {
                write!(
                    f,
                    "schedule point {index} has level {level}; levels are 0-100"
                )
            }
            Self::Unsorted { index } => {
                write!(
                    f,
                    "schedule point {index} is earlier than the one before it"
                )
            }
            Self::DuplicateTime { index } => {
                write!(
                    f,
                    "schedule point {index} repeats the time of the one before it"
                )
            }
        }
    }
}

impl std::error::Error for ScheduleError {}

/// One point in a schedule, e.g. 07:00 at 80 %.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchedulePoint {
    /// Time of day, written as `"HH:MM"` in the settings file.
    pub time: TimeOfDay,
    /// Brightness level, 0-100.
    pub level: u8,
}

impl SchedulePoint {
    /// Build a point, returning `None` for an invalid time or level.
    pub fn new(hour: u16, minute: u16, level: u8) -> Option<Self> {
        if level > 100 {
            return None;
        }
        Some(Self {
            time: TimeOfDay::new(hour, minute)?,
            level,
        })
    }
}

/// A time of day, stored as minutes after midnight.
///
/// It is serialised as `"HH:MM"`, so the settings file stays readable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimeOfDay(u16);

impl TimeOfDay {
    /// Midnight.
    pub const MIDNIGHT: Self = Self(0);

    /// Build a time from an hour and minute, returning `None` when out of range.
    pub const fn new(hour: u16, minute: u16) -> Option<Self> {
        if hour < 24 && minute < 60 {
            Some(Self(hour * 60 + minute))
        } else {
            None
        }
    }

    /// Build a time from minutes after midnight, returning `None` past 23:59.
    pub const fn from_minutes(minutes: u16) -> Option<Self> {
        if minutes < 24 * 60 {
            Some(Self(minutes))
        } else {
            None
        }
    }

    /// Minutes after midnight, 0-1439.
    pub const fn minutes(self) -> u16 {
        self.0
    }

    /// Parse a `"HH:MM"` string.
    pub fn parse(text: &str) -> Result<Self, TimeError> {
        let bytes = text.as_bytes();
        if bytes.len() != 5 || bytes.get(2) != Some(&b':') {
            return Err(TimeError);
        }
        let hour = parse_two(bytes.get(0..2).ok_or(TimeError)?)?;
        let minute = parse_two(bytes.get(3..5).ok_or(TimeError)?)?;
        Self::new(u16::from(hour), u16::from(minute)).ok_or(TimeError)
    }
}

fn parse_two(bytes: &[u8]) -> Result<u8, TimeError> {
    let [first, second] = bytes else {
        return Err(TimeError);
    };
    if !first.is_ascii_digit() || !second.is_ascii_digit() {
        return Err(TimeError);
    }
    Ok((first - b'0') * 10 + (second - b'0'))
}

impl fmt::Display for TimeOfDay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}:{:02}", self.0 / 60, self.0 % 60)
    }
}

impl Serialize for TimeOfDay {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for TimeOfDay {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).map_err(serde::de::Error::custom)
    }
}

/// Why a time string can't be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeError;

impl fmt::Display for TimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("expected a time like 07:30")
    }
}

impl std::error::Error for TimeError {}

/// A calendar date, without a time or time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date {
    year: i32,
    month: u32,
    day: u32,
}

impl Date {
    /// Build a date, returning `None` when it does not exist.
    pub fn new(year: i32, month: u32, day: u32) -> Option<Self> {
        if !(1..=9999).contains(&year) {
            return None;
        }
        if day == 0 || day > days_in_month(year, month)? {
            return None;
        }
        Some(Self { year, month, day })
    }

    /// Calendar year.
    pub const fn year(self) -> i32 {
        self.year
    }

    /// Month, 1-12.
    pub const fn month(self) -> u32 {
        self.month
    }

    /// Day of month, 1-31.
    pub const fn day(self) -> u32 {
        self.day
    }

    /// The next calendar day.
    pub fn next_day(self) -> Option<Self> {
        Self::from_days(days_from_civil(self.year, self.month, self.day) + 1)
    }

    fn from_days(days: i64) -> Option<Self> {
        let (year, month, day) = civil_from_days(days);
        Self::new(year, month, day)
    }
}

fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i32, month: u32) -> Option<u32> {
    Some(match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => return None,
    })
}

/// Days since 1970-01-01, from a proleptic Gregorian date.
///
/// This is Howard Hinnant's `days_from_civil` algorithm, which avoids a date
/// crate and works for every year in [`Date`].
fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let year = i64::from(year) - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = (i64::from(month) + 9) % 12;
    let day_of_year = (153 * month_prime + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The inverse of [`days_from_civil`], as `(year, month, day)`.
fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let days = days + 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };
    let year = year + i64::from(month <= 2);
    (year as i32, month as u32, day as u32)
}

/// A local date and time of day, plus the UTC offset in effect.
///
/// The offset is needed to turn the UTC sunrise/sunset times into local clock
/// times. It is an ordinary number, not a time zone database: the caller reads
/// it from Windows (or supplies it in tests).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct LocalDateTime {
    date: Date,
    minutes: u16,
    utc_offset_minutes: i16,
}

impl LocalDateTime {
    /// Build a local date and time, returning `None` when a value is invalid.
    pub fn new(
        year: i32,
        month: u32,
        day: u32,
        hour: u16,
        minute: u16,
        utc_offset_minutes: i16,
    ) -> Option<Self> {
        let date = Date::new(year, month, day)?;
        if hour >= 24 || minute >= 60 {
            return None;
        }
        Self::from_minutes(date, hour * 60 + minute, utc_offset_minutes)
    }

    /// Build from minutes after local midnight.
    pub fn from_minutes(date: Date, minutes: u16, utc_offset_minutes: i16) -> Option<Self> {
        if minutes >= 24 * 60 {
            return None;
        }
        Some(Self {
            date,
            minutes,
            utc_offset_minutes,
        })
    }

    /// Build from a date and a [`TimeOfDay`].
    pub fn with_time(date: Date, time: TimeOfDay, utc_offset_minutes: i16) -> Self {
        Self {
            date,
            minutes: time.minutes(),
            utc_offset_minutes,
        }
    }

    /// The local calendar date.
    pub const fn date(self) -> Date {
        self.date
    }

    /// Minutes after local midnight, 0-1439.
    pub const fn minutes(self) -> u16 {
        self.minutes
    }

    /// The local time of day.
    pub fn time(self) -> TimeOfDay {
        TimeOfDay(self.minutes)
    }

    /// Offset from UTC in minutes, e.g. 480 for UTC+8.
    pub const fn utc_offset_minutes(self) -> i16 {
        self.utc_offset_minutes
    }

    /// Move by `minutes`, carrying into the next or previous day.
    pub fn checked_add_minutes(self, minutes: i32) -> Option<Self> {
        let total = days_from_civil(self.date.year, self.date.month, self.date.day) * 24 * 60
            + i64::from(self.minutes)
            + i64::from(minutes);
        let date = Date::from_days(total.div_euclid(24 * 60))?;
        let minute_of_day = u16::try_from(total.rem_euclid(24 * 60)).ok()?;
        Self::from_minutes(date, minute_of_day, self.utc_offset_minutes)
    }

    /// The current local time, or `None` when Windows can't report it.
    #[cfg(windows)]
    pub fn now() -> Option<Self> {
        use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};

        // SAFETY: both calls fill a SYSTEMTIME value on the stack. No pointer
        // leaves this function.
        let local = unsafe { GetLocalTime() };
        let utc = unsafe { GetSystemTime() };
        let date = Date::new(
            i32::from(local.wYear),
            u32::from(local.wMonth),
            u32::from(local.wDay),
        )?;
        let minutes = u16::try_from(u32::from(local.wHour) * 60 + u32::from(local.wMinute)).ok()?;
        let offset = system_time_epoch_minutes(local)? - system_time_epoch_minutes(utc)?;
        Self::from_minutes(date, minutes, i16::try_from(offset).ok()?)
    }

    /// The current UTC time on systems without the Windows local-time call.
    ///
    /// Lumenix only ships for Windows; this keeps the library testable
    /// elsewhere. The offset is zero, so sun times are not local there.
    #[cfg(not(windows))]
    pub fn now() -> Option<Self> {
        let seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs();
        let seconds = i64::try_from(seconds).ok()?;
        let date = Date::from_days(seconds.div_euclid(24 * 60 * 60))?;
        let minute_of_day = u16::try_from(seconds.rem_euclid(24 * 60 * 60) / 60).ok()?;
        Self::from_minutes(date, minute_of_day, 0)
    }
}

#[cfg(windows)]
fn system_time_epoch_minutes(time: windows::Win32::Foundation::SYSTEMTIME) -> Option<i64> {
    let date = Date::new(
        i32::from(time.wYear),
        u32::from(time.wMonth),
        u32::from(time.wDay),
    )?;
    Some(
        days_from_civil(date.year, date.month, date.day) * 24 * 60
            + i64::from(time.wHour) * 60
            + i64::from(time.wMinute),
    )
}

/// Sunrise and sunset for one local date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SunTimes {
    sunrise: Option<TimeOfDay>,
    sunset: Option<TimeOfDay>,
    /// Whether the sun stays above the horizon all day when an event is missing.
    polar_day: bool,
}

/// The level auto brightness should use at `now_local`.
///
/// The configuration is only used as data; `enabled` is not checked here. The
/// engine checks it before applying a level. In sun mode, `None` means there is
/// no location, so the UI should suggest schedule mode.
pub fn target_level(
    config: &AutoConfig,
    now_local: LocalDateTime,
    location: Option<(f64, f64)>,
) -> Option<u8> {
    config.validate().ok()?;
    match config.mode {
        AutoMode::Sun => sun_level(config, now_local, location?),
        AutoMode::Schedule => schedule_level(&config.points, now_local.time()),
    }
}

fn sun_level(config: &AutoConfig, now: LocalDateTime, location: (f64, f64)) -> Option<u8> {
    let times = sun_times(now.date(), now.utc_offset_minutes(), location)?;
    let (Some(sunrise), Some(sunset)) = (times.sunrise, times.sunset) else {
        return Some(if times.polar_day {
            config.day_level
        } else {
            config.night_level
        });
    };

    let night = u16::from(config.night_level);
    let day = u16::from(config.day_level);
    let half_fade = f64::from(config.fade_minutes) / 2.0;

    if half_fade > 0.0 {
        let now_minutes = f64::from(now.minutes());
        let sunrise_diff = signed_minutes(now_minutes - f64::from(sunrise.minutes()));
        if sunrise_diff >= -half_fade && sunrise_diff <= half_fade {
            let progress = (sunrise_diff + half_fade) / (2.0 * half_fade);
            return Some(lerp(night, day, progress));
        }
        let sunset_diff = signed_minutes(now_minutes - f64::from(sunset.minutes()));
        if sunset_diff >= -half_fade && sunset_diff <= half_fade {
            let progress = (sunset_diff + half_fade) / (2.0 * half_fade);
            return Some(lerp(day, night, progress));
        }
    }

    let since_sunrise = (now.minutes() + 24 * 60 - sunrise.minutes()) % (24 * 60);
    let day_length = (sunset.minutes() + 24 * 60 - sunrise.minutes()) % (24 * 60);
    Some(if since_sunrise < day_length {
        config.day_level
    } else {
        config.night_level
    })
}

/// A signed difference in minutes, wrapped to -720..=720.
fn signed_minutes(difference: f64) -> f64 {
    let wrapped = difference.rem_euclid(24.0 * 60.0);
    if wrapped > 12.0 * 60.0 {
        wrapped - 24.0 * 60.0
    } else {
        wrapped
    }
}

/// Interpolate between two levels and round to the nearest whole percent.
fn lerp(from: u16, to: u16, progress: f64) -> u8 {
    let progress = progress.clamp(0.0, 1.0);
    let value = f64::from(from) + (f64::from(to) - f64::from(from)) * progress;
    value.round().clamp(0.0, 100.0) as u8
}

/// The level from a schedule, interpolating between neighbouring points.
fn schedule_level(points: &[SchedulePoint], now: TimeOfDay) -> Option<u8> {
    let first = points.first()?;
    if points.len() == 1 {
        return Some(first.level);
    }
    if let Some(point) = points.iter().find(|point| point.time == now) {
        return Some(point.level);
    }

    let next_index = points
        .iter()
        .position(|point| point.time > now)
        .unwrap_or_default();
    let next = points.get(next_index)?;
    let previous = if next_index == 0 {
        points.last()?
    } else {
        points.get(next_index - 1)?
    };

    let length = (next.time.minutes() + 24 * 60 - previous.time.minutes()) % (24 * 60);
    let elapsed = (now.minutes() + 24 * 60 - previous.time.minutes()) % (24 * 60);
    Some(interpolate(*previous, *next, elapsed, length))
}

/// Integer interpolation that rounds halves up.
fn interpolate(previous: SchedulePoint, next: SchedulePoint, elapsed: u16, length: u16) -> u8 {
    if length == 0 {
        return previous.level;
    }
    let value = i32::from(previous.level) * i32::from(length)
        + (i32::from(next.level) - i32::from(previous.level)) * i32::from(elapsed);
    let rounded = (value + i32::from(length) / 2) / i32::from(length);
    rounded.clamp(0, 100) as u8
}

/// The next moment auto brightness changes.
///
/// For sun mode this is the next sunrise or sunset, and for schedule mode the
/// next point. The result is `None` when nothing is coming (no location, no
/// points, or a polar day/night with no event).
pub fn next_change(
    config: &AutoConfig,
    now: LocalDateTime,
    location: Option<(f64, f64)>,
) -> Option<LocalDateTime> {
    config.validate().ok()?;
    match config.mode {
        AutoMode::Sun => next_sun_change(now, location?),
        AutoMode::Schedule => next_schedule_change(&config.points, now),
    }
}

fn next_sun_change(now: LocalDateTime, location: (f64, f64)) -> Option<LocalDateTime> {
    let mut next = None;
    for date in [now.date(), now.date().next_day()?] {
        let Some(times) = sun_times(date, now.utc_offset_minutes(), location) else {
            continue;
        };
        for time in [times.sunrise, times.sunset].into_iter().flatten() {
            let candidate = LocalDateTime::with_time(date, time, now.utc_offset_minutes());
            if candidate > now && next.is_none_or(|current| candidate < current) {
                next = Some(candidate);
            }
        }
    }
    next
}

fn next_schedule_change(points: &[SchedulePoint], now: LocalDateTime) -> Option<LocalDateTime> {
    let first = points.first()?;
    let (date, time) = match points.iter().find(|point| point.time > now.time()) {
        Some(point) => (now.date(), point.time),
        None => (now.date().next_day()?, first.time),
    };
    Some(LocalDateTime::with_time(
        date,
        time,
        now.utc_offset_minutes(),
    ))
}

/// Sunrise and sunset for a local date, converted to local clock times.
///
/// This is the NOAA solar position calculation: mean longitude and anomaly,
/// equation of the centre, apparent declination, equation of time and the
/// sunrise hour angle at the usual -0.833 degree zenith. It needs no date or
/// astronomy crate.
fn sun_times(date: Date, offset: i16, location: (f64, f64)) -> Option<SunTimes> {
    let (latitude, longitude) = location;
    if !(-90.0..=90.0).contains(&latitude) || !(-180.0..=180.0).contains(&longitude) {
        return None;
    }

    let julian_day = days_from_civil(date.year, date.month, date.day) as f64 + 2_440_587.5;
    let century = (julian_day - 2_451_545.0) / 36_525.0;

    let mean_longitude =
        (280.46646 + century * (36_000.769_83 + century * 0.0003032)).rem_euclid(360.0);
    let mean_anomaly = (357.52911 + century * (35_999.050_29 - 0.0001537 * century)).to_radians();
    let equation_of_centre = mean_anomaly.sin()
        * (1.914602 - century * (0.004817 + 0.000014 * century))
        + (2.0 * mean_anomaly).sin() * (0.019993 - 0.000101 * century)
        + (3.0 * mean_anomaly).sin() * 0.000289;

    let omega = (125.04 - 1_934.136 * century).to_radians();
    let apparent_longitude =
        (mean_longitude + equation_of_centre - 0.00569 - 0.00478 * omega.sin()).to_radians();

    let mean_obliquity = 23.0
        + (26.0 + (21.448 - century * (46.815 + century * (0.00059 - century * 0.001813))) / 60.0)
            / 60.0;
    let obliquity = (mean_obliquity + 0.00256 * omega.cos()).to_radians();
    let declination = (obliquity.sin() * apparent_longitude.sin()).asin();

    let y = (obliquity / 2.0).tan().powi(2);
    let eccentricity = 0.016708634 - century * (0.000042037 + 0.0000001267 * century);
    let mean_longitude_radians = mean_longitude.to_radians();
    let equation_of_time = 4.0
        * (y * (2.0 * mean_longitude_radians).sin() - 2.0 * eccentricity * mean_anomaly.sin()
            + 4.0 * eccentricity * y * mean_anomaly.sin() * (2.0 * mean_longitude_radians).cos()
            - 0.5 * y * y * (4.0 * mean_longitude_radians).sin()
            - 1.25 * eccentricity * eccentricity * (2.0 * mean_anomaly).sin())
        .to_degrees();

    let solar_noon = 720.0 - 4.0 * longitude - equation_of_time;
    let latitude = latitude.to_radians();
    let cos_hour_angle = ((-0.833_f64).to_radians().sin() - latitude.sin() * declination.sin())
        / (latitude.cos() * declination.cos());

    if cos_hour_angle < -1.0 {
        return Some(SunTimes {
            sunrise: None,
            sunset: None,
            polar_day: true,
        });
    }
    if cos_hour_angle > 1.0 {
        return Some(SunTimes {
            sunrise: None,
            sunset: None,
            polar_day: false,
        });
    }

    let hour_angle = cos_hour_angle.acos().to_degrees();
    Some(SunTimes {
        sunrise: Some(local_time_from_utc_minutes(
            solar_noon - 4.0 * hour_angle,
            offset,
        )),
        sunset: Some(local_time_from_utc_minutes(
            solar_noon + 4.0 * hour_angle,
            offset,
        )),
        polar_day: false,
    })
}

/// Convert UTC minutes of day to a rounded local time.
fn local_time_from_utc_minutes(minutes: f64, offset: i16) -> TimeOfDay {
    let local = (minutes + f64::from(offset)).round();
    TimeOfDay(local.rem_euclid(24.0 * 60.0) as u16)
}

/// What happened to auto brightness after a manual change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PauseState {
    /// Auto is running normally.
    #[default]
    Running,
    /// Auto is paused until this local moment. `None` means no future change was
    /// known, so the pause stays until the configuration changes.
    PausedUntil(Option<LocalDateTime>),
    /// The manual change asked for auto brightness to be switched off.
    TurnOff,
}

impl PauseState {
    /// Whether auto brightness is paused at `now`.
    ///
    /// [`PauseState::TurnOff`] is not a pause: the caller must set
    /// `enabled = false` instead.
    pub fn is_paused(self, now: LocalDateTime) -> bool {
        match self {
            Self::PausedUntil(Some(until)) => now < until,
            Self::PausedUntil(None) => true,
            Self::Running | Self::TurnOff => false,
        }
    }

    /// When a manual request made at `now` should stop winning.
    ///
    /// A paused-until state keeps the request until that moment. An open-ended
    /// pause and [`PauseState::TurnOff`] keep it until the caller clears it.
    /// [`PauseState::Running`] gives it no time at all.
    pub fn manual_until(self, now: LocalDateTime) -> Option<LocalDateTime> {
        match self {
            Self::PausedUntil(until) => until,
            Self::Running => Some(now),
            Self::TurnOff => None,
        }
    }
}

/// Decide the new pause state after a manual brightness change.
///
/// `next_change` is what [`next_change`] returned just before the manual
/// change; it is only used by [`PausePolicy::UntilNextChange`].
pub fn on_manual_change(
    policy: PausePolicy,
    now: LocalDateTime,
    next_change: Option<LocalDateTime>,
) -> PauseState {
    match policy {
        PausePolicy::OneHour => PauseState::PausedUntil(now.checked_add_minutes(60)),
        PausePolicy::UntilNextChange => PauseState::PausedUntil(next_change),
        PausePolicy::TurnOff => PauseState::TurnOff,
    }
}

/// Whether auto brightness is paused at `now`.
pub fn is_paused(state: PauseState, now: LocalDateTime) -> bool {
    state.is_paused(now)
}

/// Pause bookkeeping kept by the auto brightness engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pause {
    state: PauseState,
}

impl Pause {
    /// The current pause state.
    pub const fn state(self) -> PauseState {
        self.state
    }

    /// Apply a manual change and return the new state.
    pub fn on_manual_change(
        &mut self,
        policy: PausePolicy,
        now: LocalDateTime,
        next_change: Option<LocalDateTime>,
    ) -> PauseState {
        self.state = on_manual_change(policy, now, next_change);
        self.state
    }

    /// Whether auto brightness is paused at `now`.
    pub fn is_paused(self, now: LocalDateTime) -> bool {
        self.state.is_paused(now)
    }

    /// Clear a timed pause once it has ended.
    pub fn resume_if_due(&mut self, now: LocalDateTime) {
        if let PauseState::PausedUntil(Some(until)) = self.state
            && now >= until
        {
            self.state = PauseState::Running;
        }
    }
}

/// Move `current` towards `target` by at most `max_step`.
///
/// The engine calls this every few seconds so brightness changes smoothly
/// instead of jumping.
pub fn step_towards(current: u16, target: u16, max_step: u16) -> u16 {
    if current < target {
        current.saturating_add(max_step).min(target)
    } else {
        current.saturating_sub(max_step).max(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn time(hour: u16, minute: u16) -> TimeOfDay {
        match TimeOfDay::new(hour, minute) {
            Some(time) => time,
            None => panic!("the test time should be valid"),
        }
    }

    fn point(hour: u16, minute: u16, level: u8) -> SchedulePoint {
        match SchedulePoint::new(hour, minute, level) {
            Some(point) => point,
            None => panic!("the test point should be valid"),
        }
    }

    fn at(year: i32, month: u32, day: u32, hour: u16, minute: u16, offset: i16) -> LocalDateTime {
        match LocalDateTime::new(year, month, day, hour, minute, offset) {
            Some(time) => time,
            None => panic!("the test time should be valid"),
        }
    }

    fn date(year: i32, month: u32, day: u32) -> Date {
        match Date::new(year, month, day) {
            Some(date) => date,
            None => panic!("the test date should be valid"),
        }
    }

    fn sun_config() -> AutoConfig {
        AutoConfig {
            mode: AutoMode::Sun,
            ..AutoConfig::default()
        }
    }

    fn schedule_config() -> AutoConfig {
        AutoConfig {
            mode: AutoMode::Schedule,
            ..AutoConfig::default()
        }
    }

    fn level(config: &AutoConfig, now: LocalDateTime, location: Option<(f64, f64)>) -> u8 {
        match target_level(config, now, location) {
            Some(level) => level,
            None => panic!("expected a target level"),
        }
    }

    fn assert_near(actual: Option<LocalDateTime>, expected: LocalDateTime) {
        match actual {
            Some(actual)
                if actual.date() == expected.date()
                    && actual.minutes().abs_diff(expected.minutes()) <= 5 => {}
            other => panic!("expected a time near {expected:?}, got {other:?}"),
        }
    }

    #[test]
    fn time_of_day_parses_hh_mm() {
        assert_eq!(TimeOfDay::parse("07:05"), Ok(time(7, 5)));
        assert_eq!(TimeOfDay::parse("00:00"), Ok(TimeOfDay::MIDNIGHT));
        assert_eq!(time(23, 59).to_string(), "23:59");
        assert!(TimeOfDay::parse("7:05").is_err());
        assert!(TimeOfDay::parse("24:00").is_err());
        assert!(TimeOfDay::parse("07:60").is_err());
        assert!(TimeOfDay::parse("07-05").is_err());
    }

    #[test]
    fn validation_rejects_bad_levels_and_points() {
        let mut config = schedule_config();
        config.points = vec![point(9, 0, 50), point(8, 0, 50)];
        assert_eq!(config.validate(), Err(ScheduleError::Unsorted { index: 1 }));

        config.points = vec![point(8, 0, 50), point(8, 0, 60)];
        assert_eq!(
            config.validate(),
            Err(ScheduleError::DuplicateTime { index: 1 })
        );

        config.points = vec![SchedulePoint {
            time: time(8, 0),
            level: 101,
        }];
        assert_eq!(
            config.validate(),
            Err(ScheduleError::PointLevel {
                index: 0,
                level: 101
            })
        );

        config.points = vec![point(8, 0, 50)];
        config.day_level = 101;
        assert_eq!(config.validate(), Err(ScheduleError::DayLevel(101)));

        config.day_level = 80;
        config.night_level = 101;
        assert_eq!(config.validate(), Err(ScheduleError::NightLevel(101)));
    }

    #[test]
    fn schedule_interpolates_between_points_and_wraps_midnight() {
        let config = schedule_config();
        let now = |hour, minute| at(2026, 6, 21, hour, minute, 8 * 60);

        assert_eq!(level(&config, now(7, 0), None), 80);
        assert_eq!(level(&config, now(13, 0), None), 60);
        assert_eq!(level(&config, now(19, 0), None), 40);
        assert_eq!(level(&config, now(21, 0), None), 30);
        assert_eq!(level(&config, now(23, 0), None), 20);
        assert_eq!(level(&config, now(3, 0), None), 50);
        assert_eq!(level(&config, now(0, 0), None), 28);
    }

    #[test]
    fn a_single_schedule_point_is_constant() {
        let mut config = schedule_config();
        config.points = vec![point(8, 0, 60)];

        assert_eq!(level(&config, at(2026, 6, 21, 6, 0, 0), None), 60);
        assert_eq!(level(&config, at(2026, 6, 21, 23, 0, 0), None), 60);
    }

    #[test]
    fn an_empty_schedule_has_no_level_or_change() {
        let mut config = schedule_config();
        config.points.clear();
        let now = at(2026, 6, 21, 12, 0, 0);

        assert_eq!(target_level(&config, now, None), None);
        assert_eq!(next_change(&config, now, None), None);
    }

    #[test]
    fn next_schedule_change_wraps_to_the_next_day() {
        let config = schedule_config();

        assert_eq!(
            next_change(&config, at(2026, 6, 21, 13, 0, 8 * 60), None),
            Some(at(2026, 6, 21, 19, 0, 8 * 60))
        );
        assert_eq!(
            next_change(&config, at(2026, 6, 21, 7, 0, 8 * 60), None),
            Some(at(2026, 6, 21, 19, 0, 8 * 60))
        );
        assert_eq!(
            next_change(&config, at(2026, 6, 21, 23, 30, 8 * 60), None),
            Some(at(2026, 6, 22, 7, 0, 8 * 60))
        );
    }

    #[test]
    fn sun_mode_follows_kuala_lumpur_sunrise_and_sunset() {
        let config = sun_config();
        let location = Some((3.139, 101.69));
        let offset = 8 * 60;
        let level_at =
            |hour, minute| level(&config, at(2026, 6, 21, hour, minute, offset), location);

        assert_eq!(level_at(3, 0), 30);
        assert_eq!(level_at(12, 0), 80);
        assert_eq!(level_at(22, 0), 30);

        // The real sunrise is about 07:06 local, so the fade midpoint is halfway.
        assert!((50..=60).contains(&level_at(7, 6)));
        // The real sunset is about 19:24 local.
        assert!((50..=60).contains(&level_at(19, 24)));
    }

    #[test]
    fn sun_mode_matches_london_in_june() {
        let config = sun_config();
        let location = Some((51.51, -0.13));
        // London is on BST (UTC+1) in June. Its real local sunrise is about
        // 04:43 and sunset about 21:21; in UTC that is 03:43 and 20:21.
        let offset = 60;
        let level_at =
            |hour, minute| level(&config, at(2026, 6, 21, hour, minute, offset), location);
        let utc_level_at =
            |hour, minute| level(&config, at(2026, 6, 21, hour, minute, 0), location);

        assert_eq!(level_at(2, 0), 30);
        assert_eq!(level_at(12, 0), 80);
        assert_eq!(level_at(23, 0), 30);

        assert!((50..=60).contains(&level_at(4, 43)));
        assert!((50..=60).contains(&level_at(21, 21)));
        // The same moments in UTC are 03:43 and 20:21.
        assert!((50..=60).contains(&utc_level_at(3, 43)));
        assert!((50..=60).contains(&utc_level_at(20, 21)));
        assert_near(
            next_change(&config, at(2026, 6, 21, 3, 0, offset), location),
            at(2026, 6, 21, 4, 43, offset),
        );
    }

    #[test]
    fn dates_validate_and_advance_across_leap_day() {
        assert_eq!(date(2024, 2, 28).next_day(), Some(date(2024, 2, 29)));
        assert_eq!(date(2024, 2, 29).next_day(), Some(date(2024, 3, 1)));
        assert_eq!(date(2023, 2, 28).next_day(), Some(date(2023, 3, 1)));
        assert_eq!(Date::new(2023, 2, 29), None);
    }

    #[test]
    fn polar_day_and_night_use_the_whole_day_level() {
        let config = sun_config();
        let location = Some((78.2, 15.6));

        for hour in [0, 6, 12, 18] {
            assert_eq!(level(&config, at(2026, 6, 21, hour, 0, 60), location), 80);
            assert_eq!(level(&config, at(2026, 12, 21, hour, 0, 60), location), 30);
        }
    }

    #[test]
    fn sun_mode_needs_a_location() {
        let config = sun_config();

        assert_eq!(
            target_level(&config, at(2026, 6, 21, 12, 0, 8 * 60), None),
            None
        );
    }

    #[test]
    fn next_sun_change_is_the_next_sunrise_or_sunset() {
        let config = sun_config();
        let location = Some((3.139, 101.69));
        let offset = 8 * 60;

        assert_near(
            next_change(&config, at(2026, 6, 21, 3, 0, offset), location),
            at(2026, 6, 21, 7, 6, offset),
        );
        assert_near(
            next_change(&config, at(2026, 6, 21, 12, 0, offset), location),
            at(2026, 6, 21, 19, 24, offset),
        );
        assert_near(
            next_change(&config, at(2026, 6, 21, 22, 0, offset), location),
            at(2026, 6, 22, 7, 6, offset),
        );
        assert_eq!(
            next_change(&config, at(2026, 6, 21, 12, 0, 60), Some((78.2, 15.6))),
            None
        );
        assert_eq!(
            next_change(&config, at(2026, 6, 21, 12, 0, offset), None),
            None
        );
    }

    #[test]
    fn an_invalid_config_has_no_target() {
        let mut config = schedule_config();
        config.points = vec![point(9, 0, 50), point(8, 0, 50)];

        assert_eq!(target_level(&config, at(2026, 6, 21, 12, 0, 0), None), None);
    }

    #[test]
    fn one_hour_pause_resumes_after_sixty_minutes() {
        let now = at(2026, 6, 21, 12, 0, 8 * 60);
        let state = on_manual_change(PausePolicy::OneHour, now, None);

        assert_eq!(
            state,
            PauseState::PausedUntil(Some(at(2026, 6, 21, 13, 0, 8 * 60)))
        );
        assert!(is_paused(state, at(2026, 6, 21, 12, 59, 8 * 60)));
        assert!(!is_paused(state, at(2026, 6, 21, 13, 0, 8 * 60)));
    }

    #[test]
    fn until_next_change_pauses_until_that_moment() {
        let now = at(2026, 6, 21, 12, 0, 8 * 60);
        let next = at(2026, 6, 21, 19, 0, 8 * 60);
        let state = on_manual_change(PausePolicy::UntilNextChange, now, Some(next));

        assert_eq!(state, PauseState::PausedUntil(Some(next)));
        assert!(is_paused(state, at(2026, 6, 21, 18, 59, 8 * 60)));
        assert!(!is_paused(state, next));

        // Without a known change the pause has no end.
        let state = on_manual_change(PausePolicy::UntilNextChange, now, None);
        assert_eq!(state, PauseState::PausedUntil(None));
        assert!(is_paused(state, at(2026, 6, 21, 23, 59, 8 * 60)));
    }

    #[test]
    fn turn_off_asks_the_caller_to_disable_auto() {
        let now = at(2026, 6, 21, 12, 0, 8 * 60);
        let state = on_manual_change(PausePolicy::TurnOff, now, None);

        assert_eq!(state, PauseState::TurnOff);
        assert!(!is_paused(state, now));
    }

    #[test]
    fn manual_until_follows_the_pause_state() {
        let now = at(2026, 6, 21, 12, 0, 8 * 60);
        let next = at(2026, 6, 21, 19, 0, 8 * 60);

        assert_eq!(
            PauseState::PausedUntil(Some(next)).manual_until(now),
            Some(next)
        );
        assert_eq!(PauseState::PausedUntil(None).manual_until(now), None);
        assert_eq!(PauseState::TurnOff.manual_until(now), None);
        assert_eq!(PauseState::Running.manual_until(now), Some(now));
    }

    #[test]
    fn pause_clears_itself_when_the_end_passes() {
        let now = at(2026, 6, 21, 12, 0, 8 * 60);
        let mut pause = Pause::default();

        assert_eq!(pause.state(), PauseState::Running);
        pause.on_manual_change(PausePolicy::OneHour, now, None);
        assert!(pause.is_paused(at(2026, 6, 21, 12, 30, 8 * 60)));

        pause.resume_if_due(at(2026, 6, 21, 13, 0, 8 * 60));
        assert_eq!(pause.state(), PauseState::Running);
        assert!(!pause.is_paused(at(2026, 6, 21, 13, 0, 8 * 60)));
    }

    #[test]
    fn step_towards_moves_by_at_most_max_step() {
        assert_eq!(step_towards(40, 80, 10), 50);
        assert_eq!(step_towards(40, 20, 10), 30);
        assert_eq!(step_towards(40, 40, 10), 40);
        assert_eq!(step_towards(40, 80, 100), 80);
        assert_eq!(step_towards(90, 20, 200), 20);
    }

    #[test]
    fn local_datetime_carries_over_days() {
        let now = at(2026, 12, 31, 23, 30, 60);

        assert_eq!(now.checked_add_minutes(60), Some(at(2027, 1, 1, 0, 30, 60)));
    }
}
