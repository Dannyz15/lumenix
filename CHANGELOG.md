# Lumenix changelog

Every release of Lumenix, newest first. Download the latest version from [Releases](https://github.com/Dannyz15/lumenix/releases/latest).

## [Unreleased]

## [1.0.1] - 2026-12-29

A small update that fixes how Lumenix closes.

### Improved

- **Changelog:** **Settings → About → What's new** is now called **Changelog**. It has the release notes of every version, and its link opens the full changelog on GitHub.

### Fixed

- **Closing when Windows asks:** Lumenix now saves your settings and closes straight away when you uninstall it, when the Microsoft Store updates it, or when you sign out or shut down. Before, uninstalling the Store version while Lumenix was open could hang for about half a minute.

### Good to know

- Coming from 1.0.0? The old version is the one being closed, so the Store may still take a little longer this one time. To avoid it, right-click the tray icon and choose **Quit** first.
- Your settings, profiles and hotkeys stay as they are.

### Download

Get **`lumenix_1.0.1_x64-setup.exe`** (recommended, no admin needed) or the `.msi` below. To check the download, see [Download](https://github.com/Dannyz15/lumenix#download) in the README.

## [1.0.0] - 2026-12-27

The first stable version of Lumenix, with a full user guide, a cleaner look and a Microsoft Store version.

### New

- **Microsoft Store version:** the same app, updated by the Store. The version on GitHub keeps its own signed updates.
- **More picture controls:** image mode, colour temperature, saturation, hue, black level and scaling, on monitors that report them. Profiles save them with **Include colour settings**.
- **Monitor details:** **Settings → Monitors** shows what each screen reports about itself, such as model, firmware version, usage hours and supported controls. It only reads these details, and **Report my monitor** includes them.
- **User guide:** step-by-step pages for every feature, troubleshooting and an FAQ. Start at [docs/README.md](https://github.com/Dannyz15/lumenix/blob/main/docs/README.md).
- **Privacy policy:** what Lumenix does and doesn't do with your data, on [one page](https://github.com/Dannyz15/lumenix/blob/main/docs/privacy.md).

### Improved

- **New flyout layout:** the logo and name are centred at the top, and a bottom bar holds the profile dropdown, the **Link screens** icon and **Settings**. Notes about a screen sit behind a small ⓘ button.
- **Link screens:** now a link icon in the bottom bar, purple when on. The **All screens** slider sits just above it, and each screen's own slider is hidden while it is on.
- **Tidier Settings window:** every page uses the same cards, spacing and columns, so everything lines up.
- **Clearer Profiles page:** one card for **My profiles** and one for **Per-app profiles**.
- **Real monitor names:** screens that Windows calls "Generic PnP Monitor" now show their brand and model, such as **Dell P2422H**.
- **Plain words on the Monitors page:** "Brightness, contrast, input" instead of technical codes.
- **What's new:** **Settings → About** shows one version at a time, chosen from a dropdown.

### Fixed

- **Smooth sliders on slow monitors:** brightness, contrast, RGB, picture and SDR sliders no longer lag, jump back or stop at the wrong value while you drag them.
- **Schedule points:** the level slider no longer stops in the middle of a drag.
- **Tray scroll and brightness hotkeys:** brightness changes straight away and no longer jumps back to an old value.
- **Tray scroll with Link screens on:** every screen now moves together.
- **Tray scroll only over the tray icon:** scrolling in Windows menus or other places no longer changes brightness.
- **On-screen popup:** it no longer flashes as a small window or with a light-blue frame before it appears.
- **Settings pages:** a page now always opens at the top, not part-way down.

### Good to know

- Coming from 0.2.0, 0.3.0 or 0.4.0? Lumenix offers this update by itself; click **Install**. Your settings, profiles and hotkeys stay as they are.
- Install either the Microsoft Store version or the GitHub version, not both.
- Found a monitor or hub that doesn't work well? Use **Report my monitor** or **Report my hub** in **Settings → Monitors**.

### Download

Get **`lumenix_1.0.0_x64-setup.exe`** (recommended, no admin needed) or the `.msi` below. To check the download, see [Download](https://github.com/Dannyz15/lumenix#download) in the README.

## [0.4.0] - 2026-12-16

### New

- **Works with more monitor brands:** each monitor card is built from what that screen really supports. Lumenix checks a monitor model once, without changing anything on screen, remembers the result and hides controls that don't answer. A built-in list of per-model fixes adds friendly names, and you can add your own in `%APPDATA%\Lumenix\quirks.toml`.
- **Software dimming:** screens that can't change their own brightness (no DDC/CI, some TVs and docks) are dimmed by Lumenix instead, never below 20 %, with a tip to turn DDC/CI on in the monitor's menu. The original picture is always put back when Lumenix closes.
- **Connection type:** Lumenix shows how each screen is connected (built-in, direct, USB-C, Thunderbolt, MST hub or DisplayLink) and explains on the card when a dock or hub blocks hardware control.
- **Picture modes:** monitors that offer display mode (Game, Movie, sRGB…), sharpness, gamma or brand modes get a collapsed **Picture** section on their card. Profiles save them together with colour when **Include colour settings** is ticked.
- **HDR:** on external screens with Windows HDR on, an **SDR brightness** slider changes Windows' SDR content brightness. Where Windows doesn't allow that change, the card links to the Windows HDR settings instead. Built-in laptop screens keep using the normal brightness slider.
- **USB monitors:** Apple Studio Display, Pro Display XDR and LG UltraFine get brightness control over USB. This is **untested on real hardware** yet, so please report how it works.
- **Monitors page and Report my monitor:** **Settings → Monitors** shows each screen's connection, working controls and picture controls, with **Probe again**. **Report my monitor** shows a report you can **Copy** or open as a pre-filled GitHub issue. Serial numbers are removed and Lumenix never sends anything by itself.

### Improved

- **Tidier flyout:** auto brightness is now set up and switched on or off only in **Settings → Auto brightness**. Linked brightness has moved to a **Link screens** switch at the bottom of the flyout; when it's on, an **All screens** slider there moves every screen and keeps the differences between them.
- **Updates and release notes in one place:** **Settings → About** now has **Check for updates**, the automatic update switch, and a **What's new** list with these release notes built in.
- **Link screens** is only offered when every screen has hardware brightness control. It is hidden while a screen uses software dimming, and comes back by itself when every screen can change its own brightness again.
- **USB hubs and docks:** a screen behind a hub, dock or adapter that blocks DDC/CI now says so on its card, with **Hubs that work** (a [list of tested hubs](https://github.com/Dannyz15/lumenix/blob/main/docs/hubs.md)) and **Report my hub** to add yours. **Settings → Monitors** has both too.

### Fixed

- **Follows Windows brightness:** when you change brightness with Windows (the Quick Settings slider, laptop brightness keys or adaptive brightness), the laptop card follows straight away. Opening the flyout also re-reads every screen, so changes made with a monitor's own buttons show up.
- **Screens without DDC/CI no longer disappear:** monitors behind a USB-C hub or dock that blocks DDC/CI, and monitors with DDC/CI turned off, now show up with software dimming and a tip, instead of missing from Lumenix.

### Good to know

- New switches in **Settings → Features**: Software dimming, HDR SDR brightness, USB monitors, Picture modes and Auto-detect. All are on by default.
- Coming from 0.2.0 or 0.3.0? Lumenix offers this update by itself; click **Install**.

### Download

Get **`lumenix_0.4.0_x64-setup.exe`** (recommended, no admin needed) or the `.msi` below. To check the download, see [Download](https://github.com/Dannyz15/lumenix#download) in the README.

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
