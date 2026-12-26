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
//! - reports every value it reads back, and every error, to the UI,
//! - forwards brightness changes made outside Lumenix (such as Windows' own
//!   slider) without writing them back.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SendError, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::config::Config;
use crate::features::{self, Feature};
use crate::monitors::{
    Backend, BackendKind, BrightnessChange, Error, MonitorId, MonitorInfo, Result, VcpCode,
    VcpValue,
    caps::{self, Capabilities},
    connection::{self, Connection, ConnectionInfo},
    details::{self, MonitorDetails},
    hdr::{Hdr, HdrState},
    probe::{self, PROBE_VERSION, ProbeResult},
    quirks::{self, EdidId, Quirk, QuirkDb},
    software_dim::SoftwareDimBackend,
    vcp,
    vendor::{self, PictureControl},
};

/// Tip shown on a screen that doesn't answer DDC/CI at all, when it isn't a
/// laptop panel or a DisplayLink dock.
pub const DDC_TIP: &str = "No DDC/CI answer. A USB-C hub, dock or adapter may be blocking it, or DDC/CI is off in the monitor menu.";

/// Tip kept for a built-in laptop panel that can't answer DDC/CI.
const LAPTOP_DDC_TIP: &str = "Turn on DDC/CI in your monitor menu for real hardware control";

/// Small note shown on a card controlled over USB HID.
pub const USB_NOTE: &str = "USB monitor";

/// Minimum time between two writes to the same monitor feature.
///
/// DDC/CI writes take tens of milliseconds. Waiting between them keeps a
/// moving slider smooth, while the newest value is always the one written.
pub const DEFAULT_WRITE_INTERVAL: Duration = Duration::from_millis(50);

/// How often the worker checks backends for brightness changes made outside
/// Lumenix while one of them is listening for them.
const EXTERNAL_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// How long a brightness value Lumenix wrote is treated as its own echo.
///
/// Windows brightness events and read-backs can arrive after a newer write has
/// already moved the target, so matching only the last value is not enough.
pub(crate) const BRIGHTNESS_ECHO_WINDOW: Duration = Duration::from_secs(2);

/// Wait before reading a written value back. While a slider moves, its next
/// value arrives sooner than this, so a slow monitor spends its time on writes.
const READ_BACK_DELAY: Duration = Duration::from_millis(60);

/// Wait before asking again when a monitor still reports another value than the
/// one just written. Slow monitors answer with the old value for a moment.
const SETTLE_DELAY: Duration = Duration::from_millis(200);

/// How often to ask again before accepting the monitor's own value, which may
/// be clamped or rounded.
const MAX_SETTLE_READS: u8 = 3;

/// One control a write goes to: a VCP code, or `None` for the HDR SDR level.
type WriteKey = (MonitorId, Option<VcpCode>);

/// How far the writes of one control have come.
#[derive(Debug, Clone, Copy, Default)]
struct WriteCount {
    /// Sent by the UI.
    sent: u64,
    /// Taken from the channel by the worker.
    taken: u64,
    /// Confirmed or failed; the matching event is in the channel.
    done: u64,
}

/// Which writes are still on their way, shared between the UI handle and the
/// worker.
#[derive(Debug, Clone, Default)]
struct WriteTracker(Arc<Mutex<BTreeMap<WriteKey, WriteCount>>>);

impl WriteTracker {
    fn sent(&self, key: &WriteKey) {
        self.lock().entry(key.clone()).or_default().sent += 1;
    }

    /// Take back a [`Self::sent`] whose command never reached the worker.
    fn unsent(&self, key: &WriteKey) {
        if let Some(count) = self.lock().get_mut(key) {
            count.sent = count.sent.saturating_sub(1);
        }
    }

    fn taken(&self, key: &WriteKey) {
        self.lock().entry(key.clone()).or_default().taken += 1;
    }

    /// Mark every taken write as done and send its event in one step, so the
    /// UI never sees the write as done before the event is there to read.
    fn finish(&self, key: &WriteKey, events: &Sender<Event>, event: Event) {
        let mut counts = self.lock();
        if let Some(count) = counts.get_mut(key) {
            count.done = count.taken;
        }
        let _ = events.send(event);
    }

    fn is_waiting(&self, key: &WriteKey) -> bool {
        self.lock()
            .get(key)
            .is_some_and(|count| count.sent > count.done)
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<WriteKey, WriteCount>> {
        match self.0.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

/// Recent brightness values Lumenix wrote or read back on each monitor.
///
/// A Windows event or delayed read that matches one of these values within
/// [`BRIGHTNESS_ECHO_WINDOW`] is Lumenix's own echo, not an outside change.
#[derive(Debug, Default)]
pub(crate) struct BrightnessEchoes {
    recent: BTreeMap<MonitorId, Vec<(u16, Instant)>>,
}

impl BrightnessEchoes {
    /// Remember a value for `id` at `now`, dropping expired entries.
    pub(crate) fn record(&mut self, id: &MonitorId, value: u16, now: Instant) {
        self.prune(now);
        let values = self.recent.entry(id.clone()).or_default();
        values.retain(|(recorded, _)| *recorded != value);
        values.push((value, now));
        // A long scroll can record many values; keep the newest ones.
        const MAX_VALUES: usize = 64;
        if values.len() > MAX_VALUES {
            let excess = values.len() - MAX_VALUES;
            values.drain(..excess);
        }
    }

    /// Whether `value` was recorded for `id` within the echo window.
    pub(crate) fn is_echo(&mut self, id: &MonitorId, value: u16, now: Instant) -> bool {
        self.prune(now);
        self.recent
            .get(id)
            .is_some_and(|values| values.iter().any(|(recorded, _)| *recorded == value))
    }

    fn prune(&mut self, now: Instant) {
        self.recent.retain(|_, values| {
            values.retain(|(_, at)| now.saturating_duration_since(*at) < BRIGHTNESS_ECHO_WINDOW);
            !values.is_empty()
        });
    }
}

/// A [`BrightnessEchoes`] shared between the UI handle and the worker, holding
/// the brightness targets the UI asked for.
#[derive(Debug, Clone, Default)]
pub(crate) struct SharedBrightnessEchoes(Arc<Mutex<BrightnessEchoes>>);

impl SharedBrightnessEchoes {
    /// Remember a brightness target the UI sent to the worker.
    pub(crate) fn record(&self, id: &MonitorId, value: u16) {
        self.lock().record(id, value, Instant::now());
    }

    /// Whether the UI wrote `value` for `id` within the echo window.
    pub(crate) fn is_echo(&self, id: &MonitorId, value: u16) -> bool {
        self.lock().is_echo(id, value, Instant::now())
    }

    fn is_echo_at(&self, id: &MonitorId, value: u16, now: Instant) -> bool {
        self.lock().is_echo(id, value, now)
    }

    fn lock(&self) -> MutexGuard<'_, BrightnessEchoes> {
        match self.0.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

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
    /// Read every screen's brightness again, e.g. when the flyout opens.
    RefreshBrightness,
    /// Probe one monitor again, always talking to it, and refresh its card.
    Probe { id: MonitorId },
    /// Read the monitor's read-only details (firmware, hours, technology and
    /// unknown codes) on the worker thread. This never writes to a monitor.
    MonitorDetails { id: MonitorId },
    /// Read the HDR state of one monitor (on the worker thread).
    GetHdrState { id: MonitorId },
    /// Set Windows' "SDR content brightness" slider (0–100) for one monitor.
    SetSdrLevel { id: MonitorId, level: u8 },
    /// Update the monitor feature switches and refresh the cards if needed.
    Configure {
        auto_detect: bool,
        software_dimming: bool,
        hdr_sdr_brightness: bool,
        usb_monitors: bool,
    },
    /// Write whatever is still queued, then exit the worker thread.
    Shutdown,
}

impl Command {
    /// The control this command writes, or `None` when it writes nothing.
    fn write_key(&self) -> Option<WriteKey> {
        match self {
            Self::SetBrightness { id, .. } => Some((id.clone(), Some(vcp::BRIGHTNESS))),
            Self::SetVcp { id, code, .. } => Some((id.clone(), Some(*code))),
            Self::SetSdrLevel { id, .. } => Some((id.clone(), None)),
            _ => None,
        }
    }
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
    /// A brightness the screen changed outside Lumenix, for example from
    /// Windows Quick Settings or the laptop's brightness keys. The UI updates
    /// the card and remembered value without writing anything back.
    ExternalBrightness { id: MonitorId, value: VcpValue },
    /// A command failed.
    Error {
        id: MonitorId,
        code: VcpCode,
        error: Error,
    },
    /// A fresh probe result to store in the per-model cache.
    Probe { key: String, result: ProbeResult },
    /// A [`Command::Probe`] failed before a result could be made.
    ProbeError { id: MonitorId, error: Error },
    /// Answer to [`Command::MonitorDetails`]: the values that answered reads.
    MonitorDetails {
        id: MonitorId,
        details: MonitorDetails,
    },
    /// Answer to [`Command::GetHdrState`], or fresh state after setting the
    /// SDR white level.
    HdrState { id: MonitorId, state: HdrState },
    /// An HDR state read or SDR white-level write failed.
    HdrError { id: MonitorId, error: Error },
}

/// A monitor as listed in [`Event::Monitors`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorState {
    pub info: MonitorInfo,
    /// The brightness, when the monitor reports one.
    pub brightness: Option<VcpValue>,
    /// The raw capabilities string as the monitor reported it, when any.
    pub caps_text: Option<String>,
    /// The monitor's effective capabilities after probe and quirks, when it
    /// reports any.
    pub caps: Option<Capabilities>,
    /// Current values of the card controls the capabilities list:
    /// contrast, colour preset and the RGB gains. Unsupported or unreadable
    /// controls are left out.
    pub values: BTreeMap<VcpCode, VcpValue>,
    /// Friendly names for VCP values from the monitor's quirk.
    pub value_maps: BTreeMap<VcpCode, BTreeMap<u16, String>>,
    /// Picture controls the monitor lists and the probe confirmed, with their
    /// current values. Empty when the monitor offers none.
    pub picture_controls: Vec<PictureControl>,
    /// Short card note: a connection limitation or the DDC/CI tip.
    pub note: String,
    /// How Windows says the monitor is connected.
    pub connection: ConnectionInfo,
    /// The quirk entry that matched this monitor, when any.
    pub quirk: Option<Quirk>,
    /// The cached probe result for this monitor's model, when any.
    pub probe: Option<ProbeResult>,
    /// Whether brightness is currently handled by a software backend.
    pub software_brightness: bool,
    /// HDR support and Windows SDR content brightness for this screen.
    pub hdr: HdrState,
}

impl MonitorState {
    /// Friendly name for a VCP value, when the monitor's quirk declares one.
    pub fn value_name(&self, code: VcpCode, value: u16) -> Option<&str> {
        self.value_maps
            .get(&code)
            .and_then(|values| values.get(&value))
            .map(String::as_str)
    }
}

/// Which backend controls a monitor right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Owner {
    /// One of the backends supplied at startup, by index.
    Base(usize),
    /// The per-monitor software dimming backend.
    Software,
}

/// A function that detects a monitor's connection.
pub type ConnectionDetector = Box<dyn Fn(&MonitorId) -> ConnectionInfo + Send>;

/// Settings and test seams for the worker thread.
pub struct WorkerOptions {
    /// Probe each monitor model to verify the controls it claims.
    pub auto_detect: bool,
    /// Dim screens without hardware control in software.
    pub software_dimming: bool,
    /// Read and change Windows' SDR content brightness while HDR is on.
    pub hdr_sdr_brightness: bool,
    /// Enumerate and control USB HID monitors.
    pub usb_monitors: bool,
    /// Use the in-memory software backend (tests and `--fake` runs).
    pub fake_software_dimming: bool,
    /// Probe results carried over from the settings file.
    pub probe_cache: BTreeMap<String, ProbeResult>,
    /// Quirks database used for names, adds and hides.
    pub quirk_db: QuirkDb,
    /// How each monitor is connected. Only called from the worker thread.
    pub detect_connection: ConnectionDetector,
    /// HDR detection and SDR content brightness. Only called from the worker
    /// thread.
    pub hdr: Hdr,
}

impl Default for WorkerOptions {
    /// Plain options for tests: no probing, no software dimming, direct
    /// connections, a fake HDR platform and only the built-in quirks.
    fn default() -> Self {
        Self {
            auto_detect: false,
            software_dimming: false,
            hdr_sdr_brightness: true,
            usb_monitors: true,
            fake_software_dimming: true,
            probe_cache: BTreeMap::new(),
            quirk_db: QuirkDb::builtin(),
            detect_connection: Box::new(|_| ConnectionInfo::direct()),
            hdr: Hdr::fake(),
        }
    }
}

impl WorkerOptions {
    /// Build the worker options from the app config and the `--fake` flag.
    pub fn from_config(config: &Config, fake_software_dimming: bool) -> Self {
        Self {
            auto_detect: features::is_enabled(config, Feature::AutoDetect),
            software_dimming: features::is_enabled(config, Feature::SoftwareDimming),
            hdr_sdr_brightness: features::is_enabled(config, Feature::HdrSdrBrightness),
            usb_monitors: features::is_enabled(config, Feature::UsbMonitors),
            fake_software_dimming,
            probe_cache: config.probe.clone(),
            quirk_db: quirks::loaded_db(),
            detect_connection: Box::new(connection::detect),
            hdr: if fake_software_dimming {
                let external = crate::monitors::fake::FakeMonitor::msi_mp251().info.id;
                Hdr::fake_with_hdr(&external)
            } else {
                Hdr::windows()
            },
        }
    }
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
    /// Brightness targets sent from the UI, shared with the worker so delayed
    /// read-backs and Windows echoes can be told apart from outside changes.
    brightness_echoes: SharedBrightnessEchoes,
    /// Writes the worker hasn't confirmed yet.
    writes: WriteTracker,
}

impl WorkerHandle {
    /// Queue a command for the worker thread.
    ///
    /// An error means the worker thread is gone, so the command was not run.
    pub fn send(&self, command: Command) -> std::result::Result<(), SendError<Command>> {
        let target = match &command {
            Command::SetBrightness { id, value } => Some((id.clone(), *value)),
            Command::SetVcp { id, code, value } if *code == vcp::BRIGHTNESS => {
                Some((id.clone(), *value))
            }
            _ => None,
        };
        let key = command.write_key();
        // Counted before sending, so the worker can't finish it first.
        if let Some(key) = &key {
            self.writes.sent(key);
        }
        let result = match self.commands.as_ref() {
            Some(sender) => sender.send(command),
            None => Err(SendError(command)),
        };
        if result.is_err()
            && let Some(key) = &key
        {
            self.writes.unsent(key);
        }
        if result.is_ok()
            && let Some((id, value)) = target
        {
            self.brightness_echoes.record(&id, value);
        }
        result
    }

    /// Whether a brightness value matches one the UI recently wrote.
    pub fn is_brightness_echo(&self, id: &MonitorId, value: u16) -> bool {
        self.brightness_echoes.is_echo(id, value)
    }

    /// Whether a write the UI sent for this control is still on its way: queued,
    /// being written, or not confirmed by the monitor yet.
    ///
    /// Values that arrive meanwhile are older than what the user already sees,
    /// so the UI ignores them. The confirmed value always follows.
    pub fn is_write_waiting(&self, id: &MonitorId, code: VcpCode) -> bool {
        self.writes.is_waiting(&(id.clone(), Some(code)))
    }

    /// Like [`Self::is_write_waiting`], for the HDR SDR level.
    pub fn is_sdr_write_waiting(&self, id: &MonitorId) -> bool {
        self.writes.is_waiting(&(id.clone(), None))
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
    /// Which backend controls each monitor.
    owners: HashMap<MonitorId, Owner>,
    /// Per-monitor software dimming backends, kept between refreshes so the
    /// current dimmed level survives a refresh. A monitor can have one for
    /// brightness only (a `software_brightness` quirk) while other controls
    /// still use its base backend.
    software: BTreeMap<MonitorId, SoftwareDimBackend>,
    /// Monitors whose brightness must use a software backend, with the name
    /// used to recreate it if it is ever missing.
    software_brightness: BTreeMap<MonitorId, String>,
    /// Monitors that didn't answer DDC/CI on the last refresh. Each refresh
    /// re-checks them with a single brightness read and never caches them.
    silent: HashSet<MonitorId>,
    /// Picture controls from the last refresh, so writes can be checked
    /// against the monitor's lists and maxima before reaching the backend.
    picture_controls: BTreeMap<MonitorId, Vec<PictureControl>>,
    /// Raw capabilities parsed from the last refresh, used to read only the
    /// codes a monitor reported for its details.
    reported_caps: BTreeMap<MonitorId, Capabilities>,
    /// Brightness last known for each monitor. It filters echoes of Lumenix's
    /// own writes out of external brightness events.
    brightness: BTreeMap<MonitorId, VcpValue>,
    /// Brightness targets the UI sent, shared with [`WorkerHandle`].
    own_targets: SharedBrightnessEchoes,
    /// Values Lumenix wrote or read back, to filter delayed Windows events.
    own_echoes: BrightnessEchoes,
    options: WorkerOptions,
    /// Writes the UI asked for that haven't reached a monitor yet.
    queue: WriteQueue,
    /// Tells the UI which writes are not confirmed yet.
    writes: WriteTracker,
    events: Sender<Event>,
    /// Set to `false` by [`Command::Shutdown`], or when the UI is gone.
    running: bool,
}

impl Worker {
    /// Start the worker thread with the default time between two writes and
    /// the plain test options (no probing or software dimming).
    pub fn spawn(backends: Vec<Box<dyn Backend>>) -> WorkerHandle {
        Self::spawn_with_write_interval(backends, DEFAULT_WRITE_INTERVAL)
    }

    /// Start the worker thread with the app's monitor options.
    pub fn spawn_configured(
        backends: Vec<Box<dyn Backend>>,
        options: WorkerOptions,
    ) -> WorkerHandle {
        Self::spawn_with_options(backends, DEFAULT_WRITE_INTERVAL, options)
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
        Self::spawn_with_options(backends, write_interval, WorkerOptions::default())
    }

    /// Start the worker thread with explicit monitor options and interval.
    pub fn spawn_with_options(
        backends: Vec<Box<dyn Backend>>,
        write_interval: Duration,
        options: WorkerOptions,
    ) -> WorkerHandle {
        let (commands, command_queue) = mpsc::channel();
        let (events, event_queue) = mpsc::channel();
        let own_targets = SharedBrightnessEchoes::default();
        let writes = WriteTracker::default();
        let worker = Worker {
            backends,
            owners: HashMap::new(),
            software: BTreeMap::new(),
            software_brightness: BTreeMap::new(),
            silent: HashSet::new(),
            picture_controls: BTreeMap::new(),
            reported_caps: BTreeMap::new(),
            brightness: BTreeMap::new(),
            own_targets: own_targets.clone(),
            own_echoes: BrightnessEchoes::default(),
            options,
            queue: WriteQueue::new(write_interval),
            writes: writes.clone(),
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
            brightness_echoes: own_targets,
            writes,
        }
    }

    /// The worker thread's main loop.
    fn run(mut self, commands: &Receiver<Command>) {
        while self.running {
            self.write_due();
            self.check_due();
            self.poll_external_brightness();
            match self.wait_for_command(commands) {
                Wakeup::Command(command) => self.handle(command),
                Wakeup::WriteDue | Wakeup::ExternalPoll => {}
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

    /// Sleep until a command arrives, a queued write is due or a backend may
    /// have an external brightness change.
    fn wait_for_command(&self, commands: &Receiver<Command>) -> Wakeup {
        let now = Instant::now();
        let poll_deadline = self
            .backends
            .iter()
            .any(|backend| backend.watches_brightness())
            .then(|| now + EXTERNAL_POLL_INTERVAL);
        let deadline = match (self.queue.next_deadline(), poll_deadline) {
            (Some(write), Some(poll)) => Some(write.min(poll)),
            (Some(write), None) => Some(write),
            (None, Some(poll)) => Some(poll),
            (None, None) => None,
        };
        let Some(deadline) = deadline else {
            return match commands.recv() {
                Ok(command) => Wakeup::Command(command),
                Err(_) => Wakeup::Disconnected,
            };
        };
        match commands.recv_timeout(deadline.saturating_duration_since(now)) {
            Ok(command) => Wakeup::Command(command),
            Err(RecvTimeoutError::Timeout) => {
                if self
                    .queue
                    .next_deadline()
                    .is_some_and(|due| due <= Instant::now())
                {
                    Wakeup::WriteDue
                } else {
                    Wakeup::ExternalPoll
                }
            }
            Err(RecvTimeoutError::Disconnected) => Wakeup::Disconnected,
        }
    }

    /// Run one command. Writes are only queued here; [`Worker::write_due`]
    /// sends them to the monitor.
    fn handle(&mut self, command: Command) {
        if let Some(key) = command.write_key() {
            self.writes.taken(&key);
        }
        match command {
            Command::Refresh => self.refresh(),
            Command::GetVcp { id, code } => {
                let result = self.with_vcp_backend(&id, code, |backend| backend.get_vcp(&id, code));
                self.report(id, code, result);
            }
            Command::SetVcp { id, code, value } => {
                let value = if vendor::is_picture_code(code) {
                    match self.check_picture_write(&id, code, value) {
                        None => value,
                        Some(Ok(value)) => value,
                        Some(Err(error)) => {
                            self.finish_vcp(id, code, Err(error));
                            return;
                        }
                    }
                } else {
                    value
                };
                self.queue.push(
                    (id, Some(code)),
                    PendingWrite {
                        kind: WriteKind::Vcp,
                        value,
                    },
                );
            }
            Command::SetBrightness { id, value } => self.queue.push(
                (id, Some(vcp::BRIGHTNESS)),
                PendingWrite {
                    kind: WriteKind::Brightness,
                    value,
                },
            ),
            Command::RefreshBrightness => self.refresh_brightness(),
            Command::Probe { id } => self.probe(&id),
            Command::MonitorDetails { id } => {
                let details = self.read_monitor_details(&id);
                self.emit(Event::MonitorDetails { id, details });
            }
            Command::GetHdrState { id } => {
                if !self.owners.contains_key(&id) {
                    self.emit(Event::HdrError {
                        id: id.clone(),
                        error: Error::NotFound(id),
                    });
                } else if !self.options.hdr_sdr_brightness {
                    self.emit(Event::HdrState {
                        id,
                        state: HdrState::default(),
                    });
                } else {
                    let state = self.options.hdr.hdr_state(&id);
                    self.emit(Event::HdrState { id, state });
                }
            }
            // Queued like every other slider, so a fast drag doesn't pile up.
            Command::SetSdrLevel { id, level } => self.queue.push(
                (id, None),
                PendingWrite {
                    kind: WriteKind::Sdr,
                    value: u16::from(level),
                },
            ),
            Command::Configure {
                auto_detect,
                software_dimming,
                hdr_sdr_brightness,
                usb_monitors,
            } => {
                let auto_changed = self.options.auto_detect != auto_detect;
                let software_changed = self.options.software_dimming != software_dimming;
                let hdr_changed = self.options.hdr_sdr_brightness != hdr_sdr_brightness;
                let usb_changed = self.options.usb_monitors != usb_monitors;
                self.options.auto_detect = auto_detect;
                self.options.software_dimming = software_dimming;
                self.options.hdr_sdr_brightness = hdr_sdr_brightness;
                self.options.usb_monitors = usb_monitors;
                if software_changed && !software_dimming {
                    self.restore_software();
                }
                if auto_changed || software_changed || hdr_changed || usb_changed {
                    self.refresh();
                }
            }
            Command::Shutdown => self.running = false,
        }
    }

    /// List every monitor again, build each card from probe, quirks and
    /// connection info, and remember which backend controls each one.
    fn refresh(&mut self) {
        let mut found: Vec<(usize, MonitorInfo)> = Vec::new();
        self.owners.clear();
        for (index, backend) in self.backends.iter_mut().enumerate() {
            // Turning USB monitors off skips the HID backend entirely, so no
            // USB device is enumerated or opened.
            if backend.kind() == BackendKind::Usb && !self.options.usb_monitors {
                continue;
            }
            // A backend that can't be listed right now has no monitors this time.
            let Ok(infos) = call_with_retry(backend.as_mut(), |b| b.enumerate()) else {
                continue;
            };
            for info in infos {
                if info.kind == BackendKind::Usb && !self.options.usb_monitors {
                    continue;
                }
                // Two backends may list the same monitor. A backend that can
                // control it wins over one that only sees it as silent (for
                // example WMI over DDC/CI for a laptop panel).
                if let Some((existing_index, existing)) = found
                    .iter_mut()
                    .find(|(_, existing)| existing.id == info.id)
                {
                    if existing.silent && !info.silent {
                        *existing_index = index;
                        *existing = info;
                    }
                    continue;
                }
                found.push((index, info));
            }
        }

        let mut monitors = Vec::with_capacity(found.len());
        for (base_index, info) in found {
            if let Some(mut state) = self.build_monitor(base_index, info) {
                state.hdr = if self.options.hdr_sdr_brightness {
                    self.options.hdr.hdr_state(&state.info.id)
                } else {
                    HdrState::default()
                };
                monitors.push(state);
            }
        }

        // Restore and forget software backends for monitors that were unplugged.
        let listed: HashSet<&MonitorId> = monitors.iter().map(|state| &state.info.id).collect();
        let stale: Vec<MonitorId> = self
            .software
            .keys()
            .filter(|id| !listed.contains(*id))
            .cloned()
            .collect();
        for id in stale {
            self.remove_software(&id);
        }
        self.software_brightness.retain(|id, _| listed.contains(id));
        self.silent.retain(|id| listed.contains(id));
        self.picture_controls = monitors
            .iter()
            .map(|state| (state.info.id.clone(), state.picture_controls.clone()))
            .collect();
        self.reported_caps = monitors
            .iter()
            .filter_map(|state| {
                let text = state.caps_text.as_deref()?;
                let parsed = caps::parse(text).ok()?;
                Some((state.info.id.clone(), parsed))
            })
            .collect();
        self.brightness = monitors
            .iter()
            .filter_map(|state| state.brightness.map(|value| (state.info.id.clone(), value)))
            .collect();

        self.emit(Event::Monitors(monitors));
    }

    /// Read every screen's brightness again and report the ones that changed.
    ///
    /// The flyout asks for this when it opens, so a monitor changed with its
    /// own buttons shows the right value. Failed reads keep the last value.
    fn refresh_brightness(&mut self) {
        let ids: Vec<MonitorId> = self.brightness.keys().cloned().collect();
        for id in ids {
            let result = self.with_brightness_backend(&id, |backend| backend.get_brightness(&id));
            if let Ok(value) = result {
                self.accept_external_brightness(id, value);
            }
        }
    }

    /// Collect brightness changes the backends noticed from Windows and pass
    /// the new values to the UI.
    fn poll_external_brightness(&mut self) {
        let mut changes: Vec<(usize, BrightnessChange)> = Vec::new();
        for (index, backend) in self.backends.iter_mut().enumerate() {
            if !backend.watches_brightness() {
                continue;
            }
            for change in backend.take_external_brightness() {
                changes.push((index, change));
            }
        }
        for (index, change) in changes {
            if self.owners.get(&change.id) != Some(&Owner::Base(index)) {
                continue;
            }
            self.accept_external_brightness(change.id, change.value);
        }
    }

    /// Update the worker's brightness record and tell the UI about a change
    /// that didn't come from a Lumenix write.
    fn accept_external_brightness(&mut self, id: MonitorId, value: VcpValue) {
        if value.max == 0 {
            return;
        }
        let value = VcpValue {
            current: value.current.min(value.max),
            max: value.max,
        };
        // A write is still on its way. This may be the level from before it, or
        // one the panel passes while fading; the read-back settles it.
        if self.writes.is_waiting(&(id.clone(), Some(vcp::BRIGHTNESS))) {
            return;
        }
        // Ignore echoes of any value Lumenix wrote or read within the recent
        // window, even an older one that arrives after a newer write. Also
        // skip the value we already know; a real Windows change differs.
        let now = Instant::now();
        if self.own_targets.is_echo_at(&id, value.current, now)
            || self.own_echoes.is_echo(&id, value.current, now)
        {
            return;
        }
        if self.brightness.get(&id) == Some(&value) {
            return;
        }
        self.brightness.insert(id.clone(), value);
        self.emit(Event::ExternalBrightness { id, value });
    }

    /// Check a picture write against the monitor's last reported controls.
    ///
    /// `None` leaves the write for the normal backend path (not a picture code,
    /// or no monitor list yet). `Some(Err(_))` means the monitor doesn't offer
    /// that control or the value is not allowed.
    fn check_picture_write(
        &self,
        id: &MonitorId,
        code: VcpCode,
        value: u16,
    ) -> Option<Result<u16>> {
        let controls = self.picture_controls.get(id)?;
        Some(match controls.iter().find(|control| control.covers(code)) {
            Some(control) => vendor::checked_write(control, value),
            None => Err(Error::Unsupported(code)),
        })
    }

    /// Read a monitor's brightness from its base backend.
    fn read_brightness(&mut self, base_index: usize, id: &MonitorId) -> Option<VcpValue> {
        let backend = self.backends.get_mut(base_index)?;
        call_with_retry(backend.as_mut(), |b| b.get_brightness(id)).ok()
    }

    /// Build the state for one monitor found on a base backend.
    fn build_monitor(&mut self, base_index: usize, mut info: MonitorInfo) -> Option<MonitorState> {
        let id = info.id.clone();
        let connection = (self.options.detect_connection)(&id);
        let hardware_possible = connection.connection.hardware_control_possible();
        let laptop =
            info.kind == BackendKind::Laptop || connection.connection == Connection::Internal;

        let edid = EdidId::from_monitor_id(&id);
        let mut quirk: Option<Quirk> = self
            .options
            .quirk_db
            .lookup(edid.clone(), &info.name)
            .cloned();
        if let Some(name) = quirk.as_ref().and_then(|quirk| quirk.display_name.clone()) {
            info.name = name;
        }

        // USB HID monitors are brightness-only: they have no MCCS capabilities
        // and no extra controls to probe. Never route them through DDC/CI or
        // software fallback.
        if info.kind == BackendKind::Usb {
            self.silent.remove(&id);
            self.remove_software(&id);
            self.software_brightness.remove(&id);
            self.owners.insert(id.clone(), Owner::Base(base_index));
            let brightness = self.read_brightness(base_index, &id);
            return Some(MonitorState {
                info,
                brightness,
                caps_text: None,
                caps: None,
                values: BTreeMap::new(),
                value_maps: BTreeMap::new(),
                picture_controls: Vec::new(),
                note: USB_NOTE.to_owned(),
                connection,
                quirk,
                probe: None,
                software_brightness: false,
                hdr: HdrState::default(),
            });
        }

        let mut raw_caps = None;
        let mut parsed_caps = None;
        let mut base_brightness = None;
        let mut no_caps_answer = false;

        if info.silent {
            // The backend already checked this monitor during this refresh
            // and found that it doesn't answer DDC/CI. Don't ask it again.
            self.silent.insert(id.clone());
            no_caps_answer = true;
        }

        if hardware_possible && !info.silent {
            if self.silent.contains(&id) {
                // Re-check a monitor that was silent last time with one cheap
                // brightness read before asking for capabilities or probing.
                base_brightness = self.read_brightness(base_index, &id);
                if base_brightness.is_none() {
                    no_caps_answer = true;
                } else {
                    self.silent.remove(&id);
                }
            }
            if !no_caps_answer {
                raw_caps = {
                    let backend = self.backends.get_mut(base_index)?;
                    call_with_retry(backend.as_mut(), |b| b.capabilities(&id))
                        .ok()
                        .flatten()
                };
                parsed_caps = raw_caps.as_deref().and_then(|text| caps::parse(text).ok());
                if quirk.is_none()
                    && let Some(model) = parsed_caps.as_ref().and_then(|caps| caps.model.as_deref())
                {
                    quirk = self.options.quirk_db.lookup(edid, model).cloned();
                    if let Some(name) = quirk.as_ref().and_then(|quirk| quirk.display_name.clone())
                    {
                        info.name = name;
                    }
                }
                if base_brightness.is_none() {
                    base_brightness = self.read_brightness(base_index, &id);
                }
                if parsed_caps.is_none() && base_brightness.is_none() {
                    no_caps_answer = true;
                    self.silent.insert(id.clone());
                }
            }
        }

        let base_controls = parsed_caps.clone().unwrap_or_default();
        let no_quirk = Quirk::default();
        let mut effective = quirks::apply(&base_controls, quirk.as_ref().unwrap_or(&no_quirk));
        let value_maps = effective.value_maps.clone();
        let max_overrides = effective.max_overrides.clone();
        let software_brightness_quirk = effective.software_brightness;
        if let Some(name) = effective.display_name.clone() {
            info.name = name;
        }

        let probe_key = probe::model_key(&id, raw_caps.as_deref());
        let cached_probe = self
            .options
            .probe_cache
            .get(&probe_key)
            .filter(|result| result.version == PROBE_VERSION)
            .cloned();

        if !hardware_possible || no_caps_answer {
            if self.options.software_dimming {
                return Some(self.software_state(
                    info,
                    &connection,
                    no_caps_answer,
                    quirk,
                    cached_probe,
                    raw_caps,
                ));
            }
            self.remove_software(&id);
            self.software_brightness.remove(&id);
            self.owners.insert(id, Owner::Base(base_index));
            return Some(MonitorState {
                info,
                brightness: None,
                caps_text: raw_caps,
                caps: None,
                values: BTreeMap::new(),
                value_maps: BTreeMap::new(),
                picture_controls: Vec::new(),
                note: card_note(&connection, no_caps_answer, laptop),
                connection,
                quirk,
                probe: cached_probe,
                software_brightness: false,
                hdr: HdrState::default(),
            });
        }

        self.silent.remove(&id);
        self.owners.insert(id.clone(), Owner::Base(base_index));

        let mut controls = effective.capabilities.clone();
        let mut probe_result = cached_probe.clone();
        if self.options.auto_detect {
            let key = probe_key;
            let cached = self
                .options
                .probe_cache
                .get(&key)
                .filter(|result| result.version == PROBE_VERSION)
                .cloned();
            let result = match cached {
                Some(result) => result,
                None => {
                    let plan = if parsed_caps.is_some() {
                        probe::plan_for_controls(&controls)
                    } else {
                        probe::plan(raw_caps.as_deref())
                    };
                    let backend = self.backends.get_mut(base_index)?;
                    let result = probe::probe_with_plan(backend.as_mut(), &id, &plan);
                    // Never cache a "nothing answers" result. A model that
                    // answered before keeps its working controls in the cache.
                    if !result.working.is_empty() {
                        self.options.probe_cache.insert(key.clone(), result.clone());
                        self.emit(Event::Probe {
                            key,
                            result: result.clone(),
                        });
                    }
                    result
                }
            };

            if parsed_caps.is_some() {
                controls.vcp.retain(|code, _| result.supports(*code));
            } else {
                // Without a caps string the fallback probe is the claim.
                let mut discovered = Capabilities::default();
                for &code in &result.working {
                    discovered.vcp.insert(code, Vec::new());
                }
                controls =
                    quirks::apply(&discovered, quirk.as_ref().unwrap_or(&no_quirk)).capabilities;
            }
            probe_result = Some(result);
        }
        effective.capabilities = controls.clone();

        // A software_brightness quirk sends only brightness through software;
        // the rest of the card stays on the monitor's DDC/CI controls.
        let brightness_via_software = software_brightness_quirk && self.options.software_dimming;
        let brightness = if brightness_via_software {
            self.software_brightness
                .insert(id.clone(), info.name.clone());
            if !self.software.contains_key(&id) {
                let backend = self.new_software_backend(&id, &info.name);
                self.software.insert(id.clone(), backend);
            }
            self.software
                .get_mut(&id)
                .and_then(|backend| backend.get_brightness(&id).ok())
        } else {
            self.remove_software(&id);
            self.software_brightness.remove(&id);
            let known_controls = parsed_caps.is_some() || self.options.auto_detect;
            base_brightness
                .filter(|_| !known_controls || controls.supports(vcp::BRIGHTNESS))
                .map(|mut value| {
                    if let Some(&max) = max_overrides.get(&vcp::BRIGHTNESS) {
                        value.max = max;
                    }
                    value
                })
        };
        let picture_codes = vendor::candidate_codes(&effective, probe_result.as_ref());
        let values = {
            let backend = self.backends.get_mut(base_index)?;
            read_card_values(
                backend.as_mut(),
                &id,
                &controls,
                &max_overrides,
                &picture_codes,
            )
        };
        let picture_controls = vendor::picture_controls(&effective, probe_result.as_ref(), &values);
        let caps = (!controls.vcp.is_empty()).then_some(controls);

        Some(MonitorState {
            info,
            brightness,
            caps_text: raw_caps,
            caps,
            values,
            value_maps,
            picture_controls,
            note: card_note(&connection, no_caps_answer, laptop),
            connection,
            quirk,
            probe: probe_result,
            software_brightness: brightness_via_software,
            hdr: HdrState::default(),
        })
    }

    /// Build a new software brightness backend for one monitor.
    fn new_software_backend(&self, id: &MonitorId, name: &str) -> SoftwareDimBackend {
        if self.options.fake_software_dimming {
            SoftwareDimBackend::fake(id.clone(), name)
        } else {
            SoftwareDimBackend::new(id.clone(), name)
        }
    }

    /// Build a card for a screen whose brightness is controlled in software
    /// and whose other controls are unavailable (silent or DisplayLink).
    #[allow(clippy::too_many_arguments)]
    fn software_state(
        &mut self,
        mut info: MonitorInfo,
        connection: &ConnectionInfo,
        no_caps_answer: bool,
        quirk: Option<Quirk>,
        probe: Option<ProbeResult>,
        caps_text: Option<String>,
    ) -> MonitorState {
        let id = info.id.clone();
        let laptop =
            info.kind == BackendKind::Laptop || connection.connection == Connection::Internal;
        self.software_brightness
            .insert(id.clone(), info.name.clone());
        if !self.software.contains_key(&id) {
            let backend = self.new_software_backend(&id, &info.name);
            self.software.insert(id.clone(), backend);
        }
        let brightness = self
            .software
            .get_mut(&id)
            .and_then(|backend| backend.get_brightness(&id).ok());
        self.owners.insert(id, Owner::Software);
        info.kind = BackendKind::Software;
        MonitorState {
            info,
            brightness,
            caps_text,
            caps: None,
            values: BTreeMap::new(),
            value_maps: BTreeMap::new(),
            picture_controls: Vec::new(),
            note: card_note(connection, no_caps_answer, laptop),
            connection: connection.clone(),
            quirk,
            probe,
            software_brightness: true,
            hdr: HdrState::default(),
        }
    }

    /// Restore and forget every software dimming backend.
    fn restore_software(&mut self) {
        for (id, mut backend) in std::mem::take(&mut self.software) {
            if let Err(error) = backend.restore() {
                eprintln!("lumenix: cannot restore software dimming on {id}: {error}");
            }
        }
        self.software_brightness.clear();
        self.owners
            .retain(|_, owner| !matches!(owner, Owner::Software));
    }

    /// Restore and forget the software backend for one monitor.
    fn remove_software(&mut self, id: &MonitorId) {
        if let Some(mut backend) = self.software.remove(id)
            && let Err(error) = backend.restore()
        {
            eprintln!("lumenix: cannot restore software dimming on {id}: {error}");
        }
    }

    /// Write every queued value whose waiting time is over.
    fn write_due(&mut self) {
        for (key, write) in self.queue.take_due() {
            self.write(key, write);
        }
    }

    /// Write every queued value, whether its waiting time is over or not, and
    /// read each one back at once.
    fn write_all(&mut self) {
        for (key, write) in self.queue.take_all() {
            self.write(key, write);
        }
        for (key, check) in self.queue.take_all_checks() {
            self.read_back(
                key,
                ReadBack {
                    reads_left: 0,
                    ..check
                },
            );
        }
    }

    /// Write one value. [`Worker::read_back`] later asks what the monitor has.
    fn write(&mut self, key: WriteKey, write: PendingWrite) {
        let (id, code) = &key;
        let Some(code) = *code else {
            self.write_sdr_level(key, write.value);
            return;
        };
        let written = self.send_write(id, code, write);
        // The pause counts from the end of the write: a monitor that is still
        // busy with one value can silently drop the next.
        self.queue.pause(&key);
        // A failed write is reported as is, without more calls to a monitor
        // that may be gone.
        if let Err(error) = written {
            self.finish_vcp(key.0, code, Err(error));
            return;
        }
        // Monitors may clamp or round a value, so ask what it is now, but not
        // before the next slider value had a chance to arrive.
        // Input and power are read once and never sent again: the screen may
        // rightly answer something else, or nothing, after such a change.
        let reads_left = match code {
            vcp::INPUT_SOURCE | vcp::POWER_MODE => 0,
            _ => MAX_SETTLE_READS,
        };
        self.queue.check_later(
            key,
            ReadBack {
                write,
                due: Instant::now() + READ_BACK_DELAY,
                reads_left,
            },
        );
    }

    /// Send one value to the monitor.
    fn send_write(&mut self, id: &MonitorId, code: VcpCode, write: PendingWrite) -> Result<()> {
        match write.kind {
            WriteKind::Brightness => {
                self.with_brightness_backend(id, |backend| {
                    backend.set_brightness(id, write.value)
                })?;
                self.own_echoes.record(id, write.value, Instant::now());
                Ok(())
            }
            _ => self.with_vcp_backend(id, code, |backend| backend.set_vcp(id, code, write.value)),
        }
    }

    /// Read back every written value whose waiting time is over.
    fn check_due(&mut self) {
        for (key, check) in self.queue.take_due_checks() {
            self.read_back(key, check);
        }
    }

    /// Ask the monitor what a control is now and report it, waiting a little
    /// longer when it doesn't show the written value yet.
    fn read_back(&mut self, key: WriteKey, check: ReadBack) {
        let (id, Some(code)) = &key else {
            return;
        };
        let code = *code;
        let result = match check.write.kind {
            WriteKind::Brightness => {
                self.with_brightness_backend(id, |backend| backend.get_brightness(id))
            }
            _ => self.with_vcp_backend(id, code, |backend| backend.get_vcp(id, code)),
        };
        if let Ok(value) = &result
            && value.current != check.write.value
            && check.reads_left > 0
        {
            // Still another value on the second read: the monitor may have
            // dropped the write, so send it once more.
            if check.reads_left == MAX_SETTLE_READS - 1
                && let Err(error) = self.send_write(id, code, check.write)
            {
                self.finish_vcp(key.0, code, Err(error));
                return;
            }
            self.queue.check_later(
                key,
                ReadBack {
                    due: Instant::now() + SETTLE_DELAY,
                    reads_left: check.reads_left - 1,
                    ..check
                },
            );
            return;
        }
        self.finish_vcp(key.0, code, result);
    }

    /// Write the SDR content level of an HDR screen and report its new state.
    fn write_sdr_level(&mut self, key: WriteKey, level: u16) {
        let id = key.0.clone();
        let result = if !self.owners.contains_key(&id) {
            Err(Error::NotFound(id.clone()))
        } else if !self.options.hdr_sdr_brightness {
            Err(Error::Refused("HDR SDR brightness is turned off"))
        } else {
            let level = u8::try_from(level).unwrap_or(u8::MAX);
            self.options.hdr.set_sdr_level(&id, level)
        };
        let event = match result {
            Ok(()) => {
                let state = self.options.hdr.hdr_state(&id);
                Event::HdrState { id, state }
            }
            Err(error) => Event::HdrError { id, error },
        };
        self.finish(&key, event);
    }

    /// Report the outcome of a VCP or brightness write.
    fn finish_vcp(&mut self, id: MonitorId, code: VcpCode, result: Result<VcpValue>) {
        self.remember_brightness(&id, code, &result);
        let key = (id.clone(), Some(code));
        self.finish(&key, value_event(id, code, result));
    }

    /// Send the event of a write. The write only counts as done when no newer
    /// value for the same control is waiting.
    fn finish(&self, key: &WriteKey, event: Event) {
        if self.queue.is_busy(key) {
            self.emit(event);
        } else {
            self.writes.finish(key, &self.events, event);
        }
    }

    /// Probe one monitor again on the worker thread and refresh its card.
    fn probe(&mut self, id: &MonitorId) {
        if let Err(error) = self.probe_again(id) {
            self.emit(Event::ProbeError {
                id: id.clone(),
                error,
            });
            return;
        }
        self.refresh();
    }

    /// Run the probe again for one hardware-controlled monitor and update the
    /// model cache, using the same effective controls as a normal refresh.
    fn probe_again(&mut self, id: &MonitorId) -> Result<()> {
        let base_index = match self.owners.get(id).copied() {
            Some(Owner::Base(index)) => index,
            Some(Owner::Software) => {
                return Err(Error::NotImplemented(
                    "Probe again needs a hardware-controlled monitor",
                ));
            }
            None => return Err(Error::NotFound(id.clone())),
        };
        let raw_caps = {
            let backend = self
                .backends
                .get_mut(base_index)
                .ok_or_else(|| Error::NotFound(id.clone()))?;
            call_with_retry(backend.as_mut(), |b| b.capabilities(id))
                .ok()
                .flatten()
        };
        let parsed_caps = raw_caps.as_deref().and_then(|text| caps::parse(text).ok());
        let edid = EdidId::from_monitor_id(id);
        let model = parsed_caps
            .as_ref()
            .and_then(|caps| caps.model.as_deref())
            .unwrap_or("");
        let quirk = self.options.quirk_db.lookup(edid, model).cloned();
        let no_quirk = Quirk::default();
        let base_controls = parsed_caps.clone().unwrap_or_default();
        let effective = quirks::apply(&base_controls, quirk.as_ref().unwrap_or(&no_quirk));
        let plan = if parsed_caps.is_some() {
            probe::plan_for_controls(&effective.capabilities)
        } else {
            probe::plan(raw_caps.as_deref())
        };
        let result = {
            let backend = self
                .backends
                .get_mut(base_index)
                .ok_or_else(|| Error::NotFound(id.clone()))?;
            probe::probe_with_plan(backend.as_mut(), id, &plan)
        };
        if !result.working.is_empty() {
            let key = probe::model_key(id, raw_caps.as_deref());
            self.options.probe_cache.insert(key.clone(), result.clone());
            self.emit(Event::Probe { key, result });
        }
        Ok(())
    }

    /// Read the read-only details for one monitor.
    ///
    /// Only answering DDC/CI and fake monitors are asked; laptop, USB and
    /// software-only screens return no DDC details. This only calls `get_vcp`
    /// and never writes to a monitor.
    fn read_monitor_details(&mut self, id: &MonitorId) -> MonitorDetails {
        let Some(Owner::Base(index)) = self.owners.get(id).copied() else {
            return MonitorDetails::default();
        };
        if self.silent.contains(id) {
            return MonitorDetails::default();
        }
        let caps = self.reported_caps.get(id).cloned();
        let Some(backend) = self.backends.get_mut(index) else {
            return MonitorDetails::default();
        };
        if !matches!(backend.kind(), BackendKind::Ddc | BackendKind::Fake) {
            return MonitorDetails::default();
        }

        let mut result = MonitorDetails::default();
        for code in details::DETAIL_CODES {
            if let Some(caps) = &caps
                && !caps.supports(code)
            {
                continue;
            }
            if let Ok(value) = call_with_retry(backend.as_mut(), |b| b.get_vcp(id, code)) {
                result.insert(code, value);
            }
        }
        if let Some(caps) = &caps {
            let (_, unknown) = details::split_reported_codes(caps);
            for code in unknown {
                if let Ok(value) = call_with_retry(backend.as_mut(), |b| b.get_vcp(id, code)) {
                    result.insert(code, value);
                }
            }
        }
        result
    }

    /// Run a VCP call on the backend that owns the control. Brightness uses
    /// the software backend when one is attached for this monitor.
    fn with_vcp_backend<T>(
        &mut self,
        id: &MonitorId,
        code: VcpCode,
        call: impl Fn(&mut dyn Backend) -> Result<T>,
    ) -> Result<T> {
        if code == vcp::BRIGHTNESS {
            self.with_brightness_backend(id, call)
        } else {
            self.with_backend(id, call)
        }
    }

    /// Run a brightness call. A monitor with a software brightness backend
    /// (a silent screen or a `software_brightness` quirk) uses software even
    /// when its other controls stay on DDC/CI.
    fn with_brightness_backend<T>(
        &mut self,
        id: &MonitorId,
        call: impl Fn(&mut dyn Backend) -> Result<T>,
    ) -> Result<T> {
        if let Some(backend) = self.software.get_mut(id) {
            return call_with_retry(backend, call);
        }
        if let Some(name) = self.software_brightness.get(id).cloned() {
            let backend = self.new_software_backend(id, &name);
            self.software.insert(id.clone(), backend);
            if let Some(backend) = self.software.get_mut(id) {
                return call_with_retry(backend, call);
            }
        }
        self.with_backend(id, call)
    }

    /// Run `call` on the backend that controls monitor `id`, retrying once when
    /// the monitor doesn't answer.
    fn with_backend<T>(
        &mut self,
        id: &MonitorId,
        call: impl Fn(&mut dyn Backend) -> Result<T>,
    ) -> Result<T> {
        let owner = self.owners.get(id).copied();
        match owner {
            Some(Owner::Base(index)) => {
                let backend = self
                    .backends
                    .get_mut(index)
                    .map(|backend| &mut **backend)
                    .ok_or_else(|| Error::NotFound(id.clone()))?;
                call_with_retry(backend, call)
            }
            Some(Owner::Software) => {
                let backend = self
                    .software
                    .get_mut(id)
                    .ok_or_else(|| Error::NotFound(id.clone()))?;
                call_with_retry(backend, call)
            }
            None => Err(Error::NotFound(id.clone())),
        }
    }

    /// Send the event matching a result to the UI.
    fn report(&mut self, id: MonitorId, code: VcpCode, result: Result<VcpValue>) {
        self.remember_brightness(&id, code, &result);
        self.emit(value_event(id, code, result));
    }

    /// Keep a brightness the monitor just reported, so a later Windows event
    /// with the same value isn't taken for an outside change.
    fn remember_brightness(&mut self, id: &MonitorId, code: VcpCode, result: &Result<VcpValue>) {
        if let Ok(value) = result
            && code == vcp::BRIGHTNESS
        {
            self.brightness.insert(id.clone(), *value);
            self.own_echoes.record(id, value.current, Instant::now());
        }
    }

    /// Send an event to the UI. A closed channel only means the UI is already
    /// gone, which can happen while the app shuts down.
    fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }
}

/// The event for the outcome of a read or write.
fn value_event(id: MonitorId, code: VcpCode, result: Result<VcpValue>) -> Event {
    match result {
        Ok(value) => Event::Value { id, code, value },
        Err(error) => Event::Error { id, code, error },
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

/// The note shown on a monitor card: the connection explanation when hardware
/// control is limited, or the DDC/CI tip for a screen that doesn't answer at
/// all. DisplayLink screens show their connection note instead of the tip.
/// Laptop panels keep their own tip rather than the USB hub/dock wording.
fn card_note(connection: &ConnectionInfo, no_caps_answer: bool, laptop: bool) -> String {
    if connection.connection == Connection::DisplayLink {
        return connection
            .explanation
            .unwrap_or(
                "Connected through a DisplayLink dock, so hardware control isn't possible. Using software dimming.",
            )
            .to_owned();
    }
    if no_caps_answer {
        return if laptop {
            LAPTOP_DDC_TIP.to_owned()
        } else {
            DDC_TIP.to_owned()
        };
    }
    connection.explanation.unwrap_or("").to_owned()
}

/// Read the card controls the monitor's effective capabilities list. A failed
/// read is left out, which hides that control instead of showing a wrong value.
fn read_card_values(
    backend: &mut dyn Backend,
    id: &MonitorId,
    caps: &Capabilities,
    max_overrides: &BTreeMap<VcpCode, u16>,
    picture_codes: &[VcpCode],
) -> BTreeMap<VcpCode, VcpValue> {
    CARD_CODES
        .iter()
        .copied()
        .chain(picture_codes.iter().copied())
        .filter(|code| caps.supports(*code))
        .filter_map(|code| {
            call_with_retry(backend, |b| b.get_vcp(id, code))
                .ok()
                .map(|mut value| {
                    if let Some(&max) = max_overrides.get(&code) {
                        value.max = max;
                    }
                    (code, value)
                })
        })
        .collect()
}

/// What woke the worker thread.
enum Wakeup {
    Command(Command),
    /// A queued write is due now.
    WriteDue,
    /// It is time to check backends for external brightness changes.
    ExternalPoll,
    /// Every command sender is gone: the UI has shut down.
    Disconnected,
}

/// Collects writes so that each control gets at most one per interval, always
/// the newest value, and remembers which ones still have to be read back.
#[derive(Debug)]
struct WriteQueue {
    interval: Duration,
    slots: BTreeMap<WriteKey, WriteSlot>,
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
    fn push(&mut self, key: WriteKey, write: PendingWrite) {
        let slot = self.slots.entry(key).or_insert(WriteSlot {
            pending: None,
            not_before: Instant::now(),
            check: None,
        });
        slot.pending = Some(write);
        // Only the newest value is worth reading back.
        slot.check = None;
    }

    /// Start the pause before the next write of this control now.
    fn pause(&mut self, key: &WriteKey) {
        if let Some(slot) = self.slots.get_mut(key) {
            slot.not_before = Instant::now() + self.interval;
        }
    }

    /// Read a control back once `check` is due, unless a newer write comes.
    fn check_later(&mut self, key: WriteKey, check: ReadBack) {
        if let Some(slot) = self.slots.get_mut(&key)
            && slot.pending.is_none()
        {
            slot.check = Some(check);
        }
    }

    /// Remove and return the read-backs whose waiting time is over.
    fn take_due_checks(&mut self) -> Vec<(WriteKey, ReadBack)> {
        let now = Instant::now();
        self.take_checks(|check| check.due <= now)
    }

    /// Remove and return every waiting read-back.
    fn take_all_checks(&mut self) -> Vec<(WriteKey, ReadBack)> {
        self.take_checks(|_| true)
    }

    fn take_checks(&mut self, wanted: impl Fn(&ReadBack) -> bool) -> Vec<(WriteKey, ReadBack)> {
        self.slots
            .iter_mut()
            .filter_map(|(key, slot)| {
                let check = slot.check.take_if(|check| wanted(check))?;
                Some((key.clone(), check))
            })
            .collect()
    }

    /// Whether a value for this control still has to be written or read back.
    fn is_busy(&self, key: &WriteKey) -> bool {
        self.slots
            .get(key)
            .is_some_and(|slot| slot.pending.is_some() || slot.check.is_some())
    }

    /// Remove and return every queued write whose waiting time is over.
    fn take_due(&mut self) -> Vec<(WriteKey, PendingWrite)> {
        self.take(true)
    }

    /// Remove and return every queued write.
    fn take_all(&mut self) -> Vec<(WriteKey, PendingWrite)> {
        self.take(false)
    }

    /// Remove and return the queued writes: only the due ones when `only_due`
    /// is set, else all of them. A taken slot may not be written to again
    /// before one interval has passed.
    fn take(&mut self, only_due: bool) -> Vec<(WriteKey, PendingWrite)> {
        let mut taken = Vec::new();
        for (key, slot) in &mut self.slots {
            let due = !only_due || slot.not_before <= Instant::now();
            if let Some(write) = slot.pending.filter(|_| due) {
                slot.pending = None;
                // The pause also follows a failed write, so a monitor that
                // doesn't answer isn't flooded with retries.
                slot.not_before = Instant::now() + self.interval;
                taken.push((key.clone(), write));
            }
        }
        taken
    }

    /// When the next queued write or read-back is due, if there is one.
    fn next_deadline(&self) -> Option<Instant> {
        self.slots
            .values()
            .filter_map(|slot| match slot.pending {
                Some(_) => Some(slot.not_before),
                None => slot.check.map(|check| check.due),
            })
            .min()
    }
}

/// The write state of one control.
#[derive(Debug, Clone, Copy)]
struct WriteSlot {
    /// The newest value not written yet, if any.
    pending: Option<PendingWrite>,
    /// The earliest time the next write may start.
    not_before: Instant,
    /// The last written value, while it still has to be read back.
    check: Option<ReadBack>,
}

/// A written value that still has to be read back.
#[derive(Debug, Clone, Copy)]
struct ReadBack {
    write: PendingWrite,
    due: Instant,
    /// How often to ask again if the monitor shows another value.
    reads_left: u8,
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
    /// The SDR content level of an HDR screen, set through Windows.
    Sdr,
}

#[cfg(test)]
mod tests {
    use std::error::Error as StdError;
    use std::sync::MutexGuard;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, mpsc};
    use std::thread;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::monitors::fake::{FakeBackend, FakeMonitor};
    use crate::monitors::hdr::{DisplayHdr, FakeHdr};
    use crate::monitors::{BackendKind, vcp};

    /// Fail instead of hanging when the worker doesn't answer.
    const TIMEOUT: Duration = Duration::from_secs(5);
    /// Long enough that a test can see whether a write waited for it.
    const LONG_INTERVAL: Duration = Duration::from_secs(1);

    type TestResult<T = ()> = std::result::Result<T, Box<dyn StdError + Send + Sync>>;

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

        fn watches_brightness(&self) -> bool {
            true
        }

        fn take_external_brightness(&mut self) -> Vec<BrightnessChange> {
            match self.0.lock() {
                Ok(mut fake) => fake.take_external_brightness(),
                Err(_) => Vec::new(),
            }
        }
    }

    /// A fake USB HID backend that reports [`BackendKind::Usb`] and counts how
    /// often it was enumerated.
    struct UsbFake {
        fake: SharedFake,
        enumerations: Arc<AtomicUsize>,
    }

    impl Backend for UsbFake {
        fn kind(&self) -> BackendKind {
            BackendKind::Usb
        }

        fn enumerate(&mut self) -> Result<Vec<MonitorInfo>> {
            self.enumerations.fetch_add(1, Ordering::SeqCst);
            self.fake.enumerate()
        }

        fn capabilities(&mut self, id: &MonitorId) -> Result<Option<String>> {
            self.fake.capabilities(id)
        }

        fn get_vcp(&mut self, id: &MonitorId, code: VcpCode) -> Result<VcpValue> {
            self.fake.get_vcp(id, code)
        }

        fn set_vcp(&mut self, id: &MonitorId, code: VcpCode, value: u16) -> Result<()> {
            self.fake.set_vcp(id, code, value)
        }
    }

    /// A fake USB monitor: brightness only, no capabilities string.
    fn usb_monitor() -> FakeMonitor {
        let mut monitor = FakeMonitor::laptop_panel();
        monitor.info = MonitorInfo {
            id: MonitorId(r"USB\VID_05AC&PID_1114\FAKE".into()),
            name: "Apple Studio Display".into(),
            kind: BackendKind::Usb,
            silent: false,
        };
        monitor.values.insert(vcp::BRIGHTNESS, brightness(30));
        monitor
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

    /// Brightness on every simulated monitor, which all go up to 100.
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

    fn msi_value_maps() -> BTreeMap<VcpCode, BTreeMap<u16, String>> {
        BTreeMap::from([
            (
                vcp::COLOR_PRESET,
                BTreeMap::from([
                    (0x04, "Warm".to_owned()),
                    (0x05, "Normal".to_owned()),
                    (0x08, "Cool".to_owned()),
                    (0x0B, "Custom".to_owned()),
                ]),
            ),
            (
                vcp::INPUT_SOURCE,
                BTreeMap::from([(0x01, "VGA".to_owned()), (0x11, "HDMI".to_owned())]),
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
            value_maps: msi_value_maps(),
            picture_controls: Vec::new(),
            note: String::new(),
            connection: ConnectionInfo::direct(),
            quirk: quirks::lookup(Some(EdidId::new("CND", 0x60D2)), "MSI PRO MP251").cloned(),
            probe: None,
            software_brightness: false,
            hdr: Default::default(),
        }
    }

    fn laptop_state() -> MonitorState {
        MonitorState {
            info: laptop(),
            brightness: Some(brightness(80)),
            caps_text: None,
            caps: None,
            values: BTreeMap::new(),
            value_maps: BTreeMap::new(),
            picture_controls: Vec::new(),
            note: String::new(),
            connection: ConnectionInfo::direct(),
            quirk: None,
            probe: None,
            software_brightness: false,
            hdr: Default::default(),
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

    /// One refresh's monitor list plus every new probe result it saved.
    struct RefreshOutcome {
        monitors: Vec<MonitorState>,
        probes: Vec<(String, ProbeResult)>,
    }

    /// Ask for a refresh and collect the monitor list and any probe events.
    fn refresh_collect(handle: &WorkerHandle) -> TestResult<RefreshOutcome> {
        handle
            .send(Command::Refresh)
            .map_err(|error| error.to_string())?;
        collect_monitors(handle)
    }

    /// Collect events until the next monitor list.
    fn collect_monitors(handle: &WorkerHandle) -> TestResult<RefreshOutcome> {
        let mut probes = Vec::new();
        loop {
            match next_event(handle).map_err(std::io::Error::other)? {
                Event::Probe { key, result } => probes.push((key, result)),
                Event::Monitors(monitors) => {
                    return Ok(RefreshOutcome { monitors, probes });
                }
                other => {
                    return Err(std::io::Error::other(format!(
                        "expected a monitor list, got {other:?}"
                    ))
                    .into());
                }
            }
        }
    }

    /// A worker using the app's monitor features, built-in quirks and direct
    /// connections, with the in-memory software backend.
    fn configured_options() -> WorkerOptions {
        let config = Config::default();
        let mut options = WorkerOptions::from_config(&config, true);
        options.quirk_db = QuirkDb::builtin();
        options.detect_connection = Box::new(|_| ConnectionInfo::direct());
        options
    }

    /// The value a simulated fixture monitor reports for a code.
    fn fixture_value(parsed: &Capabilities, code: VcpCode) -> VcpValue {
        match code {
            vcp::BRIGHTNESS | vcp::CONTRAST | vcp::RED_GAIN | vcp::GREEN_GAIN | vcp::BLUE_GAIN => {
                VcpValue {
                    current: 50,
                    max: 100,
                }
            }
            vcp::COLOR_PRESET => VcpValue {
                current: 0x05,
                max: 0x0B,
            },
            vcp::INPUT_SOURCE => {
                let allowed = parsed.allowed_values(code).unwrap_or(&[]);
                match (allowed.first().copied(), allowed.iter().copied().max()) {
                    (Some(current), Some(max)) => VcpValue { current, max },
                    _ => VcpValue {
                        current: 0x11,
                        max: 0x11,
                    },
                }
            }
            vcp::POWER_MODE => VcpValue {
                current: 0x01,
                max: 0x05,
            },
            vcp::DISPLAY_MODE => VcpValue {
                current: 0x01,
                max: 0x0F,
            },
            _ => VcpValue { current: 1, max: 1 },
        }
    }

    /// A fake monitor that answers every code its capabilities string lists.
    fn fixture_monitor(id: &str, name: &str, caps_text: &str) -> TestResult<FakeMonitor> {
        let parsed = caps::parse(caps_text).map_err(|error| error.to_string())?;
        let values = parsed
            .vcp
            .keys()
            .copied()
            .map(|code| (code, fixture_value(&parsed, code)))
            .collect();
        Ok(FakeMonitor {
            info: MonitorInfo {
                id: MonitorId(id.into()),
                name: name.into(),
                kind: BackendKind::Fake,
                silent: false,
            },
            caps: Some(caps_text.to_owned()),
            values,
            lying: std::collections::BTreeSet::new(),
            gains_switch_preset: false,
            self_change: None,
        })
    }

    /// A fake screen that reports no capabilities and answers nothing.
    fn silent_monitor(id: &str, name: &str) -> FakeMonitor {
        FakeMonitor {
            info: MonitorInfo {
                id: MonitorId(id.into()),
                name: name.into(),
                kind: BackendKind::Fake,
                silent: false,
            },
            caps: None,
            values: std::collections::HashMap::new(),
            lying: std::collections::BTreeSet::new(),
            gains_switch_preset: false,
            self_change: None,
        }
    }

    /// A fake screen that reports no capabilities and answers nothing.
    fn no_ddc_monitor() -> FakeMonitor {
        silent_monitor(r"DISPLAY\NODDC1\FAKE", "No DDC screen")
    }

    fn shared_fake(fake: FakeBackend) -> SharedFake {
        SharedFake(Arc::new(Mutex::new(fake)))
    }

    #[test]
    fn refresh_lists_every_monitor_with_its_brightness() -> TestResult {
        let (handle, _fake) = spawn_user_setup(DEFAULT_WRITE_INTERVAL);

        handle.send(Command::Refresh)?;

        let Event::Monitors(monitors) = next_event(&handle)? else {
            return Err("expected the monitor list".into());
        };
        let listed = monitors
            .iter()
            .map(|state| {
                (
                    state.info.id.clone(),
                    state.info.name.clone(),
                    state.brightness,
                )
            })
            .collect::<Vec<_>>();
        let picture = FakeMonitor::picture_monitor().info;
        let usb = FakeMonitor::usb_monitor().info;
        assert_eq!(
            listed,
            vec![
                (msi_id(), "MSI PRO MP251".to_owned(), Some(brightness(50))),
                (laptop().id, laptop().name, Some(brightness(80))),
                (picture.id, picture.name, Some(brightness(65))),
                (usb.id, usb.name, Some(brightness(60))),
            ]
        );
        Ok(())
    }

    #[test]
    fn an_external_brightness_change_is_reported_without_a_write() -> TestResult {
        let (handle, fake) = spawn_user_setup(DEFAULT_WRITE_INTERVAL);
        refresh(&handle)?;
        let laptop_id = laptop().id;
        fake.lock()?.change_brightness_externally(&laptop_id, 35)?;

        match next_event(&handle)? {
            Event::ExternalBrightness { id, value } => {
                assert_eq!(id, laptop_id);
                assert_eq!(value, brightness(35));
            }
            other => {
                return Err(format!("expected an external brightness event, got {other:?}").into());
            }
        }
        assert!(
            fake.lock()?.writes.is_empty(),
            "an external change must not be written back"
        );
        Ok(())
    }

    #[test]
    fn an_echo_of_lumenixs_own_write_is_not_reported_back() -> TestResult {
        let (handle, fake) = spawn_user_setup(DEFAULT_WRITE_INTERVAL);
        refresh(&handle)?;
        let laptop_id = laptop().id;

        handle.send(Command::SetBrightness {
            id: laptop_id.clone(),
            value: 30,
        })?;
        assert_eq!(
            next_value(&handle)?,
            (laptop_id.clone(), vcp::BRIGHTNESS, brightness(30))
        );
        // The WMI event for our own write reports the same value, followed by
        // a real change made in Windows.
        fake.lock()?.change_brightness_externally(&laptop_id, 30)?;
        fake.lock()?.change_brightness_externally(&laptop_id, 31)?;

        match next_event(&handle)? {
            Event::ExternalBrightness { id, value } => {
                assert_eq!(id, laptop_id);
                assert_eq!(value, brightness(31));
            }
            other => {
                return Err(format!("expected the real external change, got {other:?}").into());
            }
        }
        assert_eq!(fake.lock()?.writes, vec![(laptop_id, vcp::BRIGHTNESS, 30)]);
        Ok(())
    }

    #[test]
    fn a_stale_echo_from_an_earlier_write_is_not_reported_after_a_newer_write() -> TestResult {
        let (handle, fake) = spawn_user_setup(DEFAULT_WRITE_INTERVAL);
        refresh(&handle)?;
        let laptop_id = laptop().id;

        handle.send(Command::SetBrightness {
            id: laptop_id.clone(),
            value: 30,
        })?;
        assert_eq!(
            next_value(&handle)?,
            (laptop_id.clone(), vcp::BRIGHTNESS, brightness(30))
        );
        handle.send(Command::SetBrightness {
            id: laptop_id.clone(),
            value: 35,
        })?;
        assert_eq!(
            next_value(&handle)?,
            (laptop_id.clone(), vcp::BRIGHTNESS, brightness(35))
        );

        // Windows delivers the echo of the earlier 30 after the newer write,
        // followed by a real external change to 40.
        {
            let mut fake = fake.lock()?;
            fake.change_brightness_externally(&laptop_id, 30)?;
            fake.change_brightness_externally(&laptop_id, 40)?;
        }
        match next_event(&handle)? {
            Event::ExternalBrightness { id, value } => {
                assert_eq!(id, laptop_id);
                assert_eq!(value, brightness(40));
            }
            other => {
                return Err(
                    format!("expected only the real external change, got {other:?}").into(),
                );
            }
        }
        Ok(())
    }

    #[test]
    fn a_real_external_change_after_the_echo_window_is_followed() -> TestResult {
        let (handle, fake) = spawn_user_setup(DEFAULT_WRITE_INTERVAL);
        refresh(&handle)?;
        let laptop_id = laptop().id;

        handle.send(Command::SetBrightness {
            id: laptop_id.clone(),
            value: 30,
        })?;
        assert_eq!(
            next_value(&handle)?,
            (laptop_id.clone(), vcp::BRIGHTNESS, brightness(30))
        );

        thread::sleep(BRIGHTNESS_ECHO_WINDOW + Duration::from_millis(100));
        fake.lock()?.change_brightness_externally(&laptop_id, 45)?;
        match next_event(&handle)? {
            Event::ExternalBrightness { id, value } => {
                assert_eq!(id, laptop_id);
                assert_eq!(value, brightness(45));
            }
            other => {
                return Err(format!("expected the external change, got {other:?}").into());
            }
        }
        Ok(())
    }

    #[test]
    fn echo_history_ignores_older_writes_but_not_the_latest_or_expired_values() {
        let id = msi_id();
        let base = Instant::now();
        let mut echoes = BrightnessEchoes::default();
        echoes.record(&id, 30, base);
        echoes.record(&id, 40, base);

        assert!(echoes.is_echo(&id, 30, base + Duration::from_millis(500)));

        let after_window = base + BRIGHTNESS_ECHO_WINDOW + Duration::from_millis(1);
        assert!(!echoes.is_echo(&id, 40, after_window));
    }

    #[test]
    fn refresh_brightness_rereads_every_screen_without_writing() -> TestResult {
        let (handle, fake) = spawn_user_setup(DEFAULT_WRITE_INTERVAL);
        refresh(&handle)?;
        let laptop_id = laptop().id;
        let msi_id = msi_id();
        {
            let mut fake = fake.lock()?;
            fake.set_brightness(&laptop_id, 25)?;
            fake.set_brightness(&msi_id, 65)?;
            fake.writes.clear();
        }

        handle.send(Command::RefreshBrightness)?;
        let mut changes = Vec::new();
        while changes.len() < 2 {
            match next_event(&handle)? {
                Event::ExternalBrightness { id, value } => changes.push((id, value)),
                Event::Monitors(_) => {}
                other => {
                    return Err(format!("expected a brightness refresh, got {other:?}").into());
                }
            }
        }
        changes.sort_by(|a, b| a.0.cmp(&b.0));
        let mut expected = vec![
            (laptop_id.clone(), brightness(25)),
            (msi_id.clone(), brightness(65)),
        ];
        expected.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(changes, expected);
        assert!(
            fake.lock()?.writes.is_empty(),
            "re-reading brightness must not write to any screen"
        );
        Ok(())
    }

    #[test]
    fn fake_mode_shows_external_hdr_hides_laptop_and_shows_usb_card() -> TestResult {
        let fake = shared_fake(FakeBackend::user_setup());
        let handle = Worker::spawn_configured(vec![Box::new(fake)], configured_options());
        let outcome = refresh_collect(&handle)?;

        let laptop_screen = outcome
            .monitors
            .iter()
            .find(|state| state.info.id == laptop().id)
            .ok_or("the fake laptop is missing")?;
        assert_eq!(laptop_screen.hdr, HdrState::default());
        let laptop_card = crate::controls::card(laptop_screen);
        assert!(!laptop_card.hdr_section_visible());
        assert!(!laptop_card.hdr_slider_visible());
        assert!(!laptop_card.hdr_settings_link_visible());
        assert!(!laptop_card.hub_links);

        let external = outcome
            .monitors
            .iter()
            .find(|state| state.info.id == msi_id())
            .ok_or("the fake external screen is missing")?;
        assert_eq!(
            external.hdr,
            HdrState {
                supported: true,
                enabled: true,
                sdr_level: Some(50),
                writable: true,
            }
        );
        assert!(crate::controls::card(external).hdr_slider_visible());

        let usb = outcome
            .monitors
            .iter()
            .find(|state| state.info.id == FakeMonitor::usb_monitor().info.id)
            .ok_or("the fake USB monitor is missing")?;
        assert_eq!(usb.info.name, "Apple Studio Display (fake)");
        assert_eq!(usb.info.kind, BackendKind::Usb);
        assert_eq!(usb.brightness, Some(brightness(60)));
        assert!(usb.caps.is_none());
        assert_eq!(usb.note, USB_NOTE);
        let card = crate::controls::card(usb);
        assert_eq!(card.badge, "USB");
        assert_eq!(card.note, "USB monitor");
        assert_eq!(card.brightness, Some(brightness(60)));
        assert!(card.contrast.is_none());
        assert!(card.presets.is_empty());

        handle.send(Command::SetSdrLevel {
            id: msi_id(),
            level: 30,
        })?;
        assert_eq!(
            next_event(&handle)?,
            Event::HdrState {
                id: msi_id(),
                state: HdrState {
                    sdr_level: Some(30),
                    ..external.hdr
                },
            }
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
    fn several_scroll_notches_coalesce_into_one_final_brightness_write() -> TestResult {
        let (handle, fake) = spawn_user_setup(DEFAULT_WRITE_INTERVAL);

        // Keep the backend locked until every notch is queued, as happens
        // when a slow DDC write is in flight while the wheel keeps turning.
        let held = fake.lock()?;
        handle.send(Command::Refresh)?;
        for value in [55u16, 60, 65] {
            handle.send(Command::SetBrightness {
                id: msi_id(),
                value,
            })?;
        }
        drop(held);

        assert_eq!(
            next_value(&handle)?,
            (msi_id(), vcp::BRIGHTNESS, brightness(65))
        );
        assert_eq!(
            fake.lock()?.writes,
            vec![(msi_id(), vcp::BRIGHTNESS, 65)],
            "only the newest notch may reach the monitor"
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
    fn a_slow_monitor_never_sends_an_old_value_after_a_drag() -> TestResult {
        for code in [vcp::BRIGHTNESS, vcp::CONTRAST, vcp::RED_GAIN] {
            let (handle, fake) = spawn_user_setup(DEFAULT_WRITE_INTERVAL);
            refresh(&handle)?;
            // Slow, and still answers with the old value right after a write.
            fake.lock()?.late_replies(2);
            fake.lock()?.slow_replies(Duration::from_millis(20));

            for value in 1..=30 {
                handle.send(Command::SetVcp {
                    id: msi_id(),
                    code,
                    value,
                })?;
                std::thread::sleep(Duration::from_millis(5));
            }

            assert!(handle.is_write_waiting(&msi_id(), code));
            let (_, _, value) = next_value(&handle)?;
            assert_eq!(value.current, 30, "{code} reported an old value");
            assert!(!handle.is_write_waiting(&msi_id(), code));
        }
        Ok(())
    }

    #[test]
    fn a_value_the_monitor_changes_is_accepted_after_settling() -> TestResult {
        let (handle, fake) = spawn_user_setup(DEFAULT_WRITE_INTERVAL);
        refresh(&handle)?;
        // Takes no value at all, however often it is sent.
        fake.lock()?.drop_writes(100);
        let before = fake.lock()?.get_brightness(&msi_id())?;

        handle.send(Command::SetBrightness {
            id: msi_id(),
            value: 10,
        })?;

        assert_eq!(next_value(&handle)?, (msi_id(), vcp::BRIGHTNESS, before));
        assert!(!handle.is_write_waiting(&msi_id(), vcp::BRIGHTNESS));
        Ok(())
    }

    #[test]
    fn a_dropped_write_is_sent_once_more() -> TestResult {
        let (handle, fake) = spawn_user_setup(DEFAULT_WRITE_INTERVAL);
        refresh(&handle)?;
        fake.lock()?.drop_writes(1);

        handle.send(Command::SetVcp {
            id: msi_id(),
            code: vcp::CONTRAST,
            value: 61,
        })?;

        let (_, _, value) = next_value(&handle)?;
        assert_eq!(value.current, 61);
        Ok(())
    }

    #[test]
    fn input_and_power_are_never_sent_twice() -> TestResult {
        for (code, value) in [(vcp::INPUT_SOURCE, 0x01), (vcp::POWER_MODE, 0x05)] {
            let (handle, fake) = spawn_user_setup(DEFAULT_WRITE_INTERVAL);
            refresh(&handle)?;
            // The first write is lost; a second one would get through.
            fake.lock()?.drop_writes(1);
            handle.send(Command::SetVcp {
                id: msi_id(),
                code,
                value,
            })?;
            next_value(&handle)?;
            assert!(fake.lock()?.writes.is_empty(), "{code} was sent again");
        }
        Ok(())
    }

    #[test]
    fn a_failed_write_is_no_longer_waiting() -> TestResult {
        let (handle, fake) = spawn_user_setup(DEFAULT_WRITE_INTERVAL);
        refresh(&handle)?;
        fake.lock()?.fail_next(2);
        handle.send(Command::SetVcp {
            id: msi_id(),
            code: vcp::CONTRAST,
            value: 10,
        })?;
        next_error(&handle)?;
        assert!(!handle.is_write_waiting(&msi_id(), vcp::CONTRAST));
        Ok(())
    }

    #[test]
    fn a_burst_of_sdr_levels_writes_only_the_last_one() -> TestResult {
        let fake = shared_fake(FakeBackend::new(vec![FakeMonitor::msi_mp251()]));
        let id = msi_id();
        let mut display = hdr_display(true, true, Some(3500));
        display.monitor_path = id.0.clone();
        let fake_hdr = FakeHdr::with_displays(vec![display]);
        let mut options = configured_options();
        options.hdr = Hdr::with_platform(fake_hdr.clone());
        let handle = Worker::spawn_configured(vec![Box::new(fake.clone())], options);
        refresh_collect(&handle)?;
        let before = fake_hdr.writes().len();

        // Hold the worker in a slow call while the slider moves.
        let held = fake.lock()?;
        handle.send(Command::GetVcp {
            id: id.clone(),
            code: vcp::BRIGHTNESS,
        })?;
        for level in 1..=60 {
            handle.send(Command::SetSdrLevel {
                id: id.clone(),
                level,
            })?;
        }
        drop(held);

        loop {
            if let Event::HdrState { state, .. } = next_event(&handle)? {
                assert_eq!(state.sdr_level, Some(60));
                break;
            }
        }
        assert!(!handle.is_sdr_write_waiting(&id));
        assert_eq!(fake_hdr.writes().len(), before + 1);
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
        let Event::Monitors(monitors) = next_event(&handle)? else {
            return Err("expected the monitor list".into());
        };
        assert_eq!(
            monitors
                .iter()
                .map(|state| state.info.id.clone())
                .collect::<Vec<_>>(),
            vec![
                laptop().id,
                FakeMonitor::picture_monitor().info.id,
                FakeMonitor::usb_monitor().info.id
            ]
        );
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

        let mut probe = None;
        let states = loop {
            match next_event(&handle)? {
                Event::Probe { key, result } => probe = Some((key, result)),
                Event::Monitors(states) => break states,
                other => {
                    return Err(
                        format!("expected a probe result or monitor list, got {other:?}").into(),
                    );
                }
            }
        };
        let (key, result) = probe.ok_or("the probe should report its cached result")?;
        assert_eq!(key, "CND60D2");
        assert!(result.supports(vcp::BRIGHTNESS));
        assert!(result.supports(vcp::CONTRAST));
        let state = states
            .iter()
            .find(|state| state.info.id == id)
            .ok_or("the MSI monitor is missing after the probe")?;
        assert_eq!(
            state.caps_text.as_deref(),
            Some(crate::monitors::fake::MSI_MP251_CAPS)
        );
        assert_eq!(state.probe.as_ref(), Some(&result));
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

    #[test]
    fn cards_for_each_brand_fixture_show_the_controls_it_really_supports() -> TestResult {
        let fixtures: [(&str, &str, &str); 7] = [
            (
                "MSI PRO MP251",
                include_str!("../tests/fixtures/caps/msi-mp251.txt"),
                r"DISPLAY\CND60D2\TEST",
            ),
            (
                "AOC 24G2",
                include_str!("../tests/fixtures/caps/aoc-24g2.txt"),
                r"DISPLAY\TST0001\TEST",
            ),
            (
                "ASUS ProArt PA278QV",
                include_str!("../tests/fixtures/caps/asus-proart-pa278qv.txt"),
                r"DISPLAY\TST0002\TEST",
            ),
            (
                "BenQ GW2780",
                include_str!("../tests/fixtures/caps/benq-gw2780.txt"),
                r"DISPLAY\TST0003\TEST",
            ),
            (
                "Dell U2723QE",
                include_str!("../tests/fixtures/caps/dell-u2723qe.txt"),
                r"DISPLAY\TST0004\TEST",
            ),
            (
                "LG 27GP850",
                include_str!("../tests/fixtures/caps/lg-27gp850.txt"),
                r"DISPLAY\TST0005\TEST",
            ),
            (
                "Samsung Odyssey G7",
                include_str!("../tests/fixtures/caps/samsung-odyssey-g7.txt"),
                r"DISPLAY\TST0006\TEST",
            ),
        ];

        for (name, caps_text, id) in fixtures {
            let parsed = caps::parse(caps_text).map_err(|error| error.to_string())?;
            let monitor = fixture_monitor(id, name, caps_text)?;
            let fake = shared_fake(FakeBackend::new(vec![monitor]));
            let handle = Worker::spawn_configured(vec![Box::new(fake)], configured_options());
            let outcome = refresh_collect(&handle)?;
            assert_eq!(outcome.probes.len(), 1, "{name} should be probed once");
            let state = outcome
                .monitors
                .first()
                .ok_or("the fixture monitor is missing")?;
            assert_eq!(state.info.name, name);
            assert_eq!(state.info.kind, BackendKind::Fake);

            let card = crate::controls::card(state);
            assert_eq!(card.name, name);
            assert_eq!(card.brightness, Some(brightness(50)));
            assert_eq!(
                card.contrast,
                parsed.supports(vcp::CONTRAST).then_some(brightness(50)),
                "{name}: wrong contrast control"
            );
            let expected_presets = parsed.allowed_values(vcp::COLOR_PRESET).unwrap_or(&[]);
            assert_eq!(
                card.presets
                    .iter()
                    .map(|preset| preset.value)
                    .collect::<Vec<_>>(),
                expected_presets,
                "{name}: wrong preset values"
            );
            let has_gains = parsed.supports(vcp::RED_GAIN)
                && parsed.supports(vcp::GREEN_GAIN)
                && parsed.supports(vcp::BLUE_GAIN);
            assert_eq!(
                card.gains.is_some(),
                has_gains,
                "{name}: wrong RGB gain controls"
            );
            let expected_inputs = crate::monitors::inputs::inputs(Some(&parsed));
            assert_eq!(
                card.inputs
                    .iter()
                    .map(|input| input.value)
                    .collect::<Vec<_>>(),
                expected_inputs,
                "{name}: wrong input controls"
            );
            if name == "MSI PRO MP251" {
                assert_eq!(
                    card.inputs
                        .iter()
                        .map(|input| input.name.as_str())
                        .collect::<Vec<_>>(),
                    ["VGA", "HDMI"],
                    "the MSI quirk names its inputs"
                );
            }
            assert!(card.can_power_off, "{name}: expected the DPM off control");
            assert_eq!(card.note, "");
            assert!(
                !state
                    .caps
                    .as_ref()
                    .is_some_and(|caps| caps.supports(vcp::FACTORY_RESET)),
                "{name}: factory reset must never be a card control"
            );
        }
        Ok(())
    }

    #[test]
    fn a_lying_control_is_hidden_after_the_probe() -> TestResult {
        let id = msi_id();
        let mut fake = FakeBackend::new(vec![FakeMonitor::msi_mp251()]);
        fake.lie_about(&id, vcp::CONTRAST)?;
        let fake = shared_fake(fake);
        let handle = Worker::spawn_configured(vec![Box::new(fake)], configured_options());
        let outcome = refresh_collect(&handle)?;
        assert_eq!(outcome.probes.len(), 1);

        let state = outcome
            .monitors
            .first()
            .ok_or("the MSI monitor is missing")?;
        assert!(
            !state
                .caps
                .as_ref()
                .is_some_and(|caps| caps.supports(vcp::CONTRAST)),
            "the lying contrast control should be removed from the effective caps"
        );
        let card = crate::controls::card(state);
        assert_eq!(card.contrast, None);
        assert_eq!(card.brightness, Some(brightness(50)));
        assert!(card.gains.is_some());
        Ok(())
    }

    #[test]
    fn a_model_is_probed_only_once_for_two_monitors() -> TestResult {
        let mut first = FakeMonitor::msi_mp251();
        first.info.id = MonitorId(r"DISPLAY\CND60D2\ONE".into());
        let mut second = FakeMonitor::msi_mp251();
        second.info.id = MonitorId(r"DISPLAY\CND60D2\TWO".into());
        let fake = shared_fake(FakeBackend::new(vec![first, second]));
        let handle = Worker::spawn_configured(vec![Box::new(fake.clone())], configured_options());
        let outcome = refresh_collect(&handle)?;

        assert_eq!(outcome.monitors.len(), 2);
        assert_eq!(
            outcome.probes.len(),
            1,
            "the second monitor should use the cached probe result"
        );
        assert!(
            outcome
                .monitors
                .iter()
                .all(|state| state.info.kind == BackendKind::Fake)
        );
        assert_eq!(
            fake.lock()?.writes.len(),
            3,
            "only the first monitor's probe should write back its three controls"
        );
        Ok(())
    }

    #[test]
    fn quirks_hide_add_and_rename_controls_on_the_card() -> TestResult {
        let caps_text = include_str!("../tests/fixtures/caps/aoc-24g2.txt");
        let mut monitor = fixture_monitor(r"DISPLAY\TST00AA\TEST", "AOC 24G2", caps_text)?;
        monitor.values.insert(
            vcp::DISPLAY_MODE,
            VcpValue {
                current: 0x01,
                max: 0x0F,
            },
        );
        let fake = shared_fake(FakeBackend::new(vec![monitor]));
        let mut options = configured_options();
        options.quirk_db = QuirkDb::new(vec![Quirk {
            model: Some("AOC 24G2".into()),
            display_name: Some("Friendly AOC".into()),
            hide_codes: vec![vcp::CONTRAST],
            add_codes: vec![vcp::DISPLAY_MODE],
            value_maps: BTreeMap::from([
                (
                    vcp::COLOR_PRESET,
                    BTreeMap::from([(0x04, "Warm custom".to_owned())]),
                ),
                (
                    vcp::INPUT_SOURCE,
                    BTreeMap::from([(0x01, "VGA port".to_owned())]),
                ),
            ]),
            ..Quirk::default()
        }]);
        let handle = Worker::spawn_configured(vec![Box::new(fake)], options);
        let outcome = refresh_collect(&handle)?;
        let state = outcome.monitors.first().ok_or("the monitor is missing")?;

        assert_eq!(state.info.name, "Friendly AOC");
        assert!(
            !state
                .caps
                .as_ref()
                .is_some_and(|caps| caps.supports(vcp::CONTRAST)),
            "the quirk hides contrast"
        );
        assert!(
            state
                .caps
                .as_ref()
                .is_some_and(|caps| caps.supports(vcp::DISPLAY_MODE)),
            "the quirk-added display mode is probed and added"
        );
        let card = crate::controls::card(state);
        assert_eq!(card.contrast, None);
        assert_eq!(
            card.presets
                .iter()
                .find(|preset| preset.value == 0x04)
                .map(|preset| preset.label.as_str()),
            Some("Warm custom")
        );
        assert_eq!(
            card.inputs.first().map(|input| input.name.as_str()),
            Some("VGA port")
        );
        Ok(())
    }

    #[test]
    fn a_screen_without_ddc_gets_software_brightness_and_the_tip() -> TestResult {
        let fake = shared_fake(FakeBackend::new(vec![no_ddc_monitor()]));
        let handle = Worker::spawn_configured(vec![Box::new(fake.clone())], configured_options());
        let outcome = refresh_collect(&handle)?;
        assert!(outcome.probes.is_empty(), "a silent screen is not probed");
        let state = outcome
            .monitors
            .first()
            .ok_or("the screen is missing")?
            .clone();
        let id = state.info.id.clone();

        assert_eq!(state.info.kind, BackendKind::Software);
        assert_eq!(state.brightness, Some(brightness(100)));
        assert!(state.caps.is_none());
        assert!(state.values.is_empty());
        assert_eq!(state.note, DDC_TIP);
        let card = crate::controls::card(&state);
        assert_eq!(card.badge, "Software");
        assert_eq!(card.note, DDC_TIP);
        assert!(card.hub_links);
        assert_eq!(card.brightness, Some(brightness(100)));
        assert_eq!(card.contrast, None);
        assert!(card.presets.is_empty());
        assert!(card.inputs.is_empty());
        assert!(!card.can_power_off);

        handle.send(Command::SetBrightness {
            id: id.clone(),
            value: 40,
        })?;
        assert_eq!(
            next_value(&handle)?,
            (id.clone(), vcp::BRIGHTNESS, brightness(40))
        );

        // Profiles, restore, linked/tray scroll and idle all follow state brightness.
        let profile = crate::profiles::capture("Dim", false, &outcome.monitors);
        assert_eq!(
            profile
                .monitors
                .get(&id.0)
                .and_then(|values| values.brightness),
            Some(100)
        );
        let mut config = Config::default();
        config.remember(&id, vcp::BRIGHTNESS, 35);
        let plan = crate::system_events::plan_restore(&config, &outcome.monitors, true);
        assert!(plan.writes.iter().any(|write| matches!(
            write,
            crate::system_events::RestoreWrite::Brightness { id: write_id, value: 35 }
                if *write_id == id
        )));
        let levels = crate::tray_scroll::target_monitors(
            crate::tray_scroll::ScrollTarget::All,
            &outcome.monitors,
            None,
        );
        assert_eq!(levels, vec![id.clone()]);

        // Software dimming off restores and hides the software backend; on brings it back.
        handle.send(Command::Configure {
            auto_detect: true,
            software_dimming: false,
            hdr_sdr_brightness: true,
            usb_monitors: true,
        })?;
        let off = collect_monitors(&handle)?;
        let off_state = off
            .monitors
            .first()
            .ok_or("the screen is missing after off")?;
        assert_eq!(off_state.info.kind, BackendKind::Fake);
        assert_eq!(off_state.brightness, None);
        assert!(off_state.caps.is_none());
        assert_eq!(off_state.note, DDC_TIP);
        assert_eq!(
            crate::controls::card(off_state).badge,
            BackendKind::Fake.badge()
        );

        handle.send(Command::Configure {
            auto_detect: true,
            software_dimming: true,
            hdr_sdr_brightness: true,
            usb_monitors: true,
        })?;
        let on = collect_monitors(&handle)?;
        let on_state = on
            .monitors
            .first()
            .ok_or("the screen is missing after on")?;
        assert_eq!(on_state.info.kind, BackendKind::Software);
        assert_eq!(on_state.brightness, Some(brightness(100)));
        assert_eq!(on_state.note, DDC_TIP);
        Ok(())
    }

    #[test]
    fn a_displaylink_screen_gets_software_dimming_and_the_connection_note() -> TestResult {
        let id = r"\\?\DISPLAY#DL1234#5&1&0&UID4352#{e6f07b5f}".to_owned();
        let hints = connection::ConnectionHints {
            adapter_name: "DisplayLink USB Device".into(),
            adapter_path: r"USB\VID_17E9&PID_4301".into(),
            device_path: id.clone(),
            topology: String::new(),
            output_technology: connection::OutputTechnology::Hdmi,
        };
        let connection_info = connection::describe(&hints);
        let expected_note = connection_info
            .explanation
            .ok_or("a DisplayLink connection should have a note")?
            .to_owned();
        let monitor = fixture_monitor(&id, "Dock screen", crate::monitors::fake::MSI_MP251_CAPS)?;
        let fake = shared_fake(FakeBackend::new(vec![monitor]));
        let mut options = configured_options();
        options.detect_connection = Box::new(move |_| connection_info.clone());
        let handle = Worker::spawn_configured(vec![Box::new(fake)], options);
        let outcome = refresh_collect(&handle)?;
        let state = outcome.monitors.first().ok_or("the screen is missing")?;

        assert_eq!(state.info.kind, BackendKind::Software);
        assert_eq!(state.brightness, Some(brightness(100)));
        assert!(state.caps.is_none());
        assert_eq!(state.note, expected_note);
        assert_ne!(state.note, DDC_TIP);
        assert_eq!(state.connection.label, "DisplayLink dock");
        assert!(state.software_brightness);
        let card = crate::controls::card(state);
        assert_eq!(card.badge, "Software");
        assert_eq!(card.note, expected_note);
        assert!(card.note.contains("DisplayLink dock"));
        assert!(card.note.contains("hardware control isn't possible"));
        assert!(card.hub_links);

        handle.send(Command::Configure {
            auto_detect: true,
            software_dimming: false,
            hdr_sdr_brightness: true,
            usb_monitors: true,
        })?;
        let off = collect_monitors(&handle)?;
        let off_state = off
            .monitors
            .first()
            .ok_or("the screen is missing after off")?;
        assert_eq!(off_state.info.kind, BackendKind::Fake);
        assert_eq!(off_state.note, expected_note);
        assert!(off_state.brightness.is_none());
        assert!(off_state.caps.is_none());
        Ok(())
    }

    #[test]
    fn silent_external_gets_the_hub_tip_while_displaylink_and_laptop_keep_theirs() {
        let external = ConnectionInfo::direct();
        assert_eq!(
            DDC_TIP,
            "No DDC/CI answer. A USB-C hub, dock or adapter may be blocking it, or DDC/CI is off in the monitor menu."
        );
        assert_eq!(card_note(&external, true, false), DDC_TIP);
        assert_eq!(card_note(&external, false, false), "");

        let displaylink = connection::describe(&connection::ConnectionHints {
            adapter_name: "DisplayLink USB Device".into(),
            adapter_path: r"USB\VID_17E9&PID_4301".into(),
            ..connection::ConnectionHints::default()
        });
        let displaylink_note = displaylink
            .explanation
            .unwrap_or("DisplayLink note is missing");
        assert_eq!(card_note(&displaylink, true, false), displaylink_note);
        assert_ne!(card_note(&displaylink, true, false), DDC_TIP);

        let laptop = connection::describe(&connection::ConnectionHints {
            output_technology: connection::OutputTechnology::Internal,
            ..connection::ConnectionHints::default()
        });
        assert_eq!(card_note(&laptop, true, true), LAPTOP_DDC_TIP);
        assert_eq!(card_note(&laptop, false, true), "");
        assert_ne!(card_note(&laptop, true, true), DDC_TIP);
    }

    #[test]
    fn auto_detect_off_trusts_caps_and_quirks_and_turning_it_on_uses_the_cache() -> TestResult {
        let id = msi_id();
        let mut fake = FakeBackend::new(vec![FakeMonitor::msi_mp251()]);
        fake.lie_about(&id, vcp::CONTRAST)?;
        let fake = shared_fake(fake);
        let handle = Worker::spawn_configured(vec![Box::new(fake.clone())], configured_options());
        let first = refresh_collect(&handle)?;
        assert_eq!(first.probes.len(), 1);
        let writes_after_probe = fake.lock()?.writes.len();
        let on_state = first.monitors.first().ok_or("the monitor is missing")?;
        assert!(
            !on_state
                .caps
                .as_ref()
                .is_some_and(|caps| caps.supports(vcp::CONTRAST))
        );
        assert_eq!(crate::controls::card(on_state).contrast, None);
        assert!(on_state.probe.is_some(), "the probe result is on the state");
        assert!(on_state.caps_text.is_some());
        assert!(on_state.quirk.is_some());
        assert_eq!(on_state.connection.label, "Direct");

        handle.send(Command::Configure {
            auto_detect: false,
            software_dimming: true,
            hdr_sdr_brightness: true,
            usb_monitors: true,
        })?;
        let off = collect_monitors(&handle)?;
        assert!(off.probes.is_empty(), "auto-detect off must not probe");
        let off_state = off
            .monitors
            .first()
            .ok_or("the monitor is missing after off")?;
        assert!(
            off_state
                .caps
                .as_ref()
                .is_some_and(|caps| caps.supports(vcp::CONTRAST)),
            "caps and quirks are trusted when auto-detect is off"
        );
        assert_eq!(fake.lock()?.writes.len(), writes_after_probe);

        handle.send(Command::Configure {
            auto_detect: true,
            software_dimming: true,
            hdr_sdr_brightness: true,
            usb_monitors: true,
        })?;
        let again = collect_monitors(&handle)?;
        assert!(
            again.probes.is_empty(),
            "the cached probe result should be reused"
        );
        let again_state = again
            .monitors
            .first()
            .ok_or("the monitor is missing after on")?;
        assert!(
            !again_state
                .caps
                .as_ref()
                .is_some_and(|caps| caps.supports(vcp::CONTRAST))
        );
        assert_eq!(crate::controls::card(again_state).contrast, None);
        assert_eq!(fake.lock()?.writes.len(), writes_after_probe);
        Ok(())
    }

    #[test]
    fn auto_detect_off_skips_probing_entirely() -> TestResult {
        let id = msi_id();
        let mut fake = FakeBackend::new(vec![FakeMonitor::msi_mp251()]);
        fake.lie_about(&id, vcp::CONTRAST)?;
        let fake = shared_fake(fake);
        let mut options = configured_options();
        options.auto_detect = false;
        let handle = Worker::spawn_configured(vec![Box::new(fake.clone())], options);
        let outcome = refresh_collect(&handle)?;

        assert!(outcome.probes.is_empty());
        assert!(fake.lock()?.writes.is_empty(), "no probe writes when off");
        let state = outcome.monitors.first().ok_or("the monitor is missing")?;
        assert!(
            state
                .caps
                .as_ref()
                .is_some_and(|caps| caps.supports(vcp::CONTRAST))
        );
        assert_eq!(state.info.name, "MSI PRO MP251");
        assert_eq!(state.value_name(vcp::INPUT_SOURCE, 0x11), Some("HDMI"));
        Ok(())
    }

    #[test]
    fn a_user_quirk_can_route_brightness_to_software_and_keep_ddc_controls() -> TestResult {
        let path = std::env::temp_dir().join(format!(
            "lumenix-worker-user-quirk-{}.toml",
            std::process::id()
        ));
        std::fs::write(
            &path,
            r#"
[[quirks]]
model = "MSI PRO MP251"
edid_manufacturer = "CND"
edid_product = 0x60D2
software_brightness = true
"#,
        )?;
        let quirk_db = QuirkDb::with_user_file(&path);
        let _ = std::fs::remove_file(&path);

        let fake = shared_fake(FakeBackend::new(vec![FakeMonitor::msi_mp251()]));
        let mut options = configured_options();
        options.quirk_db = quirk_db;
        let handle = Worker::spawn_configured(vec![Box::new(fake.clone())], options);
        let outcome = refresh_collect(&handle)?;
        assert_eq!(outcome.probes.len(), 1);
        let state = outcome
            .monitors
            .first()
            .ok_or("the MSI monitor is missing")?;

        // Brightness comes from the software backend (fresh at 100), while
        // the hardware card controls stay available on DDC/CI.
        assert_eq!(state.info.kind, BackendKind::Fake);
        assert!(state.software_brightness);
        assert!(
            state
                .quirk
                .as_ref()
                .is_some_and(|quirk| quirk.software_brightness)
        );
        assert_eq!(state.brightness, Some(brightness(100)));
        assert!(
            state
                .caps
                .as_ref()
                .is_some_and(|caps| caps.supports(vcp::CONTRAST))
        );
        let card = crate::controls::card(state);
        assert_eq!(card.brightness, Some(brightness(100)));
        assert!(card.contrast.is_some());
        assert!(card.gains.is_some());
        assert!(!card.presets.is_empty());
        assert!(!card.inputs.is_empty());
        assert!(card.can_power_off);
        assert_eq!(card.note, "");

        // Brightness writes go to the software backend, not the fake DDC one.
        fake.lock()?.writes.clear();
        for level in [50, 100, 30] {
            handle.send(Command::SetBrightness {
                id: state.info.id.clone(),
                value: level,
            })?;
            assert_eq!(
                next_value(&handle)?,
                (state.info.id.clone(), vcp::BRIGHTNESS, brightness(level))
            );
        }
        assert!(
            fake.lock()?.writes.is_empty(),
            "brightness must not be written over DDC/CI"
        );

        // Contrast still writes over DDC/CI.
        handle.send(Command::SetVcp {
            id: state.info.id.clone(),
            code: vcp::CONTRAST,
            value: 30,
        })?;
        let (id, code, value) = next_value(&handle)?;
        assert_eq!(id, state.info.id);
        assert_eq!(code, vcp::CONTRAST);
        assert_eq!(
            value,
            VcpValue {
                current: 30,
                max: 100
            }
        );
        assert_eq!(
            fake.lock()?.writes,
            vec![(state.info.id.clone(), vcp::CONTRAST, 30)]
        );

        // Turning Software dimming off returns brightness to DDC/CI.
        handle.send(Command::Configure {
            auto_detect: true,
            software_dimming: false,
            hdr_sdr_brightness: true,
            usb_monitors: true,
        })?;
        let off = collect_monitors(&handle)?;
        let off_state = off
            .monitors
            .first()
            .ok_or("the monitor is missing after off")?;
        assert_eq!(off_state.brightness, Some(brightness(50)));
        Ok(())
    }

    #[test]
    fn software_brightness_still_works_on_the_cached_probe_path() -> TestResult {
        let path = std::env::temp_dir().join(format!(
            "lumenix-worker-cached-quirk-{}.toml",
            std::process::id()
        ));
        std::fs::write(
            &path,
            r#"
[[quirks]]
model = "MSI PRO MP251"
edid_manufacturer = "CND"
edid_product = 0x60D2
software_brightness = true
"#,
        )?;
        let quirk_db = QuirkDb::with_user_file(&path);
        let _ = std::fs::remove_file(&path);

        // First start: no cache yet, so the model is probed.
        let first_fake = shared_fake(FakeBackend::new(vec![FakeMonitor::msi_mp251()]));
        let mut options = configured_options();
        options.quirk_db = quirk_db.clone();
        let first = Worker::spawn_configured(vec![Box::new(first_fake)], options);
        let outcome = refresh_collect(&first)?;
        assert_eq!(outcome.probes.len(), 1);
        drop(first);

        // Save the probe result the way the app saves it to config.toml.
        let mut config = Config::default();
        for (key, result) in outcome.probes {
            config.store_probe(key, result);
        }
        config.remember(&outcome.monitors[0].info.id, vcp::BRIGHTNESS, 60);

        // Second start: cached probe, remembered brightness, same user quirk.
        let fake = shared_fake(FakeBackend::new(vec![FakeMonitor::msi_mp251()]));
        let mut options = WorkerOptions::from_config(&config, true);
        options.quirk_db = quirk_db;
        options.detect_connection = Box::new(|_| ConnectionInfo::direct());
        let handle = Worker::spawn_configured(vec![Box::new(fake.clone())], options);
        let outcome = refresh_collect(&handle)?;
        assert!(outcome.probes.is_empty(), "the cached probe should be used");
        let state = outcome
            .monitors
            .first()
            .ok_or("the MSI monitor is missing")?;

        assert_eq!(state.info.kind, BackendKind::Fake);
        assert_eq!(state.brightness, Some(brightness(100)));
        assert!(
            state
                .caps
                .as_ref()
                .is_some_and(|caps| caps.supports(vcp::CONTRAST))
        );

        fake.lock()?.writes.clear();
        for level in [30, 70, 100, 40, 60] {
            handle.send(Command::SetBrightness {
                id: state.info.id.clone(),
                value: level,
            })?;
            assert_eq!(
                next_value(&handle)?,
                (state.info.id.clone(), vcp::BRIGHTNESS, brightness(level))
            );
        }
        assert!(
            fake.lock()?.writes.is_empty(),
            "brightness must go to the software backend on the cached path"
        );
        Ok(())
    }

    #[test]
    fn a_silent_screen_returns_to_hardware_controls_when_it_starts_answering() -> TestResult {
        let id = MonitorId(r"DISPLAY\CND60D2\SILENT".into());
        let silent = silent_monitor(&id.0, "MSI PRO MP251");
        let fake = shared_fake(FakeBackend::new(vec![silent]));
        let handle = Worker::spawn_configured(vec![Box::new(fake.clone())], configured_options());

        let first = refresh_collect(&handle)?;
        assert!(
            first.probes.is_empty(),
            "a silent screen's result must not be cached"
        );
        let first_state = first.monitors.first().ok_or("the screen is missing")?;
        assert_eq!(first_state.info.kind, BackendKind::Software);
        assert_eq!(first_state.note, DDC_TIP);
        assert_eq!(first_state.brightness, Some(brightness(100)));

        // Still silent: no probe and no writes.
        let still = refresh_collect(&handle)?;
        assert!(still.probes.is_empty());
        assert_eq!(still.monitors[0].info.kind, BackendKind::Software);
        assert_eq!(still.monitors[0].note, DDC_TIP);

        // The monitor starts answering: hardware controls come back, tip gone.
        let mut answering = FakeMonitor::msi_mp251();
        answering.info.id = id.clone();
        fake.lock()?.unplug(&id);
        fake.lock()?.plug(answering);
        let second = refresh_collect(&handle)?;
        assert_eq!(
            second.probes.len(),
            1,
            "it should be probed when it answers"
        );
        let second_state = second.monitors.first().ok_or("the screen is missing")?;
        assert_eq!(second_state.info.kind, BackendKind::Fake);
        assert_eq!(second_state.brightness, Some(brightness(50)));
        assert_eq!(second_state.note, "");
        assert!(
            second_state
                .caps
                .as_ref()
                .is_some_and(|caps| caps.supports(vcp::CONTRAST))
        );
        let card = crate::controls::card(second_state);
        assert!(card.contrast.is_some());
        assert_eq!(card.note, "");
        Ok(())
    }

    #[test]
    fn a_backend_flagged_silent_screen_gets_software_then_hardware_controls_back() -> TestResult {
        let id = MonitorId(
            r"\\?\DISPLAY#CND60D2#5&249ec5&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}".into(),
        );
        let mut flagged = FakeMonitor::msi_mp251();
        flagged.info = MonitorInfo {
            id: id.clone(),
            name: "MSI PRO MP251".into(),
            kind: BackendKind::Fake,
            silent: true,
        };
        let fake = shared_fake(FakeBackend::new(vec![flagged]));
        let connection_info = connection::describe(&connection::ConnectionHints {
            output_technology: connection::OutputTechnology::DisplayPortExternal,
            ..connection::ConnectionHints::default()
        });
        let expected_label = connection_info.label;
        let mut options = configured_options();
        options.detect_connection = Box::new(move |_| connection_info.clone());
        let handle = Worker::spawn_configured(vec![Box::new(fake.clone())], options);

        let first = refresh_collect(&handle)?;
        assert!(
            first.probes.is_empty(),
            "a backend-flagged silent screen is not probed"
        );
        let state = first.monitors.first().ok_or("the screen is missing")?;
        assert_eq!(state.info.kind, BackendKind::Software);
        assert_eq!(state.brightness, Some(brightness(100)));
        assert_eq!(state.note, DDC_TIP);
        assert!(state.caps.is_none());
        assert!(state.values.is_empty());
        assert!(state.software_brightness);
        assert_eq!(state.connection.label, expected_label);
        let card = crate::controls::card(state);
        assert_eq!(card.badge, "Software");
        assert_eq!(card.note, DDC_TIP);
        assert!(card.hub_links);
        assert_eq!(card.brightness, Some(brightness(100)));
        assert_eq!(card.contrast, None);

        // The Monitors page and Report my monitor show Software and the
        // connection type of the silent screen.
        let page =
            crate::monitors_page::build_page(&first.monitors, "0.4.0", "Windows 11 10.0.26100");
        let row = page.rows.first().ok_or("the page row is missing")?;
        assert_eq!(row.backend, "Software");
        assert_eq!(row.connection_label, expected_label);
        assert_eq!(row.report.backend, BackendKind::Software);
        assert!(!row.report.ddc_answers);
        assert_eq!(row.report.connection_label, expected_label);
        assert_eq!(
            row.report.output_technology,
            connection::OutputTechnology::DisplayPortExternal
        );

        // Brightness changes go to software dimming, not the silent backend.
        fake.lock()?.writes.clear();
        handle.send(Command::SetBrightness {
            id: id.clone(),
            value: 40,
        })?;
        assert_eq!(
            next_value(&handle)?,
            (id.clone(), vcp::BRIGHTNESS, brightness(40))
        );
        assert!(
            fake.lock()?.writes.is_empty(),
            "no hardware write may reach a silent screen"
        );

        // Once DDC/CI answers again, the next refresh brings hardware back.
        let mut answering = FakeMonitor::msi_mp251();
        answering.info = MonitorInfo {
            id: id.clone(),
            name: "MSI PRO MP251".into(),
            kind: BackendKind::Fake,
            silent: false,
        };
        fake.lock()?.unplug(&id);
        fake.lock()?.plug(answering);
        let second = refresh_collect(&handle)?;
        assert_eq!(second.probes.len(), 1, "it is probed once it answers");
        let second_state = second.monitors.first().ok_or("the screen is missing")?;
        assert_eq!(second_state.info.kind, BackendKind::Fake);
        assert_eq!(second_state.brightness, Some(brightness(50)));
        assert_eq!(second_state.note, "");
        assert!(!second_state.software_brightness);
        assert!(
            second_state
                .caps
                .as_ref()
                .is_some_and(|caps| caps.supports(vcp::CONTRAST))
        );
        assert_eq!(crate::controls::card(second_state).badge, "Fake");
        Ok(())
    }

    #[test]
    fn a_hardware_backend_wins_over_a_silent_duplicate_of_the_same_monitor() -> TestResult {
        let id = MonitorId(r"DISPLAY\CMN1621\DUPLICATE".into());
        let mut silent = silent_monitor(&id.0, "Laptop screen");
        silent.info.silent = true;
        let silent_backend = shared_fake(FakeBackend::new(vec![silent]));

        let mut answering = FakeMonitor::laptop_panel();
        answering.info.id = id.clone();
        let answering_backend = shared_fake(FakeBackend::new(vec![answering]));

        let handle = Worker::spawn_configured(
            vec![Box::new(silent_backend), Box::new(answering_backend)],
            configured_options(),
        );
        let outcome = refresh_collect(&handle)?;
        let state = outcome.monitors.first().ok_or("the monitor is missing")?;

        assert_eq!(
            outcome.monitors.len(),
            1,
            "the duplicate monitor must be listed once"
        );
        assert_eq!(state.info.kind, BackendKind::Fake);
        assert_eq!(state.brightness, Some(brightness(80)));
        assert_eq!(state.note, "");
        assert!(!state.software_brightness);
        Ok(())
    }

    #[test]
    fn a_good_probe_cache_is_kept_through_a_silent_refresh() -> TestResult {
        let id = MonitorId(r"DISPLAY\CND60D2\CACHED".into());
        let mut answering = FakeMonitor::msi_mp251();
        answering.info.id = id.clone();
        let fake = shared_fake(FakeBackend::new(vec![answering]));
        let handle = Worker::spawn_configured(vec![Box::new(fake.clone())], configured_options());

        let first = refresh_collect(&handle)?;
        assert_eq!(first.probes.len(), 1);
        let writes_after_probe = fake.lock()?.writes.len();

        // Same monitor goes silent later on.
        let silent = silent_monitor(&id.0, "MSI PRO MP251");
        fake.lock()?.unplug(&id);
        fake.lock()?.plug(silent);
        let silent_outcome = refresh_collect(&handle)?;
        assert!(
            silent_outcome.probes.is_empty(),
            "a silent refresh must not write a probe cache entry"
        );
        let silent_state = silent_outcome
            .monitors
            .first()
            .ok_or("the screen is missing")?;
        assert_eq!(silent_state.info.kind, BackendKind::Software);
        assert_eq!(silent_state.note, DDC_TIP);

        // When it answers again, the earlier working cache is reused unchanged.
        let mut answering = FakeMonitor::msi_mp251();
        answering.info.id = id.clone();
        fake.lock()?.unplug(&id);
        fake.lock()?.plug(answering);
        let again = refresh_collect(&handle)?;
        assert!(
            again.probes.is_empty(),
            "the cached working result should be reused"
        );
        let again_state = again.monitors.first().ok_or("the screen is missing")?;
        assert_eq!(again_state.info.kind, BackendKind::Fake);
        assert_eq!(again_state.brightness, Some(brightness(50)));
        assert_eq!(again_state.note, "");
        assert!(
            again_state
                .caps
                .as_ref()
                .is_some_and(|caps| caps.supports(vcp::CONTRAST))
        );
        assert_eq!(fake.lock()?.writes.len(), writes_after_probe);
        Ok(())
    }

    #[test]
    fn picture_controls_are_loaded_probed_and_checked_before_writing() -> TestResult {
        let caps_text = "type(LCD)model(PIC)vcp(10 12 DC(01 05) 87 72)";
        let id = MonitorId(r"DISPLAY\TST0107\TEST".into());
        let mut monitor = fixture_monitor(&id.0, "Picture Monitor", caps_text)?;
        monitor.values.insert(
            vcp::DISPLAY_MODE,
            VcpValue {
                current: 0x05,
                max: 0x0F,
            },
        );
        monitor.values.insert(
            vcp::SHARPNESS,
            VcpValue {
                current: 60,
                max: 100,
            },
        );
        monitor
            .values
            .insert(vcp::GAMMA, VcpValue { current: 2, max: 5 });
        monitor
            .values
            .insert(VcpCode(0xE3), VcpValue { current: 1, max: 2 });
        let fake = shared_fake(FakeBackend::new(vec![monitor]));
        let mut options = configured_options();
        options.quirk_db = QuirkDb::new(crate::monitors::quirks::parse_file(
            r#"
[[quirks]]
model = "Picture Monitor"

[quirks.vendor_codes."0xE3"]
label = "Blue light"
values = { 0 = "Off", 1 = "Low", 2 = "High" }
"#,
        )?);
        let handle = Worker::spawn_configured(vec![Box::new(fake.clone())], options);

        let outcome = refresh_collect(&handle)?;
        let state = outcome
            .monitors
            .first()
            .ok_or("the picture monitor is missing")?;
        assert_eq!(
            state
                .picture_controls
                .iter()
                .map(|control| control.code)
                .collect::<Vec<_>>(),
            [vcp::DISPLAY_MODE, vcp::SHARPNESS, vcp::GAMMA, VcpCode(0xE3),]
        );
        assert_eq!(
            state
                .picture_controls
                .iter()
                .map(|control| control.current)
                .collect::<Vec<_>>(),
            [0x05, 60, 2, 1]
        );
        assert_eq!(state.picture_controls[3].label, "Blue light");
        let writes = fake.lock()?.writes.clone();
        assert!(
            writes.iter().all(|(_, code, _)| *code != vcp::DISPLAY_MODE
                && *code != VcpCode(0xE3)
                && *code != vcp::FACTORY_RESET),
            "display mode and vendor picture codes must not be test-written"
        );
        assert!(
            writes
                .iter()
                .any(|(_, code, value)| *code == vcp::SHARPNESS && *value == 60),
            "sharpness should be test-written with its current value"
        );
        assert!(
            writes
                .iter()
                .any(|(_, code, value)| *code == vcp::GAMMA && *value == 2),
            "gamma should be test-written with its current value"
        );

        // An unlisted list value is refused without reaching the monitor.
        fake.lock()?.writes.clear();
        handle.send(Command::SetVcp {
            id: id.clone(),
            code: vcp::DISPLAY_MODE,
            value: 0x03,
        })?;
        assert_eq!(
            next_error(&handle)?,
            (
                id.clone(),
                vcp::DISPLAY_MODE,
                Error::NotAllowed {
                    code: vcp::DISPLAY_MODE,
                    value: 0x03,
                }
            )
        );
        assert!(fake.lock()?.writes.is_empty());

        // A listed value is written; continuous values are clamped to max.
        handle.send(Command::SetVcp {
            id: id.clone(),
            code: vcp::DISPLAY_MODE,
            value: 0x01,
        })?;
        assert_eq!(
            next_value(&handle)?,
            (
                id.clone(),
                vcp::DISPLAY_MODE,
                VcpValue {
                    current: 0x01,
                    max: 0x0F,
                }
            )
        );
        handle.send(Command::SetVcp {
            id: id.clone(),
            code: vcp::SHARPNESS,
            value: 500,
        })?;
        assert_eq!(
            next_value(&handle)?,
            (
                id.clone(),
                vcp::SHARPNESS,
                VcpValue {
                    current: 100,
                    max: 100,
                }
            )
        );
        handle.send(Command::SetVcp {
            id: id.clone(),
            code: VcpCode(0xE3),
            value: 2,
        })?;
        assert_eq!(
            next_value(&handle)?,
            (id, VcpCode(0xE3), VcpValue { current: 2, max: 2 })
        );
        Ok(())
    }

    fn hdr_display(supported: bool, enabled: bool, white_level: Option<u32>) -> DisplayHdr {
        DisplayHdr {
            monitor_path:
                "display#cnd60d2#5&249ec5&0&uid4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}".into(),
            supported,
            enabled,
            white_level,
        }
    }

    #[test]
    fn hdr_state_refreshes_and_sdr_writes_go_through_the_worker() -> TestResult {
        let id = MonitorId(
            r"\\?\DISPLAY#CND60D2#5&249ec5&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}".into(),
        );
        let monitor = fixture_monitor(
            &id.0,
            "MSI PRO MP251",
            crate::monitors::fake::MSI_MP251_CAPS,
        )?;
        let fake = shared_fake(FakeBackend::new(vec![monitor]));
        let fake_hdr = FakeHdr::with_displays(vec![hdr_display(true, true, Some(3500))]);
        let mut options = configured_options();
        options.hdr = Hdr::with_platform(fake_hdr.clone());
        let handle = Worker::spawn_configured(vec![Box::new(fake)], options);

        let expected = HdrState {
            supported: true,
            enabled: true,
            sdr_level: Some(50),
            writable: true,
        };
        let first = refresh_collect(&handle)?;
        let state = first.monitors.first().ok_or("the screen is missing")?;
        assert_eq!(state.hdr, expected);

        handle.send(Command::GetHdrState { id: id.clone() })?;
        assert_eq!(
            next_event(&handle)?,
            Event::HdrState {
                id: id.clone(),
                state: expected,
            }
        );

        // Above 100 is clamped to the top of the slider, and the new state
        // comes back as an event.
        handle.send(Command::SetSdrLevel {
            id: id.clone(),
            level: 150,
        })?;
        assert_eq!(
            next_event(&handle)?,
            Event::HdrState {
                id: id.clone(),
                state: HdrState {
                    sdr_level: Some(100),
                    ..expected
                },
            }
        );
        assert_eq!(
            fake_hdr.writes(),
            vec![(id.0.clone(), 3500), (id.0.clone(), 6000)]
        );

        handle.send(Command::SetSdrLevel {
            id: id.clone(),
            level: 25,
        })?;
        assert_eq!(
            next_event(&handle)?,
            Event::HdrState {
                id: id.clone(),
                state: HdrState {
                    sdr_level: Some(25),
                    ..expected
                },
            }
        );
        assert_eq!(
            fake_hdr.writes(),
            vec![
                (id.0.clone(), 3500),
                (id.0.clone(), 6000),
                (id.0.clone(), 2250)
            ]
        );

        // HDR turned off on the screen: a refresh updates the state and the
        // next write is refused without touching the display.
        fake_hdr.set_display(hdr_display(true, false, None));
        let after_off = refresh_collect(&handle)?;
        let off_state = after_off.monitors.first().ok_or("the screen is missing")?;
        assert_eq!(
            off_state.hdr,
            HdrState {
                supported: true,
                enabled: false,
                sdr_level: None,
                writable: false,
            }
        );
        let writes_before = fake_hdr.writes().len();
        handle.send(Command::SetSdrLevel { id, level: 40 })?;
        assert!(matches!(
            next_event(&handle)?,
            Event::HdrError {
                error: Error::Refused(_),
                ..
            }
        ));
        assert_eq!(fake_hdr.writes().len(), writes_before);
        Ok(())
    }

    #[test]
    fn usb_monitors_are_brightness_only_and_stop_enumerating_when_switched_off() -> TestResult {
        let inner = shared_fake(FakeBackend::new(vec![usb_monitor()]));
        let enumerations = Arc::new(AtomicUsize::new(0));
        let usb = UsbFake {
            fake: inner.clone(),
            enumerations: Arc::clone(&enumerations),
        };
        let handle = Worker::spawn_configured(vec![Box::new(usb)], configured_options());

        let first = refresh_collect(&handle)?;
        assert_eq!(enumerations.load(Ordering::SeqCst), 1);
        let state = first.monitors.first().ok_or("the USB monitor is missing")?;
        assert_eq!(state.info.kind, BackendKind::Usb);
        assert_eq!(state.info.name, "Apple Studio Display");
        assert_eq!(state.brightness, Some(brightness(30)));
        assert!(state.caps.is_none());
        assert!(state.caps_text.is_none());
        assert!(state.values.is_empty());
        assert!(state.picture_controls.is_empty());
        assert_eq!(state.note, USB_NOTE);
        assert_eq!(state.note, "USB monitor");
        assert!(
            inner.lock()?.writes.is_empty(),
            "USB cards must not be probed or written on refresh"
        );

        let card = crate::controls::card(state);
        assert_eq!(card.badge, "USB");
        assert_eq!(card.note, "USB monitor");
        assert_eq!(card.brightness, Some(brightness(30)));
        assert!(card.contrast.is_none());
        assert!(card.presets.is_empty());
        assert!(card.gains.is_none());
        assert!(card.inputs.is_empty());
        assert!(!card.can_power_off);

        // Profiles save and apply brightness on USB monitors.
        let profile = crate::profiles::capture("USB", false, std::slice::from_ref(state));
        let commands = crate::profiles::commands(&profile, std::slice::from_ref(state));
        assert_eq!(
            commands,
            vec![Command::SetBrightness {
                id: state.info.id.clone(),
                value: 30,
            }]
        );
        for command in &commands {
            handle.send(command.clone())?;
        }
        assert_eq!(
            next_value(&handle)?,
            (state.info.id.clone(), vcp::BRIGHTNESS, brightness(30))
        );
        assert_eq!(
            inner.lock()?.writes,
            vec![(state.info.id.clone(), vcp::BRIGHTNESS, 30)]
        );

        // Tray scroll, linked brightness, auto brightness and idle dimming
        // all use the same brightness state.
        assert_eq!(
            crate::tray_scroll::target_monitors(
                crate::tray_scroll::ScrollTarget::All,
                &first.monitors,
                None,
            ),
            vec![state.info.id.clone()]
        );

        // Switching USB monitors off stops enumeration and removes the card.
        let before_off = enumerations.load(Ordering::SeqCst);
        handle.send(Command::Configure {
            auto_detect: true,
            software_dimming: true,
            hdr_sdr_brightness: true,
            usb_monitors: false,
        })?;
        let off = collect_monitors(&handle)?;
        assert!(off.monitors.is_empty());
        assert_eq!(enumerations.load(Ordering::SeqCst), before_off);
        handle.send(Command::SetBrightness {
            id: state.info.id.clone(),
            value: 50,
        })?;
        let (id, code, error) = next_error(&handle)?;
        assert_eq!(id, state.info.id);
        assert_eq!(code, vcp::BRIGHTNESS);
        assert!(matches!(error, Error::NotFound(_)));

        // Switching it back on enumerates USB again.
        handle.send(Command::Configure {
            auto_detect: true,
            software_dimming: true,
            hdr_sdr_brightness: true,
            usb_monitors: true,
        })?;
        let again = collect_monitors(&handle)?;
        assert_eq!(again.monitors.len(), 1);
        assert_eq!(enumerations.load(Ordering::SeqCst), before_off + 1);
        Ok(())
    }

    #[test]
    fn feature_switches_configure_the_worker_options() {
        let mut config = Config::default();
        features::set_enabled(&mut config, Feature::HdrSdrBrightness, false);
        features::set_enabled(&mut config, Feature::UsbMonitors, false);

        let options = WorkerOptions::from_config(&config, true);

        assert!(!options.hdr_sdr_brightness);
        assert!(!options.usb_monitors);
        assert!(WorkerOptions::default().hdr_sdr_brightness);
        assert!(WorkerOptions::default().usb_monitors);
    }

    #[test]
    fn hdr_switch_off_hides_hdr_state_and_refuses_writes_without_calling_hdr() -> TestResult {
        let id = MonitorId(
            r"\\?\DISPLAY#CND60D2#5&249ec5&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}".into(),
        );
        let monitor = fixture_monitor(
            &id.0,
            "MSI PRO MP251",
            crate::monitors::fake::MSI_MP251_CAPS,
        )?;
        let fake = shared_fake(FakeBackend::new(vec![monitor]));
        let fake_hdr = FakeHdr::with_displays(vec![hdr_display(true, true, Some(3500))]);
        let mut options = configured_options();
        options.hdr = Hdr::with_platform(fake_hdr.clone());
        let handle = Worker::spawn_configured(vec![Box::new(fake)], options);

        let first = refresh_collect(&handle)?;
        let state = first.monitors.first().ok_or("the screen is missing")?;
        assert!(state.hdr.enabled);
        assert!(state.hdr.writable);
        assert_eq!(state.hdr.sdr_level, Some(50));
        assert_eq!(fake_hdr.attempts(), 1);

        handle.send(Command::Configure {
            auto_detect: true,
            software_dimming: true,
            hdr_sdr_brightness: false,
            usb_monitors: true,
        })?;
        let off = collect_monitors(&handle)?;
        let off_state = off.monitors.first().ok_or("the screen is missing")?;
        assert_eq!(off_state.hdr, HdrState::default());

        let attempts_before = fake_hdr.attempts();
        let writes_before = fake_hdr.writes().len();
        handle.send(Command::SetSdrLevel {
            id: id.clone(),
            level: 40,
        })?;
        assert!(matches!(
            next_event(&handle)?,
            Event::HdrError {
                error: Error::Refused(_),
                ..
            }
        ));
        assert_eq!(fake_hdr.attempts(), attempts_before);
        assert_eq!(fake_hdr.writes().len(), writes_before);

        handle.send(Command::GetHdrState { id: id.clone() })?;
        assert_eq!(
            next_event(&handle)?,
            Event::HdrState {
                id: id.clone(),
                state: HdrState::default(),
            }
        );

        handle.send(Command::Configure {
            auto_detect: true,
            software_dimming: true,
            hdr_sdr_brightness: true,
            usb_monitors: true,
        })?;
        let on = collect_monitors(&handle)?;
        let on_state = on.monitors.first().ok_or("the screen is missing")?;
        assert!(on_state.hdr.enabled);
        assert_eq!(on_state.hdr.sdr_level, Some(50));
        Ok(())
    }

    #[test]
    fn fake_picture_monitor_shows_its_picture_controls_after_the_app_probe() -> TestResult {
        let fake = shared_fake(FakeBackend::new(vec![FakeMonitor::picture_monitor()]));
        let handle = Worker::spawn_configured(vec![Box::new(fake.clone())], configured_options());

        let outcome = refresh_collect(&handle)?;
        let state = outcome
            .monitors
            .first()
            .ok_or("the fake picture monitor is missing")?;

        assert_eq!(state.info.name, "Fake Picture Monitor");
        let controls = state
            .picture_controls
            .iter()
            .map(|control| {
                (
                    control.code,
                    control.label.as_str(),
                    control.current_label(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            controls,
            vec![
                (vcp::DISPLAY_MODE, "Display mode", "Movie".to_owned()),
                (vcp::IMAGE_MODE, "Image mode", "Vivid".to_owned()),
                (
                    vcp::COLOR_TEMPERATURE,
                    "Colour temperature",
                    "6500".to_owned()
                ),
                (vcp::SATURATION, "Saturation", "60".to_owned()),
                (vcp::HUE, "Hue", "50".to_owned()),
                (vcp::RED_BLACK_LEVEL, "Black level", "50".to_owned()),
                (vcp::SHARPNESS, "Sharpness", "60".to_owned()),
                (vcp::GAMMA, "Gamma", "2".to_owned()),
                (vcp::SCALING, "Scaling", "No scaling".to_owned()),
                (VcpCode(0xE3), "Blue light", "Low".to_owned()),
            ]
        );
        let writes = fake.lock()?.writes.clone();
        assert!(
            writes.iter().all(|(_, code, _)| *code != vcp::DISPLAY_MODE
                && *code != vcp::IMAGE_MODE
                && *code != vcp::SCALING
                && *code != VcpCode(0xE3)),
            "display mode, image mode, scaling and vendor picture codes must not be test-written"
        );
        for (code, value) in [
            (vcp::COLOR_TEMPERATURE, 6500),
            (vcp::RED_BLACK_LEVEL, 50),
            (vcp::GREEN_BLACK_LEVEL, 50),
            (vcp::BLUE_BLACK_LEVEL, 50),
            (vcp::SATURATION, 60),
            (vcp::HUE, 50),
            (vcp::SHARPNESS, 60),
            (vcp::GAMMA, 2),
        ] {
            assert!(
                writes
                    .iter()
                    .any(|(_, written, written_value)| *written == code && *written_value == value),
                "{code} should be write-back tested with its current value"
            );
        }
        Ok(())
    }

    #[test]
    fn msi_card_has_no_picture_controls_and_probe_writes_nothing_new() -> TestResult {
        let fake = shared_fake(FakeBackend::new(vec![FakeMonitor::msi_mp251()]));
        let handle = Worker::spawn_configured(vec![Box::new(fake.clone())], configured_options());
        let outcome = refresh_collect(&handle)?;
        let state = outcome
            .monitors
            .first()
            .ok_or("the MSI monitor is missing")?;
        assert_eq!(state.info.id, msi_id());
        assert!(state.picture_controls.is_empty());
        assert_eq!(fake.lock()?.writes.len(), 3);
        assert!(
            fake.lock()?
                .writes
                .iter()
                .all(|(_, code, _)| !crate::monitors::vendor::is_picture_code(*code)),
            "the MSI caps list no picture controls, so none should be written"
        );
        Ok(())
    }

    #[test]
    fn hdr_failures_report_read_only_and_screens_without_hdr_are_never_written() -> TestResult {
        let hdr_id = MonitorId(
            r"\\?\DISPLAY#CND60D2#5&249ec5&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}".into(),
        );
        let plain_id = MonitorId(r"\\?\DISPLAY#DEL41A0#5&1&0&UID4352#{e6f07b5f}".into());
        let hdr_monitor = fixture_monitor(
            &hdr_id.0,
            "MSI PRO MP251",
            crate::monitors::fake::MSI_MP251_CAPS,
        )?;
        let plain_monitor = fixture_monitor(
            &plain_id.0,
            "Plain screen",
            crate::monitors::fake::MSI_MP251_CAPS,
        )?;
        let fake = shared_fake(FakeBackend::new(vec![hdr_monitor, plain_monitor]));
        let fake_hdr = FakeHdr::with_displays(vec![hdr_display(true, true, Some(3500))]);
        fake_hdr.fail_writes(true);
        let mut options = configured_options();
        options.hdr = Hdr::with_platform(fake_hdr.clone());
        let handle = Worker::spawn_configured(vec![Box::new(fake)], options);

        let outcome = refresh_collect(&handle)?;
        let plain = outcome
            .monitors
            .iter()
            .find(|state| state.info.id == plain_id)
            .ok_or("the plain screen is missing")?;
        assert_eq!(plain.hdr, HdrState::default());
        let hdr = outcome
            .monitors
            .iter()
            .find(|state| state.info.id == hdr_id)
            .ok_or("the HDR screen is missing")?;
        assert_eq!(hdr.hdr.sdr_level, Some(50));
        assert!(!hdr.hdr.writable);
        // The writability probe tried once and marked the screen read-only.
        assert_eq!(fake_hdr.attempts(), 1);

        // A screen without HDR reports nothing and no write is attempted.
        let attempts_before = fake_hdr.attempts();
        handle.send(Command::SetSdrLevel {
            id: plain_id.clone(),
            level: 50,
        })?;
        assert!(matches!(
            next_event(&handle)?,
            Event::HdrError {
                error: Error::Refused(_),
                ..
            }
        ));
        assert_eq!(fake_hdr.attempts(), attempts_before);

        // Windows refuses the write once: clear read-only error, writable
        // becomes false and later calls do not retry the write.
        handle.send(Command::SetSdrLevel {
            id: hdr_id.clone(),
            level: 60,
        })?;
        match next_event(&handle)? {
            Event::HdrError {
                error: error @ Error::ReadOnly(_),
                ..
            } => assert!(error.to_string().contains("read-only")),
            other => return Err(format!("expected a read-only error, got {other:?}").into()),
        }
        assert_eq!(fake_hdr.attempts(), 1);

        handle.send(Command::GetHdrState { id: hdr_id.clone() })?;
        match next_event(&handle)? {
            Event::HdrState { state, .. } => {
                assert_eq!(state.sdr_level, Some(50));
                assert!(!state.writable);
            }
            other => return Err(format!("expected an HDR state, got {other:?}").into()),
        }

        handle.send(Command::SetSdrLevel {
            id: hdr_id,
            level: 20,
        })?;
        assert!(matches!(
            next_event(&handle)?,
            Event::HdrError {
                error: Error::ReadOnly(_),
                ..
            }
        ));
        assert_eq!(fake_hdr.attempts(), 1);
        assert!(fake_hdr.writes().is_empty());
        Ok(())
    }

    #[test]
    fn monitor_details_are_read_only_and_omit_unanswered_codes() -> TestResult {
        let caps_text = "type(LCD)model(DET)mccs_ver(2.2)vcp(10 12 B6 C0 C9 E2 02 04)";
        let mut monitor = fixture_monitor(r"DISPLAY\TST00D1\TEST", "Details monitor", caps_text)?;
        monitor.values.insert(
            details::DISPLAY_TECHNOLOGY,
            VcpValue {
                current: 0x02,
                max: 0x05,
            },
        );
        monitor.values.insert(
            details::USAGE_HOURS,
            VcpValue {
                current: 1234,
                max: u16::MAX,
            },
        );
        monitor.values.insert(
            details::FIRMWARE_VERSION,
            VcpValue {
                current: 0x0102,
                max: u16::MAX,
            },
        );
        monitor.values.insert(
            VcpCode(0xE2),
            VcpValue {
                current: 3,
                max: 10,
            },
        );
        // 0x02 is reported in caps but doesn't answer; factory reset 0x04 is
        // left alone even though the fake monitor has a value for it.
        monitor.values.remove(&VcpCode(0x02));
        let fake = shared_fake(FakeBackend::new(vec![monitor]));
        let handle = Worker::spawn_configured(vec![Box::new(fake.clone())], configured_options());
        let outcome = refresh_collect(&handle)?;
        let id = outcome
            .monitors
            .first()
            .ok_or("the details monitor is missing")?
            .info
            .id
            .clone();
        let writes_before = fake.lock()?.writes.clone();

        handle.send(Command::MonitorDetails { id: id.clone() })?;
        let details = match next_event(&handle)? {
            Event::MonitorDetails {
                id: event_id,
                details,
            } => {
                assert_eq!(event_id, id);
                details
            }
            other => return Err(format!("expected monitor details, got {other:?}").into()),
        };

        assert_eq!(
            details.get(details::FIRMWARE_VERSION),
            Some(VcpValue {
                current: 0x0102,
                max: u16::MAX
            })
        );
        assert_eq!(
            details.get(details::USAGE_HOURS),
            Some(VcpValue {
                current: 1234,
                max: u16::MAX
            })
        );
        assert_eq!(
            details.get(details::DISPLAY_TECHNOLOGY),
            Some(VcpValue {
                current: 0x02,
                max: 0x05
            })
        );
        assert_eq!(
            details.get(VcpCode(0xE2)),
            Some(VcpValue {
                current: 3,
                max: 10
            })
        );
        assert_eq!(details.get(VcpCode(0x02)), None);
        assert_eq!(details.get(vcp::FACTORY_RESET), None);
        assert_eq!(
            fake.lock()?.writes,
            writes_before,
            "reading monitor details must never write to a monitor"
        );
        Ok(())
    }

    #[test]
    fn monitor_details_without_caps_use_answered_detail_reads_only() -> TestResult {
        let mut monitor = FakeMonitor::laptop_panel();
        monitor.info.id = MonitorId(r"DISPLAY\NOCAPS\TEST".into());
        monitor.info.name = "No caps monitor".into();
        monitor.values.insert(
            details::FIRMWARE_VERSION,
            VcpValue {
                current: 0x0102,
                max: u16::MAX,
            },
        );
        let fake = shared_fake(FakeBackend::new(vec![monitor]));
        let handle =
            Worker::spawn_configured(vec![Box::new(fake.clone())], WorkerOptions::default());
        let outcome = refresh_collect(&handle)?;
        let id = outcome
            .monitors
            .first()
            .ok_or("the monitor is missing")?
            .info
            .id
            .clone();

        handle.send(Command::MonitorDetails { id: id.clone() })?;
        let details = match next_event(&handle)? {
            Event::MonitorDetails {
                id: event_id,
                details,
            } => {
                assert_eq!(event_id, id);
                details
            }
            other => return Err(format!("expected monitor details, got {other:?}").into()),
        };

        assert_eq!(
            details
                .get(details::FIRMWARE_VERSION)
                .map(|value| value.current),
            Some(0x0102)
        );
        assert_eq!(details.get(details::USAGE_HOURS), None);
        assert_eq!(details.get(details::DISPLAY_TECHNOLOGY), None);
        assert!(fake.lock()?.writes.is_empty());
        Ok(())
    }
}
