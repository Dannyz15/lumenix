//! Software dimming: a brightness fallback for screens without hardware control.
//!
//! External monitors that answer DDC/CI and laptop panels over WMI are dimmed
//! in hardware. Screens that cannot be controlled that way (no DDC/CI,
//! DisplayLink docks, some TVs, DDC/CI switched off in the monitor menu) are
//! dimmed in software instead.
//!
//! # Gamma first, then overlay
//!
//! The preferred way is the display's gamma ramp (`SetDeviceGammaRamp` on that
//! display's device context), scaled linearly by the brightness level. When
//! Windows refuses the ramp (DisplayLink, HDR, some drivers), the backend falls
//! back to a dark overlay window covering that monitor only. The overlay is
//! borderless, topmost, click-through and never takes focus
//! (`WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW |
//! WS_EX_NOACTIVATE`), with its alpha matching the level.
//!
//! Software dimming is brightness only: all three gamma channels get the same
//! ramp, so the screen's colour does not change.
//!
//! # Never too dark
//!
//! The effective brightness is clamped to at least [`MIN_LEVEL`] (20 %), both in
//! the gamma ramp and in the overlay alpha. A user cannot black out a screen by
//! accident.
//!
//! # Always restorable
//!
//! The original gamma ramp is read before the first write and put back when
//! the level returns to 100 %, when the feature is turned off ([`Inner::restore`]
//! or [`SoftwareDimBackend::restore`]) and when the backend is dropped (Lumenix
//! exits). Overlays are removed at the same points. While a gamma ramp is
//! modified, the display is listed in a small "gamma modified" flag file; if
//! Lumenix crashes, [`recover_crashed_gamma`] resets those displays to the
//! default identity ramp on the next start.
//!
//! # Software cards
//!
//! The worker picks [`BackendKind::Software`] for screens without DDC/CI or
//! on DisplayLink connections when **Software dimming** is on, and restores
//! them when the switch is turned off. [`SoftwareDimBackend::fake`] constructs
//! a working in-memory backend for tests and for `--fake` runs without
//! touching real screens.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::monitors::{
    Backend, BackendKind, Error, MonitorId, MonitorInfo, Result, VcpCode, VcpValue, check_write,
    vcp,
};

/// Highest brightness level, as a percentage.
pub const MAX_LEVEL: u8 = 100;

/// Lowest effective brightness level, as a percentage.
///
/// The screen never gets darker than this, even when the requested level is
/// lower, so a user cannot black out a screen by accident.
pub const MIN_LEVEL: u8 = 20;

/// A 256-entry gamma ramp for each of red, green and blue, in 16-bit values.
///
/// This is the layout `GetDeviceGammaRamp` and `SetDeviceGammaRamp` expect.
pub type GammaRamp = [[u16; 256]; 3];

/// The effective brightness level after applying the readable floor.
pub fn effective_level(level: u8) -> u8 {
    level.clamp(MIN_LEVEL, MAX_LEVEL)
}

/// The neutral identity ramp: input 0..255 mapped to 0..65535.
pub fn identity_ramp() -> GammaRamp {
    let mut channel = [0u16; 256];
    for (index, value) in channel.iter_mut().enumerate() {
        let scaled = u32::try_from(index).unwrap_or(0) * 257;
        *value = u16::try_from(scaled).unwrap_or(u16::MAX);
    }
    [channel, channel, channel]
}

/// The gamma ramp for a brightness level.
///
/// Each channel is the identity ramp scaled linearly by the effective level
/// (clamped to at least [`MIN_LEVEL`]). The result is monotonic, stays within
/// the 16-bit range, and is exactly [`identity_ramp`] at 100 %.
pub fn gamma_ramp(level: u8) -> GammaRamp {
    let level = u32::from(effective_level(level));
    let mut channel = [0u16; 256];
    for (index, value) in channel.iter_mut().enumerate() {
        // identity(index) * level / 100, rounded to the nearest step.
        let numerator = (index as u32) * 65_535 * level + 12_750;
        let scaled = numerator / 25_500;
        *value = u16::try_from(scaled).unwrap_or(u16::MAX);
    }
    [channel, channel, channel]
}

/// The alpha (0..=255) of the dark overlay for a brightness level.
///
/// 100 % means no overlay (alpha 0); lower levels get a darker black overlay,
/// capped so the effective brightness never falls below [`MIN_LEVEL`].
pub fn overlay_alpha(level: u8) -> u8 {
    let percent = MAX_LEVEL - effective_level(level);
    let alpha = (u16::from(percent) * 255 + 50) / 100;
    u8::try_from(alpha).unwrap_or(u8::MAX)
}

/// What the hardware currently has applied for one display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    /// No software dimming: original gamma ramp and no overlay.
    None,
    /// The gamma ramp is dimmed.
    Gamma,
    /// A dark overlay is shown.
    Overlay,
}

/// One platform action produced by the restore state machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DimAction {
    /// Write the dimmed gamma ramp for this effective level.
    ApplyGamma { level: u8 },
    /// Put the original gamma ramp back.
    RestoreGamma,
    /// Show or update the dark overlay with this alpha.
    ShowOverlay { alpha: u8 },
    /// Remove the dark overlay.
    HideOverlay,
}

/// The pure state machine for one display's software dimming.
///
/// It decides which effect to apply and what to restore. It never touches a
/// monitor: callers execute the returned [`DimAction`]s through a platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DimState {
    level: u8,
    applied: Applied,
    gamma_blocked: bool,
}

impl Default for DimState {
    fn default() -> Self {
        Self {
            level: MAX_LEVEL,
            applied: Applied::None,
            gamma_blocked: false,
        }
    }
}

impl DimState {
    /// A fresh state at 100 % with nothing applied.
    pub fn new() -> Self {
        Self::default()
    }

    /// The effective brightness level last requested, 20..=100.
    pub fn level(&self) -> u8 {
        self.level
    }

    /// What is currently applied.
    pub fn applied(&self) -> Applied {
        self.applied
    }

    /// Whether Windows refused the gamma ramp in this dimming session.
    pub fn gamma_blocked(&self) -> bool {
        self.gamma_blocked
    }

    /// Request a brightness level (0..=100, clamped to the readable floor).
    ///
    /// 100 % restores the original gamma ramp or removes the overlay.
    pub fn set_level(&mut self, level: u8) -> Vec<DimAction> {
        if level >= MAX_LEVEL {
            return self.restore();
        }
        let level = effective_level(level);
        self.level = level;
        match self.applied {
            Applied::None if self.gamma_blocked => {
                self.applied = Applied::Overlay;
                vec![DimAction::ShowOverlay {
                    alpha: overlay_alpha(level),
                }]
            }
            Applied::None => {
                self.applied = Applied::Gamma;
                vec![DimAction::ApplyGamma { level }]
            }
            Applied::Gamma => vec![DimAction::ApplyGamma { level }],
            Applied::Overlay => vec![DimAction::ShowOverlay {
                alpha: overlay_alpha(level),
            }],
        }
    }

    /// Windows refused the gamma ramp: remember that and switch to the overlay.
    ///
    /// When a gamma ramp may already be applied, the returned actions restore
    /// it before showing the overlay.
    pub fn gamma_failed(&mut self) -> Vec<DimAction> {
        self.gamma_blocked = true;
        if self.applied != Applied::Gamma {
            return Vec::new();
        }
        self.applied = Applied::Overlay;
        let mut actions = vec![DimAction::RestoreGamma];
        if self.level < MAX_LEVEL {
            actions.push(DimAction::ShowOverlay {
                alpha: overlay_alpha(self.level),
            });
        }
        actions
    }

    /// Put everything back: original gamma ramp, no overlay, 100 %.
    ///
    /// Called when the level returns to 100 %, the feature is turned off or the
    /// app exits. Calling it again does nothing.
    pub fn restore(&mut self) -> Vec<DimAction> {
        self.level = MAX_LEVEL;
        self.gamma_blocked = false;
        match std::mem::replace(&mut self.applied, Applied::None) {
            Applied::None => Vec::new(),
            Applied::Gamma => vec![DimAction::RestoreGamma],
            Applied::Overlay => vec![DimAction::HideOverlay],
        }
    }
}

/// The display and window operations the backend is built on.
///
/// [`Win32Platform`] is the real implementation. Tests script their own, so the
/// restore and fallback logic is tested without touching real screens.
trait Platform: Send {
    /// Read the display's current gamma ramp, to restore it later.
    fn read_gamma(&mut self, id: &MonitorId) -> Result<GammaRamp>;

    /// Write a gamma ramp. An error means Windows refused the ramp.
    fn write_gamma(&mut self, id: &MonitorId, ramp: &GammaRamp) -> Result<()>;

    /// Show or update the dark click-through overlay on one display.
    fn show_overlay(&mut self, id: &MonitorId, alpha: u8) -> Result<()>;

    /// Remove the overlay from one display, if it exists.
    fn hide_overlay(&mut self, id: &MonitorId) -> Result<()>;

    /// Remember whether a display's gamma ramp may be modified.
    fn set_gamma_flag(&mut self, id: &MonitorId, modified: bool) -> Result<()>;

    /// Displays whose gamma ramp may have been left modified by a crash.
    fn gamma_flag_ids(&mut self) -> Vec<MonitorId>;
}

/// In-memory platform for tests and `--fake` runs.
#[derive(Clone)]
struct FakePlatform {
    state: Arc<Mutex<FakeState>>,
}

#[derive(Default)]
struct FakeState {
    displays: BTreeMap<String, FakeDisplay>,
    flagged: BTreeSet<String>,
}

struct FakeDisplay {
    current: GammaRamp,
    overlay: Option<u8>,
    refuse_gamma: bool,
    ignore_gamma_below: Option<u16>,
}

impl FakePlatform {
    /// A fake display whose original ramp is the identity ramp.
    fn new(id: &MonitorId) -> Self {
        Self::with_original(id, identity_ramp())
    }

    /// A fake display with a specific original gamma ramp.
    fn with_original(id: &MonitorId, original: GammaRamp) -> Self {
        let mut displays = BTreeMap::new();
        displays.insert(
            id.0.clone(),
            FakeDisplay {
                current: original,
                overlay: None,
                refuse_gamma: false,
                ignore_gamma_below: None,
            },
        );
        Self {
            state: Arc::new(Mutex::new(FakeState {
                displays,
                ..FakeState::default()
            })),
        }
    }

    fn lock(&self) -> MutexGuard<'_, FakeState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[cfg(test)]
    fn refuse_gamma(&self, id: &MonitorId, refuse: bool) {
        if let Some(display) = self.lock().displays.get_mut(&id.0) {
            display.refuse_gamma = refuse;
        }
    }

    /// Mimic Windows: accept a ramp below `floor` without applying it.
    #[cfg(test)]
    fn ignore_gamma_below(&self, id: &MonitorId, floor: Option<u16>) {
        if let Some(display) = self.lock().displays.get_mut(&id.0) {
            display.ignore_gamma_below = floor;
        }
    }

    #[cfg(test)]
    fn current_gamma(&self, id: &MonitorId) -> Option<GammaRamp> {
        self.lock()
            .displays
            .get(&id.0)
            .map(|display| display.current)
    }

    #[cfg(test)]
    fn overlay(&self, id: &MonitorId) -> Option<u8> {
        self.lock()
            .displays
            .get(&id.0)
            .and_then(|display| display.overlay)
    }

    #[cfg(test)]
    fn is_flagged(&self, id: &MonitorId) -> bool {
        self.lock().flagged.contains(&id.0)
    }

    /// Simulate a previous run that crashed with this gamma ramp still dimmed.
    #[cfg(test)]
    fn simulate_crashed_gamma(&self, id: &MonitorId, level: u8) {
        let mut state = self.lock();
        if let Some(display) = state.displays.get_mut(&id.0) {
            display.current = gamma_ramp(level);
        }
        state.flagged.insert(id.0.clone());
    }
}

impl Platform for FakePlatform {
    fn read_gamma(&mut self, id: &MonitorId) -> Result<GammaRamp> {
        self.lock()
            .displays
            .get(&id.0)
            .map(|display| display.current)
            .ok_or_else(|| Error::NotFound(id.clone()))
    }

    fn write_gamma(&mut self, id: &MonitorId, ramp: &GammaRamp) -> Result<()> {
        let mut state = self.lock();
        let display = state
            .displays
            .get_mut(&id.0)
            .ok_or_else(|| Error::NotFound(id.clone()))?;
        if display.refuse_gamma {
            return Err(Error::Os("injected gamma refusal".into()));
        }
        if display
            .ignore_gamma_below
            .is_some_and(|floor| ramp[0][255] < floor)
        {
            return Ok(());
        }
        display.current = *ramp;
        Ok(())
    }

    fn show_overlay(&mut self, id: &MonitorId, alpha: u8) -> Result<()> {
        let mut state = self.lock();
        let display = state
            .displays
            .get_mut(&id.0)
            .ok_or_else(|| Error::NotFound(id.clone()))?;
        display.overlay = Some(alpha);
        Ok(())
    }

    fn hide_overlay(&mut self, id: &MonitorId) -> Result<()> {
        let mut state = self.lock();
        let display = state
            .displays
            .get_mut(&id.0)
            .ok_or_else(|| Error::NotFound(id.clone()))?;
        display.overlay = None;
        Ok(())
    }

    fn set_gamma_flag(&mut self, id: &MonitorId, modified: bool) -> Result<()> {
        let mut state = self.lock();
        if modified {
            state.flagged.insert(id.0.clone());
        } else {
            state.flagged.remove(&id.0);
        }
        Ok(())
    }

    fn gamma_flag_ids(&mut self) -> Vec<MonitorId> {
        self.lock().flagged.iter().cloned().map(MonitorId).collect()
    }
}

/// The backend's logic, over any [`Platform`].
struct Inner<P: Platform> {
    platform: P,
    id: MonitorId,
    name: String,
    state: DimState,
    /// The ramp read before the first gamma write, for restoring it exactly.
    original_gamma: Option<GammaRamp>,
    /// Whether this backend has successfully written a gamma ramp.
    gamma_written: bool,
    /// Whether this display is already in the persisted gamma-modified flag.
    gamma_flagged: bool,
}

impl<P: Platform> Inner<P> {
    fn new(platform: P, id: MonitorId, name: String) -> Self {
        Self {
            platform,
            id,
            name,
            state: DimState::new(),
            original_gamma: None,
            gamma_written: false,
            gamma_flagged: false,
        }
    }

    fn info(&self) -> MonitorInfo {
        MonitorInfo {
            id: self.id.clone(),
            name: self.name.clone(),
            kind: BackendKind::Software,
            silent: false,
        }
    }

    fn set_level(&mut self, value: u16) -> Result<()> {
        check_write(vcp::BRIGHTNESS, value, u16::from(MAX_LEVEL))?;
        let level = u8::try_from(value).map_err(|_| Error::OutOfRange {
            code: vcp::BRIGHTNESS,
            value,
            max: u16::from(MAX_LEVEL),
        })?;
        if level >= MAX_LEVEL {
            return self.restore();
        }
        let actions = self.state.set_level(level);
        self.run_actions(&actions)
    }

    fn run_actions(&mut self, actions: &[DimAction]) -> Result<()> {
        for action in actions {
            match action {
                DimAction::ApplyGamma { level } => self.apply_gamma(&gamma_ramp(*level))?,
                DimAction::RestoreGamma => self.restore_original_gamma()?,
                DimAction::ShowOverlay { alpha } => {
                    self.platform.show_overlay(&self.id, *alpha)?;
                }
                DimAction::HideOverlay => self.platform.hide_overlay(&self.id)?,
            }
        }
        Ok(())
    }

    fn apply_gamma(&mut self, ramp: &GammaRamp) -> Result<()> {
        if self.original_gamma.is_none() {
            match self.platform.read_gamma(&self.id) {
                Ok(original) => self.original_gamma = Some(original),
                Err(_) => {
                    // Without the original ramp there is no safe way to restore
                    // gamma, so use the overlay instead.
                    return self.fallback_to_overlay(false);
                }
            }
        }
        if !self.gamma_flagged {
            if self.platform.set_gamma_flag(&self.id, true).is_err() {
                self.original_gamma = None;
                return self.fallback_to_overlay(false);
            }
            self.gamma_flagged = true;
        }
        match self.platform.write_gamma(&self.id, ramp) {
            Ok(()) => {
                // Windows can return TRUE while silently ignoring a ramp it
                // considers unreadable (for example, a very dark one). Verify
                // the ramp actually took effect; otherwise use the overlay.
                match self.platform.read_gamma(&self.id) {
                    Ok(applied) if applied == *ramp => {
                        self.gamma_written = true;
                        Ok(())
                    }
                    _ => {
                        let was_written = self.gamma_written;
                        self.fallback_to_overlay(was_written)
                    }
                }
            }
            Err(_) => {
                let was_written = self.gamma_written;
                self.fallback_to_overlay(was_written)
            }
        }
    }

    /// Windows refused the gamma ramp: restore it when needed, then use the
    /// dark overlay for the current level.
    fn fallback_to_overlay(&mut self, gamma_written: bool) -> Result<()> {
        if gamma_written {
            // Putting the original back may fail too; the marker stays set in
            // that case so the next start resets the display to identity.
            let _ = self.restore_original_gamma();
        } else {
            self.original_gamma = None;
            self.gamma_written = false;
            self.clear_gamma_flag();
        }
        let actions = self.state.gamma_failed();
        for action in actions {
            if let DimAction::ShowOverlay { alpha } = action {
                self.platform.show_overlay(&self.id, alpha)?;
            }
        }
        Ok(())
    }

    /// Put the original gamma ramp back and clear the modified marker.
    fn restore_original_gamma(&mut self) -> Result<()> {
        let Some(original) = self.original_gamma else {
            self.gamma_written = false;
            self.clear_gamma_flag();
            return Ok(());
        };
        self.platform.write_gamma(&self.id, &original)?;
        // Keep the original ramp cached for later dimming sessions, so
        // returning to 100 % and dimming again does not depend on re-reading
        // the display's current ramp.
        self.gamma_written = false;
        self.clear_gamma_flag();
        Ok(())
    }

    /// Clear the persisted gamma-modified flag for this display.
    fn clear_gamma_flag(&mut self) {
        if self.gamma_flagged {
            let _ = self.platform.set_gamma_flag(&self.id, false);
            self.gamma_flagged = false;
        }
    }

    /// Restore the original gamma ramp and remove the overlay.
    ///
    /// Called when the feature turns off and from `Drop` when the app exits.
    fn restore(&mut self) -> Result<()> {
        let actions = self.state.restore();
        let mut first_error = None;
        let mut gamma_attempted = false;
        for action in actions {
            let result = match action {
                DimAction::RestoreGamma => {
                    gamma_attempted = true;
                    self.restore_original_gamma()
                }
                DimAction::HideOverlay => self.platform.hide_overlay(&self.id),
                DimAction::ApplyGamma { .. } | DimAction::ShowOverlay { .. } => Ok(()),
            };
            if first_error.is_none()
                && let Err(error) = result
            {
                first_error = Some(error);
            }
        }
        if !gamma_attempted
            && self.gamma_written
            && first_error.is_none()
            && let Err(error) = self.restore_original_gamma()
        {
            first_error = Some(error);
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

impl<P: Platform> Drop for Inner<P> {
    fn drop(&mut self) {
        // Best effort on exit; a failed restore leaves the gamma flag set for
        // recovery on the next start.
        let _ = self.restore();
    }
}

impl<P: Platform> fmt::Debug for Inner<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SoftwareDimBackend")
            .field("info", &self.info())
            .field("state", &self.state)
            .finish()
    }
}

impl<P: Platform> Backend for Inner<P> {
    fn kind(&self) -> BackendKind {
        BackendKind::Software
    }

    fn enumerate(&mut self) -> Result<Vec<MonitorInfo>> {
        Ok(vec![self.info()])
    }

    fn capabilities(&mut self, _id: &MonitorId) -> Result<Option<String>> {
        Ok(None)
    }

    fn get_vcp(&mut self, id: &MonitorId, code: VcpCode) -> Result<VcpValue> {
        if id != &self.id {
            return Err(Error::NotFound(id.clone()));
        }
        match code {
            vcp::BRIGHTNESS => self.get_brightness(id),
            _ => Err(Error::Unsupported(code)),
        }
    }

    fn set_vcp(&mut self, id: &MonitorId, code: VcpCode, value: u16) -> Result<()> {
        check_write(code, value, u16::from(MAX_LEVEL))?;
        if id != &self.id {
            return Err(Error::NotFound(id.clone()));
        }
        match code {
            vcp::BRIGHTNESS => self.set_brightness(id, value),
            _ => Err(Error::Unsupported(code)),
        }
    }

    fn get_brightness(&mut self, id: &MonitorId) -> Result<VcpValue> {
        if id != &self.id {
            return Err(Error::NotFound(id.clone()));
        }
        Ok(VcpValue {
            current: u16::from(self.state.level()),
            max: u16::from(MAX_LEVEL),
        })
    }

    fn set_brightness(&mut self, id: &MonitorId, value: u16) -> Result<()> {
        if id != &self.id {
            return Err(Error::NotFound(id.clone()));
        }
        self.set_level(value)
    }
}

/// The real software-dimming backend for one display.
pub struct SoftwareDimBackend(Inner<BackendPlatform>);

enum BackendPlatform {
    Real(RealPlatform),
    Fake(FakePlatform),
}

impl Platform for BackendPlatform {
    fn read_gamma(&mut self, id: &MonitorId) -> Result<GammaRamp> {
        match self {
            Self::Real(platform) => platform.read_gamma(id),
            Self::Fake(platform) => platform.read_gamma(id),
        }
    }

    fn write_gamma(&mut self, id: &MonitorId, ramp: &GammaRamp) -> Result<()> {
        match self {
            Self::Real(platform) => platform.write_gamma(id, ramp),
            Self::Fake(platform) => platform.write_gamma(id, ramp),
        }
    }

    fn show_overlay(&mut self, id: &MonitorId, alpha: u8) -> Result<()> {
        match self {
            Self::Real(platform) => platform.show_overlay(id, alpha),
            Self::Fake(platform) => platform.show_overlay(id, alpha),
        }
    }

    fn hide_overlay(&mut self, id: &MonitorId) -> Result<()> {
        match self {
            Self::Real(platform) => platform.hide_overlay(id),
            Self::Fake(platform) => platform.hide_overlay(id),
        }
    }

    fn set_gamma_flag(&mut self, id: &MonitorId, modified: bool) -> Result<()> {
        match self {
            Self::Real(platform) => platform.set_gamma_flag(id, modified),
            Self::Fake(platform) => platform.set_gamma_flag(id, modified),
        }
    }

    fn gamma_flag_ids(&mut self) -> Vec<MonitorId> {
        match self {
            Self::Real(platform) => platform.gamma_flag_ids(),
            Self::Fake(platform) => platform.gamma_flag_ids(),
        }
    }
}

impl SoftwareDimBackend {
    /// Create the real Windows backend for the display with this monitor ID.
    pub fn new(id: MonitorId, name: impl Into<String>) -> Self {
        Self(Inner::new(
            BackendPlatform::Real(RealPlatform::default()),
            id,
            name.into(),
        ))
    }

    /// Create an in-memory backend for tests and `--fake` runs.
    ///
    /// It accepts brightness changes, keeps a fake gamma ramp and fake overlay
    /// in memory, and never touches a real display.
    pub fn fake(id: MonitorId, name: impl Into<String>) -> Self {
        let platform = FakePlatform::new(&id);
        Self(Inner::new(BackendPlatform::Fake(platform), id, name.into()))
    }

    /// Restore the original gamma ramp and remove the overlay.
    ///
    /// The app calls this when the **Software dimming** feature is turned off.
    pub fn restore(&mut self) -> Result<()> {
        self.0.restore()
    }
}

impl fmt::Debug for SoftwareDimBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl Backend for SoftwareDimBackend {
    fn kind(&self) -> BackendKind {
        self.0.kind()
    }

    fn enumerate(&mut self) -> Result<Vec<MonitorInfo>> {
        self.0.enumerate()
    }

    fn capabilities(&mut self, id: &MonitorId) -> Result<Option<String>> {
        self.0.capabilities(id)
    }

    fn get_vcp(&mut self, id: &MonitorId, code: VcpCode) -> Result<VcpValue> {
        self.0.get_vcp(id, code)
    }

    fn set_vcp(&mut self, id: &MonitorId, code: VcpCode, value: u16) -> Result<()> {
        self.0.set_vcp(id, code, value)
    }

    fn get_brightness(&mut self, id: &MonitorId) -> Result<VcpValue> {
        self.0.get_brightness(id)
    }

    fn set_brightness(&mut self, id: &MonitorId, value: u16) -> Result<()> {
        self.0.set_brightness(id, value)
    }
}

/// Reset displays whose gamma ramp a previous run may have left modified.
///
/// Returns `true` when a stale gamma-modified flag was found and reset. The
/// flag file lists the affected display IDs; each is set back to the identity
/// ramp and removed from the list. Displays that are gone are simply dropped
/// from the list.
fn recover_with<P: Platform>(platform: &mut P) -> Result<bool> {
    let ids = platform.gamma_flag_ids();
    if ids.is_empty() {
        return Ok(false);
    }
    let identity = identity_ramp();
    for id in &ids {
        let _ = platform.write_gamma(id, &identity);
        platform.set_gamma_flag(id, false)?;
    }
    Ok(true)
}

/// Restore any display gamma ramp left dimmed by a crashed previous run.
///
/// This only touches displays listed in the "gamma modified" flag, which is
/// written before a gamma ramp is changed and cleared when it is put back.
#[cfg(windows)]
pub fn recover_crashed_gamma() -> Result<bool> {
    let mut platform = Win32Platform::default();
    recover_with(&mut platform)
}

/// There is no Windows gamma ramp to restore on other systems.
#[cfg(not(windows))]
pub fn recover_crashed_gamma() -> Result<bool> {
    Ok(false)
}

/// File used to remember displays whose gamma ramp is modified.
fn flag_file_path() -> Option<PathBuf> {
    crate::config::path().map(|path| path.with_file_name("software-dimming.flag"))
}

fn read_flag_file(path: &Path) -> BTreeSet<String> {
    let Ok(text) = fs::read_to_string(path) else {
        return BTreeSet::new();
    };
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

fn write_flag_file(path: &Path, ids: &BTreeSet<String>) -> Result<()> {
    if ids.is_empty() {
        return match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(Error::Os(format!(
                "cannot remove the gamma flag {}: {error}",
                path.display()
            ))),
        };
    }
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent).map_err(|error| {
            Error::Os(format!(
                "cannot create the folder for the gamma flag: {error}"
            ))
        })?;
    }
    let mut text = ids.iter().cloned().collect::<Vec<_>>().join("\n");
    text.push('\n');
    let temp = path.with_extension("flag.tmp");
    if let Err(error) = fs::write(&temp, text) {
        let _ = fs::remove_file(&temp);
        return Err(Error::Os(format!("cannot write the gamma flag: {error}")));
    }
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(Error::Os(format!("cannot replace the gamma flag: {error}")));
    }
    Ok(())
}

/// Windows platform: real gamma ramps and overlay windows.
#[cfg(windows)]
mod win32 {
    use std::collections::BTreeMap;
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr;
    use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

    use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        CreateDCW, CreateSolidBrush, DISPLAY_DEVICEW, DeleteDC, EnumDisplayDevicesW,
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::ColorSystem::{GetDeviceGammaRamp, SetDeviceGammaRamp};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, HWND_TOPMOST, LWA_ALPHA,
        MSG, PM_REMOVE, PeekMessageW, RegisterClassW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
        SWP_SHOWWINDOW, SetLayeredWindowAttributes, SetWindowPos, ShowWindow, TranslateMessage,
        WNDCLASS_STYLES, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };
    use windows::core::{BOOL, PCWSTR, w};

    use crate::monitors::{Error, MonitorId, Result};
    use crate::window_style::Rect;

    use super::{GammaRamp, Platform, flag_file_path, read_flag_file, write_flag_file};

    /// `EDD_GET_DEVICE_INTERFACE_NAME`: report the monitor's device path.
    const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 1;

    /// Overlay window class name.
    const OVERLAY_CLASS: PCWSTR = w!("LumenixSoftwareDimOverlay");

    /// Real Windows gamma ramps and overlay windows.
    #[derive(Default)]
    pub struct Win32Platform {
        overlays: Option<OverlayThread>,
    }

    impl Platform for Win32Platform {
        fn read_gamma(&mut self, id: &MonitorId) -> Result<GammaRamp> {
            let info = find_display(id).ok_or_else(|| Error::NotFound(id.clone()))?;
            let hdc = create_display_dc(&info)?;
            let mut ramp = [[0u16; 256]; 3];
            // SAFETY: `hdc` is a live display DC and `ramp` is 3 * 256 u16s, the
            // buffer size GetDeviceGammaRamp writes.
            let result = unsafe { GetDeviceGammaRamp(hdc, ramp.as_mut_ptr().cast::<c_void>()) };
            let error = std::io::Error::last_os_error();
            // SAFETY: `hdc` came from CreateDCW above and is released once here.
            let _ = unsafe { DeleteDC(hdc) };
            if result.as_bool() {
                Ok(ramp)
            } else {
                Err(Error::Os(format!("GetDeviceGammaRamp failed: {error}")))
            }
        }

        fn write_gamma(&mut self, id: &MonitorId, ramp: &GammaRamp) -> Result<()> {
            let info = find_display(id).ok_or_else(|| Error::NotFound(id.clone()))?;
            let hdc = create_display_dc(&info)?;
            // SAFETY: `hdc` is a live display DC and `ramp` is 3 * 256 u16s, the
            // layout SetDeviceGammaRamp expects.
            let result = unsafe { SetDeviceGammaRamp(hdc, ramp.as_ptr().cast::<c_void>()) };
            let error = std::io::Error::last_os_error();
            // SAFETY: `hdc` came from CreateDCW above and is released once here.
            let _ = unsafe { DeleteDC(hdc) };
            if result.as_bool() {
                Ok(())
            } else {
                Err(Error::Os(format!("SetDeviceGammaRamp failed: {error}")))
            }
        }

        fn show_overlay(&mut self, id: &MonitorId, alpha: u8) -> Result<()> {
            let rect = find_display(id)
                .map(|info| info.monitorInfo.rcMonitor)
                .map(|rect| Rect {
                    left: rect.left,
                    top: rect.top,
                    right: rect.right,
                    bottom: rect.bottom,
                })
                .ok_or_else(|| Error::NotFound(id.clone()))?;
            if self.overlays.is_none() {
                self.overlays = Some(OverlayThread::start()?);
            }
            match self.overlays.as_ref() {
                Some(overlays) => overlays.show(id, rect, alpha),
                None => Err(Error::Os("overlay thread did not start".into())),
            }
        }

        fn hide_overlay(&mut self, id: &MonitorId) -> Result<()> {
            match self.overlays.as_ref() {
                Some(overlays) => overlays.hide(id),
                None => Ok(()),
            }
        }

        fn set_gamma_flag(&mut self, id: &MonitorId, modified: bool) -> Result<()> {
            let Some(path) = flag_file_path() else {
                return Err(Error::Os("no settings folder for the gamma flag".into()));
            };
            let mut ids = read_flag_file(&path);
            if modified {
                ids.insert(id.0.clone());
            } else {
                ids.remove(&id.0);
            }
            write_flag_file(&path, &ids)
        }

        fn gamma_flag_ids(&mut self) -> Vec<MonitorId> {
            let Some(path) = flag_file_path() else {
                return Vec::new();
            };
            read_flag_file(&path).into_iter().map(MonitorId).collect()
        }
    }

    /// One monitor as Windows describes it.
    fn find_display(id: &MonitorId) -> Option<MONITORINFOEXW> {
        for hmonitor in hmonitors() {
            let Some(info) = monitor_info(hmonitor) else {
                continue;
            };
            if device_path(&info).is_some_and(|path| path.eq_ignore_ascii_case(&id.0)) {
                return Some(info);
            }
        }
        None
    }

    fn create_display_dc(info: &MONITORINFOEXW) -> Result<HDC> {
        // SAFETY: `info.szDevice` is a NUL-terminated device name returned by
        // GetMonitorInfoW; the call only reads it.
        let hdc = unsafe {
            CreateDCW(
                w!("DISPLAY"),
                PCWSTR(info.szDevice.as_ptr()),
                PCWSTR::null(),
                None,
            )
        };
        if hdc.is_invalid() {
            Err(Error::Os(format!(
                "CreateDCW failed: {}",
                std::io::Error::last_os_error()
            )))
        } else {
            Ok(hdc)
        }
    }

    fn hmonitors() -> Vec<HMONITOR> {
        unsafe extern "system" fn collect(
            hmonitor: HMONITOR,
            _hdc: HDC,
            _rect: *mut RECT,
            data: LPARAM,
        ) -> BOOL {
            // SAFETY: `data` is the pointer to the caller's list passed below.
            // The list outlives the call and is not used anywhere else meanwhile.
            let monitors = unsafe { &mut *(data.0 as *mut Vec<HMONITOR>) };
            monitors.push(hmonitor);
            BOOL(1)
        }

        let mut monitors = Vec::new();
        // SAFETY: no device context and no clip rectangle select every monitor,
        // and `collect` only writes into `monitors`.
        let found = unsafe {
            EnumDisplayMonitors(
                None,
                None,
                Some(collect),
                LPARAM(ptr::from_mut(&mut monitors) as isize),
            )
        };
        if found.as_bool() {
            monitors
        } else {
            Vec::new()
        }
    }

    fn monitor_info(hmonitor: HMONITOR) -> Option<MONITORINFOEXW> {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: `info` has `cbSize` set and GetMonitorInfoW only writes into it.
        unsafe { GetMonitorInfoW(hmonitor, &mut info.monitorInfo) }
            .ok()
            .ok()?;
        Some(info)
    }

    fn device_path(info: &MONITORINFOEXW) -> Option<String> {
        let mut device = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        // SAFETY: `device` has `cb` set and the device name is NUL-terminated.
        let found = unsafe {
            EnumDisplayDevicesW(
                PCWSTR(info.szDevice.as_ptr()),
                0,
                &mut device,
                EDD_GET_DEVICE_INTERFACE_NAME,
            )
        };
        if !found.as_bool() {
            return None;
        }
        let path = utf16(&device.DeviceID);
        (!path.is_empty()).then_some(path)
    }

    fn utf16(text: &[u16]) -> String {
        let end = text
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(text.len());
        String::from_utf16_lossy(&text[..end]).trim().to_string()
    }

    enum OverlayCommand {
        Show {
            id: MonitorId,
            rect: Rect,
            alpha: u8,
            reply: Sender<Result<()>>,
        },
        Hide {
            id: MonitorId,
            reply: Sender<Result<()>>,
        },
        Shutdown,
    }

    /// A thread that owns every overlay window and pumps its messages.
    struct OverlayThread {
        commands: Sender<OverlayCommand>,
        thread: Option<JoinHandle<()>>,
    }

    impl OverlayThread {
        fn start() -> Result<Self> {
            let (commands, receiver) = mpsc::channel();
            let thread = thread::Builder::new()
                .name("lumenix-software-dim".into())
                .spawn(move || run_overlay_thread(receiver))
                .map_err(|error| Error::Os(format!("cannot start the overlay thread: {error}")))?;
            Ok(Self {
                commands,
                thread: Some(thread),
            })
        }

        fn show(&self, id: &MonitorId, rect: Rect, alpha: u8) -> Result<()> {
            let (reply, answer) = mpsc::channel();
            self.commands
                .send(OverlayCommand::Show {
                    id: id.clone(),
                    rect,
                    alpha,
                    reply,
                })
                .map_err(|_| Error::Os("the overlay thread stopped".into()))?;
            answer
                .recv_timeout(Duration::from_secs(2))
                .map_err(|_| Error::Os("the overlay thread did not answer".into()))?
        }

        fn hide(&self, id: &MonitorId) -> Result<()> {
            let (reply, answer) = mpsc::channel();
            self.commands
                .send(OverlayCommand::Hide {
                    id: id.clone(),
                    reply,
                })
                .map_err(|_| Error::Os("the overlay thread stopped".into()))?;
            answer
                .recv_timeout(Duration::from_secs(2))
                .map_err(|_| Error::Os("the overlay thread did not answer".into()))?
        }
    }

    impl Drop for OverlayThread {
        fn drop(&mut self) {
            let _ = self.commands.send(OverlayCommand::Shutdown);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    fn run_overlay_thread(commands: Receiver<OverlayCommand>) {
        let mut windows: BTreeMap<String, isize> = BTreeMap::new();
        loop {
            pump_messages();
            match commands.try_recv() {
                Ok(OverlayCommand::Show {
                    id,
                    rect,
                    alpha,
                    reply,
                }) => {
                    let result = show_window(&mut windows, &id, rect, alpha);
                    let _ = reply.send(result);
                }
                Ok(OverlayCommand::Hide { id, reply }) => {
                    let result = hide_window(&mut windows, &id);
                    let _ = reply.send(result);
                }
                Ok(OverlayCommand::Shutdown) | Err(TryRecvError::Disconnected) => break,
                Err(TryRecvError::Empty) => thread::sleep(Duration::from_millis(5)),
            }
        }
        for native in windows.values().copied() {
            destroy_window(native);
        }
    }

    fn pump_messages() {
        loop {
            let mut message = MSG::default();
            // SAFETY: `message` is a valid MSG on the stack; PeekMessageW only
            // writes into it.
            let has_message =
                unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool();
            if !has_message {
                break;
            }
            // SAFETY: the message came from this thread's queue.
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    fn show_window(
        windows: &mut BTreeMap<String, isize>,
        id: &MonitorId,
        rect: Rect,
        alpha: u8,
    ) -> Result<()> {
        let width = (rect.right - rect.left).max(1);
        let height = (rect.bottom - rect.top).max(1);
        let native = match windows.get(&id.0).copied() {
            Some(native) => native,
            None => {
                let native = create_overlay_window(rect, width, height)?;
                windows.insert(id.0.clone(), native);
                native
            }
        };
        let hwnd = HWND(native as *mut c_void);
        // SAFETY: `hwnd` is an overlay window created by this thread above or
        // on an earlier command; all calls only change its own alpha, position
        // and visibility without activating it.
        unsafe {
            SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA).map_err(|error| {
                Error::Os(format!("SetLayeredWindowAttributes failed: {error}"))
            })?;
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                rect.left,
                rect.top,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
            .map_err(|error| Error::Os(format!("SetWindowPos failed: {error}")))?;
        }
        Ok(())
    }

    fn hide_window(windows: &mut BTreeMap<String, isize>, id: &MonitorId) -> Result<()> {
        if let Some(native) = windows.remove(&id.0) {
            destroy_window(native);
        }
        Ok(())
    }

    unsafe extern "system" fn overlay_window_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // SAFETY: this is the standard window procedure, forwarding the
        // message Windows sent to this window.
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    fn create_overlay_window(rect: Rect, width: i32, height: i32) -> Result<isize> {
        // SAFETY: passing NULL asks for the handle of the current executable,
        // which has no pointer arguments or side effects.
        let module = unsafe { GetModuleHandleW(None) }
            .map_err(|error| Error::Os(format!("GetModuleHandleW failed: {error}")))?;
        let instance = HINSTANCE(module.0);
        let brush = unsafe { CreateSolidBrush(COLORREF(0)) };
        let class = WNDCLASSW {
            style: WNDCLASS_STYLES(0),
            lpfnWndProc: Some(overlay_window_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: Default::default(),
            hCursor: Default::default(),
            hbrBackground: brush,
            lpszMenuName: PCWSTR::null(),
            lpszClassName: OVERLAY_CLASS,
        };
        // SAFETY: `class` is live for the call and its strings are static.
        // Registering an already registered class fails harmlessly.
        let _ = unsafe { RegisterClassW(&class) };
        let style =
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        // SAFETY: the class is registered above, the strings are static and the
        // returned handle is owned by this thread.
        let hwnd = unsafe {
            CreateWindowExW(
                style,
                OVERLAY_CLASS,
                w!(""),
                WS_POPUP,
                rect.left,
                rect.top,
                width,
                height,
                None,
                None,
                Some(instance),
                None,
            )
        }
        .map_err(|error| Error::Os(format!("CreateWindowExW failed: {error}")))?;
        Ok(hwnd.0 as isize)
    }

    fn destroy_window(native: isize) {
        // SAFETY: `native` is an overlay window owned by this thread.
        let _ = unsafe { DestroyWindow(HWND(native as *mut c_void)) };
    }
}

/// Stub platform on non-Windows systems.
#[cfg(not(windows))]
mod stub {
    use crate::monitors::{Error, MonitorId, Result};

    use super::{GammaRamp, Platform};

    #[derive(Debug, Default)]
    pub struct StubPlatform;

    impl Platform for StubPlatform {
        fn read_gamma(&mut self, _id: &MonitorId) -> Result<GammaRamp> {
            Err(Error::NotImplemented("software dimming"))
        }

        fn write_gamma(&mut self, _id: &MonitorId, _ramp: &GammaRamp) -> Result<()> {
            Err(Error::NotImplemented("software dimming"))
        }

        fn show_overlay(&mut self, _id: &MonitorId, _alpha: u8) -> Result<()> {
            Err(Error::NotImplemented("software dimming"))
        }

        fn hide_overlay(&mut self, _id: &MonitorId) -> Result<()> {
            Ok(())
        }

        fn set_gamma_flag(&mut self, _id: &MonitorId, _modified: bool) -> Result<()> {
            Ok(())
        }

        fn gamma_flag_ids(&mut self) -> Vec<MonitorId> {
            Vec::new()
        }
    }
}

#[cfg(not(windows))]
use stub::StubPlatform;
#[cfg(windows)]
use win32::Win32Platform;

#[cfg(windows)]
type RealPlatform = Win32Platform;
#[cfg(not(windows))]
type RealPlatform = StubPlatform;

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    fn id() -> MonitorId {
        MonitorId(r"DISPLAY\SOFT01\FAKE".into())
    }

    fn sample_ramp() -> GammaRamp {
        let mut ramp = [[0u16; 256]; 3];
        for (channel_index, channel) in ramp.iter_mut().enumerate() {
            for (index, value) in channel.iter_mut().enumerate() {
                *value =
                    u16::try_from((index * 200 + channel_index * 10) % 65_536).unwrap_or(u16::MAX);
            }
        }
        ramp
    }

    fn backend_with(fake: &FakePlatform) -> Inner<FakePlatform> {
        Inner::new(fake.clone(), id(), "Software screen".into())
    }

    #[test]
    fn effective_level_never_falls_below_the_floor() {
        assert_eq!(effective_level(0), MIN_LEVEL);
        assert_eq!(effective_level(19), MIN_LEVEL);
        assert_eq!(effective_level(20), 20);
        assert_eq!(effective_level(50), 50);
        assert_eq!(effective_level(100), 100);
        assert_eq!(effective_level(150), 100);
    }

    #[test]
    fn gamma_ramp_at_100_percent_is_the_identity_ramp() {
        let ramp = gamma_ramp(100);
        let identity = identity_ramp();

        assert_eq!(ramp, identity);
        assert_eq!(ramp[0][0], 0);
        assert_eq!(ramp[0][255], 65_535);
        assert_eq!(ramp[1][128], 128 * 257);
        assert_eq!(ramp[2][1], 257);
        assert_eq!(ramp, gamma_ramp(150));
    }

    #[test]
    fn gamma_ramp_scales_with_the_level_in_16_bits() {
        let half = gamma_ramp(50);

        assert_eq!(half[0][0], 0);
        assert_eq!(half[0][255], 32_768);
        assert_eq!(half[0][128], 16_448);
        // Brightness only: all three channels are identical.
        assert_eq!(half[0], half[1]);
        assert_eq!(half[1], half[2]);
        for channel in half {
            for value in channel {
                assert!(value <= 32_768);
            }
        }
    }

    #[test]
    fn gamma_ramp_at_zero_uses_the_minimum_floor_and_stays_monotonic() {
        let floor = gamma_ramp(0);

        assert_eq!(floor, gamma_ramp(MIN_LEVEL));
        assert_eq!(floor[0][255], 13_107);
        assert_eq!(floor[0][128], 6_579);
        for level in [0, 1, 10, 20, 35, 50, 75, 100, 200] {
            let ramp = gamma_ramp(level);
            for channel in ramp {
                for pair in channel.windows(2) {
                    assert!(
                        pair[0] <= pair[1],
                        "the ramp must be monotonic at level {level}"
                    );
                }
            }
        }
        assert!(floor[0][255] >= 13_107);
    }

    #[test]
    fn overlay_alpha_matches_the_level_and_the_floor() {
        assert_eq!(overlay_alpha(100), 0);
        assert_eq!(overlay_alpha(150), 0);
        assert_eq!(overlay_alpha(50), 128);
        assert_eq!(overlay_alpha(20), 204);
        assert_eq!(overlay_alpha(0), 204);
        for level in 0..=100u8 {
            assert!(overlay_alpha(level) <= 204);
        }
        assert!(overlay_alpha(30) > overlay_alpha(60));
        assert!(overlay_alpha(60) > overlay_alpha(90));
    }

    #[test]
    fn state_machine_applies_gamma_then_restores_at_100_percent() {
        let mut state = DimState::new();
        assert_eq!(state.applied(), Applied::None);
        assert_eq!(state.level(), 100);

        assert_eq!(
            state.set_level(50),
            vec![DimAction::ApplyGamma { level: 50 }]
        );
        assert_eq!(state.applied(), Applied::Gamma);
        assert_eq!(state.level(), 50);

        // Moving the slider updates the same ramp.
        assert_eq!(
            state.set_level(30),
            vec![DimAction::ApplyGamma { level: 30 }]
        );
        assert_eq!(state.applied(), Applied::Gamma);

        // Back to 100 % restores the original ramp once.
        assert_eq!(state.set_level(100), vec![DimAction::RestoreGamma]);
        assert_eq!(state.applied(), Applied::None);
        assert_eq!(state.level(), 100);
        assert_eq!(state.set_level(100), Vec::new());
    }

    #[test]
    fn state_machine_falls_back_to_the_overlay_when_gamma_is_blocked() {
        let mut state = DimState::new();
        let _ = state.set_level(50);

        assert_eq!(
            state.gamma_failed(),
            vec![
                DimAction::RestoreGamma,
                DimAction::ShowOverlay { alpha: 128 },
            ]
        );
        assert!(state.gamma_blocked());
        assert_eq!(state.applied(), Applied::Overlay);

        assert_eq!(
            state.set_level(30),
            vec![DimAction::ShowOverlay { alpha: 179 }]
        );
        assert_eq!(state.set_level(100), vec![DimAction::HideOverlay]);
        assert_eq!(state.applied(), Applied::None);
        assert!(!state.gamma_blocked());
    }

    #[test]
    fn restoring_clears_the_gamma_block_for_a_new_session() {
        let mut state = DimState::new();
        let _ = state.set_level(50);
        let _ = state.gamma_failed();
        let _ = state.set_level(100);

        // A later dimming session tries the gamma ramp again.
        assert_eq!(
            state.set_level(60),
            vec![DimAction::ApplyGamma { level: 60 }]
        );
    }

    #[test]
    fn state_machine_restore_is_idempotent() {
        let mut state = DimState::new();
        let _ = state.set_level(40);

        assert_eq!(state.restore(), vec![DimAction::RestoreGamma]);
        assert_eq!(state.restore(), Vec::new());
        assert_eq!(state.level(), 100);

        let _ = state.set_level(40);
        let _ = state.gamma_failed();
        assert_eq!(state.restore(), vec![DimAction::HideOverlay]);
        assert_eq!(state.restore(), Vec::new());
    }

    #[test]
    fn backend_is_a_software_brightness_backend() -> TestResult {
        let fake = FakePlatform::new(&id());
        let mut backend = backend_with(&fake);

        assert_eq!(backend.kind(), BackendKind::Software);
        assert_eq!(
            backend.enumerate()?,
            vec![MonitorInfo {
                id: id(),
                name: "Software screen".into(),
                kind: BackendKind::Software,
                silent: false,
            }]
        );
        assert_eq!(backend.capabilities(&id())?, None);
        assert_eq!(
            backend.get_brightness(&id())?,
            VcpValue {
                current: 100,
                max: 100
            }
        );
        assert_eq!(
            backend.get_vcp(&id(), vcp::CONTRAST),
            Err(Error::Unsupported(vcp::CONTRAST))
        );
        assert_eq!(
            backend.set_vcp(&id(), vcp::FACTORY_RESET, 1),
            Err(Error::Refused(
                "factory reset needs explicit user confirmation"
            ))
        );
        let other = MonitorId(r"DISPLAY\OTHER\FAKE".into());
        assert_eq!(
            backend.get_brightness(&other),
            Err(Error::NotFound(other.clone()))
        );
        assert_eq!(
            backend.set_brightness(&other, 50),
            Err(Error::NotFound(other))
        );
        Ok(())
    }

    #[test]
    fn gamma_is_written_and_the_original_is_restored_at_100_percent() -> TestResult {
        let original = sample_ramp();
        let fake = FakePlatform::with_original(&id(), original);
        let mut backend = backend_with(&fake);

        backend.set_brightness(&id(), 50)?;
        assert_eq!(fake.current_gamma(&id()), Some(gamma_ramp(50)));
        assert!(fake.is_flagged(&id()));
        assert_eq!(
            backend.get_brightness(&id())?,
            VcpValue {
                current: 50,
                max: 100
            }
        );

        backend.set_brightness(&id(), 25)?;
        assert_eq!(fake.current_gamma(&id()), Some(gamma_ramp(25)));
        assert_eq!(fake.overlay(&id()), None);

        backend.set_brightness(&id(), 100)?;
        assert_eq!(fake.current_gamma(&id()), Some(original));
        assert!(!fake.is_flagged(&id()));
        assert_eq!(fake.overlay(&id()), None);
        Ok(())
    }

    #[test]
    fn gamma_dims_again_after_returning_to_100_percent() -> TestResult {
        let original = sample_ramp();
        let fake = FakePlatform::with_original(&id(), original);
        let mut backend = backend_with(&fake);

        backend.set_brightness(&id(), 50)?;
        assert_eq!(fake.current_gamma(&id()), Some(gamma_ramp(50)));

        backend.set_brightness(&id(), 100)?;
        assert_eq!(fake.current_gamma(&id()), Some(original));
        assert!(!fake.is_flagged(&id()));

        backend.set_brightness(&id(), 30)?;
        assert_eq!(fake.current_gamma(&id()), Some(gamma_ramp(30)));
        assert_eq!(backend.get_brightness(&id())?.current, 30);
        assert!(fake.is_flagged(&id()));

        backend.set_brightness(&id(), 100)?;
        assert_eq!(fake.current_gamma(&id()), Some(original));
        Ok(())
    }

    #[test]
    fn a_silently_ignored_gamma_ramp_falls_back_to_the_overlay() -> TestResult {
        let original = sample_ramp();
        let fake = FakePlatform::with_original(&id(), original);
        fake.ignore_gamma_below(&id(), Some(32_768));
        let mut backend = backend_with(&fake);

        backend.set_brightness(&id(), 50)?;
        assert_eq!(fake.current_gamma(&id()), Some(gamma_ramp(50)));
        assert_eq!(fake.overlay(&id()), None);

        backend.set_brightness(&id(), 100)?;
        assert_eq!(fake.current_gamma(&id()), Some(original));

        // Windows returns TRUE but ignores this dark ramp; the backend detects
        // that and dims with the overlay instead.
        backend.set_brightness(&id(), 30)?;
        assert_eq!(fake.current_gamma(&id()), Some(original));
        assert_eq!(fake.overlay(&id()), Some(overlay_alpha(30)));
        assert_eq!(backend.get_brightness(&id())?.current, 30);
        assert!(!fake.is_flagged(&id()));

        backend.set_brightness(&id(), 100)?;
        assert_eq!(fake.overlay(&id()), None);
        assert_eq!(fake.current_gamma(&id()), Some(original));
        Ok(())
    }

    #[test]
    fn brightness_below_the_floor_is_clamped() -> TestResult {
        let fake = FakePlatform::new(&id());
        let mut backend = backend_with(&fake);

        backend.set_brightness(&id(), 0)?;
        assert_eq!(fake.current_gamma(&id()), Some(gamma_ramp(MIN_LEVEL)));
        assert_eq!(
            backend.get_brightness(&id())?,
            VcpValue {
                current: u16::from(MIN_LEVEL),
                max: 100
            }
        );

        assert_eq!(
            backend.set_brightness(&id(), 101),
            Err(Error::OutOfRange {
                code: vcp::BRIGHTNESS,
                value: 101,
                max: 100,
            })
        );
        assert_eq!(fake.current_gamma(&id()), Some(gamma_ramp(MIN_LEVEL)));
        Ok(())
    }

    #[test]
    fn a_refused_gamma_ramp_falls_back_to_the_overlay() -> TestResult {
        let original = sample_ramp();
        let fake = FakePlatform::with_original(&id(), original);
        fake.refuse_gamma(&id(), true);
        let mut backend = backend_with(&fake);

        backend.set_brightness(&id(), 50)?;
        assert_eq!(fake.current_gamma(&id()), Some(original));
        assert_eq!(fake.overlay(&id()), Some(128));
        assert!(!fake.is_flagged(&id()));

        backend.set_brightness(&id(), 25)?;
        assert_eq!(fake.overlay(&id()), Some(191));

        backend.set_brightness(&id(), 100)?;
        assert_eq!(fake.overlay(&id()), None);
        assert_eq!(fake.current_gamma(&id()), Some(original));
        Ok(())
    }

    #[test]
    fn restore_puts_everything_back_and_is_idempotent() -> TestResult {
        let original = sample_ramp();
        let fake = FakePlatform::with_original(&id(), original);
        let mut backend = backend_with(&fake);

        backend.set_brightness(&id(), 40)?;
        backend.restore()?;
        assert_eq!(fake.current_gamma(&id()), Some(original));
        assert!(!fake.is_flagged(&id()));
        backend.restore()?;
        assert_eq!(fake.current_gamma(&id()), Some(original));

        fake.refuse_gamma(&id(), true);
        backend.set_brightness(&id(), 40)?;
        assert_eq!(fake.overlay(&id()), Some(153));
        backend.restore()?;
        assert_eq!(fake.overlay(&id()), None);
        Ok(())
    }

    #[test]
    fn dropping_the_backend_restores_the_display() -> TestResult {
        let original = sample_ramp();
        let fake = FakePlatform::with_original(&id(), original);

        {
            let mut backend = backend_with(&fake);
            backend.set_brightness(&id(), 50)?;
            assert_eq!(fake.current_gamma(&id()), Some(gamma_ramp(50)));
            assert!(fake.is_flagged(&id()));
        }

        assert_eq!(fake.current_gamma(&id()), Some(original));
        assert!(!fake.is_flagged(&id()));
        assert_eq!(fake.overlay(&id()), None);

        {
            let mut backend = backend_with(&fake);
            fake.refuse_gamma(&id(), true);
            backend.set_brightness(&id(), 50)?;
            assert_eq!(fake.overlay(&id()), Some(128));
        }
        assert_eq!(fake.overlay(&id()), None);
        Ok(())
    }

    #[test]
    fn crash_recovery_resets_flagged_displays_to_identity() -> TestResult {
        let fake = FakePlatform::with_original(&id(), sample_ramp());
        fake.simulate_crashed_gamma(&id(), 40);
        assert_eq!(fake.current_gamma(&id()), Some(gamma_ramp(40)));
        assert!(fake.is_flagged(&id()));

        assert!(recover_with(&mut fake.clone())?);
        assert_eq!(fake.current_gamma(&id()), Some(identity_ramp()));
        assert!(!fake.is_flagged(&id()));

        // The flag is gone, so a second start has nothing to do.
        assert!(!recover_with(&mut fake.clone())?);
        Ok(())
    }

    #[test]
    fn crash_recovery_with_no_flag_does_not_touch_gamma() -> TestResult {
        let original = sample_ramp();
        let fake = FakePlatform::with_original(&id(), original);

        assert!(!recover_with(&mut fake.clone())?);
        assert_eq!(fake.current_gamma(&id()), Some(original));
        Ok(())
    }

    #[test]
    fn the_gamma_flag_file_round_trips_and_is_removed_when_empty() -> TestResult {
        let mut path = std::env::temp_dir();
        path.push(format!(
            "lumenix-software-dim-{}-flag-test",
            std::process::id()
        ));
        let _ = fs::remove_file(&path);

        let mut ids = BTreeSet::new();
        ids.insert(id().0);
        write_flag_file(&path, &ids)?;
        assert_eq!(read_flag_file(&path), ids);
        assert!(!path.with_extension("flag.tmp").exists());

        write_flag_file(&path, &BTreeSet::new())?;
        assert!(!path.exists());
        assert!(read_flag_file(&path).is_empty());

        // The flag can be recreated after a restore to 100 %.
        write_flag_file(&path, &ids)?;
        assert_eq!(read_flag_file(&path), ids);
        let _ = fs::remove_file(&path);
        Ok(())
    }

    #[test]
    fn the_fake_constructor_works_like_a_backend() -> TestResult {
        let mut backend = SoftwareDimBackend::fake(id(), "Fake screen");

        assert_eq!(backend.kind(), BackendKind::Software);
        backend.set_brightness(&id(), 50)?;
        assert_eq!(
            backend.get_brightness(&id())?,
            VcpValue {
                current: 50,
                max: 100
            }
        );
        backend.restore()?;
        assert_eq!(
            backend.get_brightness(&id())?,
            VcpValue {
                current: 100,
                max: 100
            }
        );
        Ok(())
    }
}
