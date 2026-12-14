# What's new in Lumenix

Every release of Lumenix, newest first. Download the latest version from [Releases](https://github.com/Dannyz15/lumenix/releases/latest).

## [Unreleased]

### New

- **Settings window:** open it with the ⚙ button. Pages for General, Hotkeys, Profiles, Auto brightness, Features and About. The flyout stays small: auto brightness keeps its switch and status there, and its setup moved to Settings.
- **Theme:** follow Windows, or always light or dark, with Lumenix violet or your Windows accent colour.
- **Change your hotkeys:** click a shortcut in **Settings → Hotkeys** and press the keys you want; **Reset** brings back the default.
- **Manage profiles:** apply, rename, delete and reorder them in **Settings → Profiles**.
- **Feature switches:** every optional feature has an on/off switch in **Settings → Features**. Features that are not built yet are shown as *Coming soon*.
- **Restore after sleep:** when the PC wakes up or a monitor is plugged back in, each screen gets its last brightness and colour back. Turn it off with the **Restore after sleep** switch.
- **Linked brightness:** an **All screens** master slider moves every screen together while keeping the gaps between them. Move one screen's own slider to change only that gap; hotkeys and auto brightness move the master too. Turn it on with the **Linked brightness** switch.
- **Tray scroll:** scroll the mouse wheel over the tray icon to change brightness, by 5 % or 10 % per notch, on every screen or only the one with the taskbar. It shows the on-screen popup and pauses auto brightness like a slider.
- **Idle dimming:** after a few minutes without activity the screens fade to 10 %, and come back as soon as you move the mouse or press a key. Choose a wait of 1-60 minutes and a level of 0-100 % under **Settings → Features**, and turn it on with the **Idle dimming** switch. Full-screen video and games are never dimmed.
- **On-screen popup:** brightness hotkeys and profile changes show a small pill on every changed screen, with the monitor name and the new percentage. It never takes focus, sits above the taskbar and fades out after about 1.5 seconds. Turn it off with the **On-screen popup** switch.
- **Per-app profiles:** give an app a profile and Lumenix applies it while that app is in front, then puts the previous profile or brightness back when you leave. It is off by default, and the foreground watch only runs while the switch is on.
- **Per-app rules in Settings:** add, change and remove app-to-profile rules in **Settings → Profiles**. Pick an app that is running or type its file name; every change saves at once and takes effect live.
- **Input & power:** switch a monitor's input or turn it off from its card, using only the inputs and DPM off mode the monitor lists. The first switch and first turn-off ask once, with **Don't ask again**. Optional **Turn off all screens** and **Next input** hotkeys start with no keys set. Screens Lumenix turned off wake again on the next mouse or keyboard input.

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
