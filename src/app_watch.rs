//! Per-app profiles: the app in front chooses a profile.
//!
//! The Windows watcher listens for foreground changes on its own thread and
//! forwards only the executable file name, so the UI thread never waits on a
//! window event. The rule matching and the "what to put back" state machine are
//! pure, so they can be tested without a desktop or a real monitor.
//!
//! The watch only runs while [`crate::features::Feature::PerAppProfiles`] is
//! on. It reads the name of the process whose window is in front and nothing
//! else; the name is never stored in the settings file or sent anywhere.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::profiles::{self, Profile};

/// One `[[per_app.rules]]` entry: an executable and the profile it applies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    /// Executable file name, such as `game.exe`. A full path is accepted and
    /// reduced to its file name when matching.
    pub exe: String,
    /// Name of the profile to apply. Matching ignores case.
    pub profile: String,
}

/// The `[per_app]` table of the settings file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PerAppConfig {
    /// The rules, in the order they were added.
    #[serde(default)]
    pub rules: Vec<Rule>,
}

/// Why a rule could not be added or changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleError {
    /// The executable name is empty.
    EmptyExe,
    /// The executable does not end in `.exe`.
    MissingExtension,
    /// The executable includes a folder instead of just a file name.
    HasFolders,
    /// The profile name is empty.
    EmptyProfile,
    /// A rule for this executable already exists.
    DuplicateExe,
    /// No saved profile has this name.
    UnknownProfile,
    /// No rule exists for this executable.
    MissingRule,
}

impl fmt::Display for RuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyExe => f.write_str("type the name of an app, such as game.exe"),
            Self::MissingExtension => f.write_str("the app name must end with .exe"),
            Self::HasFolders => f.write_str("use the app name only, without folders"),
            Self::EmptyProfile => f.write_str("choose a profile for this rule"),
            Self::DuplicateExe => f.write_str("this app already has a rule"),
            Self::UnknownProfile => f.write_str("profile not found"),
            Self::MissingRule => f.write_str("this rule no longer exists"),
        }
    }
}

impl std::error::Error for RuleError {}

/// The file name of an executable path, without folders.
///
/// Both Windows separators are handled on every platform, because a settings
/// file may be written on Windows and inspected anywhere. Surrounding spaces
/// are ignored.
pub fn file_name(path: &str) -> Option<&str> {
    let name = path.rsplit(['\\', '/']).next()?.trim();
    (!name.is_empty()).then_some(name)
}

/// Check an executable name typed into the Settings window.
///
/// A typed rule is only a file name: it must end in `.exe` and must not carry
/// a folder path. The returned name has its surrounding spaces removed.
pub fn validate_exe_name(text: &str) -> Result<&str, RuleError> {
    let name = text.trim();
    if name.is_empty() {
        return Err(RuleError::EmptyExe);
    }
    if name.contains(['\\', '/']) {
        return Err(RuleError::HasFolders);
    }
    let lower = name.to_ascii_lowercase();
    if !lower.ends_with(".exe") || lower.len() == ".exe".len() {
        return Err(RuleError::MissingExtension);
    }
    Ok(name)
}

/// The rule for `exe`, ignoring case and folders.
///
/// `exe` may be a bare file name or a full path; the rule's `exe` may be either
/// too. A rule with an empty executable never matches.
pub fn rule_for<'a>(rules: &'a [Rule], exe: &str) -> Option<&'a Rule> {
    let exe = file_name(exe)?;
    rules.iter().find(|rule| {
        file_name(&rule.exe).is_some_and(|rule_exe| rule_exe.eq_ignore_ascii_case(exe))
    })
}

/// The rule for `exe` and the saved profile it names.
///
/// A rule whose profile no longer exists is ignored here, so callers can treat
/// it as no rule at all.
pub fn rule_and_profile<'a>(
    rules: &'a [Rule],
    exe: &str,
    profiles: &'a [Profile],
) -> Option<(&'a Rule, &'a Profile)> {
    let rule = rule_for(rules, exe)?;
    let profile = profiles::find(profiles, &rule.profile)?;
    Some((rule, profile))
}

/// Add a rule for `exe`, or return why it can't be added.
///
/// The executable is stored as its file name only, and the profile as the
/// saved profile's own spelling. A second rule for the same app is refused.
pub fn add_rule(config: &mut Config, exe: &str, profile: &str) -> Result<(), RuleError> {
    let exe = file_name(exe).ok_or(RuleError::EmptyExe)?.to_owned();
    let profile = profile.trim();
    if profile.is_empty() {
        return Err(RuleError::EmptyProfile);
    }
    let profile = profiles::find(&config.profiles, profile).ok_or(RuleError::UnknownProfile)?;
    if rule_for(&config.per_app.rules, &exe).is_some() {
        return Err(RuleError::DuplicateExe);
    }
    config.per_app.rules.push(Rule {
        exe,
        profile: profile.name.clone(),
    });
    Ok(())
}

/// Add a rule from a name typed by the user.
///
/// Unlike [`add_rule`], which also accepts a full path from the settings file,
/// this refuses folders and names that do not end in `.exe`.
pub fn add_typed_rule(config: &mut Config, exe: &str, profile: &str) -> Result<(), RuleError> {
    let exe = validate_exe_name(exe)?;
    add_rule(config, exe, profile)
}

/// Point the rule for `exe` at another saved profile.
///
/// The profile is stored in the saved profile's own spelling. Returns
/// [`RuleError::MissingRule`] when the app has no rule.
pub fn set_rule_profile(config: &mut Config, exe: &str, profile: &str) -> Result<(), RuleError> {
    let profile = profile.trim();
    if profile.is_empty() {
        return Err(RuleError::EmptyProfile);
    }
    let profile = profiles::find(&config.profiles, profile).ok_or(RuleError::UnknownProfile)?;
    let name = profile.name.clone();
    let rule = config
        .per_app
        .rules
        .iter_mut()
        .find(|rule| same_exe(&rule.exe, exe))
        .ok_or(RuleError::MissingRule)?;
    rule.profile = name;
    Ok(())
}

/// Remove the rule for `exe`, ignoring case and folders.
///
/// Returns whether a rule was removed.
pub fn remove_rule(config: &mut Config, exe: &str) -> bool {
    let Some(index) = config
        .per_app
        .rules
        .iter()
        .position(|rule| same_exe(&rule.exe, exe))
    else {
        return false;
    };
    config.per_app.rules.remove(index);
    true
}

/// Point every rule that uses `old_name` at `new_name`.
///
/// Profile names are compared ignoring case and surrounding spaces, like the
/// rest of the profile list. Returns how many rules changed.
pub fn rename_rule_profiles(config: &mut Config, old_name: &str, new_name: &str) -> usize {
    let mut renamed = 0;
    for rule in &mut config.per_app.rules {
        if same_profile_name(&rule.profile, old_name) {
            rule.profile = new_name.to_owned();
            renamed += 1;
        }
    }
    renamed
}

/// The saved rules, in the order they were added.
pub fn list_rules(config: &Config) -> &[Rule] {
    &config.per_app.rules
}

/// What was active before the first rule applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestorePoint {
    /// The profile that was active, by name.
    Profile(String),
    /// Brightness values when no profile was active, keyed by monitor ID text.
    Brightness(BTreeMap<String, u16>),
}

/// What the app should do after a foreground change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleAction {
    /// Apply this rule's profile.
    Apply {
        /// The matching rule.
        rule: Rule,
        /// The saved profile's name, in its own spelling.
        profile: String,
    },
    /// Put the state from before the first rule back.
    Restore(RestorePoint),
}

/// The active rule, plus the state to restore when it ends.
#[derive(Debug)]
struct ActiveRule {
    rule: Rule,
    restore: RestorePoint,
}

/// The "active rule + what to restore" state machine.
///
/// Entering the first rule remembers `restore`. Switching directly from one
/// rule app to another keeps that original restore point, so leaving the last
/// app puts the user back where they started. Leaving every rule app restores
/// once and clears the state.
#[derive(Debug, Default)]
pub struct RuleState {
    active: Option<ActiveRule>,
}

impl RuleState {
    /// Feed the executable in front.
    ///
    /// `restore` is used only when the first rule starts; an app switch keeps
    /// the restore point captured on the first entry. Returns `None` when the
    /// app is the same rule app as before or no rule changed.
    pub fn on_foreground(
        &mut self,
        exe: &str,
        rules: &[Rule],
        profiles: &[Profile],
        restore: RestorePoint,
    ) -> Option<RuleAction> {
        let Some((rule, profile)) = rule_and_profile(rules, exe, profiles) else {
            return self.leave();
        };
        if self
            .active
            .as_ref()
            .is_some_and(|active| same_rule(&active.rule, rule))
        {
            return None;
        }

        let restore = match self.active.take() {
            Some(active) => active.restore,
            None => restore,
        };
        let rule = rule.clone();
        self.active = Some(ActiveRule {
            rule: rule.clone(),
            restore,
        });
        Some(RuleAction::Apply {
            rule,
            profile: profile.name.clone(),
        })
    }

    /// Leave the active rule, if any, and return what must be restored.
    pub fn leave(&mut self) -> Option<RuleAction> {
        self.active
            .take()
            .map(|active| RuleAction::Restore(active.restore))
    }

    /// The rule in front, if one is active.
    pub fn active_rule(&self) -> Option<&Rule> {
        self.active.as_ref().map(|active| &active.rule)
    }

    /// Keep the active rule and its restore point pointing at a renamed
    /// profile.
    ///
    /// A profile can be renamed while a rule is in front. The restore point
    /// captured before the rule started must follow the new name too, or
    /// leaving the app would fail to put the previous profile back.
    pub fn rename_profile(&mut self, old_name: &str, new_name: &str) {
        let Some(active) = self.active.as_mut() else {
            return;
        };
        if same_profile_name(&active.rule.profile, old_name) {
            active.rule.profile = new_name.to_owned();
        }
        if let RestorePoint::Profile(name) = &mut active.restore
            && same_profile_name(name, old_name)
        {
            *name = new_name.to_owned();
        }
    }
}

/// Whether two rules name the same app and profile, ignoring case and folders.
fn same_rule(left: &Rule, right: &Rule) -> bool {
    same_exe(&left.exe, &right.exe) && same_profile_name(&left.profile, &right.profile)
}

/// Whether two profile names are the same, ignoring case and surrounding space.
fn same_profile_name(left: &str, right: &str) -> bool {
    left.trim().to_lowercase() == right.trim().to_lowercase()
}

/// Whether two executable values name the same file, ignoring case and folders.
fn same_exe(left: &str, right: &str) -> bool {
    match (file_name(left), file_name(right)) {
        (Some(left), Some(right)) => left.eq_ignore_ascii_case(right),
        _ => false,
    }
}

/// The Windows foreground watcher, or an empty watcher on other systems.
///
/// The thread is stopped and joined, and the hook removed, when this value is
/// dropped.
#[derive(Debug)]
pub struct AppWatch {
    events: Option<std::sync::mpsc::Receiver<String>>,
    #[cfg(windows)]
    thread: Option<std::thread::JoinHandle<()>>,
    #[cfg(windows)]
    thread_id: Option<u32>,
}

impl AppWatch {
    /// Start watching foreground changes.
    #[cfg(windows)]
    pub fn start() -> Result<Self, String> {
        platform::start()
    }

    /// Start watching foreground changes.
    ///
    /// This is an empty watcher on systems other than Windows.
    #[cfg(not(windows))]
    pub fn start() -> Result<Self, String> {
        Ok(Self::disabled())
    }

    /// A watcher that never reports anything.
    pub fn disabled() -> Self {
        Self {
            events: None,
            #[cfg(windows)]
            thread: None,
            #[cfg(windows)]
            thread_id: None,
        }
    }

    /// The executable name of the next foreground change, if one arrived.
    pub fn poll(&self) -> Option<String> {
        self.events.as_ref()?.try_recv().ok()
    }
}

impl Drop for AppWatch {
    fn drop(&mut self) {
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

/// The executable in front now, or `None` when no other app has a window.
#[cfg(windows)]
pub fn foreground_exe() -> Option<String> {
    platform::foreground_exe()
}

/// There is no foreground app to report outside Windows.
#[cfg(not(windows))]
pub fn foreground_exe() -> Option<String> {
    None
}

/// Executable names of apps with a visible top-level window, unique and sorted.
#[cfg(windows)]
pub fn running_apps() -> Vec<String> {
    platform::running_apps()
}

/// There are no running apps to list outside Windows.
#[cfg(not(windows))]
pub fn running_apps() -> Vec<String> {
    Vec::new()
}

#[cfg(windows)]
mod platform {
    use std::collections::BTreeMap;
    use std::sync::{Mutex, OnceLock, mpsc};
    use std::thread;

    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
    use windows::Win32::System::Threading::{
        GetCurrentProcessId, GetCurrentThreadId, OpenProcess, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };
    use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, EVENT_SYSTEM_FOREGROUND, EnumWindows, GetForegroundWindow, GetMessageW,
        GetWindowThreadProcessId, IsWindowVisible, MSG, PM_NOREMOVE, PeekMessageW,
        PostThreadMessageW, TranslateMessage, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
        WM_QUIT,
    };
    use windows::core::{BOOL, PWSTR};

    use super::{AppWatch, file_name};

    /// The callback has no user data, so the sender lives here.
    static SENDER: OnceLock<Mutex<Option<mpsc::Sender<String>>>> = OnceLock::new();

    /// Create the hook and start its message loop on a new thread.
    pub fn start() -> Result<AppWatch, String> {
        let (events, receiver) = mpsc::channel();
        let (ready, is_ready) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("lumenix-app-watch".into())
            .spawn(move || run(events, &ready))
            .map_err(|error| format!("cannot start the app watch thread: {error}"))?;

        match is_ready.recv() {
            Ok(Ok(thread_id)) => Ok(AppWatch {
                events: Some(receiver),
                thread: Some(thread),
                thread_id: Some(thread_id),
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => {
                let _ = thread.join();
                Err("the app watch thread stopped before it was ready".into())
            }
        }
    }

    /// Ask the watcher thread to leave its message loop.
    pub fn stop(thread_id: u32) {
        // SAFETY: the ready message is sent after the hook exists and the
        // thread has a message queue, so WM_QUIT reaches GetMessage.
        let _ = unsafe { PostThreadMessageW(thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
    }

    /// The watcher thread: install the hook, report readiness, then pump.
    fn run(sender: mpsc::Sender<String>, ready: &mpsc::SyncSender<Result<u32, String>>) {
        let hook = match install_hook(sender) {
            Ok(hook) => hook,
            Err(error) => {
                let _ = ready.send(Err(error));
                return;
            }
        };

        // Create this thread's message queue before reporting ready, so a
        // stop posted immediately after start cannot be lost.
        let mut message = MSG::default();
        // SAFETY: `message` is a valid MSG; PM_NOREMOVE leaves the queue alone.
        let _ = unsafe { PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE) };

        // SAFETY: no pointers; this returns the current thread's ID.
        let thread_id = unsafe { GetCurrentThreadId() };
        let _ = ready.send(Ok(thread_id));

        message_loop();

        // SAFETY: `hook` is the hook this thread installed and still owns.
        let _ = unsafe { UnhookWinEvent(hook) };
        clear_sender();
    }

    /// Install the foreground hook and keep its sender for the callback.
    fn install_hook(sender: mpsc::Sender<String>) -> Result<HWINEVENTHOOK, String> {
        if let Ok(mut slot) = sender_slot().lock() {
            *slot = Some(sender);
        } else {
            return Err("the app watch sender is poisoned".into());
        }

        // SAFETY: the callback is a valid function pointer, the hook is
        // process-wide and out-of-context, and the flags skip our own windows.
        let hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(callback),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        if hook.0.is_null() {
            clear_sender();
            return Err("cannot watch for foreground changes".into());
        }
        Ok(hook)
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

    /// The hook callback: turn a foreground window into its executable name.
    unsafe extern "system" fn callback(
        _hook: HWINEVENTHOOK,
        event: u32,
        hwnd: HWND,
        _idobject: i32,
        _idchild: i32,
        _thread: u32,
        _time: u32,
    ) {
        if event != EVENT_SYSTEM_FOREGROUND || hwnd.0.is_null() {
            return;
        }
        let pid = process_id(hwnd);
        if pid == 0 || pid == unsafe { GetCurrentProcessId() } {
            return;
        }
        if let Some(exe) = exe_for_pid(pid) {
            emit(exe);
        }
    }

    /// The executable in front now.
    pub fn foreground_exe() -> Option<String> {
        // SAFETY: GetForegroundWindow only reads the current foreground window.
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.0.is_null() {
            return None;
        }
        let pid = process_id(hwnd);
        if pid == 0 || pid == unsafe { GetCurrentProcessId() } {
            return None;
        }
        exe_for_pid(pid)
    }

    /// Executable names of apps with a visible top-level window, unique and
    /// sorted, ignoring case.
    pub fn running_apps() -> Vec<String> {
        let mut found = BTreeMap::new();
        // SAFETY: `found` lives for the whole call and the callback only writes
        // to it. EnumWindows only enumerates top-level windows.
        let _ = unsafe {
            EnumWindows(
                Some(enum_window),
                LPARAM((&mut found as *mut BTreeMap<String, String>) as isize),
            )
        };
        found.into_values().collect()
    }

    /// Collect one visible window's process.
    unsafe extern "system" fn enum_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: all arguments come straight from Windows.
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            return BOOL(1);
        }
        let pid = process_id(hwnd);
        if pid == 0 || pid == unsafe { GetCurrentProcessId() } {
            return BOOL(1);
        }
        if let Some(exe) = exe_for_pid(pid) {
            // SAFETY: `running_apps` passes a pointer to its live map.
            let found = unsafe { &mut *(lparam.0 as *mut BTreeMap<String, String>) };
            found.entry(exe.to_lowercase()).or_insert(exe);
        }
        BOOL(1)
    }

    /// The process ID that owns a window.
    fn process_id(hwnd: HWND) -> u32 {
        let mut pid = 0;
        // SAFETY: `hwnd` comes from Windows and `pid` is a valid out pointer.
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        pid
    }

    /// The executable file name of a process.
    fn exe_for_pid(pid: u32) -> Option<String> {
        // SAFETY: OpenProcess only opens the requested process. The handle is
        // closed before returning.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;

        let mut buffer = vec![0u16; 32_768];
        let mut length = buffer.len() as u32;
        // SAFETY: the buffer is valid for `length` UTF-16 units, and Windows
        // writes at most that many before updating `length`.
        let result = unsafe {
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                PWSTR(buffer.as_mut_ptr()),
                &mut length,
            )
        };
        // SAFETY: `handle` was opened by OpenProcess above and is owned here.
        let _ = unsafe { CloseHandle(handle) };
        result.ok()?;

        let path = String::from_utf16_lossy(&buffer[..length as usize]);
        Some(file_name(&path)?.to_owned())
    }

    /// Send one executable name to the UI thread. A closed receiver just means
    /// the app is shutting down.
    fn emit(exe: String) {
        if let Ok(slot) = sender_slot().lock()
            && let Some(sender) = slot.as_ref()
        {
            let _ = sender.send(exe);
        }
    }

    fn sender_slot() -> &'static Mutex<Option<mpsc::Sender<String>>> {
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

    use super::*;
    use crate::config::MonitorValues;

    fn profile(name: &str) -> Profile {
        Profile {
            name: name.into(),
            include_colour: false,
            monitors: BTreeMap::from([(
                "MON-1".to_owned(),
                MonitorValues {
                    brightness: Some(40),
                    ..MonitorValues::default()
                },
            )]),
        }
    }

    fn rule(exe: &str, profile: &str) -> Rule {
        Rule {
            exe: exe.into(),
            profile: profile.into(),
        }
    }

    fn levels(value: u16) -> RestorePoint {
        RestorePoint::Brightness(BTreeMap::from([("MON-1".to_owned(), value)]))
    }

    #[test]
    fn matching_ignores_case_and_folders() {
        let rules = vec![rule("game.exe", "Gaming")];

        assert_eq!(
            rule_for(&rules, "GAME.EXE").map(|rule| rule.profile.as_str()),
            Some("Gaming")
        );
        assert_eq!(
            rule_for(&rules, r"C:\Games\Game.EXE").map(|rule| rule.profile.as_str()),
            Some("Gaming")
        );
        assert!(rule_for(&rules, "launcher.exe").is_none());
        assert!(rule_for(&rules, "").is_none());

        // A rule may also be stored with a full path.
        let rules = vec![rule(r"C:\Games\game.exe", "Gaming")];
        assert_eq!(
            rule_for(&rules, "game.exe").map(|rule| rule.profile.as_str()),
            Some("Gaming")
        );
        assert_eq!(
            rule_for(&rules, r"D:\Other\GAME.EXE").map(|rule| rule.profile.as_str()),
            Some("Gaming")
        );
    }

    #[test]
    fn a_rule_without_its_profile_is_ignored() {
        let rules = vec![rule("game.exe", "Gaming"), rule("work.exe", "Work")];
        let profiles = vec![profile("Gaming")];

        let found = rule_and_profile(&rules, "game.exe", &profiles);
        assert_eq!(
            found.map(|(rule, profile)| (rule.exe.as_str(), profile.name.as_str())),
            Some(("game.exe", "Gaming"))
        );
        assert!(rule_and_profile(&rules, "work.exe", &profiles).is_none());
        assert!(rule_and_profile(&rules, "missing.exe", &profiles).is_none());
    }

    #[test]
    fn rules_can_be_added_listed_and_removed() {
        let mut config = Config {
            profiles: vec![profile("Gaming"), profile("Work")],
            ..Config::default()
        };

        assert_eq!(
            add_rule(&mut config, r"C:\Games\game.exe", "gaming"),
            Ok(())
        );
        assert_eq!(list_rules(&config), [rule("game.exe", "Gaming")]);
        assert_eq!(
            add_rule(&mut config, "GAME.EXE", "Work"),
            Err(RuleError::DuplicateExe)
        );
        assert_eq!(
            add_rule(&mut config, "work.exe", "Missing"),
            Err(RuleError::UnknownProfile)
        );
        assert_eq!(
            add_rule(&mut config, "work.exe", "  "),
            Err(RuleError::EmptyProfile)
        );
        assert_eq!(
            add_rule(&mut config, "  ", "Work"),
            Err(RuleError::EmptyExe)
        );

        assert_eq!(add_rule(&mut config, "work.exe", "Work"), Ok(()));
        assert_eq!(
            list_rules(&config),
            [rule("game.exe", "Gaming"), rule("work.exe", "Work")]
        );

        assert!(remove_rule(&mut config, r"D:\Apps\GAME.EXE"));
        assert_eq!(list_rules(&config), [rule("work.exe", "Work")]);
        assert!(!remove_rule(&mut config, "game.exe"));
    }

    #[test]
    fn typed_names_must_be_a_bare_exe_file_name() {
        assert_eq!(validate_exe_name("game.exe"), Ok("game.exe"));
        assert_eq!(validate_exe_name("  GAME.EXE  "), Ok("GAME.EXE"));

        assert_eq!(validate_exe_name(""), Err(RuleError::EmptyExe));
        assert_eq!(validate_exe_name("   "), Err(RuleError::EmptyExe));
        assert_eq!(validate_exe_name("game"), Err(RuleError::MissingExtension));
        assert_eq!(validate_exe_name(".exe"), Err(RuleError::MissingExtension));
        assert_eq!(
            validate_exe_name("game.exe.txt"),
            Err(RuleError::MissingExtension)
        );
        assert_eq!(
            validate_exe_name(r"C:\Games\game.exe"),
            Err(RuleError::HasFolders)
        );
        assert_eq!(
            validate_exe_name("C:/Games/game.exe"),
            Err(RuleError::HasFolders)
        );
    }

    #[test]
    fn typed_rules_round_trip_and_duplicates_are_refused() -> Result<(), Box<dyn std::error::Error>>
    {
        let mut config = Config {
            profiles: vec![profile("Gaming"), profile("Work")],
            ..Config::default()
        };

        assert_eq!(add_typed_rule(&mut config, "game.exe", "gaming"), Ok(()));
        assert_eq!(
            add_typed_rule(&mut config, "GAME.EXE", "Work"),
            Err(RuleError::DuplicateExe)
        );
        assert_eq!(
            add_typed_rule(&mut config, r"C:\Games\game.exe", "Work"),
            Err(RuleError::HasFolders)
        );
        assert_eq!(
            add_typed_rule(&mut config, "game", "Work"),
            Err(RuleError::MissingExtension)
        );

        // A saved rule comes back from the settings file unchanged.
        let text = toml::to_string(&config)?;
        let mut loaded: Config = toml::from_str(&text)?;
        assert_eq!(list_rules(&loaded), [rule("game.exe", "Gaming")]);

        assert_eq!(set_rule_profile(&mut loaded, "GAME.EXE", "work"), Ok(()));
        assert_eq!(list_rules(&loaded), [rule("game.exe", "Work")]);
        assert_eq!(
            set_rule_profile(&mut loaded, "game.exe", "Missing"),
            Err(RuleError::UnknownProfile)
        );
        assert_eq!(
            set_rule_profile(&mut loaded, "missing.exe", "Work"),
            Err(RuleError::MissingRule)
        );

        let text = toml::to_string(&loaded)?;
        let mut reloaded: Config = toml::from_str(&text)?;
        assert_eq!(list_rules(&reloaded), [rule("game.exe", "Work")]);

        assert!(remove_rule(&mut reloaded, "game.exe"));
        assert!(list_rules(&reloaded).is_empty());
        let text = toml::to_string(&reloaded)?;
        let empty: Config = toml::from_str(&text)?;
        assert!(list_rules(&empty).is_empty());
        Ok(())
    }

    #[test]
    fn renaming_a_profile_updates_every_rule_that_uses_it() {
        let mut config = Config {
            per_app: PerAppConfig {
                rules: vec![
                    rule("game.exe", "Gaming"),
                    rule("launcher.exe", "gaming"),
                    rule("work.exe", "Work"),
                ],
            },
            ..Config::default()
        };

        assert_eq!(rename_rule_profiles(&mut config, "GAMING", "Play"), 2);
        assert_eq!(
            list_rules(&config),
            [
                rule("game.exe", "Play"),
                rule("launcher.exe", "Play"),
                rule("work.exe", "Work"),
            ]
        );

        assert_eq!(rename_rule_profiles(&mut config, "Missing", "Nope"), 0);
        assert_eq!(list_rules(&config).len(), 3);
    }

    #[test]
    fn renaming_a_profile_updates_the_active_rule_and_restore_point() {
        let rules = vec![rule("game.exe", "Gaming")];
        let profiles = vec![profile("Gaming"), profile("Day")];
        let mut state = RuleState::default();
        state.on_foreground(
            "game.exe",
            &rules,
            &profiles,
            RestorePoint::Profile("Day".into()),
        );

        state.rename_profile("gaming", "Play");
        state.rename_profile("DAY", "Home");

        assert_eq!(
            state.active_rule().map(|rule| rule.profile.as_str()),
            Some("Play")
        );
        match state.active.as_ref().map(|active| &active.restore) {
            Some(RestorePoint::Profile(name)) => assert_eq!(name, "Home"),
            other => panic!("expected a profile restore point, got {other:?}"),
        }

        // Other names, including a brightness restore point, stay untouched.
        state.rename_profile("Other", "Nope");
        assert_eq!(
            state.active_rule().map(|rule| rule.profile.as_str()),
            Some("Play")
        );

        let mut state = RuleState::default();
        state.on_foreground("game.exe", &rules, &profiles, levels(40));
        state.rename_profile("Gaming", "Play");
        assert_eq!(state.leave(), Some(RuleAction::Restore(levels(40))));
    }

    #[test]
    fn entering_a_rule_app_applies_its_profile() {
        let rules = vec![rule("game.exe", "Gaming")];
        let profiles = vec![profile("Gaming")];
        let mut state = RuleState::default();

        let action = state.on_foreground(
            "game.exe",
            &rules,
            &profiles,
            RestorePoint::Profile("Day".into()),
        );

        assert_eq!(
            action,
            Some(RuleAction::Apply {
                rule: rule("game.exe", "Gaming"),
                profile: "Gaming".into(),
            })
        );
        assert_eq!(
            state.active_rule().map(|rule| rule.exe.as_str()),
            Some("game.exe")
        );

        // Another event for the same app must not reapply the profile.
        assert_eq!(
            state.on_foreground(
                "game.exe",
                &rules,
                &profiles,
                RestorePoint::Profile("ignored".into()),
            ),
            None
        );
    }

    #[test]
    fn leaving_restores_the_previous_profile_or_brightness() {
        let rules = vec![rule("game.exe", "Gaming")];
        let profiles = vec![profile("Gaming")];
        let mut state = RuleState::default();

        state.on_foreground(
            "game.exe",
            &rules,
            &profiles,
            RestorePoint::Profile("Day".into()),
        );
        assert_eq!(
            state.on_foreground("explorer.exe", &rules, &profiles, levels(99)),
            Some(RuleAction::Restore(RestorePoint::Profile("Day".into())))
        );
        assert!(state.leave().is_none());

        let mut state = RuleState::default();
        state.on_foreground("game.exe", &rules, &profiles, levels(50));
        assert_eq!(
            state.on_foreground("explorer.exe", &rules, &profiles, levels(99)),
            Some(RuleAction::Restore(levels(50)))
        );
    }

    #[test]
    fn switching_rule_apps_keeps_the_original_restore_point() {
        let rules = vec![rule("game.exe", "Gaming"), rule("work.exe", "Work")];
        let profiles = vec![profile("Gaming"), profile("Work")];
        let mut state = RuleState::default();

        assert!(matches!(
            state.on_foreground("game.exe", &rules, &profiles, levels(40)),
            Some(RuleAction::Apply { .. })
        ));
        assert_eq!(
            state.on_foreground("work.exe", &rules, &profiles, levels(99)),
            Some(RuleAction::Apply {
                rule: rule("work.exe", "Work"),
                profile: "Work".into(),
            })
        );
        assert_eq!(
            state.on_foreground("explorer.exe", &rules, &profiles, levels(99)),
            Some(RuleAction::Restore(levels(40)))
        );
    }

    #[test]
    fn leaving_a_rule_twice_restores_only_once() {
        let rules = vec![rule("game.exe", "Gaming")];
        let profiles = vec![profile("Gaming")];
        let mut state = RuleState::default();

        state.on_foreground("game.exe", &rules, &profiles, levels(40));
        assert_eq!(state.leave(), Some(RuleAction::Restore(levels(40))));
        assert!(state.leave().is_none());
    }

    #[test]
    fn a_missing_profile_acts_like_no_rule() {
        let rules = vec![rule("game.exe", "Gaming")];
        let profiles = vec![profile("Gaming")];
        let mut state = RuleState::default();

        state.on_foreground("game.exe", &rules, &profiles, levels(40));

        // The rule is still there, but its profile has gone.
        assert_eq!(
            state.on_foreground("game.exe", &rules, &[], levels(99)),
            Some(RuleAction::Restore(levels(40)))
        );
        assert!(state.active_rule().is_none());
    }
}
