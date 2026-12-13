//! Linked brightness: one master level plus a per-monitor offset.
//!
//! The offset is a monitor's level minus the master. Moving the master keeps
//! every offset, so the gaps between the screens stay the same. Every target is
//! clamped to 0-100; a screen that is clamped keeps its offset, so it returns
//! to the same gap when the master comes back into range.
//!
//! This module is pure logic. The app sends the targets it computes to the
//! worker thread, which writes and clamps them like every other value.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::monitors::MonitorId;

/// Highest brightness level, as a percentage.
pub const MAX_LEVEL: u8 = 100;

/// Master level used until the user moves the master slider.
pub const DEFAULT_MASTER: u8 = 50;

/// Linked brightness settings, stored under `[linked]` in the settings file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LinkedConfig {
    /// The master level, 0-100.
    pub master: u8,
    /// Offset from the master for each monitor, keyed by [`MonitorId`] text.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub offsets: BTreeMap<String, i16>,
}

impl Default for LinkedConfig {
    fn default() -> Self {
        Self {
            master: DEFAULT_MASTER,
            offsets: BTreeMap::new(),
        }
    }
}

impl LinkedConfig {
    /// The master level, clamped to 0-100.
    pub fn master_level(&self) -> u8 {
        self.master.min(MAX_LEVEL)
    }

    /// Set the master level, clamped to 0-100.
    pub fn set_master(&mut self, level: u8) {
        self.master = level.min(MAX_LEVEL);
    }

    /// The offset saved for this monitor.
    pub fn offset(&self, id: &MonitorId) -> Option<i16> {
        self.offsets.get(&id.0).copied()
    }

    /// The brightness this monitor should use at the current master.
    pub fn target(&self, id: &MonitorId) -> Option<u8> {
        let offset = self.offset(id)?;
        Some(level_at(self.master_level(), offset))
    }

    /// Every known monitor's target, from the saved offsets.
    pub fn targets(&self) -> BTreeMap<MonitorId, u8> {
        self.offsets
            .iter()
            .map(|(id, offset)| {
                (
                    MonitorId(id.clone()),
                    level_at(self.master_level(), *offset),
                )
            })
            .collect()
    }

    /// Capture every offset from the monitors that are connected now.
    ///
    /// The master becomes the brightest connected screen's level, so every
    /// offset is zero or negative and the whole slider range does something.
    /// Monitors missing from `levels` are dropped. Call this when linked
    /// brightness is turned on, or after values are recaptured.
    pub fn capture(&mut self, levels: impl IntoIterator<Item = (MonitorId, u8)>) {
        let levels: BTreeMap<String, u8> = levels
            .into_iter()
            .map(|(id, level)| (id.0, level.min(MAX_LEVEL)))
            .collect();
        let master = levels.values().copied().max().unwrap_or(0);
        self.set_master(master);
        let master = i32::from(master);
        self.offsets = levels
            .into_iter()
            .map(|(id, level)| (id, (i32::from(level) - master) as i16))
            .collect();
    }

    /// Update the monitor list: drop removed monitors and give monitors added
    /// later the offset that keeps their current level.
    ///
    /// Existing offsets are never changed, so a per-screen edit is kept.
    /// Returns `true` when the offset list changed.
    pub fn sync(&mut self, levels: impl IntoIterator<Item = (MonitorId, u8)>) -> bool {
        let levels: BTreeMap<String, u8> = levels
            .into_iter()
            .map(|(id, level)| (id.0, level.min(MAX_LEVEL)))
            .collect();
        // Nothing captured yet (for example the feature was switched on in
        // config.toml): start from the brightest screen, like turning it on.
        if self.offsets.is_empty() {
            if levels.is_empty() {
                return false;
            }
            self.capture(levels.into_iter().map(|(id, level)| (MonitorId(id), level)));
            return true;
        }
        let before = self.offsets.clone();
        self.offsets.retain(|id, _| levels.contains_key(id));
        let master = i32::from(self.master_level());
        for (id, level) in levels {
            self.offsets
                .entry(id)
                .or_insert((i32::from(level) - master) as i16);
        }
        self.offsets != before
    }

    /// Change one monitor's level while the master stays where it is.
    ///
    /// This is what a per-screen slider move does: it changes that screen's
    /// gap, not the master.
    pub fn set_screen(&mut self, id: &MonitorId, level: u8) {
        let offset = i32::from(level.min(MAX_LEVEL)) - i32::from(self.master_level());
        self.offsets.insert(id.0.clone(), offset as i16);
    }
}

/// A target level for one monitor, clamped to 0-100.
fn level_at(master: u8, offset: i16) -> u8 {
    let level = i32::from(master) + i32::from(offset);
    level.clamp(0, i32::from(MAX_LEVEL)) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(name: &str) -> MonitorId {
        MonitorId(name.into())
    }

    fn captured(levels: impl IntoIterator<Item = (MonitorId, u8)>) -> LinkedConfig {
        let mut linked = LinkedConfig::default();
        linked.capture(levels);
        linked
    }

    #[test]
    fn capture_at_zero_starts_the_master_at_zero() {
        let laptop = monitor("LAPTOP");
        let msi = monitor("MSI");
        let linked = captured([(laptop.clone(), 0), (msi.clone(), 0)]);

        assert_eq!(linked.master_level(), 0);
        assert_eq!(linked.offset(&laptop), Some(0));
        assert_eq!(linked.offset(&msi), Some(0));
        assert_eq!(linked.targets(), BTreeMap::from([(laptop, 0), (msi, 0)]));
    }

    #[test]
    fn capture_uses_the_brightest_screen_as_master() {
        let laptop = monitor("LAPTOP");
        let msi = monitor("MSI");
        let linked = captured([(laptop.clone(), 50), (msi.clone(), 80)]);

        assert_eq!(linked.master_level(), 80);
        assert_eq!(linked.offset(&laptop), Some(-30));
        assert_eq!(linked.offset(&msi), Some(0));
        assert_eq!(linked.target(&laptop), Some(50));
        assert_eq!(linked.target(&msi), Some(80));
    }

    #[test]
    fn moving_the_master_from_zero_changes_the_screens_at_once() {
        let laptop = monitor("LAPTOP");
        let msi = monitor("MSI");
        let mut linked = captured([(laptop.clone(), 0), (msi.clone(), 0)]);

        linked.set_master(10);
        assert_eq!(linked.target(&laptop), Some(10));
        assert_eq!(linked.target(&msi), Some(10));

        linked.set_master(25);
        assert_eq!(linked.targets(), BTreeMap::from([(laptop, 25), (msi, 25)]));
    }

    #[test]
    fn moving_the_master_keeps_the_gaps_and_clamps_each_target() {
        let laptop = monitor("LAPTOP");
        let msi = monitor("MSI");
        let mut linked = captured([(laptop.clone(), 50), (msi.clone(), 80)]);

        linked.set_master(100);
        assert_eq!(linked.target(&laptop), Some(70));
        assert_eq!(linked.target(&msi), Some(100));

        // Coming back into range restores the gap.
        linked.set_master(80);
        assert_eq!(linked.target(&laptop), Some(50));
        assert_eq!(linked.target(&msi), Some(80));

        linked.set_master(30);
        // The laptop would be 0, so it is clamped and keeps its gap of 30.
        assert_eq!(linked.target(&laptop), Some(0));
        assert_eq!(linked.target(&msi), Some(30));

        linked.set_master(50);
        assert_eq!(linked.target(&laptop), Some(20));
        assert_eq!(linked.target(&msi), Some(50));
    }

    #[test]
    fn a_target_below_zero_is_clamped_and_keeps_its_offset() {
        let msi = monitor("MSI");
        let mut linked = captured([(msi.clone(), 30), (monitor("LAPTOP"), 50)]);

        linked.set_master(20);
        assert_eq!(linked.target(&msi), Some(0));
        assert_eq!(linked.offset(&msi), Some(-20));

        linked.set_master(50);
        assert_eq!(linked.target(&msi), Some(30));
    }

    #[test]
    fn a_per_screen_edit_changes_only_that_offset() {
        let laptop = monitor("LAPTOP");
        let msi = monitor("MSI");
        let mut linked = captured([(laptop.clone(), 50), (msi.clone(), 80)]);

        linked.set_screen(&msi, 40);

        assert_eq!(linked.master_level(), 80);
        assert_eq!(linked.offset(&msi), Some(-40));
        assert_eq!(linked.target(&msi), Some(40));
        // The other screen did not move.
        assert_eq!(linked.offset(&laptop), Some(-30));
        assert_eq!(linked.target(&laptop), Some(50));
    }

    #[test]
    fn new_monitors_keep_their_level_and_removed_ones_are_dropped() {
        let first = monitor("FIRST");
        let gone = monitor("GONE");
        let added = monitor("ADDED");
        let mut linked = captured([(first.clone(), 60), (gone.clone(), 80)]);

        let changed = linked.sync([(first.clone(), 65), (added.clone(), 40)]);

        assert!(changed);
        assert_eq!(linked.offset(&gone), None);
        // An existing offset is kept as it was.
        assert_eq!(linked.offset(&first), Some(-20));
        // A monitor added later gets offset = its current level - master.
        assert_eq!(linked.offset(&added), Some(-40));
        assert_eq!(linked.target(&added), Some(40));
        assert!(!linked.sync([(first, 65), (added, 40)]));
    }

    #[test]
    fn recapturing_uses_the_new_brightest_screen_as_master() {
        let first = monitor("FIRST");
        let second = monitor("SECOND");
        let mut linked = captured([(first.clone(), 20), (second.clone(), 40)]);
        assert_eq!(linked.master_level(), 40);

        linked.capture([(first.clone(), 10), (second.clone(), 70)]);

        assert_eq!(linked.master_level(), 70);
        assert_eq!(linked.offset(&first), Some(-60));
        assert_eq!(linked.offset(&second), Some(0));
        assert_eq!(
            linked.targets(),
            BTreeMap::from([(first, 10), (second, 70)])
        );
    }

    #[test]
    fn an_out_of_range_master_still_gives_safe_targets() {
        let msi = monitor("MSI");
        let mut linked = captured([(msi.clone(), 50)]);
        linked.master = 250;

        assert_eq!(linked.master_level(), 100);
        assert_eq!(linked.target(&msi), Some(100));

        linked.set_master(250);
        assert_eq!(linked.master, 100);
    }

    #[test]
    fn first_sync_without_offsets_starts_at_the_brightest_screen() {
        let mut linked = LinkedConfig::default();
        assert!(linked.sync([(MonitorId("a".into()), 50), (MonitorId("b".into()), 80),]));
        assert_eq!(linked.master_level(), 80);
        assert_eq!(linked.offset(&MonitorId("a".into())), Some(-30));
        assert_eq!(linked.offset(&MonitorId("b".into())), Some(0));
    }

    #[test]
    fn first_sync_with_no_screens_changes_nothing() {
        let mut linked = LinkedConfig::default();
        assert!(!linked.sync(std::iter::empty()));
        assert!(linked.offsets.is_empty());
    }
}
