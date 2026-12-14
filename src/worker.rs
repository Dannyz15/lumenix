//! Background worker thread.
//!
//! All monitor I/O (DDC/CI, WMI, USB HID) is slow, so it runs on one worker
//! thread that owns the backends. The UI sends [`Command`]s over a channel and
//! receives [`Event`]s back; it never calls a backend directly.
//!
//! The worker thread:
//! - owns every [`Backend`] and remembers which of them controls each monitor,
//! - coalesces rapid slider updates: for each `(monitor, code)` only the newest
//!   value is written, and at most one write every [`DEFAULT_WRITE_INTERVAL`],
//! - retries once when a monitor doesn't answer (common with DDC/CI),
//! - reports every value it reads back, and every error, to the UI.

use std::collections::{BTreeMap, HashMap, hash_map::Entry};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SendError, Sender, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::monitors::{
    Backend, Error, MonitorId, MonitorInfo, Result, VcpCode, VcpValue,
    caps::{self, Capabilities},
    probe::{self, ProbeResult},
    vcp,
};

/// Minimum time between two writes to the same monitor feature.
///
/// DDC/CI writes take tens of milliseconds. Waiting between them keeps a
/// moving slider smooth, while the newest value is always the one written.
pub const DEFAULT_WRITE_INTERVAL: Duration = Duration::from_millis(50);

/// A request from the UI to the worker thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// List the monitors of every backend again and report them.
    Refresh,
    /// Read one VCP feature.
    GetVcp { id: MonitorId, code: VcpCode },
    /// Write one VCP feature.
    SetVcp {
        id: MonitorId,
        code: VcpCode,
        value: u16,
    },
    /// Set the brightness (also on backends without VCP, such as laptop panels).
    SetBrightness { id: MonitorId, value: u16 },
    /// Probe one monitor again, always talking to it, and report the result.
    Probe { id: MonitorId },
    /// Write whatever is still queued, then exit the worker thread.
    Shutdown,
}

/// A result reported by the worker thread to the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Answer to [`Command::Refresh`]: every monitor found, in listing order.
    Monitors(Vec<MonitorState>),
    /// The value a monitor reported, after a read or after a write (read back).
    Value {
        id: MonitorId,
        code: VcpCode,
        value: VcpValue,
    },
    /// A command failed.
    Error {
        id: MonitorId,
        code: VcpCode,
        error: Error,
    },
    /// Answer to [`Command::Probe`]: the fresh probe result and raw caps.
    Probed {
        id: MonitorId,
        result: ProbeResult,
        caps: Option<String>,
    },
    /// A [`Command::Probe`] failed before a result could be made.
    ProbeError { id: MonitorId, error: Error },
}

/// A monitor as listed in [`Event::Monitors`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorState {
    pub info: MonitorInfo,
    /// The brightness, when the monitor reports one.
    pub brightness: Option<VcpValue>,
    /// The raw capabilities string as the monitor reported it, when any.
    pub caps_text: Option<String>,
    /// The monitor's parsed capabilities, when it reports any.
    pub caps: Option<Capabilities>,
    /// Current values of the card controls the capabilities list:
    /// contrast, colour preset and the RGB gains. Unsupported or unreadable
    /// controls are left out.
    pub values: BTreeMap<VcpCode, VcpValue>,
}

/// The values read on refresh, besides brightness: the controls shown on a
/// monitor card and the current input source. Only the ones a monitor's
/// capabilities list are read.
const CARD_CODES: [VcpCode; 6] = [
    vcp::CONTRAST,
    vcp::COLOR_PRESET,
    vcp::RED_GAIN,
    vcp::GREEN_GAIN,
    vcp::BLUE_GAIN,
    vcp::INPUT_SOURCE,
];

/// The UI's end of the worker thread.
///
/// Commands are queued with [`WorkerHandle::send`] and results arrive on
/// [`WorkerHandle::events`]; neither call waits for the hardware. Dropping the
/// handle stops the worker thread.
pub struct WorkerHandle {
    commands: Option<Sender<Command>>,
    events: Receiver<Event>,
    thread: Option<JoinHandle<()>>,
}

impl WorkerHandle {
    /// Queue a command for the worker thread.
    ///
    /// An error means the worker thread is gone, so the command was not run.
    pub fn send(&self, command: Command) -> std::result::Result<(), SendError<Command>> {
        match self.commands.as_ref() {
            Some(sender) => sender.send(command),
            None => Err(SendError(command)),
        }
    }

    /// The worker's results, oldest first. Poll it with [`Receiver::try_recv`]
    /// from a UI timer.
    pub fn events(&self) -> &Receiver<Event> {
        &self.events
    }
}

impl Drop for WorkerHandle {
    fn drop(&mut self) {
        // Closing the command channel tells the worker to write what is still
        // queued and exit. Wait for it, so no thread outlives the app.
        drop(self.commands.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The thread that owns every [`Backend`]. Start it with [`Worker::spawn`].
pub struct Worker {
    backends: Vec<Box<dyn Backend>>,
    /// Index into `backends` of the backend that listed each monitor.
    owners: HashMap<MonitorId, usize>,
    /// Writes the UI asked for that haven't reached a monitor yet.
    queue: WriteQueue,
    events: Sender<Event>,
    /// Set to `false` by [`Command::Shutdown`], or when the UI is gone.
    running: bool,
}

impl Worker {
    /// Start the worker thread with the default time between two writes.
    pub fn spawn(backends: Vec<Box<dyn Backend>>) -> WorkerHandle {
        Self::spawn_with_write_interval(backends, DEFAULT_WRITE_INTERVAL)
    }

    /// Start the worker thread, keeping at least `write_interval` between two
    /// writes to the same `(monitor, code)`.
    ///
    /// If the thread can't be created, the returned handle is closed: every
    /// [`WorkerHandle::send`] fails and no events arrive.
    pub fn spawn_with_write_interval(
        backends: Vec<Box<dyn Backend>>,
        write_interval: Duration,
    ) -> WorkerHandle {
        let (commands, command_queue) = mpsc::channel();
        let (events, event_queue) = mpsc::channel();
        let worker = Worker {
            backends,
            owners: HashMap::new(),
            queue: WriteQueue::new(write_interval),
            events,
            running: true,
        };
        let thread = thread::Builder::new()
            .name("lumenix-worker".into())
            .spawn(move || worker.run(&command_queue))
            .ok();
        WorkerHandle {
            commands: Some(commands),
            events: event_queue,
            thread,
        }
    }

    /// The worker thread's main loop.
    fn run(mut self, commands: &Receiver<Command>) {
        while self.running {
            self.write_due();
            match self.wait_for_command(commands) {
                Wakeup::Command(command) => self.handle(command),
                Wakeup::WriteDue => {}
                Wakeup::Disconnected => self.running = false,
            }
            // A slider can queue many updates while the worker is busy. Take
            // them all before writing, so only the newest value is written.
            while self.running {
                match commands.try_recv() {
                    Ok(command) => self.handle(command),
                    Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
                }
            }
        }
        // Don't lose the user's last slider position on the way out.
        self.write_all();
    }

    /// Sleep until a command arrives or a queued write is due.
    fn wait_for_command(&self, commands: &Receiver<Command>) -> Wakeup {
        let Some(deadline) = self.queue.next_deadline() else {
            return match commands.recv() {
                Ok(command) => Wakeup::Command(command),
                Err(_) => Wakeup::Disconnected,
            };
        };
        match commands.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(command) => Wakeup::Command(command),
            Err(RecvTimeoutError::Timeout) => Wakeup::WriteDue,
            Err(RecvTimeoutError::Disconnected) => Wakeup::Disconnected,
        }
    }

    /// Run one command. Writes are only queued here; [`Worker::write_due`]
    /// sends them to the monitor.
    fn handle(&mut self, command: Command) {
        match command {
            Command::Refresh => self.refresh(),
            Command::GetVcp { id, code } => {
                let result = self.with_backend(&id, |backend| backend.get_vcp(&id, code));
                self.report(id, code, result);
            }
            Command::SetVcp { id, code, value } => self.queue.push(
                (id, code),
                PendingWrite {
                    kind: WriteKind::Vcp,
                    value,
                },
            ),
            Command::SetBrightness { id, value } => self.queue.push(
                (id, vcp::BRIGHTNESS),
                PendingWrite {
                    kind: WriteKind::Brightness,
                    value,
                },
            ),
            Command::Probe { id } => self.probe(&id),
            Command::Shutdown => self.running = false,
        }
    }

    /// List every monitor again and remember which backend controls each one.
    fn refresh(&mut self) {
        let mut monitors = Vec::new();
        self.owners.clear();
        for (index, backend) in self.backends.iter_mut().enumerate() {
            // A backend that can't be listed right now has no monitors this time.
            let Ok(infos) = call_with_retry(backend.as_mut(), |b| b.enumerate()) else {
                continue;
            };
            for info in infos {
                // Two backends may list the same monitor; the first one keeps it.
                if let Entry::Vacant(slot) = self.owners.entry(info.id.clone()) {
                    slot.insert(index);
                    let brightness =
                        call_with_retry(backend.as_mut(), |b| b.get_brightness(&info.id)).ok();
                    let caps_text = read_caps_text(backend.as_mut(), &info.id);
                    let caps = caps_text.as_deref().and_then(|text| caps::parse(text).ok());
                    let values = read_card_values(backend.as_mut(), &info.id, caps.as_ref());
                    monitors.push(MonitorState {
                        info,
                        brightness,
                        caps_text,
                        caps,
                        values,
                    });
                }
            }
        }
        self.emit(Event::Monitors(monitors));
    }

    /// Write every queued value whose waiting time is over.
    fn write_due(&mut self) {
        for (key, write) in self.queue.take_due() {
            self.write(key, write);
        }
    }

    /// Write every queued value, whether its waiting time is over or not.
    fn write_all(&mut self) {
        for (key, write) in self.queue.take_all() {
            self.write(key, write);
        }
    }

    /// Write one value, read it back and report what the monitor has now.
    fn write(&mut self, key: (MonitorId, VcpCode), write: PendingWrite) {
        let (id, code) = key;
        let written = match write.kind {
            WriteKind::Brightness => {
                self.with_backend(&id, |backend| backend.set_brightness(&id, write.value))
            }
            WriteKind::Vcp => {
                self.with_backend(&id, |backend| backend.set_vcp(&id, code, write.value))
            }
        };
        // Monitors may clamp or round a value, so ask what it is now. A failed
        // write is reported as is, without more calls to a monitor that may be gone.
        let read_back = written.and_then(|()| match write.kind {
            WriteKind::Brightness => self.with_backend(&id, |backend| backend.get_brightness(&id)),
            WriteKind::Vcp => self.with_backend(&id, |backend| backend.get_vcp(&id, code)),
        });
        self.report(id, code, read_back);
    }

    /// Probe one monitor again on the worker thread and report the result.
    fn probe(&mut self, id: &MonitorId) {
        let outcome = self.with_backend(id, |backend| {
            let caps = backend.capabilities(id).ok().flatten();
            let result = probe::probe(backend, id, caps.as_deref());
            Ok((result, caps))
        });
        match outcome {
            Ok((result, caps)) => self.emit(Event::Probed {
                id: id.clone(),
                result,
                caps,
            }),
            Err(error) => self.emit(Event::ProbeError {
                id: id.clone(),
                error,
            }),
        }
    }

    /// Run `call` on the backend that controls monitor `id`, retrying once when
    /// the monitor doesn't answer.
    fn with_backend<T>(
        &mut self,
        id: &MonitorId,
        call: impl Fn(&mut dyn Backend) -> Result<T>,
    ) -> Result<T> {
        let backend = self
            .owners
            .get(id)
            .copied()
            .and_then(|index| self.backends.get_mut(index))
            .map(|backend| &mut **backend)
            .ok_or_else(|| Error::NotFound(id.clone()))?;
        call_with_retry(backend, call)
    }

    /// Send the event matching a result to the UI.
    fn report(&self, id: MonitorId, code: VcpCode, result: Result<VcpValue>) {
        let event = match result {
            Ok(value) => Event::Value { id, code, value },
            Err(error) => Event::Error { id, code, error },
        };
        self.emit(event);
    }

    /// Send an event to the UI. A closed channel only means the UI is already
    /// gone, which can happen while the app shuts down.
    fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }
}

/// Call the monitor once more when it doesn't answer, then give up.
fn call_with_retry<T>(
    backend: &mut dyn Backend,
    call: impl Fn(&mut dyn Backend) -> Result<T>,
) -> Result<T> {
    match call(backend) {
        Err(Error::NoResponse(_)) => call(backend),
        result => result,
    }
}

/// Read a monitor's raw capabilities string. A backend without them (a laptop
/// panel) or one that can't be read has no capabilities string.
fn read_caps_text(backend: &mut dyn Backend, id: &MonitorId) -> Option<String> {
    call_with_retry(backend, |b| b.capabilities(id))
        .ok()
        .flatten()
}

/// Read the card controls the monitor's capabilities list. A failed read is
/// left out, which hides that control instead of showing a wrong value.
fn read_card_values(
    backend: &mut dyn Backend,
    id: &MonitorId,
    caps: Option<&Capabilities>,
) -> BTreeMap<VcpCode, VcpValue> {
    let Some(caps) = caps else {
        return BTreeMap::new();
    };
    CARD_CODES
        .iter()
        .filter(|code| caps.supports(**code))
        .filter_map(|code| {
            call_with_retry(backend, |b| b.get_vcp(id, *code))
                .ok()
                .map(|value| (*code, value))
        })
        .collect()
}

/// What woke the worker thread.
enum Wakeup {
    Command(Command),
    /// A queued write is due now.
    WriteDue,
    /// Every command sender is gone: the UI has shut down.
    Disconnected,
}

/// Collects writes so that each `(monitor, code)` gets at most one per
/// interval, always the newest value.
#[derive(Debug)]
struct WriteQueue {
    interval: Duration,
    slots: BTreeMap<(MonitorId, VcpCode), WriteSlot>,
}

impl WriteQueue {
    fn new(interval: Duration) -> Self {
        Self {
            interval,
            slots: BTreeMap::new(),
        }
    }

    /// Queue a write, replacing any value still waiting for the same monitor
    /// feature.
    fn push(&mut self, key: (MonitorId, VcpCode), write: PendingWrite) {
        let slot = self.slots.entry(key).or_insert(WriteSlot {
            pending: None,
            not_before: Instant::now(),
        });
        slot.pending = Some(write);
    }

    /// Remove and return every queued write whose waiting time is over.
    fn take_due(&mut self) -> Vec<((MonitorId, VcpCode), PendingWrite)> {
        self.take(true)
    }

    /// Remove and return every queued write.
    fn take_all(&mut self) -> Vec<((MonitorId, VcpCode), PendingWrite)> {
        self.take(false)
    }

    /// Remove and return the queued writes: only the due ones when `only_due`
    /// is set, else all of them. A taken slot may not be written to again
    /// before one interval has passed.
    fn take(&mut self, only_due: bool) -> Vec<((MonitorId, VcpCode), PendingWrite)> {
        let mut taken = Vec::new();
        for (key, slot) in &mut self.slots {
            let due = !only_due || slot.not_before <= Instant::now();
            if let Some(write) = slot.pending.filter(|_| due) {
                slot.pending = None;
                // The pause also follows a failed write, so a monitor that
                // doesn't answer isn't flooded with retries.
                slot.not_before = Instant::now() + self.interval;
                taken.push(((key.0.clone(), key.1), write));
            }
        }
        taken
    }

    /// When the next queued write is due, if any write is queued.
    fn next_deadline(&self) -> Option<Instant> {
        self.slots
            .values()
            .filter(|slot| slot.pending.is_some())
            .map(|slot| slot.not_before)
            .min()
    }
}

/// The write state of one `(monitor, code)`.
#[derive(Debug, Clone, Copy)]
struct WriteSlot {
    /// The newest value not written yet, if any.
    pending: Option<PendingWrite>,
    /// The earliest time the next write may start.
    not_before: Instant,
}

/// A value the UI asked for that hasn't reached its monitor yet.
#[derive(Debug, Clone, Copy)]
struct PendingWrite {
    kind: WriteKind,
    value: u16,
}

/// Which [`Backend`] method a queued write uses.
#[derive(Debug, Clone, Copy)]
enum WriteKind {
    /// [`Backend::set_brightness`], which laptop panels implement without VCP.
    Brightness,
    /// [`Backend::set_vcp`].
    Vcp,
}

#[cfg(test)]
mod tests {
    use std::error::Error as StdError;
    use std::sync::MutexGuard;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, mpsc};
    use std::thread;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::monitors::fake::{FakeBackend, FakeMonitor};
    use crate::monitors::{BackendKind, vcp};

    /// Fail instead of hanging when the worker doesn't answer.
    const TIMEOUT: Duration = Duration::from_secs(5);
    /// Long enough that a test can see whether a write waited for it.
    const LONG_INTERVAL: Duration = Duration::from_secs(1);

    type TestResult = std::result::Result<(), Box<dyn StdError + Send + Sync>>;

    /// A [`FakeBackend`] that a test and the worker thread can both reach.
    #[derive(Clone)]
    struct SharedFake(Arc<Mutex<FakeBackend>>);

    impl SharedFake {
        /// The shared backend, for checks from the test thread. A poisoned
        /// lock fails the test.
        fn lock(&self) -> std::result::Result<MutexGuard<'_, FakeBackend>, String> {
            self.0
                .lock()
                .map_err(|_| "fake backend mutex poisoned".to_string())
        }

        /// Run `call` on the shared backend. A poisoned lock counts as a
        /// backend error.
        fn with<R>(&self, call: impl FnOnce(&mut FakeBackend) -> Result<R>) -> Result<R> {
            let mut fake = self
                .0
                .lock()
                .map_err(|_| Error::Os("fake backend mutex poisoned".into()))?;
            call(&mut fake)
        }
    }

    impl Backend for SharedFake {
        fn kind(&self) -> BackendKind {
            BackendKind::Fake
        }

        fn enumerate(&mut self) -> Result<Vec<MonitorInfo>> {
            self.with(FakeBackend::enumerate)
        }

        fn capabilities(&mut self, id: &MonitorId) -> Result<Option<String>> {
            self.with(|fake| fake.capabilities(id))
        }

        fn get_vcp(&mut self, id: &MonitorId, code: VcpCode) -> Result<VcpValue> {
            self.with(|fake| fake.get_vcp(id, code))
        }

        fn set_vcp(&mut self, id: &MonitorId, code: VcpCode, value: u16) -> Result<()> {
            self.with(|fake| fake.set_vcp(id, code, value))
        }
    }

    /// A backend with no monitors that records when it is dropped. That
    /// happens on the worker thread, as it exits.
    struct ProbeBackend(Arc<AtomicBool>);

    impl Drop for ProbeBackend {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    impl Backend for ProbeBackend {
        fn kind(&self) -> BackendKind {
            BackendKind::Fake
        }

        fn enumerate(&mut self) -> Result<Vec<MonitorInfo>> {
            Ok(Vec::new())
        }

        fn capabilities(&mut self, _id: &MonitorId) -> Result<Option<String>> {
            Ok(None)
        }

        fn get_vcp(&mut self, _id: &MonitorId, code: VcpCode) -> Result<VcpValue> {
            Err(Error::Unsupported(code))
        }

        fn set_vcp(&mut self, _id: &MonitorId, code: VcpCode, _value: u16) -> Result<()> {
            Err(Error::Unsupported(code))
        }
    }

    fn msi() -> MonitorInfo {
        FakeMonitor::msi_mp251().info
    }

    fn laptop() -> MonitorInfo {
        FakeMonitor::laptop_panel().info
    }

    fn msi_id() -> MonitorId {
        msi().id
    }

    /// Brightness on either simulated monitor, which both go up to 100.
    fn brightness(current: u16) -> VcpValue {
        VcpValue { current, max: 100 }
    }

    fn msi_caps() -> Capabilities {
        match caps::parse(crate::monitors::fake::MSI_MP251_CAPS) {
            Ok(caps) => caps,
            Err(error) => panic!("the MSI capabilities fixture should parse: {error}"),
        }
    }

    /// The card controls the simulated MSI monitor reports.
    fn msi_values() -> BTreeMap<VcpCode, VcpValue> {
        BTreeMap::from([
            (
                vcp::CONTRAST,
                VcpValue {
                    current: 70,
                    max: 100,
                },
            ),
            (
                vcp::COLOR_PRESET,
                VcpValue {
                    current: 0x05,
                    max: 0x0B,
                },
            ),
            (
                vcp::RED_GAIN,
                VcpValue {
                    current: 50,
                    max: 100,
                },
            ),
            (
                vcp::GREEN_GAIN,
                VcpValue {
                    current: 50,
                    max: 100,
                },
            ),
            (
                vcp::BLUE_GAIN,
                VcpValue {
                    current: 50,
                    max: 100,
                },
            ),
            (
                vcp::INPUT_SOURCE,
                VcpValue {
                    current: 0x11,
                    max: 0x11,
                },
            ),
        ])
    }

    fn msi_state() -> MonitorState {
        MonitorState {
            info: msi(),
            brightness: Some(brightness(50)),
            caps_text: Some(crate::monitors::fake::MSI_MP251_CAPS.into()),
            caps: Some(msi_caps()),
            values: msi_values(),
        }
    }

    fn laptop_state() -> MonitorState {
        MonitorState {
            info: laptop(),
            brightness: Some(brightness(80)),
            caps_text: None,
            caps: None,
            values: BTreeMap::new(),
        }
    }

    /// Start a worker with the given write interval on one shared backend.
    fn start(backends: Vec<Box<dyn Backend>>, write_interval: Duration) -> WorkerHandle {
        Worker::spawn_with_write_interval(backends, write_interval)
    }

    /// Start a worker on the user's simulated setup, which the test shares.
    fn spawn_user_setup(write_interval: Duration) -> (WorkerHandle, SharedFake) {
        let fake = SharedFake(Arc::new(Mutex::new(FakeBackend::user_setup())));
        let handle = start(vec![Box::new(fake.clone())], write_interval);
        (handle, fake)
    }

    fn next_event(handle: &WorkerHandle) -> std::result::Result<Event, String> {
        handle
            .events()
            .recv_timeout(TIMEOUT)
            .map_err(|error| match error {
                RecvTimeoutError::Timeout => "no event arrived in time".into(),
                RecvTimeoutError::Disconnected => "the worker thread exited".into(),
            })
    }

    /// Wait for the next [`Event::Value`]. Monitor lists are skipped.
    fn next_value(
        handle: &WorkerHandle,
    ) -> std::result::Result<(MonitorId, VcpCode, VcpValue), String> {
        loop {
            match next_event(handle)? {
                Event::Value { id, code, value } => return Ok((id, code, value)),
                Event::Monitors(_) => {}
                other => return Err(format!("expected a value, got {other:?}")),
            }
        }
    }

    /// Wait for the next [`Event::Error`]. Monitor lists are skipped.
    fn next_error(
        handle: &WorkerHandle,
    ) -> std::result::Result<(MonitorId, VcpCode, Error), String> {
        loop {
            match next_event(handle)? {
                Event::Error { id, code, error } => return Ok((id, code, error)),
                Event::Monitors(_) => {}
                other => return Err(format!("expected an error, got {other:?}")),
            }
        }
    }

    /// Wait until the worker thread has exited, which closes its event queue.
    fn wait_for_exit(handle: &WorkerHandle) -> std::result::Result<(), String> {
        loop {
            match handle.events().recv_timeout(TIMEOUT) {
                Ok(_) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
                Err(RecvTimeoutError::Timeout) => {
                    return Err("the worker thread did not exit".into());
                }
            }
        }
    }

    /// Sort values by monitor and feature, so tests don't depend on the order
    /// in which the worker writes to different monitors.
    fn sort_values(values: &mut [(MonitorId, VcpCode, VcpValue)]) {
        values.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    }

    /// Sort writes by monitor and feature, for the same reason.
    fn sort_writes(writes: &mut [(MonitorId, VcpCode, u16)]) {
        writes.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    }

    /// Ask for the monitor list and wait until the worker has reported it.
    fn refresh(handle: &WorkerHandle) -> std::result::Result<Event, String> {
        handle
            .send(Command::Refresh)
            .map_err(|error| error.to_string())?;
        match next_event(handle)? {
            event @ Event::Monitors(_) => Ok(event),
            other => Err(format!("expected the monitor list, got {other:?}")),
        }
    }

    #[test]
    fn refresh_lists_every_monitor_with_its_brightness() -> TestResult {
        let (handle, _fake) = spawn_user_setup(DEFAULT_WRITE_INTERVAL);

        handle.send(Command::Refresh)?;

        assert_eq!(
            next_event(&handle)?,
            Event::Monitors(vec![msi_state(), laptop_state()])
        );
        Ok(())
    }

    #[test]
    fn refresh_fills_capabilities_and_card_values() -> TestResult {
        let (handle, _fake) = spawn_user_setup(DEFAULT_WRITE_INTERVAL);
        handle.send(Command::Refresh)?;

        let Event::Monitors(monitors) = next_event(&handle)? else {
            return Err("expected the monitor list".into());
        };

        let msi = monitors
            .iter()
            .find(|state| state.info.id == msi_id())
            .ok_or("the MSI monitor is missing")?;
        let caps = msi
            .caps
            .as_ref()
            .ok_or("the MSI monitor has no capabilities")?;
        assert!(caps.supports(vcp::CONTRAST));
        assert_eq!(
            caps.allowed_values(vcp::COLOR_PRESET),
            Some(&[0x04u16, 0x05, 0x08, 0x0B][..])
        );
        assert_eq!(msi.values, msi_values());

        let laptop = monitors
            .iter()
            .find(|state| state.info.id == laptop().id)
            .ok_or("the laptop panel is missing")?;
        assert_eq!(laptop.caps, None);
        assert!(laptop.values.is_empty());
        Ok(())
    }

    #[test]
    fn get_vcp_reports_the_value() -> TestResult {
        let (handle, _fake) = spawn_user_setup(DEFAULT_WRITE_INTERVAL);
        refresh(&handle)?;

        handle.send(Command::GetVcp {
            id: msi_id(),
            code: vcp::CONTRAST,
        })?;

        assert_eq!(
            next_value(&handle)?,
            (
                msi_id(),
                vcp::CONTRAST,
                VcpValue {
                    current: 70,
                    max: 100
                }
            )
        );
        Ok(())
    }

    #[test]
    fn each_monitor_is_controlled_by_its_own_backend() -> TestResult {
        let external = SharedFake(Arc::new(Mutex::new(FakeBackend::new(vec![
            FakeMonitor::msi_mp251(),
        ]))));
        let internal = SharedFake(Arc::new(Mutex::new(FakeBackend::new(vec![
            FakeMonitor::laptop_panel(),
        ]))));
        let handle = start(
            vec![Box::new(external.clone()), Box::new(internal.clone())],
            DEFAULT_WRITE_INTERVAL,
        );

        handle.send(Command::Refresh)?;
        assert_eq!(
            next_event(&handle)?,
            Event::Monitors(vec![msi_state(), laptop_state()])
        );

        handle.send(Command::SetBrightness {
            id: msi_id(),
            value: 20,
        })?;
        handle.send(Command::SetBrightness {
            id: laptop().id,
            value: 30,
        })?;
        let mut values = vec![next_value(&handle)?, next_value(&handle)?];
        sort_values(&mut values);
        assert_eq!(
            values,
            vec![
                (laptop().id, vcp::BRIGHTNESS, brightness(30)),
                (msi_id(), vcp::BRIGHTNESS, brightness(20)),
            ]
        );
        assert_eq!(
            external.lock()?.writes,
            vec![(msi_id(), vcp::BRIGHTNESS, 20)]
        );
        assert_eq!(
            internal.lock()?.writes,
            vec![(laptop().id, vcp::BRIGHTNESS, 30)]
        );
        Ok(())
    }

    #[test]
    fn a_burst_of_brightness_updates_writes_only_the_last_value() -> TestResult {
        let (handle, fake) = spawn_user_setup(DEFAULT_WRITE_INTERVAL);

        // Keep the backend locked until the whole burst is queued, so the
        // worker sees every slider position before it can write any of them.
        let held = fake.lock()?;
        handle.send(Command::Refresh)?;
        for value in 1..=100 {
            handle.send(Command::SetBrightness {
                id: msi_id(),
                value,
            })?;
        }
        drop(held);

        assert_eq!(
            next_value(&handle)?,
            (msi_id(), vcp::BRIGHTNESS, brightness(100))
        );
        assert_eq!(fake.lock()?.writes, vec![(msi_id(), vcp::BRIGHTNESS, 100)]);
        Ok(())
    }

    #[test]
    fn different_features_are_written_separately() -> TestResult {
        let (handle, fake) = spawn_user_setup(DEFAULT_WRITE_INTERVAL);
        refresh(&handle)?;

        handle.send(Command::SetBrightness {
            id: msi_id(),
            value: 10,
        })?;
        handle.send(Command::SetVcp {
            id: msi_id(),
            code: vcp::CONTRAST,
            value: 20,
        })?;
        handle.send(Command::SetBrightness {
            id: laptop().id,
            value: 30,
        })?;

        let mut values = vec![
            next_value(&handle)?,
            next_value(&handle)?,
            next_value(&handle)?,
        ];
        sort_values(&mut values);
        assert_eq!(
            values,
            vec![
                (laptop().id, vcp::BRIGHTNESS, brightness(30)),
                (msi_id(), vcp::BRIGHTNESS, brightness(10)),
                (
                    msi_id(),
                    vcp::CONTRAST,
                    VcpValue {
                        current: 20,
                        max: 100
                    }
                ),
            ]
        );
        let mut writes = fake.lock()?.writes.clone();
        sort_writes(&mut writes);
        assert_eq!(
            writes,
            vec![
                (laptop().id, vcp::BRIGHTNESS, 30),
                (msi_id(), vcp::BRIGHTNESS, 10),
                (msi_id(), vcp::CONTRAST, 20),
            ]
        );
        Ok(())
    }

    #[test]
    fn commands_for_an_unknown_monitor_report_not_found() -> TestResult {
        let (handle, fake) = spawn_user_setup(DEFAULT_WRITE_INTERVAL);
        let id = MonitorId(r"DISPLAY\GONE\FAKE".into());

        handle.send(Command::SetBrightness {
            id: id.clone(),
            value: 10,
        })?;
        assert_eq!(
            next_error(&handle)?,
            (id.clone(), vcp::BRIGHTNESS, Error::NotFound(id.clone()))
        );

        handle.send(Command::GetVcp {
            id: id.clone(),
            code: vcp::CONTRAST,
        })?;
        assert_eq!(
            next_error(&handle)?,
            (id.clone(), vcp::CONTRAST, Error::NotFound(id.clone()))
        );
        assert!(fake.lock()?.writes.is_empty());
        Ok(())
    }

    #[test]
    fn an_unplugged_monitor_is_reported_as_not_found() -> TestResult {
        let (handle, fake) = spawn_user_setup(DEFAULT_WRITE_INTERVAL);
        refresh(&handle)?;

        // The worker still believes the monitor exists; the backend knows better.
        fake.lock()?.unplug(&msi_id());
        handle.send(Command::SetBrightness {
            id: msi_id(),
            value: 10,
        })?;
        assert_eq!(
            next_error(&handle)?,
            (msi_id(), vcp::BRIGHTNESS, Error::NotFound(msi_id()))
        );

        // After a refresh the worker has forgotten the monitor too.
        handle.send(Command::Refresh)?;
        assert_eq!(next_event(&handle)?, Event::Monitors(vec![laptop_state()]));
        handle.send(Command::GetVcp {
            id: msi_id(),
            code: vcp::CONTRAST,
        })?;
        assert_eq!(
            next_error(&handle)?,
            (msi_id(), vcp::CONTRAST, Error::NotFound(msi_id()))
        );
        assert!(fake.lock()?.writes.is_empty());
        Ok(())
    }

    #[test]
    fn a_write_survives_one_missed_reply() -> TestResult {
        let (handle, fake) = spawn_user_setup(DEFAULT_WRITE_INTERVAL);
        refresh(&handle)?;
        fake.lock()?.fail_next(1);

        handle.send(Command::SetBrightness {
            id: msi_id(),
            value: 42,
        })?;

        assert_eq!(
            next_value(&handle)?,
            (msi_id(), vcp::BRIGHTNESS, brightness(42))
        );
        assert_eq!(fake.lock()?.writes, vec![(msi_id(), vcp::BRIGHTNESS, 42)]);
        Ok(())
    }

    #[test]
    fn a_read_survives_one_missed_reply() -> TestResult {
        let (handle, fake) = spawn_user_setup(DEFAULT_WRITE_INTERVAL);
        refresh(&handle)?;
        fake.lock()?.fail_next(1);

        handle.send(Command::GetVcp {
            id: msi_id(),
            code: vcp::CONTRAST,
        })?;

        assert_eq!(
            next_value(&handle)?,
            (
                msi_id(),
                vcp::CONTRAST,
                VcpValue {
                    current: 70,
                    max: 100
                }
            )
        );
        Ok(())
    }

    #[test]
    fn a_write_fails_after_two_missed_replies() -> TestResult {
        let (handle, fake) = spawn_user_setup(DEFAULT_WRITE_INTERVAL);
        refresh(&handle)?;
        let id = msi_id();
        fake.lock()?.fail_next(3);

        handle.send(Command::SetBrightness {
            id: id.clone(),
            value: 42,
        })?;

        assert_eq!(
            next_error(&handle)?,
            (id, vcp::BRIGHTNESS, Error::NoResponse(msi_id()))
        );
        assert!(fake.lock()?.writes.is_empty());
        // Only the two write attempts failed: the worker didn't read back.
        assert_eq!(
            fake.lock()?.get_brightness(&msi_id()),
            Err(Error::NoResponse(msi_id()))
        );
        Ok(())
    }

    #[test]
    fn writes_to_the_same_feature_are_spaced_out() -> TestResult {
        let (handle, fake) = spawn_user_setup(LONG_INTERVAL);
        refresh(&handle)?;

        // The first value goes out at once.
        handle.send(Command::SetBrightness {
            id: msi_id(),
            value: 10,
        })?;
        let first = Instant::now();
        assert_eq!(
            next_value(&handle)?,
            (msi_id(), vcp::BRIGHTNESS, brightness(10))
        );
        assert!(
            first.elapsed() < LONG_INTERVAL / 2,
            "the first write waited for the interval"
        );

        // The next one waits, so a moving slider doesn't flood the monitor.
        handle.send(Command::SetBrightness {
            id: msi_id(),
            value: 20,
        })?;
        assert_eq!(
            next_value(&handle)?,
            (msi_id(), vcp::BRIGHTNESS, brightness(20))
        );
        assert!(
            first.elapsed() >= LONG_INTERVAL - Duration::from_millis(50),
            "the second write came before the interval had passed"
        );
        assert_eq!(
            fake.lock()?.writes,
            vec![
                (msi_id(), vcp::BRIGHTNESS, 10),
                (msi_id(), vcp::BRIGHTNESS, 20)
            ]
        );
        Ok(())
    }

    #[test]
    fn shutdown_writes_what_is_still_queued_and_exits() -> TestResult {
        let (handle, fake) = spawn_user_setup(LONG_INTERVAL);
        refresh(&handle)?;
        handle.send(Command::SetBrightness {
            id: msi_id(),
            value: 10,
        })?;
        assert_eq!(
            next_value(&handle)?,
            (msi_id(), vcp::BRIGHTNESS, brightness(10))
        );

        // This update can't be written before the interval has passed.
        handle.send(Command::SetBrightness {
            id: msi_id(),
            value: 20,
        })?;
        handle.send(Command::Shutdown)?;

        assert_eq!(
            next_value(&handle)?,
            (msi_id(), vcp::BRIGHTNESS, brightness(20))
        );
        wait_for_exit(&handle)?;
        assert_eq!(
            fake.lock()?.writes,
            vec![
                (msi_id(), vcp::BRIGHTNESS, 10),
                (msi_id(), vcp::BRIGHTNESS, 20)
            ]
        );
        Ok(())
    }

    #[test]
    fn dropping_the_handle_writes_what_is_still_queued() -> TestResult {
        let (handle, fake) = spawn_user_setup(LONG_INTERVAL);
        refresh(&handle)?;
        handle.send(Command::SetBrightness {
            id: msi_id(),
            value: 10,
        })?;
        assert_eq!(
            next_value(&handle)?,
            (msi_id(), vcp::BRIGHTNESS, brightness(10))
        );
        handle.send(Command::SetBrightness {
            id: msi_id(),
            value: 20,
        })?;

        // Dropping waits for the worker thread, so the write has happened now.
        drop(handle);

        assert_eq!(
            fake.lock()?.writes,
            vec![
                (msi_id(), vcp::BRIGHTNESS, 10),
                (msi_id(), vcp::BRIGHTNESS, 20)
            ]
        );
        Ok(())
    }

    #[test]
    fn probe_command_reports_a_fresh_result_and_caps() -> TestResult {
        let (handle, fake) = spawn_user_setup(DEFAULT_WRITE_INTERVAL);
        refresh(&handle)?;
        let id = msi_id();

        handle.send(Command::Probe { id: id.clone() })?;

        let event = next_event(&handle)?;
        let Event::Probed {
            id: event_id,
            result,
            caps,
        } = event
        else {
            return Err(format!("expected a probe result, got {event:?}").into());
        };
        assert_eq!(event_id, id);
        assert_eq!(caps.as_deref(), Some(crate::monitors::fake::MSI_MP251_CAPS));
        assert!(result.supports(vcp::BRIGHTNESS));
        assert!(result.supports(vcp::CONTRAST));
        assert!(!fake.lock()?.writes.is_empty());
        Ok(())
    }

    #[test]
    fn probe_command_reports_an_unknown_monitor() -> TestResult {
        let (handle, _fake) = spawn_user_setup(DEFAULT_WRITE_INTERVAL);
        let id = MonitorId(r"DISPLAY\GONE\FAKE".into());

        handle.send(Command::Probe { id: id.clone() })?;

        match next_event(&handle)? {
            Event::ProbeError {
                id: event_id,
                error,
            } => {
                assert_eq!(event_id, id);
                assert_eq!(error, Error::NotFound(id));
            }
            other => return Err(format!("expected a probe error, got {other:?}").into()),
        }
        Ok(())
    }

    #[test]
    fn dropping_the_handle_stops_the_thread_within_a_second() -> TestResult {
        let dropped = Arc::new(AtomicBool::new(false));
        let handle = Worker::spawn(vec![Box::new(ProbeBackend(Arc::clone(&dropped)))]);

        // Drop the handle on another thread: if the worker didn't stop, the
        // test fails below instead of hanging.
        let (done, is_done) = mpsc::channel();
        thread::spawn(move || {
            drop(handle);
            let _ = done.send(());
        });
        is_done.recv_timeout(Duration::from_secs(1))?;

        assert!(
            dropped.load(Ordering::SeqCst),
            "the worker thread is still running"
        );
        Ok(())
    }
}
