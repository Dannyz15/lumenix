//! Input switching and monitor power, as app-level actions.
//!
//! The flyout, its confirm panel and the hotkeys call these functions. They
//! check a request against the monitor's capabilities, check it again with
//! [`check_write`], and send the write to the worker thread, so no DDC/CI call
//! ever runs on the UI thread. The worker reads the value back and reports it
//! like any other change.
//!
//! Only VCP `0x60` (input source) and `0xD6` (power mode) are written, and a
//! monitor that doesn't list the feature simply gets [`Error::Unsupported`].
//! VCP `0x04` (factory reset) is refused by [`check_write`] before anything is
//! sent.
//!
//! Turning a screen off also remembers it in [`WakeOnInput`], so the next user
//! input can send DPM on (`0xD6` = `01`) to the screens Lumenix turned off.

use std::collections::BTreeMap;

use crate::config::InputPowerConfig;
use crate::monitors::{
    Error, MonitorId, Result, check_write, inputs,
    vcp::{self, POWER_MODE},
};
use crate::worker::{Command, MonitorState, WorkerHandle};

/// The MCCS DPM "on" value for VCP `0xD6`.
pub const POWER_ON: u16 = 0x01;

/// How long after a turn-off before new input wakes that monitor.
///
/// The click or key that turned the screen off is input too, so an input that
/// arrives within this grace period is ignored.
pub const WAKE_GRACE_MILLIS: u32 = 1000;

/// The monitors Lumenix turned off, waiting for the next user input.
///
/// Pure: the caller supplies `GetTickCount` ticks in milliseconds. A monitor is
/// due once the last input is strictly newer than its turn-off tick plus
/// [`WAKE_GRACE_MILLIS`], so the click or hotkey that turned it off doesn't wake
/// it at once.
#[derive(Debug, Default)]
pub struct WakeOnInput {
    monitors: BTreeMap<MonitorId, u32>,
}

impl WakeOnInput {
    /// Remember monitors that were turned off at tick `now`.
    pub fn remember(&mut self, monitors: impl IntoIterator<Item = MonitorId>, now: u32) {
        for id in monitors {
            self.monitors.insert(id, now);
        }
    }

    /// Whether any monitor is waiting to be woken.
    pub fn is_empty(&self) -> bool {
        self.monitors.is_empty()
    }

    /// Remove and return the monitors whose grace passed after new input.
    ///
    /// `last_input` and `now` come from [`crate::idle::input_ticks`]. Each
    /// monitor is returned once and then forgotten.
    pub fn due(&mut self, last_input: u32, now: u32) -> Vec<MonitorId> {
        let due = self
            .monitors
            .iter()
            .filter(|&(_, &turned_off)| input_after_grace(last_input, now, turned_off))
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for id in &due {
            self.monitors.remove(id);
        }
        due
    }
}

/// Whether the last input came after a turn-off plus the grace period.
fn input_after_grace(last_input: u32, now: u32, turned_off: u32) -> bool {
    let since_input = now.wrapping_sub(last_input);
    let since_turn_off = now.wrapping_sub(turned_off);
    since_input < since_turn_off.saturating_sub(WAKE_GRACE_MILLIS)
}

/// The two actions that ask once before their first use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmKind {
    /// Switching a monitor to another input.
    Input,
    /// Turning a monitor off.
    Power,
}

impl ConfirmKind {
    /// Whether this action still needs the safety confirm.
    ///
    /// "Don't ask again" turns the matching flag on, so the question is asked
    /// only until the user answers it once for that action.
    pub const fn needs_confirm(self, config: &InputPowerConfig) -> bool {
        match self {
            Self::Input => !config.skip_input_confirm,
            Self::Power => !config.skip_power_confirm,
        }
    }

    /// Remember "Don't ask again" for this action.
    pub const fn remember(self, config: &mut InputPowerConfig) {
        match self {
            Self::Input => config.skip_input_confirm = true,
            Self::Power => config.skip_power_confirm = true,
        }
    }

    /// The flyout panel value: 0 is closed, 1 input and 2 power.
    pub const fn panel(self) -> i32 {
        match self {
            Self::Input => 1,
            Self::Power => 2,
        }
    }

    /// The primary button in the confirm panel.
    pub const fn action(self) -> &'static str {
        match self {
            Self::Input => "Switch",
            Self::Power => "Turn off",
        }
    }
}

/// The input confirm shown before the first switch.
pub fn input_confirm_text(monitor: &str, input: &str) -> String {
    format!(
        "{monitor} will show {input}. To come back, use the monitor's own buttons or switch back here."
    )
}

/// The power confirm shown before the first turn-off.
pub fn power_confirm_text(monitor: &str) -> String {
    format!("{monitor} will turn off. Move the mouse or press a key to wake it.")
}

/// Switch a monitor to one of the input values its capabilities list.
pub fn set_input(
    worker: &WorkerHandle,
    states: &[MonitorState],
    id: &MonitorId,
    value: u16,
) -> Result<()> {
    let state = state_for(states, id)?;
    send(worker, input_command(state, value)?)
}

/// Turn a monitor off with DPM off (`0xD6` = `05`).
///
/// Returns the monitor that was queued, so the caller can remember it for
/// waking on the next input.
pub fn power_off(
    worker: &WorkerHandle,
    states: &[MonitorState],
    id: &MonitorId,
) -> Result<MonitorId> {
    let state = state_for(states, id)?;
    send(worker, power_command(state)?)?;
    Ok(state.info.id.clone())
}

/// Turn off every monitor that lists DPM off.
///
/// Monitors without the control are skipped, and the command is never sent to
/// a monitor that only lists another power mode. Returns the monitors that were
/// queued, so the caller can remember them for waking.
pub fn power_off_all(worker: &WorkerHandle, states: &[MonitorState]) -> Result<Vec<MonitorId>> {
    let mut turned_off = Vec::new();
    for state in states {
        if inputs::power_off_value(state.caps.as_ref()).is_some() {
            send(worker, power_command(state)?)?;
            turned_off.push(state.info.id.clone());
        }
    }
    Ok(turned_off)
}

/// Turn a monitor back on with DPM on (`0xD6` = `01`).
pub fn wake(worker: &WorkerHandle, states: &[MonitorState], id: &MonitorId) -> Result<()> {
    let state = state_for(states, id)?;
    send(worker, wake_command(state)?)
}

/// Switch a monitor to the input after its current one, wrapping around.
///
/// When the monitor reports no current input, or one it doesn't list, the
/// first listed input is next.
pub fn next_input(worker: &WorkerHandle, states: &[MonitorState], id: &MonitorId) -> Result<()> {
    let state = state_for(states, id)?;
    let current = state
        .values
        .get(&vcp::INPUT_SOURCE)
        .map(|value| value.current);
    let value = inputs::next(inputs::inputs(state.caps.as_ref()), current)
        .ok_or(Error::Unsupported(vcp::INPUT_SOURCE))?;
    send(worker, input_command(state, value)?)
}

/// The monitor with this ID, as the worker last reported it.
fn state_for<'a>(states: &'a [MonitorState], id: &MonitorId) -> Result<&'a MonitorState> {
    states
        .iter()
        .find(|state| &state.info.id == id)
        .ok_or_else(|| Error::NotFound(id.clone()))
}

/// Build and check the write that selects an input.
fn input_command(state: &MonitorState, value: u16) -> Result<Command> {
    let allowed = inputs::inputs(state.caps.as_ref());
    let max = allowed
        .iter()
        .copied()
        .max()
        .ok_or(Error::Unsupported(vcp::INPUT_SOURCE))?;
    if !allowed.contains(&value) {
        return Err(Error::NotAllowed {
            code: vcp::INPUT_SOURCE,
            value,
        });
    }
    check_write(vcp::INPUT_SOURCE, value, max)?;
    Ok(Command::SetVcp {
        id: state.info.id.clone(),
        code: vcp::INPUT_SOURCE,
        value,
    })
}

/// Build and check the write that turns a monitor off.
fn power_command(state: &MonitorState) -> Result<Command> {
    let value =
        inputs::power_off_value(state.caps.as_ref()).ok_or(Error::Unsupported(POWER_MODE))?;
    check_write(POWER_MODE, value, value)?;
    Ok(Command::SetVcp {
        id: state.info.id.clone(),
        code: POWER_MODE,
        value,
    })
}

/// Build and check the write that turns a monitor back on.
///
/// DPM on is the MCCS standard value `01`. It is used when the monitor lists
/// `01` for `0xD6` or when it lists `0xD6` at all; a monitor without the power
/// mode control is left alone.
fn wake_command(state: &MonitorState) -> Result<Command> {
    let caps = state.caps.as_ref();
    let allowed = inputs::allowed(caps, POWER_MODE);
    let can_wake =
        allowed.contains(&POWER_ON) || caps.is_some_and(|caps| caps.supports(POWER_MODE));
    if !can_wake {
        return Err(Error::Unsupported(POWER_MODE));
    }
    check_write(POWER_MODE, POWER_ON, POWER_ON)?;
    Ok(Command::SetVcp {
        id: state.info.id.clone(),
        code: POWER_MODE,
        value: POWER_ON,
    })
}

/// Queue a command for the worker thread.
fn send(worker: &WorkerHandle, command: Command) -> Result<()> {
    worker
        .send(command)
        .map_err(|_| Error::Os("the worker thread is not running".to_owned()))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::error::Error as StdError;
    use std::sync::{Arc, Mutex, MutexGuard};
    use std::time::Duration;

    use super::*;
    use crate::monitors::{
        Backend, BackendKind, MonitorInfo, VcpCode, VcpValue,
        caps::{self, Capabilities},
        fake::{FakeBackend, FakeMonitor, MSI_MP251_CAPS},
        vcp,
    };
    use crate::worker::{Event, Worker};

    type TestResult<T = ()> = std::result::Result<T, Box<dyn StdError + Send + Sync>>;

    const TIMEOUT: Duration = Duration::from_secs(5);

    /// A [`FakeBackend`] shared by the test and the worker thread.
    #[derive(Clone)]
    struct SharedFake(Arc<Mutex<FakeBackend>>);

    impl SharedFake {
        fn user_setup() -> Self {
            Self(Arc::new(Mutex::new(FakeBackend::user_setup())))
        }

        fn lock(&self) -> MutexGuard<'_, FakeBackend> {
            self.0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        }

        fn writes(&self) -> Vec<(MonitorId, VcpCode, u16)> {
            self.lock().writes.clone()
        }
    }

    impl Backend for SharedFake {
        fn kind(&self) -> BackendKind {
            BackendKind::Fake
        }

        fn enumerate(&mut self) -> Result<Vec<MonitorInfo>> {
            self.lock().enumerate()
        }

        fn capabilities(&mut self, id: &MonitorId) -> Result<Option<String>> {
            self.lock().capabilities(id)
        }

        fn get_vcp(&mut self, id: &MonitorId, code: VcpCode) -> Result<VcpValue> {
            self.lock().get_vcp(id, code)
        }

        fn set_vcp(&mut self, id: &MonitorId, code: VcpCode, value: u16) -> Result<()> {
            self.lock().set_vcp(id, code, value)
        }
    }

    fn msi_id() -> MonitorId {
        FakeMonitor::msi_mp251().info.id
    }

    fn laptop_id() -> MonitorId {
        FakeMonitor::laptop_panel().info.id
    }

    fn monitor(name: &str) -> MonitorId {
        MonitorId(name.into())
    }

    fn msi_caps() -> Capabilities {
        caps::parse(MSI_MP251_CAPS)
            .unwrap_or_else(|error| panic!("the MSI capabilities should parse: {error}"))
    }

    fn parsed(text: &str) -> Capabilities {
        caps::parse(text).unwrap_or_else(|error| panic!("test capabilities should parse: {error}"))
    }

    fn value(current: u16, max: u16) -> VcpValue {
        VcpValue { current, max }
    }

    fn state(caps: Option<Capabilities>, input: Option<u16>) -> MonitorState {
        let mut values = BTreeMap::new();
        if let Some(current) = input {
            values.insert(vcp::INPUT_SOURCE, value(current, 0x12));
        }
        MonitorState {
            info: FakeMonitor::msi_mp251().info,
            brightness: None,
            caps_text: None,
            caps,
            values,
            value_maps: BTreeMap::new(),
            picture_controls: Vec::new(),
            note: String::new(),
            connection: crate::monitors::connection::ConnectionInfo::direct(),
            quirk: None,
            probe: None,
            software_brightness: false,
            hdr: Default::default(),
        }
    }

    fn msi_state(input: Option<u16>) -> MonitorState {
        state(Some(msi_caps()), input)
    }

    fn laptop_state() -> MonitorState {
        MonitorState {
            info: FakeMonitor::laptop_panel().info,
            brightness: Some(value(80, 100)),
            caps_text: None,
            caps: None,
            values: BTreeMap::new(),
            value_maps: BTreeMap::new(),
            picture_controls: Vec::new(),
            note: String::new(),
            connection: crate::monitors::connection::ConnectionInfo::direct(),
            quirk: None,
            probe: None,
            software_brightness: false,
            hdr: Default::default(),
        }
    }

    /// Start a worker on the simulated setup and collect the monitor list.
    fn running_states() -> TestResult<(WorkerHandle, SharedFake, Vec<MonitorState>)> {
        let fake = SharedFake::user_setup();
        let worker = Worker::spawn(vec![Box::new(fake.clone())]);
        worker.send(Command::Refresh)?;
        loop {
            match worker.events().recv_timeout(TIMEOUT)? {
                Event::Monitors(states) => return Ok((worker, fake, states)),
                Event::Error { error, .. } => return Err(error.into()),
                _ => {}
            }
        }
    }

    /// Wait for the worker to report the value it read back.
    fn wait_for(worker: &WorkerHandle, code: VcpCode, current: u16) -> TestResult<VcpValue> {
        loop {
            match worker.events().recv_timeout(TIMEOUT)? {
                Event::Value {
                    code: event_code,
                    value,
                    ..
                } if event_code == code && value.current == current => return Ok(value),
                Event::Error { error, .. } => return Err(error.into()),
                _ => {}
            }
        }
    }

    #[test]
    fn input_command_uses_a_listed_value() {
        let command = input_command(&msi_state(Some(0x11)), 0x01)
            .unwrap_or_else(|error| panic!("a listed input should be accepted: {error}"));

        assert_eq!(
            command,
            Command::SetVcp {
                id: msi_id(),
                code: vcp::INPUT_SOURCE,
                value: 0x01,
            }
        );
    }

    #[test]
    fn input_command_rejects_a_value_the_monitor_does_not_list() {
        assert_eq!(
            input_command(&msi_state(Some(0x11)), 0x09),
            Err(Error::NotAllowed {
                code: vcp::INPUT_SOURCE,
                value: 0x09,
            })
        );
    }

    #[test]
    fn input_command_rejects_monitors_without_the_control() {
        assert_eq!(
            input_command(&laptop_state(), 0x01),
            Err(Error::Unsupported(vcp::INPUT_SOURCE))
        );
        assert_eq!(
            input_command(&state(Some(parsed("vcp(10 60)")), None), 0x01),
            Err(Error::Unsupported(vcp::INPUT_SOURCE))
        );
    }

    #[test]
    fn power_command_only_uses_dpm_off_when_it_is_listed() {
        let command = power_command(&msi_state(Some(0x11)))
            .unwrap_or_else(|error| panic!("the MSI lists DPM off: {error}"));
        assert_eq!(
            command,
            Command::SetVcp {
                id: msi_id(),
                code: vcp::POWER_MODE,
                value: inputs::POWER_OFF,
            }
        );

        for caps in ["vcp(10 D6(01))", "vcp(10 D6)", "vcp(10)"] {
            assert_eq!(
                power_command(&state(Some(parsed(caps)), None)),
                Err(Error::Unsupported(vcp::POWER_MODE)),
                "{caps}"
            );
        }
        assert_eq!(
            power_command(&laptop_state()),
            Err(Error::Unsupported(vcp::POWER_MODE))
        );
    }

    #[test]
    fn no_command_ever_writes_factory_reset() {
        let states = [
            msi_state(Some(0x11)),
            state(Some(parsed("vcp(10 60(01 04) D6(01 05))")), Some(0x04)),
        ];
        let commands = [
            input_command(&states[0], 0x01),
            input_command(&states[1], 0x04),
            power_command(&states[0]),
            power_command(&states[1]),
            wake_command(&states[0]),
            wake_command(&states[1]),
        ];

        for command in commands {
            let command =
                command.unwrap_or_else(|error| panic!("the write should be allowed: {error}"));
            match command {
                Command::SetVcp { code, .. } => {
                    assert_ne!(code, vcp::FACTORY_RESET);
                    assert!(code == vcp::INPUT_SOURCE || code == vcp::POWER_MODE);
                }
                other => panic!("expected a VCP write, got {other:?}"),
            }
        }
    }

    #[test]
    fn next_input_goes_through_the_worker_and_wraps() -> TestResult {
        let (worker, fake, states) = running_states()?;

        // The fake MSI starts on HDMI-1 (0x11); the next listed input is VGA-1.
        next_input(&worker, &states, &msi_id())?;

        assert_eq!(
            wait_for(&worker, vcp::INPUT_SOURCE, 0x01)?,
            value(0x01, 0x11)
        );
        assert_eq!(fake.writes(), vec![(msi_id(), vcp::INPUT_SOURCE, 0x01)]);
        Ok(())
    }

    #[test]
    fn set_input_rejects_an_unlisted_value_without_writing() -> TestResult {
        let (worker, fake, states) = running_states()?;

        assert_eq!(
            set_input(&worker, &states, &msi_id(), 0x09),
            Err(Error::NotAllowed {
                code: vcp::INPUT_SOURCE,
                value: 0x09,
            })
        );
        assert!(fake.writes().is_empty());
        Ok(())
    }

    #[test]
    fn power_off_all_turns_off_only_the_monitors_that_list_it() -> TestResult {
        let (worker, fake, states) = running_states()?;

        let turned_off = power_off_all(&worker, &states)?;

        assert_eq!(turned_off, vec![msi_id()]);
        assert_eq!(
            wait_for(&worker, vcp::POWER_MODE, inputs::POWER_OFF)?,
            value(inputs::POWER_OFF, inputs::POWER_OFF)
        );
        let writes = fake.writes();
        assert_eq!(writes, vec![(msi_id(), vcp::POWER_MODE, inputs::POWER_OFF)]);
        assert!(!writes.iter().any(|(id, _, _)| *id == laptop_id()));
        assert!(
            !writes
                .iter()
                .any(|(_, code, _)| *code == vcp::FACTORY_RESET)
        );
        Ok(())
    }

    #[test]
    fn wake_command_uses_dpm_on_only_when_allowed_or_listed() {
        let command = wake_command(&msi_state(Some(0x11)))
            .unwrap_or_else(|error| panic!("the MSI lists DPM on: {error}"));
        assert_eq!(
            command,
            Command::SetVcp {
                id: msi_id(),
                code: vcp::POWER_MODE,
                value: POWER_ON,
            }
        );

        // The MCCS standard value may be used when D6 is listed.
        assert!(wake_command(&state(Some(parsed("vcp(10 D6)")), None)).is_ok());
        assert!(wake_command(&state(Some(parsed("vcp(10 D6(05))")), None)).is_ok());

        for caps in ["vcp(10 60(01 11))", "vcp(10)"] {
            assert_eq!(
                wake_command(&state(Some(parsed(caps)), None)),
                Err(Error::Unsupported(vcp::POWER_MODE)),
                "{caps}"
            );
        }
        assert_eq!(
            wake_command(&laptop_state()),
            Err(Error::Unsupported(vcp::POWER_MODE))
        );
    }

    #[test]
    fn wake_sends_dpm_on_through_the_worker() -> TestResult {
        let (worker, fake, states) = running_states()?;

        power_off(&worker, &states, &msi_id())?;
        wait_for(&worker, vcp::POWER_MODE, inputs::POWER_OFF)?;
        wake(&worker, &states, &msi_id())?;

        assert_eq!(
            wait_for(&worker, vcp::POWER_MODE, POWER_ON)?,
            value(POWER_ON, inputs::POWER_OFF)
        );
        assert_eq!(
            fake.writes().last(),
            Some(&(msi_id(), vcp::POWER_MODE, POWER_ON))
        );
        Ok(())
    }

    #[test]
    fn wake_state_remembers_the_turned_off_monitor_and_waits_for_input() {
        let mut wake = WakeOnInput::default();
        assert!(wake.is_empty());

        wake.remember([monitor("a")], 10_000);
        assert!(!wake.is_empty());

        // The click that turned it off and anything inside the grace is ignored.
        assert!(wake.due(10_000, 10_500).is_empty());
        assert!(wake.due(10_900, 11_100).is_empty());

        // Time passing without input is not input either.
        assert!(wake.due(10_000, 30_000).is_empty());
        assert!(!wake.is_empty());
    }

    #[test]
    fn wake_state_wakes_once_after_input_past_the_grace() {
        let mut wake = WakeOnInput::default();
        let id = monitor("a");
        wake.remember([id.clone()], 10_000);

        assert_eq!(wake.due(11_001, 11_100), vec![id.clone()]);
        assert!(wake.is_empty(), "the monitor is forgotten after the wake");
        assert!(
            wake.due(12_000, 12_100).is_empty(),
            "a monitor is woken only once"
        );
    }

    #[test]
    fn turning_off_all_screens_remembers_every_monitor() {
        let mut wake = WakeOnInput::default();
        let ids = [monitor("a"), monitor("b"), monitor("c")];

        wake.remember(ids.clone(), 100);
        assert_eq!(wake.due(1_101, 1_200), ids.to_vec());
        assert!(wake.is_empty());
    }

    #[test]
    fn power_off_reports_unsupported_without_writing() -> TestResult {
        let (worker, fake, states) = running_states()?;

        assert_eq!(
            power_off(&worker, &states, &laptop_id()),
            Err(Error::Unsupported(vcp::POWER_MODE))
        );
        assert!(fake.writes().is_empty());
        Ok(())
    }

    #[test]
    fn confirm_is_asked_until_the_user_remembers() {
        let mut config = InputPowerConfig::default();

        assert!(ConfirmKind::Input.needs_confirm(&config));
        assert!(ConfirmKind::Power.needs_confirm(&config));

        ConfirmKind::Input.remember(&mut config);
        assert!(
            !ConfirmKind::Input.needs_confirm(&config),
            "the input answer is remembered"
        );
        assert!(
            ConfirmKind::Power.needs_confirm(&config),
            "remembering input must not skip the power confirm"
        );

        ConfirmKind::Power.remember(&mut config);
        assert!(!ConfirmKind::Power.needs_confirm(&config));
        assert!(config.skip_input_confirm);
        assert!(config.skip_power_confirm);
    }

    #[test]
    fn confirm_kinds_drive_the_flyout_panel() {
        assert_eq!(ConfirmKind::Input.panel(), 1);
        assert_eq!(ConfirmKind::Power.panel(), 2);
        assert_eq!(ConfirmKind::Input.action(), "Switch");
        assert_eq!(ConfirmKind::Power.action(), "Turn off");
    }

    #[test]
    fn confirm_text_names_the_monitor_and_the_change() {
        assert_eq!(
            input_confirm_text("MSI PRO MP251", "HDMI-1"),
            "MSI PRO MP251 will show HDMI-1. To come back, use the monitor's own buttons or switch back here."
        );
        assert_eq!(
            power_confirm_text("MSI PRO MP251"),
            "MSI PRO MP251 will turn off. Move the mouse or press a key to wake it."
        );
    }
}
