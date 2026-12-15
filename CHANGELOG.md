# What's new in Lumenix

Every release of Lumenix, newest first. Download the latest version from [Releases](https://github.com/Dannyz15/lumenix/releases/latest).

## [Unreleased]

### New

- **HDR brightness slider:** external cards show an **SDR brightness** slider while Windows HDR is on and writes work; built-in laptop panels hide it. Lumenix checks writability once when HDR turns on, and when Windows refuses the change it replaces the slider with a note to change SDR content brightness in Windows HDR settings and an **Open Windows HDR settings** link. Turn **HDR SDR brightness** off in Settings → Features to hide it.
- **USB monitors in the flyout:** USB monitors such as Apple Studio Display, Pro Display XDR and LG UltraFine appear as brightness-only cards with a **USB monitor** note, and work with profiles, hotkeys, tray scroll, linked brightness, auto brightness and idle dimming. Turn **USB monitors** off in Settings → Features to stop USB enumeration.
- **HDR detection and SDR brightness backend:** Lumenix detects when Windows HDR is on for each screen, reads the Windows **SDR content brightness** level (the 0–100 slider in Windows Settings), and changes it safely on the worker thread, falling back to read-only when Windows refuses.
- **USB monitors:** brightness control for Apple Studio Display, Pro Display XDR and LG UltraFine over USB HID, **untested on real hardware** — please report.
- **Multi-brand monitor cards:** each card is built from what the screen really supports. Auto-detect checks a model once and remembers the result, quirks add friendly names and per-model fixes, screens without DDC/CI use a **Software** brightness slider when Software dimming is on, and USB-C, dock, hub or DisplayLink limits are explained right on the card.
- **Connection type:** Lumenix detects how each screen is connected (direct, USB-C, Thunderbolt, MST hub or DisplayLink) and explains when hardware control isn't possible, such as on DisplayLink docks.
- **Monitor quirks:** a built-in database of per-model fixes and friendly names is compiled into Lumenix, and your own entries in `%APPDATA%\Lumenix\quirks.toml` override them. The monitor cards use it to hide, add and rename controls.
- **Software dimming:** screens that can't change brightness themselves are dimmed with the display's gamma ramp first, with a dark click-through overlay when Windows refuses the ramp. The screen never dims below 20 % so it stays readable, and the original gamma ramp is always put back when Lumenix exits, the feature is turned off or a previous run crashed. A screen without DDC/CI gets a tip to turn it on in its menu.
- **Monitors page and monitor reports:** **Settings → Monitors** shows each screen's connection, backend, working controls and quirks entry, with **Probe again** and a **Report my monitor** preview. **Copy** copies the report and **Open GitHub issue** pre-fills a GitHub issue; serial numbers are stripped and Lumenix never uploads anything. Cards with a problem also show a **Report this monitor** link.
- **Picture controls:** monitors that offer display mode, sharpness, gamma or brand-specific picture codes from a quirk are detected, named and saved with colour settings in profiles. Writes only use values the monitor lists and never send factory reset.
- **Picture section on the card:** a monitor with picture controls gets a collapsed **Picture** row on its card, with a dropdown for named modes and a slider for continuous controls; cards without any hide it completely. **Settings → Monitors** lists them read-only, and the **Picture modes** switch in **Settings → Features** turns the section off and on.

### Improved

- **Auto-detect:** Lumenix checks which brightness, colour, input and power controls each monitor model really supports, without changing anything on screen, and remembers the result so later starts skip the check. Controls that don't answer are hidden. Turn **Auto-detect** off in Settings → Features to trust the monitor's capabilities string and quirks only.

## [0.3.0] - 2026-12-14

### New

- **Settings window:** open it with the ⚙ button in the flyout. Pages for General, Hotkeys, Profiles, Auto brightness, Features and About.
- **Theme:** follow Windows, or always light or dark, with Lumenix violet or your Windows accent colour.
- **Change your hotkeys:** click a shortcut in **Settings → Hotkeys** and press the keys you want; **Reset** brings back the default.
- **Manage profiles:** apply, rename, delete and reorder them in **Settings → Profiles**.
- **Per-app profiles:** give an app a profile in **Settings → Profiles** (pick a running app or type its file name). Lumenix applies it while that app is in front and puts the previous profile or brightness back when you leave.
- **Idle dimming:** after a few minutes without activity the screens fade to 10 %, and come back as soon as you move the mouse or press a key. Choose the wait (1–60 minutes) and the level. Full-screen video and games are never dimmed.
- **Linked brightness:** an **All screens** slider moves every screen together and keeps the gaps between them.
- **Tray scroll:** scroll the mouse wheel over the tray icon to change brightness, by 5 % or 10 % per notch, on every screen or only the one with the taskbar.
- **On-screen popup:** hotkeys, tray scroll and profile changes show a small pill with the new brightness on each changed screen. It never takes focus.
- **Restore after sleep:** when the PC wakes up or a monitor is plugged back in, each screen gets its last brightness and colour back.
- **Input & power:** switch a monitor's input or turn it off from its card, using only what the monitor supports. Lumenix asks once before the first switch or turn-off, and wakes screens it turned off on your next mouse or key input. Optional hotkeys: **Turn off all screens** and **Next input**.
- **Feature switches:** every optional feature can be turned on or off in **Settings → Features**. Features that aren't built yet are shown as *Coming soon*.

### Improved

- The flyout stays small: auto brightness keeps its switch and status there, and its setup moved to **Settings → Auto brightness**.

### Good to know

- Per-app profiles, idle dimming, linked brightness and input & power are **off** until you turn them on in **Settings → Features**.
- Coming from 0.2.0? Lumenix offers this update by itself; click **Install**. Coming from 0.1.0? Install 0.3.0 once by hand.

### Download

Get **`lumenix_0.3.0_x64-setup.exe`** (recommended, no admin needed) or the `.msi` below. To check the download, see [Download](https://github.com/Dannyz15/lumenix#download) in the README.

## [0.2.0] - 2026-12-13

### New

- **Profiles:** save the current brightness, and optionally the colour settings, under a name. Switch profiles from the flyout, from the tray menu, or with **Ctrl+Alt+P**.
- **Global hotkeys:** **Ctrl+Alt+↑** and **Ctrl+Alt+↓** change the brightness of all screens, even when the flyout is closed. You can change the keys in `config.toml`.
- **Auto brightness:** follow sunrise and sunset for your approximate location (from Windows), or set your own time schedule. Brightness fades smoothly, and you choose what happens when you change it yourself: pause for an hour, pause until the next change, or turn auto brightness off.
- **Updates inside the app:** Lumenix tells you when a new version is out and installs it only when you click **Install**, after checking its signature. You can turn the update check off.

### Improved

- The flyout now opens in the taskbar corner, like Windows notifications.
- Clearer colour preset names: **Warm** (5000K), **Normal** (6500K), **Cool** (9300K) and **Custom** (R/G/B).

### Good to know

- Coming from 0.1.0? Install 0.2.0 once by hand. From 0.2.0 on, Lumenix updates itself.

### Download

Get **`lumenix_0.2.0_x64-setup.exe`** (recommended, no admin needed) or the `.msi` below. To check the download, see [Download](https://github.com/Dannyz15/lumenix#download) in the README.

## [0.1.0] - 2026-12-12

The first public version.

### New

- **Brightness for every screen:** external monitors over DDC/CI and laptop screens, from a Windows 11 style flyout in the notification area.
- **Hardware colour controls** on DDC/CI monitors: contrast, colour presets and R/G/B gain.
- **Tray app** with a light/dark icon and an optional **Start with Windows**.
- Lumenix **remembers** each monitor's last values.
- A **per-user installer** (no admin needed) or an `.msi`, plus a `--list` / `--get` / `--set` command line.

### Download

Get **`lumenix_0.1.0_x64-setup.exe`** (recommended, no admin needed) or the `.msi` below. To check the download, see [Download](https://github.com/Dannyz15/lumenix#download) in the README.
