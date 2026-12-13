//! The brightness arbiter: one place that decides which request wins.
//!
//! Several parts of Lumenix can want to set a screen's brightness. The arbiter
//! keeps the newest request from each source and returns the winning level for
//! each monitor. Manual changes expire according to the auto brightness pause
//! policy, so a slider, hotkey or profile is not overruled while it is paused.
//!
//! This module is pure bookkeeping. It never writes to a monitor; the callers
//! send the level it returns to the worker thread.

use std::collections::BTreeMap;

use crate::monitors::MonitorId;
use crate::schedule::{LocalDateTime, Pause, PausePolicy, PauseState};

/// Where a brightness request came from.
///
/// The order is the priority: a later variant wins over an earlier one, so
/// manual changes beat idle dimming, which beats per-app profiles, which beat
/// auto brightness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    /// Auto brightness.
    Auto,
    /// A per-app profile (planned for M8).
    PerApp,
    /// Idle dimming (planned for M8).
    Idle,
    /// A slider, hotkey or profile the user chose.
    Manual,
}

/// One source's brightness request for one monitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Claim {
    /// Brightness level, 0-100.
    level: u8,
    /// When the claim stops winning; `None` means it is open-ended.
    until: Option<LocalDateTime>,
}

impl Claim {
    /// Whether the claim still wins at `now`.
    fn is_active(self, now: LocalDateTime) -> bool {
        self.until.is_none_or(|until| now < until)
    }
}

/// The winning brightness request per monitor.
///
/// A request replaces the previous request from the same source for the same
/// monitor. A source that is turned off releases its claims, and the next
/// highest source takes over. Expired claims are ignored at once and removed by
/// [`BrightnessArbiter::expire`].
#[derive(Debug, Default)]
pub struct BrightnessArbiter {
    claims: BTreeMap<MonitorId, BTreeMap<Source, Claim>>,
    pause: Pause,
}

impl BrightnessArbiter {
    /// Record a brightness request for one monitor.
    ///
    /// `level` is a 0-100 level and is clamped. `until` is when the request
    /// stops winning; `None` keeps it until another request replaces it or the
    /// caller releases it.
    pub fn request(
        &mut self,
        monitor: MonitorId,
        source: Source,
        level: u8,
        until: Option<LocalDateTime>,
    ) {
        self.claims.entry(monitor).or_default().insert(
            source,
            Claim {
                level: level.min(100),
                until,
            },
        );
    }

    /// Drop one source's request for one monitor.
    pub fn release(&mut self, monitor: &MonitorId, source: Source) {
        let Some(claims) = self.claims.get_mut(monitor) else {
            return;
        };
        claims.remove(&source);
        if claims.is_empty() {
            self.claims.remove(monitor);
        }
    }

    /// Drop one source's requests for every monitor, e.g. when the feature is
    /// turned off.
    pub fn release_source(&mut self, source: Source) {
        for claims in self.claims.values_mut() {
            claims.remove(&source);
        }
        self.claims.retain(|_, claims| !claims.is_empty());
    }

    /// Forget every request and the pause state.
    pub fn clear(&mut self) {
        self.claims.clear();
        self.pause = Pause::default();
    }

    /// Apply the auto brightness pause policy after a manual change.
    ///
    /// The returned state tells the caller whether to show a pause and whether
    /// auto brightness must be switched off. Use [`PauseState::manual_until`]
    /// to find when a manual request recorded from it should stop winning.
    pub fn pause_for_manual_change(
        &mut self,
        policy: PausePolicy,
        now: LocalDateTime,
        next_change: Option<LocalDateTime>,
    ) -> PauseState {
        self.pause.on_manual_change(policy, now, next_change)
    }

    /// When a manual request made at `now` stops winning.
    ///
    /// This is [`PauseState::manual_until`] for the current pause.
    pub fn manual_until(&self, now: LocalDateTime) -> Option<LocalDateTime> {
        self.pause.state().manual_until(now)
    }

    /// The current auto brightness pause state, for the UI.
    pub fn pause_state(&self) -> PauseState {
        self.pause.state()
    }

    /// Whether auto brightness is paused at `now`.
    pub fn is_paused(&self, now: LocalDateTime) -> bool {
        self.pause.is_paused(now)
    }

    /// Forget the pause without touching any requests.
    pub fn reset_pause(&mut self) {
        self.pause = Pause::default();
    }

    /// The winning request for a monitor at `now`, if any is still active.
    pub fn winner(&self, monitor: &MonitorId, now: LocalDateTime) -> Option<(Source, u8)> {
        self.claims
            .get(monitor)?
            .iter()
            .rev()
            .find_map(|(source, claim)| claim.is_active(now).then_some((*source, claim.level)))
    }

    /// The winning brightness level for a monitor at `now`, if any.
    pub fn level_for(&self, monitor: &MonitorId, now: LocalDateTime) -> Option<u8> {
        self.winner(monitor, now).map(|(_, level)| level)
    }

    /// The source that currently wins a monitor at `now`, if any.
    pub fn source_for(&self, monitor: &MonitorId, now: LocalDateTime) -> Option<Source> {
        self.winner(monitor, now).map(|(source, _)| source)
    }

    /// Remove expired claims and clear a pause that has ended.
    pub fn expire(&mut self, now: LocalDateTime) {
        for claims in self.claims.values_mut() {
            claims.retain(|_, claim| claim.is_active(now));
        }
        self.claims.retain(|_, claims| !claims.is_empty());
        self.pause.resume_if_due(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(name: &str) -> MonitorId {
        MonitorId(name.into())
    }

    fn at(hour: u16, minute: u16) -> LocalDateTime {
        match LocalDateTime::new(2026, 6, 21, hour, minute, 8 * 60) {
            Some(time) => time,
            None => panic!("the test time should be valid"),
        }
    }

    fn requested(source: Source, level: u8) -> (MonitorId, Source, u8, Option<LocalDateTime>) {
        (monitor("MON-1"), source, level, None)
    }

    fn add(arbiter: &mut BrightnessArbiter, source: Source, level: u8) {
        let (id, source, level, until) = requested(source, level);
        arbiter.request(id, source, level, until);
    }

    #[test]
    fn sources_win_in_priority_order() {
        let id = monitor("MON-1");
        let now = at(12, 0);
        let mut arbiter = BrightnessArbiter::default();

        add(&mut arbiter, Source::Auto, 20);
        assert_eq!(arbiter.level_for(&id, now), Some(20));
        assert_eq!(arbiter.source_for(&id, now), Some(Source::Auto));

        add(&mut arbiter, Source::PerApp, 30);
        assert_eq!(arbiter.level_for(&id, now), Some(30));
        assert_eq!(arbiter.source_for(&id, now), Some(Source::PerApp));

        add(&mut arbiter, Source::Idle, 40);
        assert_eq!(arbiter.level_for(&id, now), Some(40));
        assert_eq!(arbiter.source_for(&id, now), Some(Source::Idle));

        add(&mut arbiter, Source::Manual, 50);
        assert_eq!(arbiter.level_for(&id, now), Some(50));
        assert_eq!(arbiter.source_for(&id, now), Some(Source::Manual));

        // Releasing the winner lets the next source take over.
        arbiter.release(&id, Source::Manual);
        assert_eq!(arbiter.level_for(&id, now), Some(40));
        arbiter.release_source(Source::Idle);
        assert_eq!(arbiter.level_for(&id, now), Some(30));
        arbiter.release(&id, Source::PerApp);
        assert_eq!(arbiter.level_for(&id, now), Some(20));
        arbiter.release_source(Source::Auto);
        assert_eq!(arbiter.level_for(&id, now), None);
        assert_eq!(arbiter.source_for(&id, now), None);
    }

    #[test]
    fn the_same_source_replaces_its_previous_request() {
        let id = monitor("MON-1");
        let now = at(12, 0);
        let mut arbiter = BrightnessArbiter::default();

        add(&mut arbiter, Source::Auto, 20);
        add(&mut arbiter, Source::Auto, 70);

        assert_eq!(arbiter.level_for(&id, now), Some(70));
    }

    #[test]
    fn requests_are_kept_per_monitor() {
        let first = monitor("MON-1");
        let second = monitor("MON-2");
        let now = at(12, 0);
        let mut arbiter = BrightnessArbiter::default();

        arbiter.request(first.clone(), Source::Auto, 20, None);
        arbiter.request(second.clone(), Source::Manual, 80, None);

        assert_eq!(arbiter.level_for(&first, now), Some(20));
        assert_eq!(arbiter.level_for(&second, now), Some(80));
        assert_eq!(arbiter.source_for(&first, now), Some(Source::Auto));
        assert_eq!(arbiter.source_for(&second, now), Some(Source::Manual));

        arbiter.release_source(Source::Manual);
        assert_eq!(arbiter.level_for(&first, now), Some(20));
        assert_eq!(arbiter.level_for(&second, now), None);
    }

    #[test]
    fn a_manual_claim_expires_at_the_pause_end() {
        let id = monitor("MON-1");
        let now = at(12, 0);
        let next = at(19, 0);
        let mut arbiter = BrightnessArbiter::default();

        let state = arbiter.pause_for_manual_change(PausePolicy::UntilNextChange, now, Some(next));
        assert_eq!(state, PauseState::PausedUntil(Some(next)));
        assert_eq!(arbiter.manual_until(now), Some(next));
        assert!(arbiter.is_paused(at(18, 59)));

        arbiter.request(id.clone(), Source::Manual, 40, arbiter.manual_until(now));
        arbiter.request(id.clone(), Source::Auto, 80, None);

        assert_eq!(arbiter.level_for(&id, at(18, 59)), Some(40));
        assert_eq!(arbiter.source_for(&id, at(18, 59)), Some(Source::Manual));
        assert!(!arbiter.is_paused(next));

        // At the pause end the manual claim no longer wins, and expires away.
        assert_eq!(arbiter.level_for(&id, next), Some(80));
        assert_eq!(arbiter.source_for(&id, next), Some(Source::Auto));
        arbiter.expire(next);
        assert_eq!(arbiter.source_for(&id, next), Some(Source::Auto));
    }

    #[test]
    fn an_hour_pause_expires_sixty_minutes_later() {
        let now = at(12, 0);
        let mut arbiter = BrightnessArbiter::default();

        arbiter.pause_for_manual_change(PausePolicy::OneHour, now, None);

        assert!(arbiter.is_paused(at(12, 59)));
        assert_eq!(arbiter.manual_until(now), Some(at(13, 0)));
        assert!(!arbiter.is_paused(at(13, 0)));

        arbiter.expire(at(13, 0));
        assert_eq!(arbiter.pause_state(), PauseState::Running);
    }

    #[test]
    fn turning_auto_off_keeps_the_manual_request() {
        let id = monitor("MON-1");
        let now = at(12, 0);
        let mut arbiter = BrightnessArbiter::default();

        let state = arbiter.pause_for_manual_change(PausePolicy::TurnOff, now, None);
        assert_eq!(state, PauseState::TurnOff);
        assert_eq!(arbiter.manual_until(now), None);

        arbiter.request(id.clone(), Source::Manual, 35, None);
        arbiter.request(id.clone(), Source::Auto, 70, None);
        assert_eq!(arbiter.level_for(&id, at(23, 59)), Some(35));
    }

    #[test]
    fn a_source_turning_off_releases_its_claims_everywhere() {
        let first = monitor("MON-1");
        let second = monitor("MON-2");
        let now = at(12, 0);
        let mut arbiter = BrightnessArbiter::default();

        arbiter.request(first.clone(), Source::Auto, 20, None);
        arbiter.request(second.clone(), Source::Auto, 30, None);
        arbiter.request(first.clone(), Source::PerApp, 40, None);

        arbiter.release_source(Source::Auto);

        assert_eq!(arbiter.level_for(&first, now), Some(40));
        assert_eq!(arbiter.level_for(&second, now), None);
        assert_eq!(arbiter.source_for(&second, now), None);
    }

    #[test]
    fn clear_forgets_requests_and_the_pause() {
        let id = monitor("MON-1");
        let now = at(12, 0);
        let mut arbiter = BrightnessArbiter::default();

        arbiter.pause_for_manual_change(PausePolicy::OneHour, now, None);
        arbiter.request(id.clone(), Source::Auto, 50, None);
        arbiter.clear();

        assert_eq!(arbiter.level_for(&id, now), None);
        assert!(!arbiter.is_paused(now));
        assert_eq!(arbiter.pause_state(), PauseState::Running);
    }

    #[test]
    fn levels_are_clamped_to_one_hundred() {
        let id = monitor("MON-1");
        let now = at(12, 0);
        let mut arbiter = BrightnessArbiter::default();

        arbiter.request(id.clone(), Source::Auto, 250, None);

        assert_eq!(arbiter.level_for(&id, now), Some(100));
    }

    #[test]
    fn an_empty_arbiter_has_no_winner() {
        let arbiter = BrightnessArbiter::default();

        assert_eq!(arbiter.level_for(&monitor("MON-1"), at(12, 0)), None);
        assert_eq!(arbiter.source_for(&monitor("MON-1"), at(12, 0)), None);
    }
}
