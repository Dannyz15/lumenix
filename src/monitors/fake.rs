//! In-memory test backend.
//!
//! [`FakeBackend`] simulates monitors so logic can be tested without touching
//! real screens (CI never has real screens). It can simulate:
//! - an MSI PRO MP251-like DDC monitor (with its real capabilities string,
//!   including input-source and power-mode controls),
//! - a laptop panel (brightness only, no capabilities),
//! - a USB HID monitor (brightness only, USB badge and note),
//! - a fake picture monitor with display mode, image mode, colour temperature,
//!   saturation, hue, RGB black levels, sharpness, gamma, scaling and a
//!   quirk-provided Blue light vendor code,
//! - unsupported codes, slow replies, injected failures, lying controls,
//!   presets that switch to Custom on gain writes, and values the monitor
//!   changes by itself.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::time::Duration;

use super::{
    Backend, BackendKind, BrightnessChange, Error, MonitorId, MonitorInfo, Result, VcpCode,
    VcpValue, check_write, vcp,
};

/// Real capabilities string reported by an MSI PRO MP251 E14L (read 2026-12-11).
pub const MSI_MP251_CAPS: &str = "(prot(monitor)type(LCD)model(CND)cmds(01 02 03 07 0C E3 F3)vcp(04 10 12 14(04 05 08 0B) 16 18 1A 60(01 11) CC(01 02 03 04 05 06 07 08 09 0A 0B 0C 0D 0F 12 13 14 18 19 1A 1D 1E 21 23 24 25 30 31 32) D6(05))mswhql(1)asset_eep(40)mccs_ver(2.2))";

/// Capabilities string of the simulated picture monitor used by `--fake`.
///
/// Lists display mode `0xDC` (Standard/Default, Productivity, Movie, Games),
/// image mode `0xDB`, colour temperature `0x0C`, RGB black levels `0x6C`/`0x6E`/
/// `0x70`, scaling `0x86`, saturation `0x8A`, hue `0x90`, sharpness `0x87`
/// and gamma `0x72`. The `0xE3` Blue light vendor code and the image-mode
/// names come from the matching `quirks/fake.toml` entry.
pub const PICTURE_MONITOR_CAPS: &str = "type(LCD)model(PIC)vcp(10 12 0C 6C 6E 70 86(01 02 03 04 05) 8A 90 DB(01 02 03) DC(00 01 03 05) 87 72)";

/// One simulated monitor.
#[derive(Debug, Clone)]
pub struct FakeMonitor {
    pub info: MonitorInfo,
    pub caps: Option<String>,
    /// Supported codes with their `(current, max)` values.
    pub values: HashMap<VcpCode, VcpValue>,
    /// Codes the monitor claims in its caps string but doesn't really support.
    /// Reads fail and writes are ignored without changing the value.
    pub lying: BTreeSet<VcpCode>,
    /// Writing any RGB gain switches the colour preset to Custom (`0x0B`),
    /// like the user's MSI PRO MP251.
    pub gains_switch_preset: bool,
    /// After the first read of this code the monitor changes it to this value
    /// by itself.
    pub self_change: Option<(VcpCode, u16)>,
}

impl FakeMonitor {
    /// A DDC monitor matching the user's MSI PRO MP251 E14L.
    pub fn msi_mp251() -> Self {
        let mut values = HashMap::new();
        let mut set = |code: VcpCode, current: u16, max: u16| {
            values.insert(code, VcpValue { current, max });
        };
        set(vcp::BRIGHTNESS, 50, 100);
        set(vcp::CONTRAST, 70, 100);
        set(vcp::COLOR_PRESET, 0x05, 0x0B);
        set(vcp::RED_GAIN, 50, 100);
        set(vcp::GREEN_GAIN, 50, 100);
        set(vcp::BLUE_GAIN, 50, 100);
        set(vcp::INPUT_SOURCE, 0x11, 0x11);
        set(vcp::POWER_MODE, 0x01, 0x05);
        Self {
            info: MonitorInfo {
                id: MonitorId(r"DISPLAY\CND60D2\FAKE".into()),
                name: "MSI PRO MP251".into(),
                kind: BackendKind::Fake,
                silent: false,
            },
            caps: Some(MSI_MP251_CAPS.into()),
            values,
            lying: BTreeSet::new(),
            gains_switch_preset: false,
            self_change: None,
        }
    }

    /// A laptop panel: brightness only, no capabilities string.
    pub fn laptop_panel() -> Self {
        let mut values = HashMap::new();
        values.insert(
            vcp::BRIGHTNESS,
            VcpValue {
                current: 80,
                max: 100,
            },
        );
        Self {
            info: MonitorInfo {
                id: MonitorId(r"DISPLAY\CMN1621\FAKE".into()),
                name: "Laptop screen".into(),
                kind: BackendKind::Fake,
                silent: false,
            },
            caps: None,
            values,
            lying: BTreeSet::new(),
            gains_switch_preset: false,
            self_change: None,
        }
    }

    /// A fake USB HID monitor: brightness only, no capabilities string.
    pub fn usb_monitor() -> Self {
        let mut values = HashMap::new();
        values.insert(
            vcp::BRIGHTNESS,
            VcpValue {
                current: 60,
                max: 100,
            },
        );
        Self {
            info: MonitorInfo {
                id: MonitorId(r"USB\VID_05AC&PID_1114\FAKE".into()),
                name: "Apple Studio Display (fake)".into(),
                kind: BackendKind::Usb,
                silent: false,
            },
            caps: None,
            values,
            lying: BTreeSet::new(),
            gains_switch_preset: false,
            self_change: None,
        }
    }

    /// A monitor with picture controls for trying the card in `--fake` mode.
    ///
    /// Display mode is Movie, image mode Vivid, colour temperature 6500K,
    /// saturation 60, hue 50, black level 50 on all three channels, scaling
    /// No scaling, sharpness 60, gamma 2 and Blue light Low; the Blue light
    /// vendor code comes from the matching built-in quirk.
    pub fn picture_monitor() -> Self {
        let mut values = HashMap::new();
        let mut set = |code: VcpCode, current: u16, max: u16| {
            values.insert(code, VcpValue { current, max });
        };
        set(vcp::BRIGHTNESS, 65, 100);
        set(vcp::CONTRAST, 75, 100);
        set(vcp::COLOR_TEMPERATURE, 6500, 9300);
        set(vcp::RED_BLACK_LEVEL, 50, 100);
        set(vcp::GREEN_BLACK_LEVEL, 50, 100);
        set(vcp::BLUE_BLACK_LEVEL, 50, 100);
        set(vcp::SCALING, 0x01, 0x05);
        set(vcp::SATURATION, 60, 100);
        set(vcp::HUE, 50, 100);
        set(vcp::IMAGE_MODE, 0x02, 0x03);
        set(vcp::DISPLAY_MODE, 0x03, 0x05);
        set(vcp::SHARPNESS, 60, 100);
        set(vcp::GAMMA, 2, 5);
        set(VcpCode(0xE3), 1, 2);
        Self {
            info: MonitorInfo {
                id: MonitorId(r"DISPLAY\FAK0110\FAKE".into()),
                name: "Fake Picture Monitor".into(),
                kind: BackendKind::Fake,
                silent: false,
            },
            caps: Some(PICTURE_MONITOR_CAPS.into()),
            values,
            lying: BTreeSet::new(),
            gains_switch_preset: false,
            self_change: None,
        }
    }
}

/// In-memory [`Backend`] for tests and for running the UI without real monitors.
#[derive(Debug, Default)]
pub struct FakeBackend {
    monitors: Vec<FakeMonitor>,
    /// Number of upcoming calls that will fail with [`Error::NoResponse`].
    fail_next: u32,
    /// Artificial delay per call, to simulate slow DDC/CI.
    delay: Option<Duration>,
    /// Brightness changes made outside Lumenix, waiting to be reported.
    external_brightness: VecDeque<BrightnessChange>,
    /// How many upcoming writes are accepted but not applied.
    drop_writes: u32,
    /// How many reads after a write still answer with the old value.
    late_reads: u32,
    /// Old values still being answered, with the reads left.
    settling: HashMap<(MonitorId, VcpCode), (VcpValue, u32)>,
    /// Every successful write, in order: `(monitor, code, value)`.
    pub writes: Vec<(MonitorId, VcpCode, u16)>,
}

impl FakeBackend {
    pub fn new(monitors: Vec<FakeMonitor>) -> Self {
        Self {
            monitors,
            ..Self::default()
        }
    }

    /// The simulated `--fake` setup: MSI PRO MP251, laptop panel, picture
    /// monitor and fake USB monitor.
    pub fn user_setup() -> Self {
        Self::new(vec![
            FakeMonitor::msi_mp251(),
            FakeMonitor::laptop_panel(),
            FakeMonitor::picture_monitor(),
            FakeMonitor::usb_monitor(),
        ])
    }

    /// Make the next `n` calls fail with [`Error::NoResponse`].
    pub fn fail_next(&mut self, n: u32) {
        self.fail_next = n;
    }

    /// Add an artificial delay to every call.
    pub fn set_delay(&mut self, delay: Option<Duration>) {
        self.delay = delay;
    }

    /// Simulate a slow monitor that takes `delay` to answer every call.
    pub fn slow_replies(&mut self, delay: Duration) {
        self.set_delay(Some(delay));
    }

    /// Simulate a busy monitor: the next `n` writes seem to work but are lost.
    pub fn drop_writes(&mut self, n: u32) {
        self.drop_writes = n;
    }

    /// Simulate a monitor that takes a while to apply a write: the next `reads`
    /// reads of that code still answer with the old value.
    pub fn late_replies(&mut self, reads: u32) {
        self.late_reads = reads;
    }

    /// Replace a monitor's capabilities string.
    ///
    /// `None` or an empty string simulates a monitor with missing caps.
    pub fn set_caps(&mut self, id: &MonitorId, caps: Option<&str>) -> Result<()> {
        self.monitor_mut(id)?.caps = caps.map(str::to_owned);
        Ok(())
    }

    /// Make a monitor claim a VCP code in its caps string that doesn't work.
    ///
    /// Reads fail and writes are ignored, like a cheap monitor that lies in
    /// its capabilities string.
    pub fn lie_about(&mut self, id: &MonitorId, code: VcpCode) -> Result<()> {
        self.monitor_mut(id)?.lying.insert(code);
        Ok(())
    }

    /// Emulate a monitor where writing any RGB gain switches colour preset
    /// `0x14` to Custom (`0x0B`).
    pub fn gains_switch_preset(&mut self, id: &MonitorId) -> Result<()> {
        self.monitor_mut(id)?.gains_switch_preset = true;
        Ok(())
    }

    /// Make a monitor change one of its values by itself right after that
    /// code is read.
    pub fn change_after_read(&mut self, id: &MonitorId, code: VcpCode, value: u16) -> Result<()> {
        self.monitor_mut(id)?.self_change = Some((code, value));
        Ok(())
    }

    /// Simulate a brightness change made in Windows, not by Lumenix.
    ///
    /// Updates the monitor's brightness and queues an external change event.
    /// Unlike [`Backend::set_brightness`], it is not recorded in [`Self::writes`].
    pub fn change_brightness_externally(&mut self, id: &MonitorId, value: u16) -> Result<()> {
        let (max, value) = {
            let monitor = self.monitor_mut(id)?;
            let entry = monitor
                .values
                .get_mut(&vcp::BRIGHTNESS)
                .ok_or(Error::Unsupported(vcp::BRIGHTNESS))?;
            check_write(vcp::BRIGHTNESS, value, entry.max)?;
            entry.current = value;
            (entry.max, value)
        };
        self.external_brightness.push_back(BrightnessChange {
            id: id.clone(),
            value: VcpValue {
                current: value,
                max,
            },
        });
        Ok(())
    }

    /// Simulate unplugging a monitor.
    pub fn unplug(&mut self, id: &MonitorId) {
        self.monitors.retain(|m| &m.info.id != id);
    }

    /// Simulate plugging a monitor in.
    pub fn plug(&mut self, monitor: FakeMonitor) {
        self.monitors.push(monitor);
    }

    fn before_call(&mut self, id: Option<&MonitorId>) -> Result<()> {
        if let Some(d) = self.delay {
            std::thread::sleep(d);
        }
        if self.fail_next > 0 {
            self.fail_next -= 1;
            return Err(Error::NoResponse(
                id.cloned().unwrap_or_else(|| MonitorId("*".into())),
            ));
        }
        Ok(())
    }

    fn monitor_mut(&mut self, id: &MonitorId) -> Result<&mut FakeMonitor> {
        self.monitors
            .iter_mut()
            .find(|m| &m.info.id == id)
            .ok_or_else(|| Error::NotFound(id.clone()))
    }
}

impl Backend for FakeBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Fake
    }

    fn enumerate(&mut self) -> Result<Vec<MonitorInfo>> {
        self.before_call(None)?;
        Ok(self.monitors.iter().map(|m| m.info.clone()).collect())
    }

    fn capabilities(&mut self, id: &MonitorId) -> Result<Option<String>> {
        self.before_call(Some(id))?;
        Ok(self.monitor_mut(id)?.caps.clone())
    }

    fn get_vcp(&mut self, id: &MonitorId, code: VcpCode) -> Result<VcpValue> {
        self.before_call(Some(id))?;
        if let Some((old, left)) = self.settling.get_mut(&(id.clone(), code))
            && *left > 0
        {
            *left -= 1;
            return Ok(*old);
        }
        let monitor = self.monitor_mut(id)?;
        if monitor.lying.contains(&code) {
            return Err(Error::Unsupported(code));
        }
        let value = monitor
            .values
            .get(&code)
            .copied()
            .ok_or(Error::Unsupported(code))?;
        if let Some((changed_code, changed_value)) = monitor.self_change
            && changed_code == code
        {
            monitor.self_change = None;
            if let Some(entry) = monitor.values.get_mut(&changed_code) {
                entry.current = changed_value;
            }
        }
        Ok(value)
    }

    fn set_vcp(&mut self, id: &MonitorId, code: VcpCode, value: u16) -> Result<()> {
        self.before_call(Some(id))?;
        if self.drop_writes > 0 {
            self.drop_writes -= 1;
            return Ok(());
        }
        let late_reads = self.late_reads;
        let monitor = self.monitor_mut(id)?;
        if monitor.lying.contains(&code) {
            // The monitor says it worked but ignored the write.
            return Ok(());
        }
        let old;
        {
            let entry = monitor
                .values
                .get_mut(&code)
                .ok_or(Error::Unsupported(code))?;
            check_write(code, value, entry.max)?;
            old = *entry;
            entry.current = value;
        }
        if monitor.gains_switch_preset
            && matches!(code, vcp::RED_GAIN | vcp::GREEN_GAIN | vcp::BLUE_GAIN)
            && let Some(preset) = monitor.values.get_mut(&vcp::COLOR_PRESET)
        {
            preset.current = vcp::PRESET_USER_1;
        }
        if late_reads > 0 {
            self.settling.insert((id.clone(), code), (old, late_reads));
        }
        self.writes.push((id.clone(), code, value));
        Ok(())
    }

    fn watches_brightness(&self) -> bool {
        true
    }

    fn take_external_brightness(&mut self) -> Vec<BrightnessChange> {
        self.external_brightness.drain(..).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msi_id() -> MonitorId {
        FakeMonitor::msi_mp251().info.id
    }

    #[test]
    fn enumerates_user_setup() {
        let mut b = FakeBackend::user_setup();
        let names: Vec<String> = b
            .enumerate()
            .unwrap_or_default()
            .into_iter()
            .map(|m| m.name)
            .collect();
        assert_eq!(
            names,
            vec![
                "MSI PRO MP251",
                "Laptop screen",
                "Fake Picture Monitor",
                "Apple Studio Display (fake)"
            ]
        );
    }

    #[test]
    fn picture_monitor_lists_its_controls_and_msi_is_unchanged() {
        let msi = FakeMonitor::msi_mp251();
        assert_eq!(msi.caps.as_deref(), Some(MSI_MP251_CAPS));
        assert!(!msi.values.contains_key(&vcp::DISPLAY_MODE));
        assert!(!msi.values.contains_key(&vcp::SHARPNESS));
        assert!(!msi.values.contains_key(&vcp::GAMMA));
        assert!(!msi.values.contains_key(&VcpCode(0xE3)));

        let picture = FakeMonitor::picture_monitor();
        assert_eq!(picture.info.name, "Fake Picture Monitor");
        let caps = crate::monitors::caps::parse(picture.caps.as_deref().unwrap_or_default())
            .unwrap_or_else(|error| panic!("the picture caps should parse: {error}"));
        assert_eq!(
            caps.allowed_values(vcp::DISPLAY_MODE),
            Some(&[0x00u16, 0x01, 0x03, 0x05][..])
        );
        assert!(caps.supports(vcp::SHARPNESS));
        assert!(caps.supports(vcp::GAMMA));
        assert_eq!(
            caps.allowed_values(vcp::SCALING),
            Some(&[0x01u16, 0x02, 0x03, 0x04, 0x05][..])
        );
        assert_eq!(
            caps.allowed_values(vcp::IMAGE_MODE),
            Some(&[0x01u16, 0x02, 0x03][..])
        );
        for code in [
            vcp::COLOR_TEMPERATURE,
            vcp::RED_BLACK_LEVEL,
            vcp::GREEN_BLACK_LEVEL,
            vcp::BLUE_BLACK_LEVEL,
            vcp::SATURATION,
            vcp::HUE,
        ] {
            assert!(caps.supports(code), "picture monitor should list {code}");
            assert!(picture.values.contains_key(&code));
        }
        assert_eq!(
            picture.values.get(&vcp::COLOR_TEMPERATURE).copied(),
            Some(VcpValue {
                current: 6500,
                max: 9300
            })
        );
        assert_eq!(
            picture
                .values
                .get(&vcp::DISPLAY_MODE)
                .map(|value| value.current),
            Some(0x03)
        );
        assert_eq!(
            picture
                .values
                .get(&vcp::IMAGE_MODE)
                .map(|value| value.current),
            Some(0x02)
        );
        assert_eq!(
            picture
                .values
                .get(&VcpCode(0xE3))
                .map(|value| (value.current, value.max)),
            Some((1, 2))
        );
    }

    #[test]
    fn read_write_round_trip() -> Result<()> {
        let mut b = FakeBackend::user_setup();
        let id = msi_id();
        b.set_brightness(&id, 30)?;
        assert_eq!(
            b.get_brightness(&id)?,
            VcpValue {
                current: 30,
                max: 100
            }
        );
        assert_eq!(b.writes, vec![(id, vcp::BRIGHTNESS, 30)]);
        Ok(())
    }

    #[test]
    fn rejects_out_of_range_and_unsupported() {
        let mut b = FakeBackend::user_setup();
        let id = msi_id();
        assert!(matches!(
            b.set_vcp(&id, vcp::BRIGHTNESS, 101),
            Err(Error::OutOfRange { .. })
        ));
        assert_eq!(
            b.get_vcp(&id, vcp::DISPLAY_MODE),
            Err(Error::Unsupported(vcp::DISPLAY_MODE))
        );
        assert!(b.writes.is_empty());
    }

    #[test]
    fn laptop_has_no_caps_and_brightness_only() -> Result<()> {
        let mut b = FakeBackend::user_setup();
        let id = FakeMonitor::laptop_panel().info.id;
        assert_eq!(b.capabilities(&id)?, None);
        assert_eq!(
            b.get_vcp(&id, vcp::CONTRAST),
            Err(Error::Unsupported(vcp::CONTRAST))
        );
        assert_eq!(
            b.get_vcp(&id, vcp::INPUT_SOURCE),
            Err(Error::Unsupported(vcp::INPUT_SOURCE))
        );
        assert_eq!(
            b.get_vcp(&id, vcp::POWER_MODE),
            Err(Error::Unsupported(vcp::POWER_MODE))
        );
        Ok(())
    }

    #[test]
    fn msi_switches_input_and_turns_off() -> Result<()> {
        let mut b = FakeBackend::user_setup();
        let id = msi_id();

        assert_eq!(b.get_vcp(&id, vcp::INPUT_SOURCE)?.current, 0x11);
        b.set_vcp(&id, vcp::INPUT_SOURCE, 0x01)?;
        assert_eq!(b.get_vcp(&id, vcp::INPUT_SOURCE)?.current, 0x01);

        b.set_vcp(&id, vcp::POWER_MODE, 0x05)?;
        assert_eq!(b.get_vcp(&id, vcp::POWER_MODE)?.current, 0x05);
        assert_eq!(
            b.writes,
            vec![
                (id.clone(), vcp::INPUT_SOURCE, 0x01),
                (id, vcp::POWER_MODE, 0x05),
            ]
        );
        Ok(())
    }

    #[test]
    fn injected_failures_then_recovery() {
        let mut b = FakeBackend::user_setup();
        let id = msi_id();
        b.fail_next(2);
        assert_eq!(b.get_brightness(&id), Err(Error::NoResponse(id.clone())));
        assert_eq!(b.get_brightness(&id), Err(Error::NoResponse(id.clone())));
        assert!(b.get_brightness(&id).is_ok());
    }

    #[test]
    fn unplug_and_replug() {
        let mut b = FakeBackend::user_setup();
        let id = msi_id();
        b.unplug(&id);
        assert_eq!(b.get_brightness(&id), Err(Error::NotFound(id.clone())));
        b.plug(FakeMonitor::msi_mp251());
        assert!(b.get_brightness(&id).is_ok());
    }

    #[test]
    fn lying_caps_and_slow_modes() -> Result<()> {
        let mut b = FakeBackend::user_setup();
        let id = msi_id();

        b.lie_about(&id, vcp::CONTRAST)?;
        assert_eq!(
            b.get_vcp(&id, vcp::CONTRAST),
            Err(Error::Unsupported(vcp::CONTRAST))
        );
        b.set_vcp(&id, vcp::CONTRAST, 30)?;
        assert!(b.writes.is_empty(), "a lying write changes nothing");

        b.set_caps(&id, None)?;
        assert_eq!(b.capabilities(&id)?, None);
        b.set_caps(&id, Some("vcp(10)"))?;
        assert_eq!(b.capabilities(&id)?, Some("vcp(10)".into()));

        b.slow_replies(Duration::from_millis(1));
        assert!(b.get_brightness(&id).is_ok());
        Ok(())
    }

    #[test]
    fn external_brightness_changes_are_queued_without_a_write() -> Result<()> {
        let mut b = FakeBackend::new(vec![FakeMonitor::laptop_panel()]);
        let id = FakeMonitor::laptop_panel().info.id;

        b.change_brightness_externally(&id, 35)?;

        assert_eq!(
            b.get_brightness(&id)?,
            VcpValue {
                current: 35,
                max: 100
            }
        );
        assert!(b.writes.is_empty());
        assert_eq!(
            b.take_external_brightness(),
            vec![BrightnessChange {
                id: id.clone(),
                value: VcpValue {
                    current: 35,
                    max: 100
                }
            }]
        );
        assert!(b.take_external_brightness().is_empty());
        Ok(())
    }

    #[test]
    fn gain_writes_can_switch_the_preset_and_values_can_change_by_themselves() -> Result<()> {
        let mut b = FakeBackend::user_setup();
        let id = msi_id();
        assert_eq!(b.get_vcp(&id, vcp::COLOR_PRESET)?.current, 0x05);

        b.gains_switch_preset(&id)?;
        b.set_vcp(&id, vcp::RED_GAIN, 50)?;
        assert_eq!(
            b.get_vcp(&id, vcp::COLOR_PRESET)?.current,
            vcp::PRESET_USER_1
        );

        b.change_after_read(&id, vcp::CONTRAST, 20)?;
        assert_eq!(b.get_vcp(&id, vcp::CONTRAST)?.current, 70);
        assert_eq!(b.get_vcp(&id, vcp::CONTRAST)?.current, 20);
        Ok(())
    }
}
