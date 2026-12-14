//! Input sources and monitor power, per MCCS.
//!
//! VCP `0x60` is the input source. The monitor lists the values it accepts in
//! its capabilities string, for example `60(01 11)` for VGA-1 and HDMI-1.
//! [`name`] turns such a value into the label the UI shows.
//!
//! VCP `0xD6` is the power mode. `05` means DPM off: the monitor turns off and
//! wakes again when it receives a signal. A monitor declares it as `D6(05)`.
//! Both are optional, so a monitor without them simply offers no input or power
//! control.
//!
//! This module is pure: it reads the parsed capabilities and never talks to a
//! monitor. The app checks every write with
//! [`check_write`](crate::monitors::check_write) before sending it.

use super::caps::Capabilities;
use super::{VcpCode, vcp};

/// The VCP `0xD6` value that turns a monitor off (DPM off).
pub const POWER_OFF: u16 = 0x05;

/// The values a monitor lists for a VCP code, in the order it declared them.
///
/// An empty slice means the monitor doesn't offer that control.
pub fn allowed(caps: Option<&Capabilities>, code: VcpCode) -> &[u16] {
    caps.and_then(|caps| caps.allowed_values(code))
        .unwrap_or(&[])
}

/// The input source values a monitor lists for VCP `0x60`.
pub fn inputs(caps: Option<&Capabilities>) -> &[u16] {
    allowed(caps, vcp::INPUT_SOURCE)
}

/// The MCCS name of an input source value.
///
/// Values outside the names below are shown as `Input 0xNN`, so a newer
/// monitor with an extra port still gets a useful label.
pub fn name(value: u16) -> String {
    match value {
        0x01 => "VGA-1".to_owned(),
        0x02 => "VGA-2".to_owned(),
        0x03 => "DVI-1".to_owned(),
        0x04 => "DVI-2".to_owned(),
        0x05 => "Composite-1".to_owned(),
        0x06 => "Composite-2".to_owned(),
        0x07 => "S-Video-1".to_owned(),
        0x08 => "S-Video-2".to_owned(),
        0x09 => "Tuner-1".to_owned(),
        0x0A => "Tuner-2".to_owned(),
        0x0B => "Tuner-3".to_owned(),
        0x0C => "Component-1".to_owned(),
        0x0D => "Component-2".to_owned(),
        0x0E => "Component-3".to_owned(),
        0x0F => "DisplayPort-1".to_owned(),
        0x10 => "DisplayPort-2".to_owned(),
        0x11 => "HDMI-1".to_owned(),
        0x12 => "HDMI-2".to_owned(),
        0x1B => "USB-C".to_owned(),
        other => format!("Input 0x{other:02X}"),
    }
}

/// The input after `current` in the monitor's list, wrapping around.
///
/// When nothing is selected yet, or the monitor reports a value it doesn't
/// list, the first listed input is next. Returns `None` when the monitor has no
/// input control.
pub fn next(inputs: &[u16], current: Option<u16>) -> Option<u16> {
    let position = current.and_then(|current| inputs.iter().position(|&value| value == current));
    match position {
        Some(index) => inputs.get((index + 1) % inputs.len()).copied(),
        None => inputs.first().copied(),
    }
}

/// The value that turns this monitor off, if it lists DPM off.
pub fn power_off_value(caps: Option<&Capabilities>) -> Option<u16> {
    allowed(caps, vcp::POWER_MODE)
        .iter()
        .copied()
        .find(|&value| value == POWER_OFF)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitors::caps;
    use crate::monitors::fake::MSI_MP251_CAPS;

    fn msi_caps() -> Capabilities {
        caps::parse(MSI_MP251_CAPS)
            .unwrap_or_else(|error| panic!("the MSI capabilities should parse: {error}"))
    }

    fn parsed(text: &str) -> Capabilities {
        caps::parse(text).unwrap_or_else(|error| panic!("test capabilities should parse: {error}"))
    }

    #[test]
    fn known_input_values_get_their_mccs_names() {
        assert_eq!(name(0x01), "VGA-1");
        assert_eq!(name(0x02), "VGA-2");
        assert_eq!(name(0x03), "DVI-1");
        assert_eq!(name(0x04), "DVI-2");
        assert_eq!(name(0x05), "Composite-1");
        assert_eq!(name(0x06), "Composite-2");
        assert_eq!(name(0x07), "S-Video-1");
        assert_eq!(name(0x08), "S-Video-2");
        assert_eq!(name(0x09), "Tuner-1");
        assert_eq!(name(0x0A), "Tuner-2");
        assert_eq!(name(0x0B), "Tuner-3");
        assert_eq!(name(0x0C), "Component-1");
        assert_eq!(name(0x0D), "Component-2");
        assert_eq!(name(0x0E), "Component-3");
        assert_eq!(name(0x0F), "DisplayPort-1");
        assert_eq!(name(0x10), "DisplayPort-2");
        assert_eq!(name(0x11), "HDMI-1");
        assert_eq!(name(0x12), "HDMI-2");
        assert_eq!(name(0x1B), "USB-C");
    }

    #[test]
    fn unknown_input_values_show_as_hex() {
        assert_eq!(name(0x00), "Input 0x00");
        assert_eq!(name(0x13), "Input 0x13");
        assert_eq!(name(0xFF), "Input 0xFF");
    }

    #[test]
    fn only_the_values_the_monitor_lists_are_offered() {
        let caps = msi_caps();

        assert_eq!(inputs(Some(&caps)), &[0x01, 0x11]);
        assert_eq!(
            inputs(Some(&parsed("vcp(10 60)"))),
            &[] as &[u16],
            "a code without values lists no inputs"
        );
        assert!(inputs(Some(&parsed("vcp(10 12)"))).is_empty());
        assert!(inputs(None).is_empty());
    }

    #[test]
    fn next_input_wraps_and_falls_back_to_the_first() {
        let caps = msi_caps();
        let listed = inputs(Some(&caps));

        assert_eq!(next(listed, Some(0x01)), Some(0x11));
        assert_eq!(next(listed, Some(0x11)), Some(0x01), "wraps around");
        assert_eq!(next(listed, None), Some(0x01));
        assert_eq!(
            next(listed, Some(0x09)),
            Some(0x01),
            "a current value that is not listed starts at the first one"
        );
        assert_eq!(next(&[], Some(0x01)), None);
        assert_eq!(next(&[0x11], Some(0x11)), Some(0x11));
    }

    #[test]
    fn power_off_is_offered_only_when_dpm_off_is_listed() {
        assert_eq!(power_off_value(Some(&msi_caps())), Some(POWER_OFF));
        assert_eq!(
            power_off_value(Some(&parsed("vcp(10 D6(01 05))"))),
            Some(POWER_OFF)
        );
        assert_eq!(power_off_value(Some(&parsed("vcp(10 D6(01))"))), None);
        assert_eq!(power_off_value(Some(&parsed("vcp(10 D6)"))), None);
        assert_eq!(power_off_value(Some(&parsed("vcp(10)"))), None);
        assert_eq!(power_off_value(None), None);
    }
}
