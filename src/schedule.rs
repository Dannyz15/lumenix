//! Auto brightness: the level Lumenix should use at any moment.
//!
//! There are two modes. **Sun** follows sunrise and sunset for a latitude and
//! longitude, with a smooth fade around each event. **Schedule** fades linearly
//! between times the user picked, wrapping around midnight.
//!
//! This module is logic only. It never writes to a monitor; the flyout panel and
//! the timer that apply the level are separate.

use std::fmt;

use chrono::{DateTime, Datelike, NaiveDate, TimeDelta, Timelike, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sunrise::{Coordinates, SolarDay, SolarEvent};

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
        NaiveDate::from_ymd_opt(year, month, day)?;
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
        let date = self.naive()?.succ_opt()?;
        Self::from_naive(date)
    }

    fn from_naive(date: NaiveDate) -> Option<Self> {
        Self::new(date.year(), date.month(), date.day())
    }

    fn naive(self) -> Option<NaiveDate> {
        NaiveDate::from_ymd_opt(self.year, self.month, self.day)
    }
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
        let start = self.date.naive()?.and_hms_opt(0, 0, 0)?;
        let local = start
            .checked_add_signed(TimeDelta::minutes(i64::from(self.minutes)))?
            .checked_add_signed(TimeDelta::minutes(i64::from(minutes)))?;
        let minute_of_day = local.time().hour() * 60 + local.time().minute();
        Self::from_minutes(
            Date::from_naive(local.date())?,
            u16::try_from(minute_of_day).ok()?,
            self.utc_offset_minutes,
        )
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
        let time = DateTime::from_timestamp(i64::try_from(seconds).ok()?, 0)?;
        let date = Date::new(time.year(), time.month(), time.day())?;
        Self::from_minutes(
            date,
            u16::try_from(time.hour() * 60 + time.minute()).ok()?,
            0,
        )
    }
}

#[cfg(windows)]
fn system_time_epoch_minutes(time: windows::Win32::Foundation::SYSTEMTIME) -> Option<i64> {
    let date = NaiveDate::from_ymd_opt(
        i32::from(time.wYear),
        u32::from(time.wMonth),
        u32::from(time.wDay),
    )?;
    let clock = chrono::NaiveTime::from_hms_opt(
        u32::from(time.wHour),
        u32::from(time.wMinute),
        u32::from(time.wSecond),
    )?;
    Some(date.and_time(clock).and_utc().timestamp().div_euclid(60))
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
fn sun_times(date: Date, offset: i16, location: (f64, f64)) -> Option<SunTimes> {
    let day = date.naive()?;
    let coordinates = Coordinates::new(location.0, location.1)?;
    let solar_day = SolarDay::new(coordinates, day);
    Some(SunTimes {
        sunrise: solar_day
            .event_time(SolarEvent::Sunrise)
            .map(|time| local_minute(time, offset)),
        sunset: solar_day
            .event_time(SolarEvent::Sunset)
            .map(|time| local_minute(time, offset)),
        polar_day: sun_up_at_noon(location.0, day),
    })
}

/// Convert a UTC event time to a rounded local minute of day.
fn local_minute(time: DateTime<Utc>, offset: i16) -> TimeOfDay {
    let minutes = (time.timestamp() + 30).div_euclid(60) + i64::from(offset);
    TimeOfDay(minutes.rem_euclid(24 * 60) as u16)
}

/// Whether the sun is above the horizon at local noon.
///
/// This only decides between polar day and polar night when the sunrise crate
/// reports no event. It uses the usual approximation for the solar declination.
fn sun_up_at_noon(latitude: f64, date: NaiveDate) -> bool {
    let latitude = latitude.to_radians();
    let day = f64::from(date.ordinal());
    let gamma = 2.0 * std::f64::consts::PI * (day - 1.0) / 365.0;
    let declination = 0.006_918 - 0.399_912 * gamma.cos() + 0.070_257 * gamma.sin()
        - 0.006_758 * (2.0 * gamma).cos()
        + 0.000_907 * (2.0 * gamma).sin()
        - 0.002_697 * (3.0 * gamma).cos()
        + 0.001_48 * (3.0 * gamma).sin();
    let altitude = (latitude.sin() * declination.sin() + latitude.cos() * declination.cos()).asin();
    altitude > 0.0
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
