//! HDR detection and Windows "SDR content brightness" (SDR white level).
//!
//! Windows reports advanced colour (HDR) support and whether it is enabled for
//! each active display path through DisplayConfig's
//! `DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO` (`DisplayConfigGetDeviceInfo`).
//! The SDR white level is read with `DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL`
//! and changed with the undocumented `DisplayConfigSetDeviceInfo` request type
//! used by other open-source HDR brightness tools.
//!
//! DisplayConfig identifies displays by adapter LUID, target ID and the
//! monitor device interface path. Lumenix monitors are matched by their device
//! path with the same [`super::connection::paths_match`] rules as connection
//! detection, so case, the `\\?\` prefix and a `#1` suffix do not matter.
//!
//! # Units and the Windows slider
//!
//! Windows stores the SDR white level as a multiplier of 80 nits multiplied by
//! 1000: `1000` means 80 nits, `6000` means 480 nits. The Windows Settings
//! slider runs from 0 to 100 over 80–480 nits, which is exactly 4 nits (50 raw
//! units) per step:
//!
//! ```text
//! slider 0..=100  <->  nits = 80 + 4 * slider
//! white level raw = 1000 + 50 * slider
//! slider          = (raw - 1000) / 50
//! ```
//!
//! # Setting and read-only fallback
//!
//! `DISPLAYCONFIG_SET_SDR_WHITE_LEVEL` is not in the Windows SDK headers. Its
//! request type is `0xFFFFFFEE` (-18 as a signed 32-bit integer), as used by
//! Twinkle Tray, Monitorian and HDRTray, and the packet is the device-info
//! header, the `u32` white level and a final `u8` flag set to `1`.
//!
//! Every write goes through [`Hdr::set_sdr_level`], which clamps the slider to
//! 0–100 and refuses to write when HDR is unsupported or off. If Windows
//! refuses the set call, the screen is marked read-only and the error is a
//! clear [`Error::ReadOnly`]; later calls return the same error without trying
//! the write again.
//!
//! All display calls go through [`HdrPlatform`], with [`WindowsHdr`] as the
//! real implementation and [`FakeHdr`] for tests and `--fake` runs. The worker
//! thread owns an [`Hdr`] instance; nothing here runs on the UI thread.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};

use super::connection::paths_match;
use super::{Error, MonitorId, Result};

/// Lowest SDR content brightness Windows offers, in nits (slider 0).
pub const MIN_SDR_NITS: u32 = 80;

/// Highest SDR content brightness Windows offers, in nits (slider 100).
pub const MAX_SDR_NITS: u32 = 480;

/// Highest value of the 0–100 slider.
pub const MAX_SDR_LEVEL: u8 = 100;

/// Nits per slider step: (480 - 80) / 100.
const NITS_PER_STEP: u32 = 4;

/// Raw Windows white level for 0 %: 80 nits * 1000 / 80.
const MIN_WHITE_LEVEL: u32 = 1000;

/// Raw Windows white-level units per slider step: 4 nits * 1000 / 80.
const WHITE_LEVEL_PER_STEP: u32 = 50;

/// The undocumented `DISPLAYCONFIG_DEVICE_INFO_TYPE` value for setting the SDR
/// white level: `0xFFFFFFEE` as a signed 32-bit integer (`-18`). See the
/// module docs for the open-source tools that document this value.
const SET_SDR_WHITE_LEVEL_TYPE: i32 = -18;

/// Convert a 0–100 slider value to nits, clamping values above 100.
///
/// The Windows slider spans 80–480 nits, four nits per step.
pub fn nits_from_slider(level: u8) -> u32 {
    let level = u32::from(level.min(MAX_SDR_LEVEL));
    MIN_SDR_NITS + level * NITS_PER_STEP
}

/// Convert nits to the 0–100 slider value, clamping to 80–480 nits.
///
/// Values between two steps round to the nearest step.
pub fn slider_from_nits(nits: u32) -> u8 {
    let nits = nits.clamp(MIN_SDR_NITS, MAX_SDR_NITS);
    let steps = (nits - MIN_SDR_NITS + NITS_PER_STEP / 2) / NITS_PER_STEP;
    u8::try_from(steps.min(u32::from(MAX_SDR_LEVEL))).unwrap_or(MAX_SDR_LEVEL)
}

/// Convert a raw Windows `SDRWhiteLevel` to nits, rounded to the nearest nit.
pub fn nits_from_white_level(raw: u32) -> u32 {
    (raw.saturating_mul(MIN_SDR_NITS) + 500) / 1000
}

/// Convert a raw Windows `SDRWhiteLevel` to the 0–100 slider, clamped.
///
/// Windows stores 80 nits as 1000 and 480 nits as 6000.
pub fn slider_from_white_level(raw: u32) -> u8 {
    slider_from_nits(nits_from_white_level(raw))
}

/// Convert a 0–100 slider value to the raw Windows `SDRWhiteLevel` to write,
/// clamping values above 100.
pub fn white_level_from_slider(level: u8) -> u32 {
    let level = u32::from(level.min(MAX_SDR_LEVEL));
    MIN_WHITE_LEVEL + level * WHITE_LEVEL_PER_STEP
}

/// HDR state of one monitor, as exposed to the rest of the app.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HdrState {
    /// The display supports advanced colour / HDR.
    pub supported: bool,
    /// HDR is currently enabled for the display.
    pub enabled: bool,
    /// Windows' "SDR content brightness" as the 0–100 slider value, when HDR
    /// is on and Windows reported a white level.
    pub sdr_level: Option<u8>,
    /// Whether changing the SDR white level is allowed right now. False for
    /// screens without HDR and after Windows refused a write.
    pub writable: bool,
}

/// What Windows reports for one active display path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayHdr {
    /// Display device interface path (`\\?\DISPLAY#...`), matched against
    /// Lumenix monitor IDs like [`super::connection`] does.
    pub monitor_path: String,
    /// Advanced colour (HDR) is supported.
    pub supported: bool,
    /// Advanced colour / HDR is enabled.
    pub enabled: bool,
    /// Raw `SDRWhiteLevel` (1000 = 80 nits), when Windows returned one while
    /// HDR is on.
    pub white_level: Option<u32>,
}

/// Map one Lumenix monitor ID to its HDR state from Windows' display paths.
///
/// The path matching uses the same rules as connection detection, so a monitor
/// ID matches with or without the `\\?\` prefix, case differences or the
/// `#1` suffix. Unknown monitors and screens without HDR get the default
/// (unsupported) state.
pub fn state_from_displays(monitor: &MonitorId, displays: &[DisplayHdr]) -> HdrState {
    let Some(display) = displays
        .iter()
        .find(|display| paths_match(&display.monitor_path, &monitor.0))
    else {
        return HdrState::default();
    };
    let supported = display.supported;
    let enabled = supported && display.enabled;
    let sdr_level = if enabled {
        display.white_level.map(slider_from_white_level)
    } else {
        None
    };
    HdrState {
        supported,
        enabled,
        sdr_level,
        writable: sdr_level.is_some(),
    }
}

/// The DisplayConfig calls HDR support is built on.
///
/// Kept behind a trait so tests and `--fake` runs never touch real displays.
pub trait HdrPlatform: Send {
    /// Read every active display path Windows reports.
    fn displays(&mut self) -> Vec<DisplayHdr>;

    /// Write one raw Windows `SDRWhiteLevel` to the monitor's display path.
    fn write_white_level(&mut self, monitor: &MonitorId, white_level: u32) -> Result<()>;
}

/// HDR detection and SDR content brightness control over a platform seam.
///
/// One instance lives on the worker thread so it remembers screens Windows
/// refused to change and never retries those writes.
pub struct Hdr {
    platform: Box<dyn HdrPlatform>,
    /// Monitors whose SDR white-level write failed; reported as read-only.
    read_only: BTreeSet<String>,
    /// Monitors whose writability was already checked for the current HDR-on
    /// session, so the write-back probe runs once per turn-on.
    checked: BTreeSet<String>,
}

impl fmt::Debug for Hdr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Hdr")
            .field("read_only", &self.read_only)
            .field("checked", &self.checked)
            .finish_non_exhaustive()
    }
}

impl Hdr {
    /// The real Windows DisplayConfig implementation.
    pub fn windows() -> Self {
        Self::with_platform(WindowsHdr)
    }

    /// In-memory platform with no displays, for tests.
    pub fn fake() -> Self {
        Self::with_platform(FakeHdr::default())
    }

    /// Fake platform for `--fake` runs: one external screen reports HDR
    /// enabled at SDR content brightness 50 and writable.
    pub fn fake_with_hdr(monitor: &MonitorId) -> Self {
        let display = DisplayHdr {
            monitor_path: monitor.0.clone(),
            supported: true,
            enabled: true,
            white_level: Some(white_level_from_slider(50)),
        };
        Self::with_platform(FakeHdr::with_displays(vec![display]))
    }

    /// Use an explicit platform seam, e.g. a scripted fake in tests.
    pub fn with_platform(platform: impl HdrPlatform + 'static) -> Self {
        Self {
            platform: Box::new(platform),
            read_only: BTreeSet::new(),
            checked: BTreeSet::new(),
        }
    }

    /// Read the HDR state for one monitor.
    ///
    /// When HDR is on and writability hasn't been checked yet for this HDR-on
    /// session, writes back the current raw white level once. A failed probe
    /// (including Windows' `ERROR_NOT_SUPPORTED`) marks the screen read-only
    /// for the rest of the run and is never retried.
    pub fn hdr_state(&mut self, monitor: &MonitorId) -> HdrState {
        let displays = self.platform.displays();
        let mut state = state_from_displays(monitor, &displays);
        if !state.enabled {
            self.checked.remove(&monitor.0);
            if self.read_only.contains(&monitor.0) {
                state.writable = false;
            }
            return state;
        }
        if self.read_only.contains(&monitor.0) {
            state.writable = false;
            return state;
        }
        if state.sdr_level.is_none() {
            state.writable = false;
            return state;
        }

        if self.checked.insert(monitor.0.clone()) {
            let white_level = displays
                .iter()
                .find(|display| paths_match(&display.monitor_path, &monitor.0))
                .and_then(|display| display.white_level);
            let writable = white_level.is_some_and(|white_level| {
                self.platform
                    .write_white_level(monitor, white_level)
                    .is_ok()
            });
            if !writable {
                self.read_only.insert(monitor.0.clone());
                state.writable = false;
            }
        }
        state
    }

    /// Set Windows' "SDR content brightness" slider (0–100, clamped).
    ///
    /// Screens without HDR or with HDR off are refused without any write. If
    /// Windows refuses the write, the screen is remembered as read-only and a
    /// clear [`Error::ReadOnly`] is returned; the write is never retried in a
    /// loop.
    pub fn set_sdr_level(&mut self, monitor: &MonitorId, level: u8) -> Result<()> {
        let level = level.min(MAX_SDR_LEVEL);
        let state = self.hdr_state(monitor);
        if !state.supported {
            return Err(Error::Refused("HDR is not supported on this monitor"));
        }
        if !state.enabled {
            return Err(Error::Refused("HDR is not enabled on this monitor"));
        }
        if !state.writable || self.read_only.contains(&monitor.0) {
            return Err(Error::ReadOnly(
                "SDR content brightness is read-only on this screen",
            ));
        }

        let white_level = white_level_from_slider(level);
        match self.platform.write_white_level(monitor, white_level) {
            Ok(()) => Ok(()),
            Err(_) => {
                self.read_only.insert(monitor.0.clone());
                Err(Error::ReadOnly(
                    "SDR content brightness is read-only on this screen",
                ))
            }
        }
    }
}

/// Read the HDR state for one monitor through the Windows API.
///
/// This calls DisplayConfig and may take a few milliseconds; run it off the UI
/// thread (the worker thread does).
pub fn hdr_state(monitor: &MonitorId) -> HdrState {
    Hdr::windows().hdr_state(monitor)
}

/// Set Windows' "SDR content brightness" slider (0–100, clamped) for one
/// monitor through the Windows API.
///
/// Run this off the UI thread. Refuses screens without HDR without writing,
/// and returns [`Error::ReadOnly`] when Windows refuses the change.
pub fn set_sdr_level(monitor: &MonitorId, level: u8) -> Result<()> {
    Hdr::windows().set_sdr_level(monitor, level)
}

/// In-memory platform for tests and `--fake` runs.
#[derive(Debug, Clone, Default)]
pub struct FakeHdr {
    state: Arc<Mutex<FakeHdrState>>,
}

#[derive(Debug, Default)]
struct FakeHdrState {
    displays: Vec<DisplayHdr>,
    /// Raw white levels passed to `write_white_level`, in order.
    writes: Vec<(String, u32)>,
    /// Every `write_white_level` call, including refused ones.
    attempts: usize,
    fail_write: bool,
}

impl FakeHdr {
    /// A fake platform with no displays.
    pub fn new() -> Self {
        Self::default()
    }

    /// A fake platform with the given display paths.
    pub fn with_displays(displays: Vec<DisplayHdr>) -> Self {
        let fake = Self::default();
        {
            let mut state = fake.lock();
            state.displays = displays;
        }
        fake
    }

    fn lock(&self) -> MutexGuard<'_, FakeHdrState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Replace (by path) or add a display entry.
    pub fn set_display(&self, display: DisplayHdr) {
        let mut state = self.lock();
        if let Some(existing) = state
            .displays
            .iter_mut()
            .find(|entry| entry.monitor_path == display.monitor_path)
        {
            *existing = display;
        } else {
            state.displays.push(display);
        }
    }

    /// Make the next (and later) writes fail, like Windows refusing the call.
    pub fn fail_writes(&self, fail: bool) {
        self.lock().fail_write = fail;
    }

    /// Successful writes so far: `(monitor, raw white level)`.
    pub fn writes(&self) -> Vec<(String, u32)> {
        self.lock().writes.clone()
    }

    /// Number of write attempts, including ones that failed.
    pub fn attempts(&self) -> usize {
        self.lock().attempts
    }
}

impl HdrPlatform for FakeHdr {
    fn displays(&mut self) -> Vec<DisplayHdr> {
        self.lock().displays.clone()
    }

    fn write_white_level(&mut self, monitor: &MonitorId, white_level: u32) -> Result<()> {
        let mut state = self.lock();
        state.attempts += 1;
        let Some(index) = state
            .displays
            .iter()
            .position(|display| paths_match(&display.monitor_path, &monitor.0))
        else {
            return Err(Error::NotFound(monitor.clone()));
        };
        if state.fail_write {
            return Err(Error::Os("injected HDR write failure".into()));
        }
        state.displays[index].white_level = Some(white_level);
        state.writes.push((monitor.0.clone(), white_level));
        Ok(())
    }
}

/// Windows implementation of [`HdrPlatform`] using DisplayConfig.
#[cfg(windows)]
#[derive(Debug, Default)]
struct WindowsHdr;

#[cfg(windows)]
mod win32 {
    use std::mem::size_of;

    use windows::Win32::Devices::Display::{
        DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
        DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
        DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_DEVICE_INFO_TYPE,
        DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
        DISPLAYCONFIG_SDR_WHITE_LEVEL, DISPLAYCONFIG_TARGET_DEVICE_NAME,
        DisplayConfigGetDeviceInfo, DisplayConfigSetDeviceInfo, GetDisplayConfigBufferSizes,
        QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
    };
    use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, LUID};

    use crate::monitors::{Error, MonitorId, Result};

    use super::{DisplayHdr, HdrPlatform, SET_SDR_WHITE_LEVEL_TYPE, paths_match, utf16};

    /// Windows `ERROR_NOT_SUPPORTED`: `DisplayConfigSetDeviceInfo` returns it
    /// on builds that do not support the undocumented SDR white-level set.
    const ERROR_NOT_SUPPORTED: i32 = 50;

    /// Turn a `DisplayConfigSetDeviceInfo` status into the app's error, with
    /// `ERROR_NOT_SUPPORTED` reported as read-only.
    pub(super) fn set_status_error(status: i32) -> Error {
        if status == ERROR_NOT_SUPPORTED {
            Error::ReadOnly("SDR content brightness is not supported by this Windows build")
        } else {
            Error::Os(format!("DisplayConfigSetDeviceInfo failed: error {status}"))
        }
    }

    /// The undocumented set-SDR-white-level packet: device-info header, raw
    /// white level and a final flag byte set to 1.
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub(super) struct SetSdrWhiteLevel {
        pub header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
        pub sdr_white_level: u32,
        pub final_value: u8,
    }

    /// One active display path, with the monitor device path that matches a
    /// Lumenix [`MonitorId`].
    struct ActivePath {
        monitor_path: String,
        adapter_id: LUID,
        target_id: u32,
    }

    /// Query every active display path and resolve its monitor device path.
    fn active_paths() -> Vec<ActivePath> {
        // The display layout can change while querying, so retry a few times.
        for _ in 0..4 {
            let mut path_count = 0u32;
            let mut mode_count = 0u32;
            // SAFETY: the two out-pointers are valid for the call.
            let status = unsafe {
                GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
            };
            if status != ERROR_SUCCESS {
                return Vec::new();
            }
            if path_count == 0 || path_count > 1024 {
                return Vec::new();
            }
            let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
            let mut modes = if mode_count == 0 {
                Vec::new()
            } else {
                vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize]
            };
            // SAFETY: the buffers have exactly the element counts returned by
            // `GetDisplayConfigBufferSizes`, and the counts are valid out-pointers.
            let status = unsafe {
                QueryDisplayConfig(
                    QDC_ONLY_ACTIVE_PATHS,
                    &mut path_count,
                    paths.as_mut_ptr(),
                    &mut mode_count,
                    if modes.is_empty() {
                        std::ptr::null_mut()
                    } else {
                        modes.as_mut_ptr()
                    },
                    None,
                )
            };
            if status == ERROR_INSUFFICIENT_BUFFER {
                continue;
            }
            if status != ERROR_SUCCESS {
                return Vec::new();
            }
            paths.truncate(path_count as usize);

            return paths
                .iter()
                .filter_map(|path| {
                    let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
                    target.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
                    target.header.size = size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
                    target.header.adapterId = path.targetInfo.adapterId;
                    target.header.id = path.targetInfo.id;
                    // SAFETY: `target` starts with a valid device-info header
                    // whose size matches the struct, as the API requires.
                    let target_status = unsafe { DisplayConfigGetDeviceInfo(&mut target.header) };
                    if target_status != 0 {
                        return None;
                    }
                    let monitor_path = utf16(&target.monitorDevicePath);
                    if monitor_path.is_empty() {
                        return None;
                    }
                    Some(ActivePath {
                        monitor_path,
                        adapter_id: path.targetInfo.adapterId,
                        target_id: path.targetInfo.id,
                    })
                })
                .collect();
        }
        Vec::new()
    }

    impl HdrPlatform for super::WindowsHdr {
        fn displays(&mut self) -> Vec<DisplayHdr> {
            active_paths()
                .into_iter()
                .map(|path| {
                    let mut color = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO::default();
                    color.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO;
                    color.header.size = size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32;
                    color.header.adapterId = path.adapter_id;
                    color.header.id = path.target_id;
                    // SAFETY: `color` starts with a valid device-info header
                    // whose size matches the struct, as the API requires.
                    let color_status = unsafe { DisplayConfigGetDeviceInfo(&mut color.header) };
                    // Bit 0 is advancedColorSupported and bit 1 is
                    // advancedColorEnabled in DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO.
                    // SAFETY: a default-initialised union may be read as its
                    // POD u32 bitfield value.
                    let flags = unsafe { color.Anonymous.value };
                    let supported = color_status == 0 && (flags & 0x1) != 0;
                    let enabled = color_status == 0 && (flags & 0x2) != 0;

                    let white_level = if supported && enabled {
                        let mut level = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
                        level.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL;
                        level.header.size = size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32;
                        level.header.adapterId = path.adapter_id;
                        level.header.id = path.target_id;
                        // SAFETY: `level` starts with a valid device-info header
                        // whose size matches the struct, as the API requires.
                        let level_status = unsafe { DisplayConfigGetDeviceInfo(&mut level.header) };
                        (level_status == 0).then_some(level.SDRWhiteLevel)
                    } else {
                        None
                    };

                    DisplayHdr {
                        monitor_path: path.monitor_path,
                        supported,
                        enabled,
                        white_level,
                    }
                })
                .collect()
        }

        fn write_white_level(&mut self, monitor: &MonitorId, white_level: u32) -> Result<()> {
            let Some(path) = active_paths()
                .into_iter()
                .find(|path| paths_match(&path.monitor_path, &monitor.0))
            else {
                return Err(Error::NotFound(monitor.clone()));
            };

            let packet = SetSdrWhiteLevel {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_TYPE(SET_SDR_WHITE_LEVEL_TYPE),
                    size: size_of::<SetSdrWhiteLevel>() as u32,
                    adapterId: path.adapter_id,
                    id: path.target_id,
                },
                sdr_white_level: white_level,
                final_value: 1,
            };
            debug_assert_eq!(packet.sdr_white_level, white_level);
            debug_assert_eq!(packet.final_value, 1);
            // SAFETY: `packet` is a valid request with a matching header size
            // and lives for the duration of the call. This is one call, never a
            // retry loop.
            let status = unsafe { DisplayConfigSetDeviceInfo(&packet.header) };
            if status == 0 {
                Ok(())
            } else {
                Err(set_status_error(status))
            }
        }
    }
}

/// Stub Windows platform on other systems: no displays, no writes.
#[cfg(not(windows))]
#[derive(Debug, Default)]
struct WindowsHdr;

#[cfg(not(windows))]
impl HdrPlatform for WindowsHdr {
    fn displays(&mut self) -> Vec<DisplayHdr> {
        Vec::new()
    }

    fn write_white_level(&mut self, _monitor: &MonitorId, _white_level: u32) -> Result<()> {
        Err(Error::NotImplemented("HDR SDR brightness"))
    }
}

/// Decode a NUL-terminated UTF-16 string from Windows.
#[cfg(windows)]
fn utf16(text: &[u16]) -> String {
    let end = text
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(text.len());
    String::from_utf16_lossy(&text[..end]).trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    fn display_path(path: &str) -> MonitorId {
        MonitorId(path.into())
    }

    fn hdr_display() -> DisplayHdr {
        DisplayHdr {
            monitor_path:
                r"\\?\DISPLAY#CND60D2#5&249ec5&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"
                    .into(),
            supported: true,
            enabled: true,
            white_level: Some(3500),
        }
    }

    #[test]
    fn slider_and_nits_convert_and_clamp() {
        assert_eq!(nits_from_slider(0), 80);
        assert_eq!(nits_from_slider(50), 280);
        assert_eq!(nits_from_slider(100), 480);
        assert_eq!(nits_from_slider(150), 480);
        assert_eq!(nits_from_slider(u8::MAX), 480);

        assert_eq!(slider_from_nits(0), 0);
        assert_eq!(slider_from_nits(80), 0);
        assert_eq!(slider_from_nits(82), 1);
        assert_eq!(slider_from_nits(84), 1);
        assert_eq!(slider_from_nits(280), 50);
        assert_eq!(slider_from_nits(480), 100);
        assert_eq!(slider_from_nits(1000), 100);

        // Every slider step round-trips exactly.
        for level in 0..=MAX_SDR_LEVEL {
            assert_eq!(slider_from_nits(nits_from_slider(level)), level);
        }
    }

    #[test]
    fn white_level_converts_and_clamps() {
        assert_eq!(white_level_from_slider(0), 1000);
        assert_eq!(white_level_from_slider(50), 3500);
        assert_eq!(white_level_from_slider(100), 6000);
        assert_eq!(white_level_from_slider(200), 6000);

        assert_eq!(nits_from_white_level(1000), 80);
        assert_eq!(nits_from_white_level(3500), 280);
        assert_eq!(nits_from_white_level(6000), 480);

        assert_eq!(slider_from_white_level(0), 0);
        assert_eq!(slider_from_white_level(500), 0);
        assert_eq!(slider_from_white_level(1000), 0);
        assert_eq!(slider_from_white_level(3500), 50);
        assert_eq!(slider_from_white_level(6000), 100);
        assert_eq!(slider_from_white_level(100_000), 100);

        for level in 0..=MAX_SDR_LEVEL {
            assert_eq!(
                slider_from_white_level(white_level_from_slider(level)),
                level
            );
        }
    }

    #[test]
    fn state_maps_monitor_paths_with_connection_matching_rules() {
        let displays = vec![
            DisplayHdr {
                monitor_path: r"\\?\DISPLAY#DEL41A0#5&1&0&UID4352#{e6f07b5f}".into(),
                supported: false,
                enabled: false,
                white_level: None,
            },
            hdr_display(),
        ];

        // Same path with lowercase, without the \\?\ prefix and with a #1 suffix.
        let id = display_path(
            r"display#cnd60d2#5&249ec5&0&uid4352#{E6F07B5F-EE97-4A90-B076-33F57BF4EAA7}#1",
        );
        assert_eq!(
            state_from_displays(&id, &displays),
            HdrState {
                supported: true,
                enabled: true,
                sdr_level: Some(50),
                writable: true,
            }
        );

        let other = display_path(r"\\?\DISPLAY#DEL41A0#5&1&0&UID4352#{e6f07b5f}");
        assert_eq!(state_from_displays(&other, &displays), HdrState::default());

        let unknown = display_path(r"\\?\DISPLAY#NOPE#1#{guid}");
        assert_eq!(
            state_from_displays(&unknown, &displays),
            HdrState::default()
        );
    }

    #[test]
    fn unsupported_or_disabled_hdr_has_no_slider() {
        let id = display_path("DISPLAY#A#1");
        let unsupported = DisplayHdr {
            monitor_path: "DISPLAY#A#1".into(),
            supported: false,
            enabled: false,
            white_level: Some(3500),
        };
        let state = state_from_displays(&id, &[unsupported]);
        assert!(!state.supported);
        assert!(!state.enabled);
        assert_eq!(state.sdr_level, None);
        assert!(!state.writable);

        let disabled = DisplayHdr {
            monitor_path: "DISPLAY#A#1".into(),
            supported: true,
            enabled: false,
            white_level: Some(3500),
        };
        let state = state_from_displays(&id, &[disabled]);
        assert!(state.supported);
        assert!(!state.enabled);
        assert_eq!(state.sdr_level, None);
        assert!(!state.writable);
    }

    #[test]
    fn fake_platform_clamps_writes_and_updates_state() -> TestResult {
        let id = display_path(
            r"\\?\DISPLAY#CND60D2#5&249ec5&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}",
        );
        let fake = FakeHdr::with_displays(vec![hdr_display()]);
        let mut hdr = Hdr::with_platform(fake.clone());

        let initial = hdr.hdr_state(&id);
        assert!(initial.supported);
        assert!(initial.enabled);
        assert_eq!(initial.sdr_level, Some(50));
        assert!(initial.writable);
        // The first read checks writability by writing the current level back.
        assert_eq!(fake.attempts(), 1);
        assert_eq!(fake.writes(), vec![(id.0.clone(), 3500)]);

        hdr.set_sdr_level(&id, 30)?;
        assert_eq!(hdr.hdr_state(&id).sdr_level, Some(30));
        assert_eq!(
            fake.writes(),
            vec![(id.0.clone(), 3500), (id.0.clone(), 2500)]
        );

        // Values above 100 are clamped to the top of the Windows slider.
        hdr.set_sdr_level(&id, 200)?;
        assert_eq!(hdr.hdr_state(&id).sdr_level, Some(100));
        assert_eq!(
            fake.writes(),
            vec![
                (id.0.clone(), 3500),
                (id.0.clone(), 2500),
                (id.0.clone(), 6000)
            ]
        );
        Ok(())
    }

    #[test]
    fn writability_is_checked_once_when_hdr_turns_on() -> TestResult {
        let id = display_path(
            r"\\?\DISPLAY#CND60D2#5&249ec5&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}",
        );
        let fake = FakeHdr::with_displays(vec![hdr_display()]);
        let mut hdr = Hdr::with_platform(fake.clone());

        assert!(hdr.hdr_state(&id).writable);
        assert_eq!(fake.attempts(), 1);
        assert_eq!(fake.writes(), vec![(id.0.clone(), 3500)]);

        // Repeated reads do not write again.
        assert!(hdr.hdr_state(&id).writable);
        assert_eq!(fake.attempts(), 1);

        // HDR off then on gets one fresh writability check.
        fake.set_display(DisplayHdr {
            monitor_path: hdr_display().monitor_path,
            supported: true,
            enabled: false,
            white_level: None,
        });
        assert!(!hdr.hdr_state(&id).writable);
        fake.set_display(hdr_display());
        assert!(hdr.hdr_state(&id).writable);
        assert_eq!(fake.attempts(), 2);
        Ok(())
    }

    #[test]
    fn failed_writability_probe_marks_read_only_without_retrying() -> TestResult {
        let id = display_path(
            r"\\?\DISPLAY#CND60D2#5&249ec5&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}",
        );
        let fake = FakeHdr::with_displays(vec![hdr_display()]);
        fake.fail_writes(true);
        let mut hdr = Hdr::with_platform(fake.clone());

        let state = hdr.hdr_state(&id);
        assert!(state.supported);
        assert!(state.enabled);
        assert_eq!(state.sdr_level, Some(50));
        assert!(!state.writable);
        assert_eq!(fake.attempts(), 1);

        // Repeated reads, an HDR off/on cycle and a slider write never retry.
        assert!(!hdr.hdr_state(&id).writable);
        fake.set_display(DisplayHdr {
            monitor_path: hdr_display().monitor_path,
            supported: true,
            enabled: false,
            white_level: None,
        });
        let _ = hdr.hdr_state(&id);
        fake.set_display(hdr_display());
        let state = hdr.hdr_state(&id);
        assert!(state.enabled);
        assert!(!state.writable);
        assert!(matches!(
            hdr.set_sdr_level(&id, 40),
            Err(Error::ReadOnly(_))
        ));
        assert_eq!(fake.attempts(), 1);
        assert!(fake.writes().is_empty());
        Ok(())
    }

    #[test]
    fn screens_without_hdr_are_never_written() -> TestResult {
        let id = display_path("DISPLAY#A#1");
        let unsupported = DisplayHdr {
            monitor_path: "DISPLAY#A#1".into(),
            supported: false,
            enabled: false,
            white_level: None,
        };
        let fake = FakeHdr::with_displays(vec![unsupported]);
        let mut hdr = Hdr::with_platform(fake.clone());
        assert!(matches!(hdr.set_sdr_level(&id, 50), Err(Error::Refused(_))));
        assert_eq!(fake.attempts(), 0);
        assert!(fake.writes().is_empty());

        let disabled = DisplayHdr {
            monitor_path: "DISPLAY#A#1".into(),
            supported: true,
            enabled: false,
            white_level: Some(3500),
        };
        fake.set_display(disabled);
        assert!(matches!(hdr.set_sdr_level(&id, 50), Err(Error::Refused(_))));
        assert_eq!(fake.attempts(), 0);
        assert!(fake.writes().is_empty());
        Ok(())
    }

    #[test]
    fn failed_write_falls_back_to_read_only_without_retrying() -> TestResult {
        let id = display_path(
            r"\\?\DISPLAY#CND60D2#5&249ec5&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}",
        );
        let fake = FakeHdr::with_displays(vec![hdr_display()]);
        fake.fail_writes(true);
        let mut hdr = Hdr::with_platform(fake.clone());

        let error = match hdr.set_sdr_level(&id, 80) {
            Ok(()) => return Err("the failed write should be an error".into()),
            Err(error) => error,
        };
        assert!(matches!(error, Error::ReadOnly(_)));
        assert!(error.to_string().contains("read-only"));
        assert_eq!(fake.attempts(), 1);

        // The setting stays readable, but is now marked read-only.
        let state = hdr.hdr_state(&id);
        assert_eq!(state.sdr_level, Some(50));
        assert!(!state.writable);

        // A second attempt returns the read-only error without calling Windows.
        assert!(matches!(
            hdr.set_sdr_level(&id, 20),
            Err(Error::ReadOnly(_))
        ));
        assert_eq!(fake.attempts(), 1);
        assert!(fake.writes().is_empty());
        Ok(())
    }

    #[test]
    fn fake_hdr_without_displays_reports_unsupported() {
        let fake = FakeHdr::new();
        let mut hdr = Hdr::with_platform(fake);
        assert_eq!(
            hdr.hdr_state(&display_path("DISPLAY#A#1")),
            HdrState::default()
        );
    }

    #[test]
    fn fake_hdr_for_fake_runs_reports_level_50_and_writes() -> TestResult {
        let id = display_path(r"DISPLAY\CND60D2\FAKE");
        let mut hdr = Hdr::fake_with_hdr(&id);

        assert_eq!(
            hdr.hdr_state(&id),
            HdrState {
                supported: true,
                enabled: true,
                sdr_level: Some(50),
                writable: true,
            }
        );
        hdr.set_sdr_level(&id, 35)?;
        assert_eq!(hdr.hdr_state(&id).sdr_level, Some(35));
        assert_eq!(
            hdr.hdr_state(&display_path("DISPLAY\\CMN1621\\FAKE")),
            HdrState::default()
        );
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn set_packet_matches_the_windows_layout() {
        use std::mem::size_of;

        assert_eq!(size_of::<win32::SetSdrWhiteLevel>(), 28);
        assert_eq!(SET_SDR_WHITE_LEVEL_TYPE as u32, 0xFFFF_FFEE);
        assert!(matches!(win32::set_status_error(50), Error::ReadOnly(_)));
        assert!(matches!(win32::set_status_error(87), Error::Os(_)));
    }

    #[cfg(not(windows))]
    #[test]
    fn real_detection_is_unsupported_without_windows() {
        let state = hdr_state(&display_path(r"DISPLAY\CND60D2\FAKE"));
        assert_eq!(state, HdrState::default());
    }
}
