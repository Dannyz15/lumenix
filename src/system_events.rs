//! Sleep, wake, monitor-change and shutdown notifications.
//!
//! A hidden window on its own thread receives `WM_POWERBROADCAST`,
//! `WM_DISPLAYCHANGE`, `WM_DEVICECHANGE`, `WM_QUERYENDSESSION`,
//! `WM_ENDSESSION` and `WM_CLOSE`, and forwards a small [`SystemEvent`] to the
//! UI thread. Waiting is never done on the UI thread; only `WM_ENDSESSION`
//! waits on the listener thread, for at most [`QUIT_WAIT_TIMEOUT`], so the UI
//! thread can finish saving before Windows ends the process.
//!
//! The rest of the module is pure: [`RestoreState`] debounces a burst of events
//! and schedules a few retries, and [`plan_restore`] decides which remembered
//! values actually need writing. The app applies that plan through the worker
//! thread, so every write still goes through the usual clamp and safety checks.

use std::sync::mpsc::Receiver;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::config::{Config, MonitorValues};
use crate::monitors::{MonitorId, VcpCode, check_write, vcp};
use crate::worker::{Command, MonitorState};

/// How long the events must be quiet before Lumenix restores anything.
///
/// Waking and plugging a monitor in produce several messages in a row; waiting
/// for the burst to end avoids refreshing the list halfway through.
pub const QUIET_PERIOD: Duration = Duration::from_secs(2);

/// Delay before each retry after the first restore attempt.
///
/// DDC/CI often fails right after wake, so the first attempt is followed by two
/// more, about 3 and 10 seconds after the event burst.
pub const RETRY_DELAYS: [Duration; 2] = [Duration::from_secs(3), Duration::from_secs(7)];

/// How many refresh-and-restore attempts one burst gets.
pub const MAX_ATTEMPTS: u8 = 3;

/// How long `WM_ENDSESSION` waits for the UI thread to finish saving.
///
/// Windows may end the process as soon as `WM_ENDSESSION` returns, so the
/// listener thread waits briefly for the save while staying well under
/// Windows' hang timeout.
pub const QUIT_WAIT_TIMEOUT: Duration = Duration::from_secs(2);

/// A notification from Windows that monitors need attention or the app should quit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemEvent {
    /// The PC woke from sleep, hibernate or modern standby.
    Resume,
    /// The display mode or monitor layout changed.
    DisplayChange,
    /// A device arrived, such as a monitor plugged back in.
    DeviceArrival,
    /// Windows asked the app to close (uninstall, update, restart, sign-out or shutdown).
    Quit,
}

/// One-way signal set once the UI thread has saved and asked to quit.
///
/// It only locks a `bool` and never calls back into the window thread or takes
/// the event sender lock, so waiting on it cannot deadlock.
#[derive(Debug, Clone, Default)]
struct QuitAck {
    state: Arc<(Mutex<bool>, Condvar)>,
}

impl QuitAck {
    /// Mark saving as done and wake any waiting `WM_ENDSESSION` handler.
    fn confirm(&self) {
        let (lock, ready) = &*self.state;
        if let Ok(mut done) = lock.lock() {
            *done = true;
            ready.notify_all();
        }
    }

    /// Wait until [`Self::confirm`] is called or `timeout` elapses.
    ///
    /// Returns `true` when confirmed before the timeout.
    #[cfg(any(windows, test))]
    fn wait(&self, timeout: Duration) -> bool {
        let (lock, ready) = &*self.state;
        let Ok(guard) = lock.lock() else {
            return false;
        };
        match ready.wait_timeout_while(guard, timeout, |done| !*done) {
            Ok((done, _)) => *done,
            Err(_) => false,
        }
    }
}

/// What the hidden window should do with a close or end-session message.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MessageDecision {
    /// Tell Windows the app can close, without quitting yet.
    Allow,
    /// Do nothing and return 0.
    Ignore,
    /// Send [`SystemEvent::Quit`] to the UI thread; wait when `wait` is true.
    Quit { wait: bool },
    /// Not a close or end-session message; handle it normally.
    Other,
}

/// Windows message numbers for closing and ending a session.
#[cfg(any(windows, test))]
mod wm {
    pub const CLOSE: u32 = 0x0010;
    pub const QUERY_END_SESSION: u32 = 0x0011;
    pub const END_SESSION: u32 = 0x0016;
}

/// Decide what the hidden window should do with a close or end-session message.
#[cfg(any(windows, test))]
fn decide_close_message(message: u32, wparam: usize) -> MessageDecision {
    match message {
        wm::QUERY_END_SESSION => MessageDecision::Allow,
        wm::END_SESSION if wparam != 0 => MessageDecision::Quit { wait: true },
        wm::END_SESSION => MessageDecision::Ignore,
        wm::CLOSE => MessageDecision::Quit { wait: false },
        _ => MessageDecision::Other,
    }
}

/// The Windows listener, or an empty listener when the platform has none.
///
/// The thread is stopped and joined when this value is dropped.
#[derive(Debug)]
pub struct SystemEvents {
    events: Option<Receiver<SystemEvent>>,
    quit_ack: QuitAck,
    #[cfg(windows)]
    thread: Option<std::thread::JoinHandle<()>>,
    #[cfg(windows)]
    thread_id: Option<u32>,
}

impl SystemEvents {
    /// Start listening for wake, monitor changes and Windows shutdown requests.
    ///
    /// The returned listener has no events on systems other than Windows.
    #[cfg(windows)]
    pub fn start() -> Result<Self, String> {
        platform::start()
    }

    /// Start listening for wake, monitor changes and Windows shutdown requests.
    ///
    /// This is an empty listener on systems other than Windows.
    #[cfg(not(windows))]
    pub fn start() -> Result<Self, String> {
        Ok(Self::disabled())
    }

    /// A listener that never reports anything.
    pub fn disabled() -> Self {
        Self {
            events: None,
            quit_ack: QuitAck::default(),
            #[cfg(windows)]
            thread: None,
            #[cfg(windows)]
            thread_id: None,
        }
    }

    /// Build a listener backed by a test receiver.
    #[cfg(test)]
    pub(crate) fn from_receiver(events: Receiver<SystemEvent>) -> Self {
        Self {
            events: Some(events),
            quit_ack: QuitAck::default(),
            #[cfg(windows)]
            thread: None,
            #[cfg(windows)]
            thread_id: None,
        }
    }

    /// Take the next event, if one arrived since the last call.
    pub fn poll(&self) -> Option<SystemEvent> {
        let events = self.events.as_ref()?;
        events.try_recv().ok()
    }

    /// Tell a waiting `WM_ENDSESSION` handler that settings have been saved.
    pub fn confirm_quit(&self) {
        self.quit_ack.confirm();
    }
}

impl Drop for SystemEvents {
    fn drop(&mut self) {
        // Wake any waiting WM_ENDSESSION handler before joining its thread.
        self.quit_ack.confirm();
        // Drop the receiver first so a late send fails instead of waiting.
        self.events.take();
        #[cfg(windows)]
        {
            if let Some(thread_id) = self.thread_id.take() {
                platform::stop(thread_id);
            }
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }
}

/// Debounces a burst of system events and schedules the restore retries.
///
/// Time is passed in by the caller, so the state machine can be tested without
/// sleeping or touching a real monitor.
#[derive(Debug, Default)]
pub struct RestoreState {
    /// When the last event arrived, until the quiet period has passed.
    pending_since: Option<Instant>,
    /// Refresh attempts started for the current burst.
    attempts: u8,
    /// When the next retry may start.
    next_at: Option<Instant>,
    /// A refresh was requested and its monitor list has not arrived yet.
    waiting: bool,
}

impl RestoreState {
    /// Whether a refresh should be requested now.
    ///
    /// The first call becomes due [`QUIET_PERIOD`] after the last event. After
    /// [`RestoreState::finish`], the next calls become due after each entry in
    /// [`RETRY_DELAYS`]. While a refresh is in flight this returns `false`, so
    /// one burst never queues several refreshes.
    pub fn poll(&mut self, now: Instant) -> bool {
        if self.waiting {
            return false;
        }
        if let Some(at) = self.next_at {
            if now < at {
                return false;
            }
        } else if let Some(since) = self.pending_since {
            if now.saturating_duration_since(since) < QUIET_PERIOD {
                return false;
            }
        } else {
            return false;
        }

        self.waiting = true;
        self.attempts = self.attempts.saturating_add(1);
        self.pending_since = None;
        self.next_at = None;
        true
    }

    /// Record a system event and restart the quiet period.
    ///
    /// A new event also cancels a refresh that was waiting for its reply: the
    /// newer burst gets its own quiet period and attempts.
    pub fn on_event(&mut self, now: Instant) {
        self.pending_since = Some(now);
        self.attempts = 0;
        self.next_at = None;
        self.waiting = false;
    }

    /// Whether a refresh has been requested but its monitor list is not in yet.
    pub fn is_waiting(&self) -> bool {
        self.waiting
    }

    /// Finish one attempt.
    ///
    /// `complete` ends the burst. Otherwise a retry is scheduled while attempts
    /// remain, and the burst ends after [`MAX_ATTEMPTS`].
    pub fn finish(&mut self, now: Instant, complete: bool) {
        self.waiting = false;
        if complete || self.attempts >= MAX_ATTEMPTS {
            self.cancel();
            return;
        }
        let index =
            usize::from(self.attempts.saturating_sub(1)).min(RETRY_DELAYS.len().saturating_sub(1));
        self.next_at = Some(now + RETRY_DELAYS[index]);
    }

    /// Forget the current burst and every pending retry.
    pub fn cancel(&mut self) {
        *self = Self::default();
    }
}

/// One value that should be written back to a monitor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreWrite {
    /// Brightness, also for backends without VCP such as a laptop panel.
    Brightness { id: MonitorId, value: u16 },
    /// A colour control written with [`Command::SetVcp`].
    Vcp {
        id: MonitorId,
        code: VcpCode,
        value: u16,
    },
}

impl RestoreWrite {
    /// The worker command that performs this write.
    pub fn command(&self) -> Command {
        match self {
            Self::Brightness { id, value } => Command::SetBrightness {
                id: id.clone(),
                value: *value,
            },
            Self::Vcp { id, code, value } => Command::SetVcp {
                id: id.clone(),
                code: *code,
                value: *value,
            },
        }
    }

    /// The monitor this write belongs to.
    pub fn id(&self) -> &MonitorId {
        match self {
            Self::Brightness { id, .. } | Self::Vcp { id, .. } => id,
        }
    }

    /// The VCP code written, or [`vcp::BRIGHTNESS`] for brightness.
    pub fn code(&self) -> VcpCode {
        match self {
            Self::Brightness { .. } => vcp::BRIGHTNESS,
            Self::Vcp { code, .. } => *code,
        }
    }

    /// The value written.
    pub fn value(&self) -> u16 {
        match self {
            Self::Brightness { value, .. } | Self::Vcp { value, .. } => *value,
        }
    }
}

/// The writes to send after a refresh, plus whether another retry may help.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RestorePlan {
    /// Writes in a safe order: brightness first, then preset before the gains.
    pub writes: Vec<RestoreWrite>,
    /// A current value could not be read, or a remembered monitor is missing.
    ///
    /// This makes the app retry a few times while monitors wake up, then stop.
    pub incomplete: bool,
}

/// Decide which remembered values differ from what the monitors report now.
///
/// Only monitors that Lumenix has remembered values for are touched; an unknown
/// monitor in the list is ignored. Unsupported controls, equal values and
/// factory reset are skipped. Every value is clamped to the monitor's current
/// maximum and checked with [`check_write`].
pub fn plan_restore(config: &Config, monitors: &[MonitorState], enabled: bool) -> RestorePlan {
    if !enabled {
        return RestorePlan::default();
    }

    let mut plan = RestorePlan::default();
    for (id, remembered) in &config.monitors {
        if !has_remembered_values(remembered) {
            continue;
        }
        let id = MonitorId(id.clone());
        let Some(state) = monitors.iter().find(|state| state.info.id == id) else {
            // The monitor may still be waking up, so give it a few retries.
            plan.incomplete = true;
            continue;
        };
        plan_monitor(state, remembered, &mut plan);
    }

    plan.writes.sort_by(|a, b| {
        write_rank(a)
            .cmp(&write_rank(b))
            .then_with(|| a.id().cmp(b.id()))
            .then_with(|| a.code().cmp(&b.code()))
    });
    plan
}

/// Whether a monitor entry has any value worth restoring.
fn has_remembered_values(values: &MonitorValues) -> bool {
    values.brightness.is_some()
        || values.contrast.is_some()
        || values.preset.is_some()
        || values.red.is_some()
        || values.green.is_some()
        || values.blue.is_some()
}

/// Add the writes for one monitor that is present.
fn plan_monitor(state: &MonitorState, remembered: &MonitorValues, plan: &mut RestorePlan) {
    if let Some(value) = remembered.brightness {
        match state.brightness {
            Some(current) => {
                let value = value.min(current.max);
                if check_write(vcp::BRIGHTNESS, value, current.max).is_ok()
                    && value != current.current
                {
                    plan.writes.push(RestoreWrite::Brightness {
                        id: state.info.id.clone(),
                        value,
                    });
                }
            }
            None => plan.incomplete = true,
        }
    }

    // Brightness also works without VCP (laptop panels); every other control
    // needs the monitor to list it in its capabilities.
    let Some(caps) = state.caps.as_ref() else {
        return;
    };

    if let Some(value) = remembered.contrast
        && caps.supports(vcp::CONTRAST)
    {
        plan_vcp(state, vcp::CONTRAST, value, plan);
    }
    if let Some(value) = remembered.preset
        && caps.supports(vcp::COLOR_PRESET)
        && caps
            .allowed_values(vcp::COLOR_PRESET)
            .is_none_or(|allowed| allowed.contains(&value))
    {
        plan_vcp(state, vcp::COLOR_PRESET, value, plan);
    }
    for (code, value) in [
        (vcp::RED_GAIN, remembered.red),
        (vcp::GREEN_GAIN, remembered.green),
        (vcp::BLUE_GAIN, remembered.blue),
    ] {
        if let Some(value) = value
            && caps.supports(code)
        {
            plan_vcp(state, code, value, plan);
        }
    }
}

/// Add one colour write when its current value is known and differs.
fn plan_vcp(state: &MonitorState, code: VcpCode, value: u16, plan: &mut RestorePlan) {
    let Some(current) = state.values.get(&code).copied() else {
        // The capabilities list the control but the last read failed. Retry.
        plan.incomplete = true;
        return;
    };
    let value = value.min(current.max);
    if check_write(code, value, current.max).is_ok() && value != current.current {
        plan.writes.push(RestoreWrite::Vcp {
            id: state.info.id.clone(),
            code,
            value,
        });
    }
}

/// The write order: brightness first, then the preset before the RGB gains.
fn write_rank(write: &RestoreWrite) -> u8 {
    match write {
        RestoreWrite::Brightness { .. } => 0,
        RestoreWrite::Vcp { code, .. } => match *code {
            vcp::COLOR_PRESET => 1,
            vcp::CONTRAST => 2,
            vcp::RED_GAIN => 3,
            vcp::GREEN_GAIN => 4,
            vcp::BLUE_GAIN => 5,
            _ => 6,
        },
    }
}

#[cfg(windows)]
mod platform {
    use std::sync::{Mutex, OnceLock, mpsc};
    use std::thread;

    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DBT_DEVICEARRIVAL, DefWindowProcW, DestroyWindow, DispatchMessageW,
        GetMessageW, MSG, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PostQuitMessage,
        PostThreadMessageW, RegisterClassW, TranslateMessage, WM_CLOSE, WM_DESTROY,
        WM_DEVICECHANGE, WM_DISPLAYCHANGE, WM_ENDSESSION, WM_POWERBROADCAST, WM_QUERYENDSESSION,
        WM_QUIT, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows::core::w;

    use super::{
        MessageDecision, QUIT_WAIT_TIMEOUT, QuitAck, SystemEvent, SystemEvents,
        decide_close_message, wm,
    };

    const _: () = assert!(wm::CLOSE == WM_CLOSE);
    const _: () = assert!(wm::QUERY_END_SESSION == WM_QUERYENDSESSION);
    const _: () = assert!(wm::END_SESSION == WM_ENDSESSION);

    struct EventChannel {
        sender: mpsc::Sender<SystemEvent>,
        quit_ack: QuitAck,
    }

    /// The window procedure has no user data, so the sender lives here.
    static SENDER: OnceLock<Mutex<Option<EventChannel>>> = OnceLock::new();

    /// Create the hidden window and start its message loop on a new thread.
    pub fn start() -> Result<SystemEvents, String> {
        let (events, receiver) = mpsc::channel();
        let quit_ack = QuitAck::default();
        let worker_ack = quit_ack.clone();
        let (ready, is_ready) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("lumenix-system-events".into())
            .spawn(move || run(events, worker_ack, &ready))
            .map_err(|error| format!("cannot start the system event thread: {error}"))?;

        match is_ready.recv() {
            Ok(Ok(thread_id)) => Ok(SystemEvents {
                events: Some(receiver),
                quit_ack,
                thread: Some(thread),
                thread_id: Some(thread_id),
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => {
                let _ = thread.join();
                Err("the system event thread stopped before it was ready".into())
            }
        }
    }

    /// Ask the listener thread to leave its message loop.
    pub fn stop(thread_id: u32) {
        // SAFETY: the thread owns a message queue (the ready message was sent
        // after its window was created), so WM_QUIT is delivered to GetMessage.
        let _ = unsafe { PostThreadMessageW(thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
    }

    /// The listener thread: create the window, report readiness, then pump.
    fn run(
        sender: mpsc::Sender<SystemEvent>,
        quit_ack: QuitAck,
        ready: &mpsc::SyncSender<Result<u32, String>>,
    ) {
        let result = create_window(sender, quit_ack);
        let (hwnd, thread_id) = match result {
            Ok(value) => value,
            Err(error) => {
                let _ = ready.send(Err(error));
                return;
            }
        };
        let _ = ready.send(Ok(thread_id));

        message_loop();

        // SAFETY: `hwnd` is the window this thread created and still owns.
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        clear_sender();
    }

    /// Register the window class and create one hidden top-level window.
    ///
    /// This is deliberately not a message-only (`HWND_MESSAGE`) window: those
    /// do not receive broadcast messages such as the power and display ones.
    fn create_window(
        sender: mpsc::Sender<SystemEvent>,
        quit_ack: QuitAck,
    ) -> Result<(HWND, u32), String> {
        if let Ok(mut slot) = sender_slot().lock() {
            *slot = Some(EventChannel { sender, quit_ack });
        } else {
            return Err("the system event sender is poisoned".into());
        }

        // SAFETY: no pointer arguments; the returned module handle stays valid
        // for the lifetime of the process.
        let instance = unsafe { GetModuleHandleW(None) }
            .map_err(|error| format!("cannot get the app module: {error}"))?;
        let class = WNDCLASSW {
            hInstance: HINSTANCE(instance.0),
            lpfnWndProc: Some(wndproc),
            lpszClassName: w!("LumenixSystemEvents"),
            ..Default::default()
        };

        // SAFETY: `class` points to a fully initialized class description and
        // stays alive for the duration of the call.
        if unsafe { RegisterClassW(&class) } == 0 {
            clear_sender();
            return Err("cannot register the system event window class".into());
        }

        // SAFETY: the class name is a static wide string, the window is a
        // hidden popup with no parent or menu, and all sizes are zero.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("LumenixSystemEvents"),
                w!("Lumenix system events"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(HINSTANCE(instance.0)),
                None,
            )
        }
        .map_err(|error| {
            clear_sender();
            format!("cannot create the system event window: {error}")
        })?;

        // SAFETY: no pointers; this returns the current thread's ID.
        let thread_id = unsafe { GetCurrentThreadId() };
        Ok((hwnd, thread_id))
    }

    /// Pump messages until [`stop`] posts `WM_QUIT`.
    fn message_loop() {
        let mut message = MSG::default();
        loop {
            // SAFETY: `message` is a valid MSG for GetMessageW to write into.
            let result = unsafe { GetMessageW(&mut message, None, 0, 0) };
            if result.0 == -1 || result.0 == 0 {
                break;
            }
            // SAFETY: GetMessageW filled `message` with one message for this
            // thread; both calls only read it.
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    /// The hidden window's procedure: turn broadcasts into [`SystemEvent`]s.
    unsafe extern "system" fn wndproc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match decide_close_message(message, wparam.0) {
            MessageDecision::Allow => return LRESULT(1),
            MessageDecision::Ignore => return LRESULT(0),
            MessageDecision::Quit { wait } => {
                emit_quit(wait);
                return LRESULT(0);
            }
            MessageDecision::Other => {}
        }

        match message {
            WM_POWERBROADCAST => {
                let event = wparam.0 as u32;
                if event == PBT_APMRESUMEAUTOMATIC || event == PBT_APMRESUMESUSPEND {
                    emit(SystemEvent::Resume);
                }
                LRESULT(1)
            }
            WM_DISPLAYCHANGE => {
                emit(SystemEvent::DisplayChange);
                LRESULT(0)
            }
            WM_DEVICECHANGE => {
                if wparam.0 as u32 == DBT_DEVICEARRIVAL {
                    emit(SystemEvent::DeviceArrival);
                }
                // SAFETY: all arguments come straight from Windows.
                unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
            }
            WM_DESTROY => {
                // SAFETY: ends this thread's message loop.
                unsafe { PostQuitMessage(0) };
                LRESULT(0)
            }
            // SAFETY: all arguments come straight from Windows.
            _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        }
    }

    /// Send one event to the UI thread. A closed receiver just means the app is
    /// shutting down, so there is nothing left to do.
    fn emit(event: SystemEvent) {
        let sender = {
            let Ok(slot) = sender_slot().lock() else {
                return;
            };
            slot.as_ref().map(|channel| channel.sender.clone())
        };
        if let Some(sender) = sender {
            let _ = sender.send(event);
        }
    }

    /// Tell the UI thread to save and quit.
    ///
    /// When `wait` is set (from `WM_ENDSESSION`), wait up to
    /// [`QUIT_WAIT_TIMEOUT`] after releasing the sender lock. A closed receiver
    /// returns immediately without waiting.
    fn emit_quit(wait: bool) {
        let (sender, ack) = {
            let Ok(slot) = sender_slot().lock() else {
                return;
            };
            let Some(channel) = slot.as_ref() else {
                return;
            };
            (
                channel.sender.clone(),
                wait.then(|| channel.quit_ack.clone()),
            )
        };
        if sender.send(SystemEvent::Quit).is_ok()
            && let Some(ack) = ack
        {
            let _ = ack.wait(QUIT_WAIT_TIMEOUT);
        }
    }

    fn sender_slot() -> &'static Mutex<Option<EventChannel>> {
        SENDER.get_or_init(|| Mutex::new(None))
    }

    fn clear_sender() {
        if let Ok(mut slot) = sender_slot().lock() {
            *slot = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::error::Error as StdError;

    use super::*;
    use crate::monitors::{
        Backend,
        caps::{self, Capabilities},
        fake::{FakeBackend, FakeMonitor, MSI_MP251_CAPS},
    };

    type TestResult<T = ()> = std::result::Result<T, Box<dyn StdError + Send + Sync>>;

    fn msi_id() -> MonitorId {
        FakeMonitor::msi_mp251().info.id
    }

    fn laptop_id() -> MonitorId {
        FakeMonitor::laptop_panel().info.id
    }

    fn value(current: u16, max: u16) -> crate::monitors::VcpValue {
        crate::monitors::VcpValue { current, max }
    }

    fn msi_caps() -> Capabilities {
        match caps::parse(MSI_MP251_CAPS) {
            Ok(caps) => caps,
            Err(error) => panic!("the MSI fixture should parse: {error}"),
        }
    }

    /// Read a monitor the way the worker's refresh does.
    fn read_state(backend: &mut FakeBackend, id: &MonitorId) -> TestResult<MonitorState> {
        let info = backend
            .enumerate()?
            .into_iter()
            .find(|monitor| &monitor.id == id)
            .ok_or("the fake monitor is missing")?;
        let brightness = backend.get_brightness(id).ok();
        let caps = match backend.capabilities(id)? {
            Some(text) => caps::parse(&text).ok(),
            None => None,
        };
        let mut values = BTreeMap::new();
        if let Some(caps) = &caps {
            for code in [
                vcp::CONTRAST,
                vcp::COLOR_PRESET,
                vcp::RED_GAIN,
                vcp::GREEN_GAIN,
                vcp::BLUE_GAIN,
            ] {
                if caps.supports(code)
                    && let Ok(current) = backend.get_vcp(id, code)
                {
                    values.insert(code, current);
                }
            }
        }
        Ok(MonitorState {
            info,
            brightness,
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
        })
    }

    fn states(backend: &mut FakeBackend) -> TestResult<Vec<MonitorState>> {
        let ids = backend
            .enumerate()?
            .into_iter()
            .map(|info| info.id)
            .collect::<Vec<_>>();
        ids.iter()
            .map(|id| read_state(backend, id))
            .collect::<std::result::Result<_, _>>()
    }

    fn remember(
        brightness: Option<u16>,
        contrast: Option<u16>,
        preset: Option<u16>,
        gains: [Option<u16>; 3],
    ) -> MonitorValues {
        MonitorValues {
            brightness,
            contrast,
            preset,
            red: gains[0],
            green: gains[1],
            blue: gains[2],
            ..MonitorValues::default()
        }
    }

    fn config_with(entries: &[(MonitorId, MonitorValues)]) -> Config {
        let mut config = Config::default();
        for (id, values) in entries {
            config.monitors.insert(id.0.clone(), values.clone());
        }
        config
    }

    fn apply(backend: &mut FakeBackend, writes: &[RestoreWrite]) -> TestResult {
        for write in writes {
            match write {
                RestoreWrite::Brightness { id, value } => backend.set_brightness(id, *value)?,
                RestoreWrite::Vcp { id, code, value } => backend.set_vcp(id, *code, *value)?,
            }
        }
        Ok(())
    }

    #[test]
    fn restores_only_different_values_in_write_order() -> TestResult {
        let mut backend = FakeBackend::user_setup();
        let monitors = states(&mut backend)?;
        let config = config_with(&[
            (
                msi_id(),
                remember(
                    Some(80),
                    Some(70),
                    Some(vcp::PRESET_USER_1),
                    [Some(60), Some(50), Some(40)],
                ),
            ),
            // The laptop is already at 80, so nothing should be written.
            (
                laptop_id(),
                remember(Some(80), None, None, [None, None, None]),
            ),
        ]);

        let plan = plan_restore(&config, &monitors, true);

        assert!(!plan.incomplete);
        assert_eq!(
            plan.writes,
            vec![
                RestoreWrite::Brightness {
                    id: msi_id(),
                    value: 80,
                },
                RestoreWrite::Vcp {
                    id: msi_id(),
                    code: vcp::COLOR_PRESET,
                    value: vcp::PRESET_USER_1,
                },
                RestoreWrite::Vcp {
                    id: msi_id(),
                    code: vcp::RED_GAIN,
                    value: 60,
                },
                RestoreWrite::Vcp {
                    id: msi_id(),
                    code: vcp::BLUE_GAIN,
                    value: 40,
                },
            ]
        );

        apply(&mut backend, &plan.writes)?;
        assert_eq!(backend.get_brightness(&msi_id())?, value(80, 100));
        assert_eq!(
            backend.get_vcp(&msi_id(), vcp::COLOR_PRESET)?,
            value(vcp::PRESET_USER_1, 0x0B)
        );
        assert_eq!(backend.get_vcp(&msi_id(), vcp::RED_GAIN)?, value(60, 100));
        assert_eq!(backend.get_vcp(&msi_id(), vcp::BLUE_GAIN)?, value(40, 100));
        // The equal values were never written.
        assert_eq!(
            backend.writes,
            plan.writes
                .iter()
                .map(|write| (write.id().clone(), write.code(), write.value()))
                .collect::<Vec<_>>()
        );
        Ok(())
    }

    #[test]
    fn remembered_values_are_clamped_to_the_monitor_range() -> TestResult {
        let mut backend = FakeBackend::user_setup();
        let monitors = states(&mut backend)?;
        let config = config_with(&[(
            msi_id(),
            remember(Some(120), Some(200), Some(0x06), [Some(150), None, None]),
        )]);

        let plan = plan_restore(&config, &monitors, true);

        assert!(!plan.incomplete);
        // 0x06 is not an allowed preset on this monitor, so it is skipped.
        assert_eq!(
            plan.writes,
            vec![
                RestoreWrite::Brightness {
                    id: msi_id(),
                    value: 100,
                },
                RestoreWrite::Vcp {
                    id: msi_id(),
                    code: vcp::CONTRAST,
                    value: 100,
                },
                RestoreWrite::Vcp {
                    id: msi_id(),
                    code: vcp::RED_GAIN,
                    value: 100,
                },
            ]
        );

        apply(&mut backend, &plan.writes)?;
        assert_eq!(backend.get_brightness(&msi_id())?, value(100, 100));
        assert_eq!(backend.get_vcp(&msi_id(), vcp::CONTRAST)?, value(100, 100));
        assert_eq!(backend.get_vcp(&msi_id(), vcp::RED_GAIN)?, value(100, 100));
        Ok(())
    }

    #[test]
    fn unsupported_controls_and_unknown_monitors_are_skipped() -> TestResult {
        let mut backend = FakeBackend::new(vec![FakeMonitor::laptop_panel()]);
        let monitors = states(&mut backend)?;
        let gone = MonitorId(r"DISPLAY\GONE\FAKE".into());
        let config = config_with(&[
            (
                laptop_id(),
                remember(
                    Some(90),
                    Some(50),
                    Some(vcp::PRESET_USER_1),
                    [Some(60), Some(70), Some(80)],
                ),
            ),
            (gone, remember(Some(10), None, None, [None, None, None])),
        ]);

        let plan = plan_restore(&config, &monitors, true);

        // The laptop has no capabilities: only brightness is supported.
        assert_eq!(
            plan.writes,
            vec![RestoreWrite::Brightness {
                id: laptop_id(),
                value: 90,
            }]
        );
        // The missing monitor keeps the burst eligible for a retry.
        assert!(plan.incomplete);
        Ok(())
    }

    #[test]
    fn turned_off_restore_writes_nothing() -> TestResult {
        let mut backend = FakeBackend::user_setup();
        let monitors = states(&mut backend)?;
        let config = config_with(&[(
            msi_id(),
            remember(Some(1), Some(2), Some(0x04), [Some(3), Some(4), Some(5)]),
        )]);

        assert_eq!(
            plan_restore(&config, &monitors, false),
            RestorePlan::default()
        );
        Ok(())
    }

    #[test]
    fn equal_values_and_monitors_without_remembered_values_are_left_alone() -> TestResult {
        let mut backend = FakeBackend::user_setup();
        let monitors = states(&mut backend)?;
        let config = config_with(&[
            (
                msi_id(),
                remember(
                    Some(50),
                    Some(70),
                    Some(0x05),
                    [Some(50), Some(50), Some(50)],
                ),
            ),
            (laptop_id(), MonitorValues::default()),
        ]);

        let plan = plan_restore(&config, &monitors, true);

        assert_eq!(plan, RestorePlan::default());
        assert!(backend.writes.is_empty());
        Ok(())
    }

    #[test]
    fn a_missing_read_asks_for_a_retry() {
        let state = MonitorState {
            info: FakeMonitor::msi_mp251().info,
            brightness: None,
            caps_text: None,
            caps: Some(msi_caps()),
            values: BTreeMap::new(),
            value_maps: BTreeMap::new(),
            picture_controls: Vec::new(),
            note: String::new(),
            connection: crate::monitors::connection::ConnectionInfo::direct(),
            quirk: None,
            probe: None,
            software_brightness: false,
            hdr: Default::default(),
        };
        let config = config_with(&[(
            msi_id(),
            remember(Some(80), Some(70), Some(0x05), [None, None, None]),
        )]);

        let plan = plan_restore(&config, &[state], true);

        assert!(plan.writes.is_empty());
        assert!(plan.incomplete);
    }

    #[test]
    fn the_quiet_period_restarts_with_each_event() {
        let start = Instant::now();
        let mut state = RestoreState::default();

        assert!(!state.poll(start));
        state.on_event(start);
        state.on_event(start + Duration::from_secs(1));

        assert!(!state.poll(start + QUIET_PERIOD));
        assert!(state.poll(start + Duration::from_secs(1) + QUIET_PERIOD));
        assert!(state.is_waiting());
        // A refresh is already in flight, so polling again does nothing.
        assert!(!state.poll(start + Duration::from_secs(60)));
    }

    #[test]
    fn retries_back_off_and_stop_after_three_attempts() {
        let start = Instant::now();
        let mut state = RestoreState::default();
        state.on_event(start);

        let first = start + QUIET_PERIOD;
        assert!(state.poll(first));
        state.finish(first, false);
        assert!(!state.poll(first + RETRY_DELAYS[0] - Duration::from_millis(1)));
        let second = first + RETRY_DELAYS[0];
        assert!(state.poll(second));
        state.finish(second, false);
        assert!(!state.poll(second + RETRY_DELAYS[1] - Duration::from_millis(1)));
        let third = second + RETRY_DELAYS[1];
        assert!(state.poll(third));
        state.finish(third, false);

        // Three attempts were made: the burst is over until the next event.
        assert!(!state.poll(third + Duration::from_secs(60)));
        assert!(!state.is_waiting());
    }

    #[test]
    fn a_complete_attempt_stops_the_retries() {
        let start = Instant::now();
        let mut state = RestoreState::default();
        state.on_event(start);

        let first = start + QUIET_PERIOD;
        assert!(state.poll(first));
        state.finish(first, true);

        assert!(!state.poll(first + Duration::from_secs(60)));
        assert!(!state.is_waiting());
    }

    #[test]
    fn a_new_event_cancels_a_refresh_that_is_still_waiting() {
        let start = Instant::now();
        let mut state = RestoreState::default();
        state.on_event(start);
        assert!(state.poll(start + QUIET_PERIOD));

        let later = start + Duration::from_secs(5);
        state.on_event(later);
        assert!(!state.is_waiting());
        assert!(!state.poll(later + QUIET_PERIOD - Duration::from_millis(1)));
        assert!(state.poll(later + QUIET_PERIOD));
    }

    #[test]
    fn query_end_session_allows_without_quitting() {
        assert_eq!(
            decide_close_message(wm::QUERY_END_SESSION, 0),
            MessageDecision::Allow
        );
        assert_eq!(
            decide_close_message(wm::QUERY_END_SESSION, 1),
            MessageDecision::Allow
        );
    }

    #[test]
    fn end_session_true_quits_and_waits() {
        assert_eq!(
            decide_close_message(wm::END_SESSION, 1),
            MessageDecision::Quit { wait: true }
        );
    }

    #[test]
    fn end_session_false_does_nothing() {
        assert_eq!(
            decide_close_message(wm::END_SESSION, 0),
            MessageDecision::Ignore
        );
    }

    #[test]
    fn close_message_quits_without_waiting() {
        assert_eq!(
            decide_close_message(wm::CLOSE, 0),
            MessageDecision::Quit { wait: false }
        );
    }

    #[test]
    fn other_messages_are_left_to_the_window_proc() {
        assert_eq!(decide_close_message(0x0001, 0), MessageDecision::Other);
    }

    #[test]
    fn quit_wait_ends_after_its_timeout_when_nobody_answers() {
        let ack = QuitAck::default();
        let timeout = Duration::from_millis(40);
        let start = Instant::now();

        assert!(!ack.wait(timeout));
        assert!(start.elapsed() >= Duration::from_millis(25));
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn quit_wait_returns_when_confirmed() {
        let ack = QuitAck::default();
        let confirmer = ack.clone();
        let thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            confirmer.confirm();
        });

        assert!(ack.wait(QUIT_WAIT_TIMEOUT));
        assert!(thread.join().is_ok());
    }
}
