# Architecture

Lumenix is a Windows tray app written in Rust with a Slint UI. All logic lives in the library crate (`src/lib.rs`) so it can be unit-tested; `src/main.rs` only chooses between the tray app and the command line. This page is for contributors who want to find their way around the code.

![Settings → Monitors](media/settings-monitors.png)

## Module map

### App and UI

| Module | What it does |
| --- | --- |
| `src/main.rs` | Entry point: loads quirks, parses arguments, runs the tray app or a `--list` / `--get` / `--set` / `--locate` command. |
| `src/lib.rs` | Library root that exports the modules below. |
| `src/app.rs` | Builds the Slint windows, tray icon and timers, handles UI callbacks, owns app state and sends `Command`s to the worker. |
| `src/tray.rs` | Notification-area icon and right-click menu (`tray-icon`), polled on the UI thread. |
| `src/tray_scroll.rs` | Wheel-over-tray-icon brightness changes: low-level mouse hook while the pointer is over the icon, plus pure step logic. |
| `src/window_style.rs` | Windows 11 flyout styling and positioning (rounded corners, Acrylic, dark mode, taskbar corner). |
| `src/osd.rs` | On-screen brightness popup: borderless click-through pills, placement maths and fade timer on the UI thread. |
| `src/settings_window.rs` | Pure helpers for the Settings window: version, update summary text and location date text. |
| `src/changelog.rs` | Embeds `CHANGELOG.md` and parses it for the built-in **What's new** list. |
| `src/theme.rs` | Resolves light/dark theme and accent colour from the Windows registry, with WCAG contrast maths. |
| `src/controls.rs` | Turns a worker `MonitorState` into card data and keeps the colour preset / RGB gain rules. No I/O. |
| `src/monitors_page.rs` | Builds the **Settings → Monitors** rows and report data from worker monitor states. No I/O. |
| `src/monitor_report.rs` | Formats monitor and hub reports, strips serial numbers, builds GitHub issue links and copies to the clipboard. |
| `src/cli.rs` | Argument parsing and CLI commands, and `create_backends` (also used by the app to build the real or fake backends). |

The Slint UI is in `ui/`: `app.slint`, `flyout.slint`, `settings.slint`, `osd.slint`, `theme.slint` and the pages under `ui/settings/`. `app.rs` includes them with `slint::include_modules!()`.

### Worker, state and features

| Module | What it does |
| --- | --- |
| `src/worker.rs` | Owns the backend thread: monitor refresh, commands, coalesced writes, retries, read-back and events to the UI. |
| `src/arbiter.rs` | Pure brightness arbiter: keeps the newest claim per source per monitor and decides which source wins. Never writes a monitor. |
| `src/features.rs` | The `Feature` list, names, groups, defaults, on/off flags and where each flag lives in the config. |
| `src/config.rs` | Reads and writes `%APPDATA%\Lumenix\config.toml`: forgiving load, atomic save, `SaveDebounce` and all persisted sections. |
| `src/hotkeys.rs` | Parses and formats key strings and registers global hotkeys on Windows (`RegisterHotKey`, no keyboard hook). |
| `src/schedule.rs` | Auto brightness maths: sun mode (sunrise/sunset with fades), schedule mode, pause policy and `LocalDateTime`. |
| `src/idle.rs` | Idle dimming state machine, last-input timestamp (`GetLastInputInfo`) and full-screen app check. |
| `src/input_power.rs` | Input switching and monitor power actions: capability checks, one-time confirmations and wake-on-input bookkeeping. |
| `src/linked.rs` | Linked brightness master and per-monitor offsets, with 0-100 clamping. Pure logic. |
| `src/profiles.rs` | Named profiles: capture, validation, ordering and safe apply commands. |
| `src/app_watch.rs` | Per-app profiles: foreground watcher thread and the rule / restore state machine. |
| `src/autostart.rs` | **Start with Windows**: the per-user value under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, or the `LumenixStartup` startup task in the Store build. |
| `src/location.rs` | One-shot approximate Windows location request, rounded to two decimals (about 1 km) and run on a background thread. |
| `src/system_events.rs` | Hidden-window thread for sleep/wake, display, device and shutdown (`WM_QUERYENDSESSION`, `WM_ENDSESSION`, `WM_CLOSE`) broadcasts, plus the debounced restore plan. |
| `src/updater.rs` | The only network call: background update check and signed installer download/install. Switched off in the Store build. |
| `src/store_version.rs` | Turns the Cargo version into the four-part version that the Microsoft Store package needs. Pure logic. |

### Monitor layer (`src/monitors/`)

| Module | What it does |
| --- | --- |
| `src/monitors/mod.rs` | Core monitor types (`MonitorId`, `BackendKind`, `VcpCode`, `VcpValue`, `Error`), the `Backend` trait and `check_write`. |
| `src/monitors/ddc.rs` | DDC/CI backend over Windows `dxva2`: enumeration, device-path IDs, capabilities and VCP reads/writes; marks non-answering screens silent. |
| `src/monitors/wmi.rs` | Laptop panel backend over WMI `root\wmi`, brightness only; uses the same device-path ID form and listens for Windows brightness events. |
| `src/monitors/usb_hid.rs` | USB HID backend for known Apple and LG monitors, brightness only; matches a Windows display by EDID. |
| `src/monitors/software_dim.rs` | Software brightness fallback: gamma ramp first, dark overlay if Windows refuses it, 20 % floor and always-restorable state. |
| `src/monitors/hdr.rs` | HDR detection and Windows SDR content brightness reads/writes over DisplayConfig, with read-only fallback. |
| `src/monitors/probe.rs` | Auto-detect probe plan and execution, model cache key, `ProbeResult`, `PROBE_VERSION` and the restore safety net. |
| `src/monitors/quirks.rs` | Per-model quirk schema, built-in and user database loading, EDID/model lookup and pure `apply`. |
| `src/monitors/caps.rs` | Tolerant MCCS capabilities string parser: model, type, MCCS version, supported VCP codes and allowed values. |
| `src/monitors/details.rs` | Read-only monitor details for **Settings → Monitors** and reports: firmware, usage hours, display technology and unknown codes. Pure formatting. |
| `src/monitors/identity.rs` | Real maker and model names from the monitor's EDID (WMI `WmiMonitorID`), used instead of "Generic PnP Monitor". |
| `src/monitors/connection.rs` | Read-only connection detection: adapter, DisplayConfig output technology and paths mapped to `Connection` labels and explanations. |
| `src/monitors/vendor.rs` | Picture controls (display mode, sharpness, gamma, vendor codes `0xE0`-`0xFF`) and their checked writes. |
| `src/monitors/inputs.rs` | Input source `0x60` and power mode `0xD6` helpers: allowed values, names and next-input / power values. Pure logic. |
| `src/monitors/fake.rs` | In-memory `FakeBackend` and `FakeMonitor` for tests and `--fake` runs; can simulate failures, silence and slow replies. |

## Threads and timers

The UI thread never talks to a monitor. Every slow call (DDC/CI, WMI, USB HID, HDR, connection detection, software dimming) runs on the worker thread or a helper thread, and results come back over channels.

### UI thread

The main thread runs the Slint event loop and owns all Slint windows, the tray icon, the theme watcher, the OSD manager, the global hotkey manager and the Settings/flyout state. Slint `Timer`s do the periodic work:

- Every 30 ms: drain worker events into the cards, poll system events, save the config when due, poll idle dimming and per-app profiles, refresh the theme/update state and sync the windows.
- Every 30 ms on the tray timer: handle tray clicks/menu actions, global hotkeys and tray-scroll steps.
- Every 2 s: run one auto brightness tick (the target is recomputed every 30 s).
- While the flyout is open: 100 ms focus and size checks, plus the short style retry when the window is first shown.

The UI only queues `Command`s with `WorkerHandle::send`; it never waits for an IPC reply or a disk write.

### Worker thread

`Worker::spawn_configured` starts one named thread, `lumenix-worker`. It owns every `Backend` (DDC/CI, WMI, USB HID and per-monitor software backends) and the whole monitor state:

- it listens for `Command`s on an `mpsc` channel and sends `Event`s back;
- it coalesces rapid slider writes: the `WriteQueue` keeps only the newest value for each `(MonitorId, VcpCode)` and allows at most one write per `DEFAULT_WRITE_INTERVAL` (50 ms);
- it retries a failed read or write once when the backend returns `NoResponse`;
- after the last write of a control it reads the value back and reports what the monitor really has;
- it polls backends that watch Windows brightness changes every 100 ms and forwards them as `ExternalBrightness` without writing them back.

When the app exits, the UI saves the config, sends `Command::Shutdown`, and the worker writes any queued values before the thread is joined.

### Helper threads

| Thread | Job |
| --- | --- |
| `lumenix-wmi-events` | Subscribes to `WmiMonitorBrightnessEvent` so Windows-side laptop brightness changes reach the worker. Started by the WMI backend when a panel is enumerated. |
| `lumenix-system-events` | Hidden Win32 window pumping `WM_POWERBROADCAST`, `WM_DISPLAYCHANGE`, `WM_DEVICECHANGE`, `WM_QUERYENDSESSION`, `WM_ENDSESSION` and `WM_CLOSE`; forwards small events to the UI and waits up to 2 s on `WM_ENDSESSION` for the UI thread to finish saving. |
| `lumenix-app-watch` | Installs a `SetWinEventHook` foreground watcher while **Per-app profiles** is on and forwards only the executable file name. |
| `lumenix-software-dim` | Owns the dark overlay windows when software dimming falls back from the gamma ramp; started only when an overlay is first needed. |
| `lumenix-update-check` | Runs one HTTPS update check and sends the result back. |
| `lumenix-update-install` | Downloads and verifies the update, then launches the installer. |
| `lumenix-autostart` | Store build only: reads or changes the Windows startup task and sends the result back. |
| `lumenix-hub-scan` | Lists present USB hubs, Billboard and DisplayLink devices for the hub report. |
| `lumenix-app-list` | Lists visible apps for the **Settings → Profiles → Per-app profiles** picker. |
| Location request | Calls the Windows geolocation API off the UI thread when sunrise/sunset mode needs a position. |
| Startup gamma recovery | Calls `software_dim::recover_crashed_gamma()` on a short thread at startup to reset any gamma ramp left modified by a previous crash. |

The tray-scroll mouse hook callback runs on the UI message loop; it only forwards wheel deltas and does no monitor work.

## Slider change flow

A brightness slider uses the callback `on_brightness_changed` in `src/app.rs`. The path for one change is:

1. Slint calls the callback with the card index and the new slider value. The UI looks up the card's `MonitorId` (never its list position) and clamps the value to the card's brightness maximum.
2. The UI applies the auto brightness pause policy (`pause_auto_for_manual_change`), then `apply_manual_brightness` updates the card at once so dragging and repeated hotkeys feel responsive, records the new value in the config and registers a `Manual` claim in the brightness arbiter.
3. The UI sends `Command::SetBrightness { id, value }` through the worker channel. No backend is touched on the UI thread.
4. The worker queues the write in its `WriteQueue` keyed by `(MonitorId, 0x10)`. New slider values for the same monitor and code replace the queued value, so only the newest one is written, at most once every 50 ms.
5. When the write is due, the worker calls `Backend::set_brightness` on the backend that owns the monitor (the default trait method forwards to `set_vcp(0x10)`; WMI, USB HID and software dimming override it). The backend checks range and safety rules first.
6. The worker reads the value back 60 ms later (`READ_BACK_DELAY`), unless a newer value arrived first. So while a slider moves, a slow monitor only gets writes. If the monitor still answers with another value, the worker asks up to three more times, 200 ms apart, before it accepts that value as clamped or rounded. It also sends the value once more in between, because a busy monitor can silently drop a write. Input and power are read back once and never sent twice. Then it sends `Event::Value`, or `Event::Error` if something failed.
7. The 30 ms UI timer drains the event, remembers the value in the config (debounced), updates the card model with the read-back value and redraws the row. A monitor's own buttons or Windows' brightness keys arrive separately as `Event::ExternalBrightness` and are never written back.

`WriteTracker` counts, per control, which writes are sent and which are confirmed. While one is on its way, the UI ignores other values for that control (`is_write_waiting`), so a late reply can't pull the slider back.

Contrast, colour preset, RGB gains, picture controls, input and power follow the same pattern with `Command::SetVcp` and `Event::Value` / `Event::Error`. The SDR brightness slider uses `Command::SetSdrLevel` through the same queue and gets `Event::HdrState` back.

`set_row` reuses the lists a card already shows (`keep_lists`). Slint rebuilds every item of a replaced list, which would destroy a picture slider during a drag. The DDC/CI backend also remembers the newest maximum each monitor reported per code until the monitors are listed again, so a write doesn't have to ask for it every time.

## Brightness arbiter

`src/arbiter.rs` decides which brightness request wins when more than one part of Lumenix wants to set a screen. It is pure bookkeeping: it never writes a monitor, and the callers send the winning level to the worker.

Each monitor has a set of claims, one per `Source`. The `Source` enum order is the priority:

1. `Manual` - a slider, hotkey, tray scroll or profile the user chose.
2. `Idle` - idle dimming.
3. `PerApp` - a per-app profile.
4. `Auto` - auto brightness.

The highest active claim wins. A new request from the same source replaces that source's previous claim. A source that turns off releases its claims so the next source can take over. Claim levels are clamped to 0-100. A claim can carry an expiry time (`until`). Manual claims expire at the end of the auto brightness pause policy when it is one hour or the next sunrise/sunset or schedule point; choosing to turn auto brightness off when changing brightness leaves the manual claim open-ended and switches auto brightness off. Expired claims are ignored at once and removed by `expire`.

```mermaid
flowchart TD
    Manual["Manual (slider, hotkey, profile)"] -->|"released or expired"| Idle["Idle dimming"]
    Idle -->|"inactive"| PerApp["Per-app profiles"]
    PerApp -->|"inactive"| Auto["Auto brightness"]
```

If the highest source has no active claim, the next source down wins. If no source has a claim, `level_for` returns `None` and the caller leaves the monitor alone. The arbiter also tracks the auto brightness `Pause` state and is cleared when auto brightness or the app state is reset.

## Monitor discovery

Real runs create three backends in `cli::create_backends`: `DdcBackend` (external monitors), `WmiBackend` (laptop panels) and `UsbHidBackend` (USB monitors). `--fake` uses one `FakeBackend` instead. `Command::Refresh` (sent at startup, when a relevant feature switch changes, after wake/replug and after **Probe again**) runs discovery on the worker:

1. Each backend enumerates its monitors. When **USB monitors** is off, the USB backend is skipped before enumeration.
2. Monitors are identified by `MonitorId`, a stable device interface path such as `\\?\DISPLAY#ABC1234#...`. IDs never depend on list order. DDC/CI uses the Windows device path; WMI builds the same path form from its instance name so a laptop panel keeps one ID across backends; USB HID matches a Windows display by EDID and uses its own device path as a fallback ID if no display matches.
3. Duplicate IDs from two backends are kept once. A backend that can control the monitor wins over one that only sees it as silent (for example WMI over a silent DDC/CI duplicate).
4. A monitor's connection is detected read-only on the worker (`connection::detect`). DisplayLink cannot carry hardware control; its explanation is shown on the card. Other connection types get an explanatory note when hardware control may be limited.
5. The quirks database is looked up by EDID first (manufacturer and product code from the device path) and then by model name. A quirk's friendly name replaces the Windows name.
6. Capabilities are read and parsed, then the quirk is applied (hide/add codes, names, max overrides, vendor codes and so on). A monitor with no capabilities string or one that fails to parse gets the safe probe fallback.
7. **Auto-detect** probes the model unless a current cached result exists; unsupported controls are removed from the card's capabilities. Controls are then read (`contrast`, preset, gains, input, picture controls) and only the ones that worked are offered.
8. If the monitor cannot be controlled in hardware (DisplayLink, no DDC/CI answer, or a silent backend entry) and **Software dimming** is on, the worker attaches a `SoftwareDimBackend` for that monitor. The card gets the `Software` badge and the DDC/CI or connection tip. If **Software dimming** is off, the card is still listed but has no hardware controls. A `software_brightness` quirk sends only brightness through software while the rest of the card stays on DDC/CI.

Silent screens are rechecked on the next refresh with one cheap brightness read; if the monitor answers again it returns to hardware controls. Silent screens are never probed and never cached.

Software dimming scales the display gamma ramp first. If Windows refuses the ramp (DisplayLink, HDR, some drivers), it uses a dark click-through overlay window for that screen only. Effective brightness never goes below 20 %. The original gamma ramp is restored when brightness returns to 100 %, when **Software dimming** is turned off and when Lumenix exits; a flag file lets `recover_crashed_gamma` reset it after a crash.

The worker emits `Event::Monitors(Vec<MonitorState>)`. The UI builds one card per monitor from that state, and **Settings → Monitors** and reports read the same state through `src/monitors_page.rs`.

## Probe and cache

A monitor's capabilities string is only a claim, so **Auto-detect** (on by default) probes each model once on the worker thread. `src/monitors/probe.rs` defines the safe plan:

- Write-back codes: brightness `0x10`, contrast `0x12`, colour preset `0x14`, RGB gains `0x16`/`0x18`/`0x1A`, sharpness `0x87` and gamma `0x72`. Each is read once, written back with the value just read and read again. It counts as working only when all three calls succeed and `current` is unchanged, so the probe never changes anything visible.
- RGB gains are only test-written when the current colour preset is already Custom (`0x0B`) or the monitor has no `0x14` control. Otherwise writing a gain would switch the preset to Custom, so the gains are read only and count as working when the read succeeds.
- Read-only codes: input `0x60`, power mode `0xD6`, display mode `0xDC` and quirk-listed vendor picture codes (`0xE0`-`0xFF`) are read and never test-written.
- Factory reset `0x04` is never read or written. `write_back_unchanged` and `read_works` refuse it explicitly as well.
- After the checks, `restore_changed_values` re-reads every write-back code that was read at the start and puts back any value that changed, with the colour preset restored last (after the gains).

If a monitor has a missing, empty or unparseable capabilities string, `probe::plan` selects the fallback: read the common write-back codes first, test-write only the ones that read successfully, and read `0x60` and `0xDC` (not `0xD6`). Quirk additions are included in the probe plan; quirk hides are never touched.

Results are cached per model in `config.toml` under `[probe.<model key>]`. The key comes from `probe::model_key`: the 7-character EDID key from the device path (for example `ABC1234`), else the model from the capabilities string, else the monitor ID. `ProbeResult` stores the sorted working codes, the probe time and `PROBE_VERSION`. A cached result from an older version is ignored and probed again. The worker never stores a result with no working codes, and silent screens are not probed or cached.

When the worker finishes a fresh probe it sends `Event::Probe`, and the UI stores the result and debounces the config save. **Probe again** (`Command::Probe`) always talks to the monitor, uses the same effective plan for that monitor, updates the cache when it finds working codes and refreshes the card. Turning **Auto-detect** off skips probing and trusts capabilities plus quirks.

## Quirks database

The built-in quirks live in `quirks/*.toml` and are compiled into the app with `include_str!` (`src/monitors/quirks.rs`). At startup `main.rs` calls `quirks::init()`, which loads the built-ins and then `%APPDATA%\Lumenix\quirks.toml` if it exists. A missing user file adds nothing; a bad or unreadable user file is logged and ignored so it can never stop the app from starting.

User entries win over built-in entries that target the same model name (case-insensitive) or the same EDID manufacturer/product pair. The worker takes a copy of the database in `WorkerOptions::from_config` and refreshes never touch the file system.

Lookup tries EDID manufacturer + product code first, then model name (trimmed, case-insensitive). If the Windows name yields no match, the worker tries the model from the parsed capabilities string once it has read it.

`quirks::apply` is pure and turns parsed capabilities plus a quirk into `EffectiveControls`:

- `display_name` renames the card.
- `hide_codes` removes codes from the card; `add_codes` adds forgotten codes (which are probed like listed codes when **Auto-detect** is on).
- `value_maps` gives friendly preset / input / display-mode names.
- `vendor_codes` declares brand-specific picture controls in `0xE0`-`0xFF`, either named values or a continuous range.
- `max_overrides` changes the maximum used for a VCP code.
- `write_delay_ms` is stored on `EffectiveControls` as part of the quirk schema.
- `software_brightness` sends only brightness through software dimming while the other controls stay on DDC/CI.
- `notes` is free-form text for that model.

Factory reset (`0x04`) is never added by a quirk, even if a hand-built entry asks for it.

## Update check

`src/updater.rs` is the only module that makes a network call. It does a normal HTTPS `GET` for the release `latest.json` manifest (no personal data and no custom headers) using `cargo-packager-updater`. The default endpoint is `DEFAULT_ENDPOINT`; an optional `[updates] endpoint` in the config is a hidden override used for testing. There is no telemetry and no other network request.

Automatic checks are controlled by `[updates] check_automatically` (default on). `updater::is_due` is true at startup when no `last_check` exists, then once `CHECK_INTERVAL` (24 hours) has passed. `UpdateCheck::poll` in `app.rs` checks the timer, starts a background check if none is running, and drains results from the channel. `start_check` records `last_check = now` and calls `save_now` before starting, so an offline or failed attempt waits a full day instead of retrying every timer tick. Manual checks from the tray or **Settings → About** bypass `is_due` even when automatic checks are off, but still wait for an install in progress.

`check_in_background` runs `check_now` on the `lumenix-update-check` thread. It only offers versions semver-newer than the running version and hides the version in `skipped_version`. `install_in_background` runs on `lumenix-update-install` only after the user clicks **Install**: it downloads the release, verifies its signature against the built-in `PUBLIC_KEY` before installing, and reports `Downloading`, `Installing` and `Finished`. A tampered or unsigned download is refused. On Windows the installer runs in Passive mode and relaunches Lumenix when it finishes.

## Microsoft Store build

The Store version is the same code built with `--features store`; `lumenix::STORE_BUILD` is true in that build. It differs from the normal build in two ways:

- **Updates:** the Microsoft Store updates the app. `is_due` is always false, `check_in_background` and `install_in_background` do nothing, and the update controls are left out of the flyout, tray menu, Features page and **Settings → About**.
- **Start with Windows:** uses the `LumenixStartup` startup task from the package manifest and never touches the Run key. The state is read in the background at startup and each time Settings opens, because it can also be changed in Windows Settings. A start from that task behaves like `--tray`.

The package files and build script are described in [`packaging/msix/README.md`](../packaging/msix/README.md). CI runs clippy, the tests and the package build for this version as the `store build` check.

## Config save

`src/config.rs` owns `%APPDATA%\Lumenix\config.toml`. Loading is forgiving: `serde` defaults fill missing fields, and a file that cannot be read or parsed is moved aside as `config.toml.bad` before defaults are used. Loading never writes to a monitor. Remembered monitor values are a record only and are not applied at startup; separate features such as **Restore after sleep** use them when Windows reports a wake, display change or replug.

Saving uses `save_to`: create the folder if needed, serialise pretty TOML, write `config.toml.tmp`, then rename it over `config.toml`; a failed save removes the temporary file. Discrete changes call `Settings::save_now` immediately (for example profile edits, feature switches, autostart, update state, `Don't ask again` and quitting). Value updates from the worker call `Settings::remember`, which updates the in-memory config and restarts `SaveDebounce`; the 30 ms UI timer calls `save_when_due`, which writes once 1 second (`config::SAVE_DELAY`) has passed since the last change. The tray **Quit** action saves immediately, and the run function saves again after the event loop ends so a pending slider change is not lost.

The file stores settings, hotkeys, auto brightness, approximate location, remembered monitor values, profiles, update state, linked brightness, per-app rules, feature flags, tray scroll, idle dimming, input-power confirmations and the per-model probe cache. Three switches keep their existing home instead of being duplicated: auto brightness is in `[auto] enabled`, the update check is `[updates] check_automatically`, and **Start with Windows** is `[settings] autostart` (kept in step with the Windows Run key, or with the startup task in the Store build).

## Monitor safety rules

These rules apply to every write path, not just the UI:

- **`check_write` is the shared gate** (`src/monitors/mod.rs`). It refuses `vcp::FACTORY_RESET` (`0x04`) with `Error::Refused` and rejects any value above the given maximum with `Error::OutOfRange`.
- **Clamped or checked ranges.** Profiles clamp saved values to the monitor's reported maximum (or 100 when unknown) before sending. Picture list controls only accept listed values and continuous picture controls clamp to their maximum in `vendor::checked_write`. Windows SDR brightness clamps to 0-100 and refuses writes when HDR is unsupported or off. Software dimming rejects values above 100 and clamps its effective ramp/overlay level to 20-100. DDC/CI reads the monitor's maximum for the code first and runs `check_write` again; WMI and USB HID use a maximum of 100. Every backend calls `check_write` before sending anything.
- **Factory reset `0x04` is never sent.** `check_write` refuses it before a backend touches the monitor. The probe never reads or writes it, `quirks::apply` never adds it, `vendor::checked_write` checks it before list lookup or clamping, and the CLI refuses `--set ... 0x04` before calling a backend. Input and power actions only write `0x60` and `0xD6`: input values must be in the monitor's list, power-off requires listed DPM off (`05`), and wake sends DPM on (`01`) only to screens that list the power mode control.
- **Probing may only write back what it read.** The probe's write-back codes test the exact current value after clamping to the same maximum, and the safety net puts back any changed value. Input, power, display mode and vendor picture codes are read only. Silent monitors get no DDC/CI requests at all.
- **HDR is guarded.** The HDR check writes back the current SDR white level once when HDR turns on to see if Windows allows it; a refusal (including `ERROR_NOT_SUPPORTED`) marks the screen read-only for the rest of the run and is never retried. Screens without HDR or with HDR off are refused without writing.
- **Software dimming is always reversible.** The original gamma ramp is read before the first change and restored on 100 %, when the feature is turned off and on exit; the gamma-modified flag lets the next start recover from a crash.
