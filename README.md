# Lumenix

[![CI](https://github.com/Dannyz15/lumenix/actions/workflows/ci.yml/badge.svg)](https://github.com/Dannyz15/lumenix/actions/workflows/ci.yml) [![Latest release](https://img.shields.io/github/v/release/Dannyz15/lumenix)](https://github.com/Dannyz15/lumenix/releases/latest) [![Licence: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#licence)

**One app to control all your displays.**

Lumenix is a display control app for Windows. It controls brightness, colour, input and HDR for monitors of any brand, from a small Windows 11 style tray flyout.

<p align="center"><img src="docs/media/flyout.png" alt="The Lumenix flyout with an MSI monitor and a laptop screen" width="360"></p>

Read the [User guide](docs/README.md) for installing, using and troubleshooting Lumenix.

## Features

- **Brightness for every screen:** external monitors over DDC/CI, laptop panels and USB monitors, from a Windows 11 style flyout in the taskbar corner. Brightness changes made in Windows (Quick Settings, laptop brightness keys, adaptive brightness) show on the laptop card straight away without writing them back, and opening the flyout re-reads every screen's brightness
- **HDR SDR brightness:** when Windows HDR is on, a card has an **SDR brightness** slider; if Windows makes it read-only, a link opens Windows HDR settings
- **Hardware colour controls** on DDC/CI monitors: contrast, colour temperature presets and R/G/B gain (moving a gain switches the monitor to its Custom preset first)
- **Picture controls:** display mode, sharpness, gamma and brand-specific picture codes from the quirks database where the monitor supports them, shown in a collapsed **Picture** section on the card (a dropdown for named modes and a slider for continuous controls) and listed read-only in **Settings → Monitors**; saved with colour settings in profiles
- **Any brand:** each monitor card is built from what the screen really supports. Auto-detect checks a model once and remembers the result, the quirks database adds friendly names and per-model fixes, screens without DDC/CI get a **Software** brightness slider with a tip to turn DDC/CI on (or check for a blocking USB-C hub or dock), and limited connections such as DisplayLink docks, hubs or USB-C are explained on the card. Cards behind a blocking hub or DisplayLink dock link to [Hubs that work](https://github.com/Dannyz15/lumenix/blob/main/docs/hubs.md) and **Report my hub**. Your own quirks live in `%APPDATA%\Lumenix\quirks.toml`
- **Tray app:** a matching tray icon, runs as a single instance, optional **Start with Windows**
- **Settings window**: General, Hotkeys, Profiles, Monitors, Auto brightness, Features and About pages; light/dark theme that follows Windows or stays light or dark, with Lumenix violet or the Windows accent colour
- **Remembers** each monitor's last values in a small settings file
- **Profiles:** save the current brightness (and optionally colour) under a name, switch from the flyout, the tray menu or a hotkey
- **Global hotkeys:** Ctrl+Alt+↑/↓ change brightness on all screens, Ctrl+Alt+P switches to the next profile; the keys can be changed in Settings
- **Tray scroll**: scroll the mouse wheel over the tray icon to change brightness, by 5 % or 10 % per notch, on every screen or only the one with the taskbar
- **Auto brightness:** follow sunrise and sunset (approximate Windows location) or your own time schedule, with smooth fades and a pause when you change brightness yourself; set it up and switch it on or off in **Settings → Auto brightness** (or its switch on **Settings → Features**)
- **On-screen popup**: a small pill on each changed screen shows the new brightness when a hotkey or profile changes it, then fades away
- **Linked brightness**: a **Link screens** icon in the flyout bottom bar (purple when on, grey when off) shows an **All screens** slider that moves every screen together and keeps the gaps between them; each screen card hides its own brightness slider while linked is on
- **Idle dimming**: after a few minutes without activity the screens fade down, and come back as soon as you move the mouse or press a key; a full-screen video or game is never dimmed
- **Per-app profiles**: apply a profile while a chosen app is in front, then put the previous profile or brightness back when you leave; choose the rules in **Settings → Profiles**
- **Input & power**: switch a monitor's input or turn it off from its card, using only the ports and power mode the monitor reports. The first switch and the first turn-off ask once, with **Don't ask again**. Optional **Turn off all screens** and **Next input** hotkeys have no default keys. Screens Lumenix turned off wake on the next mouse or keyboard input.
- **Monitors page and reports:** **Settings → Monitors** shows each screen's connection, backend, working controls, picture controls and quirks entry, with **Probe again** and a **Report my monitor** preview. **Copy** copies the report and **Open GitHub issue** opens a pre-filled issue; serial numbers are stripped and Lumenix never uploads anything. Cards with a problem also show a **Report this monitor** link.
- **Restore after sleep**: puts each monitor's last brightness and colour back after sleep, hibernate or a monitor being plugged back in
- **Signed updates:** Lumenix tells you when a new version is out and installs it only when you click Install, after checking its signature
- **Per-user installer** (no admin) or `.msi`, plus a `--list / --get / --set` command line
- **Private by design:** no telemetry and no account; the only network request is the update check, and it can be switched off

## Supported monitors

- External monitors over DDC/CI and laptop panels over WMI
- USB monitors (Apple Studio Display, Pro Display XDR, LG UltraFine): brightness, **untested on real hardware** — please report

Using a USB-C hub, dock or adapter? Some pass DDC/CI and some don't; see [USB hubs, docks and adapters](docs/hubs.md).

## Download

Get the latest installer from [Releases](https://github.com/Dannyz15/lumenix/releases/latest). See [what's new](CHANGELOG.md) in each version.

- **`lumenix_<version>_x64-setup.exe`** (recommended): installs for your user only, no admin needed.
- **`lumenix_<version>_x64_en-US.msi`**: the same app as a Windows Installer package.

Lumenix isn't code-signed yet, so Windows SmartScreen may say "Windows protected your PC" the first time. Click **More info → Run anyway** if you trust the download, and check it first:

```powershell
# Compare with SHA256SUMS.txt from the same release
Get-FileHash .\lumenix_<version>_x64-setup.exe -Algorithm SHA256

# Verify the build provenance (needs the GitHub CLI)
gh attestation verify .\lumenix_<version>_x64-setup.exe --repo Dannyz15/lumenix
```

Uninstall from **Settings → Apps**. The uninstaller also removes the "Start with Windows" entry.

## Requirements

- Windows 10 or 11
- For hardware control of an external monitor, **DDC/CI must be enabled** in the monitor's on-screen menu (often under *System* or *Settings*)

## Building from source

```powershell
git clone https://github.com/Dannyz15/lumenix
cd lumenix
cargo run                # start in the notification area
cargo run -- --show      # start with the flyout open
cargo run -- --fake --show  # try it with simulated monitors
```

You need [Rust](https://rustup.rs) (stable, MSVC toolchain).

## Usage

Lumenix starts in the notification area. The flyout shows one card per monitor. Moving a slider sends the change to the worker thread and the card shows the value read back, so the window stays responsive while a monitor updates.

Left-click the tray icon to open the flyout above it; left-click again, press **Esc** or click anywhere else to hide it. Right-click the icon for **Open Lumenix**, **Profiles**, **Check for updates**, **Settings…**, **Start with Windows** and **Quit**. Lumenix runs as a single instance: starting it again while it is already running exits at once.

**Start with Windows** is a per-user setting, so it needs no admin rights: it writes `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Lumenix` with the app path and `--tray`, and removes that value when turned off. Lumenix also remembers the last brightness, contrast, colour preset and RGB gain values in `%APPDATA%\Lumenix\config.toml`, saving about a second after the last change. The remembered values are only a record for now; Lumenix doesn't apply them to monitors at startup. To open the flyout at startup instead of staying in the tray, set `start_hidden = false` in the file's `[settings]` table.

### Settings

Open **Settings** from the ⚙ button in the flyout bottom bar, or with **Settings…** in the tray menu. It opens a normal Windows 11 window with a sidebar:

- **General:** the **Theme** (Follow Windows, Light or Dark) and **Accent colour** (Lumenix violet or Windows accent) choices, Start with Windows and Start hidden in the tray.
- **Hotkeys:** change the keys for brightness, profiles, input and power, turn them off or reset them, and switch all global hotkeys on or off.
- **Profiles:** apply, rename, delete and reorder the saved profiles, and save the current values as a new one. The **Per-app profiles** section below the list adds, changes and removes the app rules.
- **Monitors:** what Lumenix knows about each screen: its connection, backend (including **USB**), **HDR: On/Off**, working controls in plain words and quirks entry, with **Probe again** and **Report my monitor**.
- **Auto brightness:** the switch and the full setup for sunrise/sunset and schedule mode, with the current status and approximate location. The flyout has no auto brightness card; turn it on or off here or on the Features page.
- **Features:** every optional feature with its own switch. Features that are not built yet are greyed out and marked **Coming soon**.
- **About:** the version, the **Check for updates** button with its status line, the **Check for updates automatically** switch, the built-in **What's new** release notes in a scrollable area, links to the website, releases and issue tracker, the licence and the Slint attribution. **Check for updates** reports whether Lumenix is up to date, and **Install** appears when a newer version is ready.

Closing Settings hides the window; Lumenix keeps running in the tray. **Ctrl+W** or **Alt+F4** closes it, while **Esc** leaves it open.

The theme choices apply to the flyout and Settings as you click them. **Follow Windows** switches with the Windows light/dark setting while Lumenix is running, and the **Windows accent** option also follows a change of accent colour in Windows Settings. Text on the accent colour switches between black and white to stay readable. The choices are stored as `theme` and `accent` in the `[settings]` table of `%APPDATA%\Lumenix\config.toml`.

### Profiles and hotkeys

Save the current monitor values as a named profile from the profile dropdown in the flyout bottom bar. The save panel asks for a name and has an **Include colour settings** checkbox: leave it off to save brightness only. The same dropdown can rename or delete the active profile, and switch between profiles. The **Profiles** submenu in the tray menu does the same, with a check mark on the active profile.

**Settings → Profiles** lists every saved profile with its kind (**Brightness only** or **Brightness + colour**) and a check mark on the active one. **Apply** switches to it, **Rename** and **Delete** (after a confirmation) change the list, and the arrows move a profile up or down. **Save current as…** uses the same name rules and **Replace?** prompt as the flyout. The order in the list is the order **Ctrl+Alt+P** uses, and every change appears in the flyout dropdown and the tray menu at once.

After a profile is applied, changing a slider marks the profile button as **Custom**: the values no longer match the profile, but it stays remembered as the starting point for the next-profile hotkey.

Profiles are stored in `config.toml`, so they survive restarts. Global hotkeys work while Lumenix is in the tray:

| Action | Default key | `config.toml` key |
| --- | --- | --- |
| Brightness up | `Ctrl+Alt+Up` | `[hotkeys] brightness_up` |
| Brightness down | `Ctrl+Alt+Down` | `[hotkeys] brightness_down` |
| Apply the next profile | `Ctrl+Alt+P` | `[hotkeys] next_profile` |
| Turn off all screens | No key | `[hotkeys] power_off_all` |
| Next input (screen under the mouse) | No key | `[hotkeys] next_input` |

Change a key in **Settings → Hotkeys**: click the key box, press the new combination (it must include Ctrl, Alt or Win) and it works at once; **Esc** cancels. **✕** turns that action off, and **Reset** puts its default key back (for **Turn off all screens** and **Next input**, whose default is no key, Reset turns the action off). If Windows refuses a key because another app owns it, or two actions use the same combination, the problem appears under the row and the old key stays. The switch at the top is the same **Global hotkeys** feature flag as the Features page.

The keys are saved in `%APPDATA%\Lumenix\config.toml`, so you can still edit the strings there; an empty string turns one off. To turn every global hotkey off at once, use the switch on the Hotkeys page or set `hotkeys = false` in the file's `[features]` table. Brightness changes every screen by 10.

Brightness hotkeys and profile changes show a small on-screen popup on each changed screen. It has the monitor name, a progress bar and the new percentage, sits above the taskbar and fades out after about 1.5 seconds. Another change while it is visible updates the same pill and restarts the timer. Auto brightness and the sliders in the flyout or Settings do not show it. Turn it off with the **On-screen popup** switch on **Settings → Features** or `osd = false` in `[features]`.

### Tray scroll

Scroll the mouse wheel over the Lumenix tray icon to change brightness. Each notch changes the chosen screens by 5 % (the default) or 10 %, shows the same on-screen popup as a hotkey, and pauses auto brightness like a manual slider.

Choose **All screens** (the default) or **Screen with the taskbar** under **Settings → Features → Tray scroll**, and pick 5 % or 10 % per notch there. The settings live in `%APPDATA%\Lumenix\config.toml`:

```toml
[tray_scroll]
target = "all"      # "all" or "taskbar"
step = 5            # 5 or 10 percent per notch
```

Lumenix only listens for the wheel while the pointer is over its tray icon, and stops as soon as the pointer leaves. It works for an icon in the hidden-icons flyout too while that flyout is open, because Windows reports the icon's position then. Turn the whole feature off with the **Tray scroll** switch or `tray_scroll = false` in `[features]`.

### Auto brightness

Turn on **Auto brightness** on **Settings → Auto brightness** (or on the Features page). The line under the switch shows what is happening, for example `Auto: following the sun (day)`, `Auto: 19:00 schedule`, `Paused until 14:05` or `Off`. The flyout no longer shows an auto brightness card.

- **Sun** follows sunrise and sunset for your approximate location. Set the day and night levels and a fade of 0-180 minutes around each change. While this mode is on, Lumenix asks Windows for a position when it has none and refreshes it once a week. The position is rounded to about 1 km and kept on the PC. If Windows location is off, the page shows the reason and a **Use time schedule** button. **Refresh location** asks Windows again and shows the date the saved position was updated.
- **Schedule** uses up to eight time-and-brightness points and fades between them. The default is 07:00 at 80 %, 19:00 at 40 % and 23:00 at 20 %; add or remove points on the same page.
- **When I change brightness myself** chooses what a manual slider, hotkey or profile change does: pause for one hour, pause until the next sunrise/sunset or schedule point, or turn auto brightness off.

Lumenix moves each monitor about 1 % every two seconds, so a change is a smooth ramp rather than a jump. The card sliders and the remembered values follow along. Auto brightness settings are stored in `config.toml` and survive a restart; a pause is only for the current run.

### Idle dimming

When the PC is left alone, Lumenix fades the screens down and brings them back the moment you move the mouse or press a key. Turn it on with the **Idle dimming** switch under **Settings → Features**. The default is 10 % after 5 minutes without input; the two sliders under the switch choose a wait of 1-60 minutes and a level of 0-100 %.

The fade reuses the same smooth ramp as auto brightness. Any input restores the exact levels from before the fade at once, with no slow fade back. While a full-screen app such as a video or a game is in front, Lumenix does not dim; a maximised window is not treated as full-screen. A manual slider, hotkey or profile change counts as activity too, and leaves your new level in place.

The settings live in `%APPDATA%\Lumenix\config.toml`:

```toml
[idle]
minutes = 5
level = 10
```

Linked brightness keeps its master and gaps: each screen dims to the level on its own, and the old levels come back exactly. When more than one thing wants to set brightness, idle dimming wins over per-app profiles and auto brightness but loses to a manual change.

### Input & power

Turn on **Input & power** under **Settings → Features** and every card whose monitor reports an input or DPM off gets an **Input** picker and a **⏻** button. The picker lists only the inputs in the monitor's own capabilities and starts on the input it reports. A monitor with neither control is left exactly as it was, and turning the switch off hides both.

Switching input or turning a screen off asks once, with **Don't ask again** in the same small panel. **Don't ask again** is remembered per action in `%APPDATA%\Lumenix\config.toml`:

```toml
[input_power]
skip_input_confirm = false
skip_power_confirm = false
```

The **Turn off all screens** and **Next input (screen under the mouse)** hotkeys do not ask, because you set them up on purpose. **Next input** uses the screen that contains the mouse pointer. Both use the same DDC/CI checks as the buttons: only values the monitor lists are written, and factory reset is never sent.

After Lumenix turns a screen off, the next mouse move or key press sends DPM on (`0xD6` = `01`) back to exactly the screens it turned off. The click or hotkey that turned them off does not count, and a screen that was already woken some other way simply gets a harmless **on**. This only happens on screens whose capabilities list the power mode control.

### Auto-detect

Lumenix checks each monitor model once to find out which controls really work instead of trusting its capabilities string alone. Brightness, contrast, colour preset, sharpness and gamma are read, written back with the same value and read again; a control counts only when all three calls succeed and the value is unchanged, so nothing visible changes. The RGB gains are only test-written when the colour preset is already Custom or the monitor has no colour preset; otherwise they are read only, because writing a gain on many monitors switches the preset to Custom. Input, power, display mode and quirk vendor picture codes (`0x60`, `0xD6`, `0xDC`, `0xE0`-`0xFF`) are read only and are never test-written, and factory reset (`0x04`) is never sent. At the end, any value that changed during the probe is put back (colour preset last, after gains). Monitors with a missing or broken capabilities string get a safe fallback that checks the common codes, with write-back only for codes that read successfully. Quirk additions are checked too, and quirk hides are never touched.

The result is cached per monitor model in `%APPDATA%\Lumenix\config.toml` under `[probe.<model>]`, with the working codes, the probe date and the probe version, so later starts don't probe that model again. Controls that fail the check are hidden, and each monitor card only shows the controls that passed. Turn **Auto-detect** off under **Settings → Features** to trust the capabilities string and quirks only, with no probing.

### Monitor quirks

Lumenix compiles in a small per-model quirks database for fixes and friendly names: a nicer display name, codes to hide, codes to add when a monitor's capabilities string forgets them, friendly names for preset/input/display-mode values, brand-specific picture controls, per-code maximum overrides, a write delay, "brightness via software only" and notes. Entries match first by EDID manufacturer ID and product code, then by model name (ignoring case and surrounding spaces). Each refresh applies the matching quirk to that monitor's card: hidden codes are removed, added codes are probed, and friendly preset and input names replace the MCCS defaults.

To override a built-in entry or add your own model, create `%APPDATA%\Lumenix\quirks.toml`. It uses the same schema as the built-in `quirks/*.toml` files, is loaded at startup, and wins over a built-in entry for the same model or EDID. A missing or invalid file is ignored (a bad file is logged) and never stops Lumenix starting. Example:

```toml
[[quirks]]
model = "MSI PRO MP251"       # or omit and use the EDID pair
edid_manufacturer = "CND"
edid_product = 0x60D2
display_name = "My monitor"
hide_codes = ["0x12"]
add_codes = ["0xDC"]
write_delay_ms = 40
software_brightness = false
notes = "Optional note"

[quirks.value_maps."0x14"]
"0x05" = "Normal"

[quirks.vendor_codes."0xE3"]
label = "Blue light"
values = { 0 = "Off", 1 = "Low", 2 = "High" }

[quirks.max_overrides]
"0x10" = 100
```

All fields are optional, but an entry needs a model name or both EDID fields. Codes and value-map keys are hexadecimal strings, and value-map keys must be 0-255. `vendor_codes` entries are manufacturer-specific picture codes in `0xE0`-`0xFF`; omit `values` for a continuous range control.

### Picture modes

Lumenix reads the picture controls a monitor really offers: MCCS display mode (`0xDC`), sharpness (`0x87`) and gamma (`0x72`), plus brand-specific codes (`0xE0`-`0xFF`) declared by a monitor quirk. Display mode values get their MCCS names (**Standard/Default**, **Productivity**, **Movie**, **Games**, **Sports**, and so on), which a quirk can override with `value_maps`; sharpness, gamma and vendor codes without a value list are continuous ranges.

A control is offered only when the monitor lists it and Auto-detect confirms it. Display mode (`0xDC`) is read only during probing, never test-written, so it counts as present when it is listed and readable. On a card with picture controls, a collapsed **Picture** row opens them: list controls (display mode and named vendor modes) use a dropdown with friendly names, and sharpness, gamma and continuous vendor codes use a slider. A card with no picture controls has no **Picture** row. **Settings → Monitors** lists each screen's picture controls read-only.

Changes go through the worker thread and keep to values the monitor lists for list controls or clamp continuous controls to the monitor maximum; changing one marks the profile button **Custom** like the other controls. Factory reset (`0x04`) is never sent. Turn **Picture modes** off under **Settings → Features** to hide picture controls on the cards and the Monitors page. A profile saved with **Include colour settings** saves the present picture controls too and applies them after the colour settings.

### Monitors and reports

**Settings → Monitors** lists every screen with its name, connection label (such as **Direct (HDMI)**, **USB-C** or **Built-in**), backend (**DDC/CI**, **Laptop**, **Software** or **USB**), the controls that work, any picture controls and the quirks entry used, if any. **Probe again** re-checks that monitor's safe controls on the worker thread and updates the cached result; it only writes back the value it just read and never sends factory reset.

**Report my monitor** builds a plain-text report with the model name, EDID manufacturer and product code, capabilities string, probe result, connection, backend, Lumenix version and Windows version. The report is shown in a read-only preview first. **Copy** puts it on the clipboard, and **Open GitHub issue** opens the monitor report form in your browser with the fields pre-filled. If the link would be too long (about 8000 characters), the report is left out of the link, copied to the clipboard automatically and you're asked to paste it into the **Report data** box. Serial fields from the capabilities string are removed and the report never includes a device path, user folder or user name. Lumenix itself never uploads the report. Cards with a problem (no working controls, Software fallback or a failed probe) also show a small **Report this monitor** link that opens the preview.

**Report my hub** appears on cards behind a hub or dock that blocks DDC/CI (and on DisplayLink docks), next to **Hubs that work**, which opens [the tested hub list](https://github.com/Dannyz15/lumenix/blob/main/docs/hubs.md). Every row on **Settings → Monitors** also has **Report my hub**. It shows a plain-text report first, with **Copy** and **Open GitHub issue** for the hub report form; the report lists the monitor's connection and Windows output technology, whether DDC/CI answers and the backend, plus only the friendly names and `VID_xxxx&PID_yyyy` IDs of present USB hubs, USB Billboard devices and DisplayLink devices. Device instance paths and serial numbers never appear in it.

### Software dimming

Screens that can't change brightness in hardware (no DDC/CI answers, a monitor with DDC/CI turned off, a screen behind a hub or dock that blocks DDC/CI, or a monitor on a DisplayLink dock) get a **Software** brightness slider when **Software dimming** is on (the default). Dimming scales the display's gamma ramp first; when Windows refuses the ramp it uses a dark click-through overlay instead. The screen never dims below 20 % so it stays readable, and the original gamma ramp is always put back when the brightness returns to 100 %, when the feature is turned off or when Lumenix exits (and after a crash, on the next start). Brightness-only controls, profiles, idle dimming, auto brightness, per-app profiles, restore after sleep and the on-screen popup all work the same way as on hardware-controlled screens. Linked brightness needs every screen to have hardware brightness control, so its **Link screens** icon in the flyout bottom bar is hidden while any screen uses software dimming.

Cards for screens without DDC/CI show a tip to turn DDC/CI on in the monitor menu, while DisplayLink, MST hub, USB-C and Thunderbolt cards show the connection explanation. A `software_brightness` quirk sends only brightness through software while the rest of the card keeps its DDC/CI controls. Turn **Software dimming** off under **Settings → Features** to stop using software backends and restore any dimmed screen at once.

### HDR

Windows HDR has its own brightness setting for non-HDR content: **SDR content brightness** in **Settings → System → Display → HDR**. Lumenix detects whether each screen supports HDR and whether HDR is currently on, and reads that setting as the same 0–100 slider Windows shows (80–480 nits, four nits per step). The detection and reads run on the worker thread and refresh when HDR is turned on or off or the display layout changes.

While HDR is on, an external screen's card shows an **SDR brightness** slider under the normal brightness slider. Built-in laptop panels never show it, because Windows uses the normal brightness slider there in HDR mode. When Windows allows it, Lumenix changes the setting, clamped to 0–100. Lumenix checks writability once when HDR turns on by writing back the current level. If Windows refuses the change (including `ERROR_NOT_SUPPORTED`), the slider is replaced by **SDR content brightness: change it in Windows HDR settings** and an **Open Windows HDR settings** link, and Lumenix remembers the screen as read-only without retrying the write. Screens without HDR are left alone: no HDR control is shown and no write is ever sent to them. Turn **HDR SDR brightness** off under **Settings → Features** to hide the control and stop HDR reads.

### USB monitors

USB monitors such as Apple Studio Display, Pro Display XDR and LG UltraFine get a card with brightness only and a small **USB monitor** note. They work with profiles (brightness), hotkeys, tray scroll, linked brightness, auto brightness and idle dimming like other brightness-only screens (linked brightness when every screen has hardware brightness control). Turn **USB monitors** off under **Settings → Features** to stop USB enumeration; the cards disappear until it is turned back on.

### Feature switches

Every optional feature has its own switch on **Settings → Features**, grouped under *Brightness & display*, *Automation*, *Monitors* and *App*. The flags are stored in `%APPDATA%\Lumenix\config.toml`, and the built features take effect at once:

| Feature | `config.toml` key | Default |
| --- | --- | --- |
| Global hotkeys | `[features] hotkeys` | on |
| Restore after sleep | `[features] restore_on_wake` | on |
| On-screen popup | `[features] osd` | on |
| Tray scroll | `[features] tray_scroll` | on |
| Linked brightness | `[features] linked_brightness` | off |
| Idle dimming | `[features] idle_dimming` | off |
| Per-app profiles | `[features] per_app_profiles` | off |
| Input & power | `[features] input_power` | off |
| Software dimming | `[features] software_dimming` | on |
| HDR SDR brightness | `[features] hdr_sdr_brightness` | on |
| USB monitors | `[features] usb_monitors` | on |
| Picture modes | `[features] picture_modes` | on |
| Auto-detect | `[features] auto_detect` | on |

The built features take effect at once: turning **Global hotkeys** off unregisters the keys, turning **Auto brightness** off stops its ramps, turning **On-screen popup** off hides the popup, turning **Tray scroll** off stops listening for the wheel, turning **Idle dimming** off brings the screens straight back, turning **Per-app profiles** off restores the previous state and stops watching the app in front, turning **Input & power** off hides the input picker and power button on every card, turning **Software dimming** off restores software-dimmed screens and removes their Software controls, turning **HDR SDR brightness** off hides the SDR brightness slider, turning **USB monitors** off stops USB enumeration, turning **Picture modes** off hides the **Picture** section on every card and the picture controls on the Monitors page, and turning **Auto-detect** off refreshes the cards from the capabilities string and quirks without probing. **Update check** off stops the timer while **Check for updates** in the tray still works. The planned features are greyed out and marked **Coming soon**, so they can't be switched on yet.

**Linked brightness** adds a **Link screens** icon to the flyout bottom bar, next to the **Settings** button. The icon is purple when linked brightness is on and grey when off. It is only offered when there are at least two screens and every screen has hardware brightness control (DDC/CI, laptop WMI or USB); while a screen uses software dimming the icon is hidden and linked brightness is treated as off, without changing the saved setting. Turning it on remembers the current gap between the screens and shows an **All screens** card above the bottom bar, with a 0-100 slider that moves every screen together and keeps those gaps, with each screen clamped to 0-100. While linked brightness is on, each screen card hides its own brightness slider. With linked brightness off, moving one screen's slider changes only that screen. The same switch is under **Settings → Features → Linked brightness**. Hotkeys, tray scroll (with the *All screens* target) and auto brightness move the master slider, and applying a profile recaptures the gaps from the result. The master and offsets are stored under `[linked]` in `config.toml`.

**Per-app profiles** applies the profile you chose for an app while that app is in front. When you leave it, Lumenix puts back the profile that was active before, or the brightness levels if no profile was active. Switching straight from one rule app to another applies the second app's profile and still returns to the original state afterwards. Matching uses the executable file name only, ignoring case and any folder path, and a rule whose profile was deleted is ignored. The foreground watch runs only while the switch is on. Rules live in `config.toml`:

```toml
[[per_app.rules]]
exe = "game.exe"
profile = "Gaming"
```

Add, change and remove the rules under **Settings → Profiles → Per-app profiles**. Pick an app from the list of running apps, or type its file name: typed names must end in `.exe`, have no folders and be unique. Changes save as soon as you make them; if the **Per-app profiles** switch is off, the page says so and the rules stay editable until you turn it on. Renaming a profile updates every rule that uses it, so the rules keep working.

Turn the feature on with the **Per-app profiles** switch or `per_app_profiles = true` in `[features]`.

**Restore after sleep** puts each monitor's last brightness, contrast, colour preset and RGB gains back after the PC wakes from sleep or hibernate, the display layout changes, or a monitor is plugged back in. It waits about two seconds for the burst of Windows messages to settle and retries a few times while DDC/CI wakes up. Values that already match are not written, monitors with no remembered values are left alone, and auto brightness takes over again afterwards.

Three switches keep their existing setting instead of being duplicated in `[features]`: auto brightness is `[auto] enabled`, the update check is `[updates] check_automatically`, and Start with Windows is `[settings] autostart` (plus the Run key that the tray menu changes).

When more than one thing wants to set brightness, one arbiter decides per monitor: **manual** changes (a slider, hotkey or profile) win over **idle dimming**, which wins over **per-app profiles**, which win over **auto brightness**.

## Updates

Lumenix checks for a new version once at startup and then every 24 hours. When one is ready, a slim notice at the top of the flyout says **Lumenix vX.Y.Z is available**, with **Install**, **Later** and a **What's new** link to the release page. Nothing is downloaded or installed until you click **Install**; Lumenix then downloads the release, checks its signature and restarts on the new version.

- **Later** hides the notice until the next check.
- **Skip this version** stops that version from being offered again; a later release is still offered.
- **Check for updates** in the tray menu or on **Settings → About** starts a check yourself, even when automatic checks are off. If there is nothing new, the flyout and Settings briefly say **Lumenix is up to date**.

Turn automatic checks off with the **Check for updates automatically** switch in **Settings → About**, or set `check_automatically = false` in the `[updates]` table of `%APPDATA%\Lumenix\config.toml`. A manual check from **Settings → About** or the tray still works while automatic checks are off.

Every update is checked against the release signing key built into Lumenix before it is installed. A download that is tampered with or not signed by the Lumenix release key is refused, so an unsigned update can never be installed.

## Command line

Lumenix can check monitors from a terminal before the window exists:

```powershell
lumenix --tray                        # start with only the tray icon (used by autostart)
lumenix --list                        # monitors, brightness and supported VCP codes
lumenix --get 1 0x10                  # read brightness of monitor 1 as current/max
lumenix --set 1 0x10 40               # set it, then print the value read back
lumenix --set "DISPLAY\..." 0x12 75   # select a monitor by the ID shown in --list
```

Add `--fake` to any command to use simulated monitors instead of real hardware. Monitors are selected by their 1-based position in `--list` or by ID. VCP codes are hexadecimal (`0x10` or `10`), values are decimal, and factory reset (`0x04`) is always refused. The command exits with code 1 on errors.

`lumenix.exe` is a Windows GUI program, so it never opens a terminal window of its own. Run from a terminal, the command-line modes print to that terminal, but the shell doesn't wait for them: the prompt can come back before the output. Pipe the output to wait for it and get the exit code, for example `lumenix --list | Out-String` in PowerShell or `lumenix --list | more` in cmd.

## Privacy

Lumenix has no telemetry, no analytics and no account. **The update check is the only network request:** a normal HTTPS `GET` for the `latest.json` manifest of [Lumenix Releases](https://github.com/Dannyz15/lumenix/releases/latest), with no personal data and no special headers. It runs when Lumenix starts (at most once every 24 hours) and then every 24 hours while it is running.

To switch it off, use the **Check for updates automatically** switch in **Settings → About** or set `check_automatically = false` in the `[updates]` table of `%APPDATA%\Lumenix\config.toml`. Lumenix then makes no automatic request; the manual **Check for updates** on **Settings → About** and in the tray still work. See [Updates](#updates).

An update is only installed when you ask for it, and every download is signature-checked with the key built into Lumenix: a tampered or unsigned download is refused, never installed.

Lumenix asks Windows for an approximate location only for sunrise/sunset mode, rounds it to about 1 km and keeps it on the PC.

A monitor report is built on your PC and shown to you first. Lumenix never uploads it: **Copy** puts it on the clipboard, and **Open GitHub issue** opens your browser with the report pre-filled only when you click it. Serial fields are stripped and the report has no device path, user folder or user name.

While **Per-app profiles** is on, Lumenix reads the file name of the app in front so it can match your rules. The name is used for that match only: it is never saved to the settings file and never sent anywhere. The watch stops as soon as the switch is turned off.

## Contributing

Contributions are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md). If Lumenix doesn't work well with your monitor, the **Report my monitor** button in **Settings → Monitors** (or a [monitor report issue](https://github.com/Dannyz15/lumenix/issues/new?template=monitor-report.yml)) helps us add support for it.

## Licence

Lumenix is dual-licensed under either of the following, at your option:

- [MIT licence](LICENSE-MIT)
- [Apache License 2.0](LICENSE-APACHE)

Unless you explicitly state otherwise, any contribution you intentionally submit for inclusion in Lumenix is dual-licensed as above, without any additional terms or conditions.

The UI is built with [Slint](https://slint.dev), used under its Royalty-free licence.

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-whitebg.png)](https://slint.dev)
