# Settings reference

Open **Settings** with the gear button in the flyout bottom bar, or with **Settings…** in the tray menu. The Settings window has a sidebar with seven pages: **General**, **Hotkeys**, **Profiles**, **Monitors**, **Auto brightness**, **Features** and **About**. The Lumenix version is shown at the bottom of the sidebar.

Every page uses the same rounded cards: rows have a label and short description on the left and their control on the right, with separators between rows. Helper text sits under its section title or inside a card.

Closing Settings hides the window; Lumenix keeps running in the tray. **Ctrl+W** or **Alt+F4** closes it. **Esc** leaves it open.

![The Settings window on the Features page](media/settings-features.png)

## General

How Lumenix looks and starts.

- **Theme**: **Follow Windows** (default), **Light** or **Dark**. **Follow Windows** switches with the Windows light/dark setting while Lumenix is running.
- **Accent colour**: **Lumenix violet** (default) or **Windows accent**. The Windows accent option follows a change of accent colour in Windows Settings.
- **Start with Windows** (default off): launches Lumenix in the tray when you sign in. It uses a per-user startup entry, so it needs no admin rights. In the Microsoft Store version, Windows manages this switch, and Lumenix shows a note if it was turned off in Windows Settings. This is the same setting as **Start with Windows** on the Features page.
- **Start hidden in the tray** (default on): keeps the flyout closed at startup. Turn it off to open the flyout when Lumenix starts.

Theme and accent changes apply to the flyout and Settings as you click them, and the accent colour is also used by the on-screen popup.

## Hotkeys

- **Use global hotkeys** (default on): the same setting as **Global hotkeys** on the Features page. Turning it off unregisters every key while keeping your key choices.
- The rows list every action with its key box, **✕** to turn it off and **Reset** to restore its default.
- Click a key box and press the new combination. It must include **Ctrl**, **Alt** or **Win**. **Esc** cancels.

See [Hotkeys, tray scroll and the on-screen popup](hotkeys.md) for all default keys and supported keys.

## Profiles

- **My profiles**: **Save current as…** sits in the card header. Each profile row shows a star (**★**) on the active one, its name, **Colour ✓** or **Colour —** for whether it includes colour settings, **Apply**, a pencil (**✎**) rename button, a bin (**🗑**) delete button (with confirmation) and **↑** / **↓** reorder buttons. The order is the order the next-profile hotkey follows, shown in a small footer line. When there are no profiles yet, the card shows one line explaining how to save one.
- **Save current as…**: saves the current monitor values under a new name. The panel asks for a profile name and has an **Include colour settings** checkbox.
- **Per-app profiles**: the switch in the card header is the same setting as **Per-app profiles** in **Settings → Features**. Add rules from running apps (with **Refresh**) or by typing an `.exe` name, choose a profile for each rule and delete rules with the bin button. Rules save as soon as you change them. When the switch is off, the card stays visible and the rules area is dimmed with "Turn this on to use these rules." until you turn the feature on. When there are no profiles yet, the card says "Save a profile first."

See [Profiles](profiles.md) for saving, switching, managing and per-app rules.

## Monitors

This page shows what Lumenix knows about each screen, with each monitor in one card. The card header shows the monitor name and a backend badge such as **DDC/CI**, **Laptop**, **Software** or **USB**. Below it are label/value rows:

- **Connection**, such as direct HDMI or USB-C,
- **HDR** **On** or **Off**,
- **Working controls** in plain words, such as "Brightness, contrast, colour preset, RGB gains, input, power",
- **Picture controls** listed read-only when the monitor reports any,
- **Monitor details** read-only from the monitor itself: **Type**, **Reported model**, **DDC/CI version** and **Reported controls** from its capabilities string, plus **Firmware version**, **Usage hours** and **Display technology** when the monitor answers those reads. Codes Lumenix doesn't know, including brand-specific codes `0xE0`–`0xFF`, are listed under **Other codes the monitor reports (not changed by Lumenix)** with their current values. A laptop panel shows a **Source** row with **Laptop screen (WMI)** and a screen without DDC/CI shows **Source: No DDC/CI answer**. These reads never change anything on the monitor,
- **Quirk entry**, if a quirks entry matched it,
- **Needs attention** with the reason when there is a problem.

Each monitor card has these buttons aligned on the right in one row:

- **Probe again** re-checks that monitor's safe controls on the worker thread and updates the cached result. It only writes back the value it just read for sliders, reads display mode, image mode and scaling without writing them, and never sends factory reset.
- **Report my monitor** opens a report preview. **Copy** puts the report on the clipboard, and **Open GitHub issue** opens the monitor report form in your browser with the fields filled in. **Hide report** closes the preview.
- **Report my hub** opens the same style of preview for a hub report.

A small card at the top of the page has a **Tested USB hubs and docks** row with a **Hubs that work** link.

Reports are built on your PC and shown in the preview first. The monitor report includes the same **Monitor details** block, including the values of any other codes the monitor reports, so reports can help teach Lumenix brand-specific codes. Lumenix never uploads anything by itself. Serial fields are stripped, and the report has no device path, user folder or user name. A link with too much data to fit is left out of the URL, copied to the clipboard and you are asked to paste it into the report form.

Your own model fixes and friendly names can go in `%APPDATA%\Lumenix\quirks.toml`. A missing or invalid file is ignored and never stops Lumenix starting.

See [USB hubs, docks and adapters](hubs.md) for the tested hub list.

## Auto brightness

- **Auto brightness** switch (default off) with a status line underneath.
- **Mode**: **Sun** or **Schedule**.
- In **Sun** mode: **Day** level (default 80 %), **Night** level (default 30 %) and **Fade (min)** (default 45, 0 to 180 minutes in 5-minute steps). The **Approximate location** row shows the saved location date, with **Refresh location** and, when Windows location is off, **Use time schedule**.
- In **Schedule** mode: time-and-level points, default `07:00` at 80 %, `19:00` at 40 % and `23:00` at 20 %. Each point has a time field, a level slider and **Remove**, and **Add point** adds one up to eight points.
- **When I change brightness myself**: **Pause for 1 hour** (default), **Pause until the next change**, or **Turn auto brightness off**.

See [Auto brightness](auto-brightness.md) for how both modes, pauses and idle dimming work.

## Features

Every optional feature has its own switch. Changes take effect at once, and the switches are grouped under **Brightness & display**, **Automation**, **Monitors** and **App**.

Directly under **Idle dimming** are its two options:

- **Idle dimming wait** (default 5 minutes, from 1 to 60 minutes).
- **Idle dimming level** (default 10 %, from 0 to 100 %).

Directly under **Tray scroll** are its two options:

- **Tray scroll target**: **All screens** (default) or **Screen with the taskbar**. While **Linked brightness** is on, a tray scroll moves every screen together whatever this target is.
- **Tray scroll step**: **5%** (default) or **10%**.

### Brightness & display

| Feature | Default | What it does |
| --- | --- | --- |
| **Linked brightness** | Off | Moves every screen together and keeps the gaps between them. Only usable with at least two screens and when every screen has hardware brightness control (DDC/CI, laptop or USB). Otherwise the switch is disabled with a note. Also adds a **Link screens** icon to the flyout bottom bar: purple when on, grey when off, and hidden when linked brightness isn't available. While linked is on, an **All screens** card above the bottom bar shows a 0-100 slider that moves every screen together and keeps the gaps, and each screen card hides its own brightness slider. |
| **Software dimming** | On | Dims screens that can't change brightness themselves, such as screens without DDC/CI or behind a blocking hub, with a **Software** brightness slider. It uses the display's gamma ramp first, then a dark overlay if Windows refuses the ramp, and never dims below 20 %. Turning it off restores dimmed screens and removes their software controls. |
| **HDR SDR brightness** | On | While Windows HDR is on, shows an **SDR brightness** slider on external screens that support it. Built-in laptop panels never show it. If Windows refuses writes, the slider is replaced by a note and **Open Windows HDR settings** link. Turning it off hides the control and stops HDR reads. |

### Automation

| Feature | Default | What it does |
| --- | --- | --- |
| **Auto brightness** | Off | Follows sunrise and sunset or your own time schedule. Its switch here is the same setting as on **Settings → Auto brightness**. |
| **Restore after sleep** | On | Puts each monitor's remembered brightness and colour values back after sleep or hibernate, a display layout change, or a monitor being plugged back in. |
| **Idle dimming** | Off | Lowers the screens after a while without mouse or keyboard input, and restores them on any input. It does not dim while a full-screen app is in front. Its wait and level options sit under the switch. |
| **Per-app profiles** | Off | Applies a chosen profile while a chosen app is in front, then puts the previous profile or brightness back when you leave the app. Its rules are in **Settings → Profiles**. |

### Monitors

| Feature | Default | What it does |
| --- | --- | --- |
| **Input & power** | Off | Shows an **Input** picker and power button on cards whose monitor reports them. The first switch or turn-off asks with **Don't ask again**. Also enables the optional **Turn off all screens** and **Next input** hotkeys. Turning it off hides the controls. |
| **USB monitors** | On | Controls USB monitors such as Apple Studio Display, Pro Display XDR and LG UltraFine (brightness only). Turning it off stops USB enumeration and their cards disappear until it is turned back on. |
| **Picture modes** | On | Shows the collapsed **Picture** section on cards when the monitor reports picture controls: display mode, image mode, colour temperature, saturation, hue, black level, sharpness, gamma, scaling and brand-specific picture controls. Also lists them read-only in **Settings → Monitors**. Turning it off hides them. |
| **Auto-detect** | On | Checks each monitor model once to find out which controls really work, and caches the result. Controls that fail the check are hidden. Turning it off trusts the monitor's capabilities string and quirks only, with no probing. |

### App

| Feature | Default | What it does |
| --- | --- | --- |
| **Global hotkeys** | On | Lets the brightness, next-profile, input and power shortcuts work while Lumenix is in the tray. Turning it off unregisters every key; your key choices stay saved. |
| **Update check** | On | Looks for a new Lumenix version at startup and every 24 hours. Turning it off stops the automatic timer, while **Check for updates** in the tray and on **Settings → About** still works. Not shown in the Microsoft Store version. |
| **Start with Windows** | Off | Opens Lumenix in the tray when you sign in, using a per-user startup entry. This is the same switch as on **Settings → General**. |
| **On-screen popup** | On | Shows the small brightness pill when a hotkey, profile or tray scroll changes a screen. Turning it off hides the popup. |
| **Tray scroll** | On | Lets you scroll the mouse wheel over the tray icon to change brightness, ignoring wheel events anywhere else. Its target and step options sit under the switch. Turning it off stops listening for the wheel. |

## About

The page starts with the Lumenix logo, the app name and version, followed by:

- **Check for updates automatically** (default on): looks for a new version at startup and every 24 hours.
- **Update status** and **Check for updates**: the status line shows when the last check ran or the result of a manual check. **Check for updates** works even when automatic checks are off. When a newer version is found, an **Install** button appears.
- **Changelog**: the built-in release notes of every version, one version at a time. Choose a version from the dropdown (newest first; it starts on the version you are running). Its release date appears on the right and **Read the full changelog on GitHub ↗** opens every version on one page.
- **Links**: **Website and GitHub**, **Releases**, **Report a problem** and **Licence**.
- **Third-party licences**: notes on open-source software.
- **Built with Slint**: the Slint attribution centred in a full-width card at the very bottom of the page.

Updates are only downloaded and installed when you click **Install**, and every update is checked for a valid Lumenix signature before it is installed. In the Microsoft Store version, updates come from the Microsoft Store and the update controls are replaced by that note; there is no **Check for updates** in the tray menu or on the Features page.

## Settings file

Lumenix stores its settings, profiles, remembered monitor values and feature switches in:

```
%APPDATA%\Lumenix\config.toml
```

Editing this file by hand is optional; you can do everything in the app. Lumenix writes it for you, and a missing file simply gives the defaults. If the file can't be read or parsed, Lumenix moves it aside as `config.toml.bad` and starts with defaults, so a damaged file never stops the app from starting.

Feature switches live in the `[features]` table under lowercase keys: `hotkeys`, `restore_on_wake`, `osd`, `tray_scroll`, `linked_brightness`, `idle_dimming`, `per_app_profiles`, `input_power`, `software_dimming`, `hdr_sdr_brightness`, `usb_monitors`, `picture_modes` and `auto_detect`. Three switches keep their existing settings instead: **Auto brightness** uses `[auto] enabled`, **Update check** uses `[updates] check_automatically`, and **Start with Windows** uses `[settings] autostart`. Other tables include `[settings]`, `[hotkeys]`, `[[profiles]]`, `[auto]`, `[idle]`, `[tray_scroll]`, `[linked]`, `[[per_app.rules]]`, `[input_power]` and `[updates]`. The file is plain TOML and easy to read.
