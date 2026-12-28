# Getting started

Lumenix is a Windows app that runs in the notification area. There is no account and no setup wizard: install it, find the tray icon and your screens appear in the flyout.

![The Lumenix flyout with two monitor cards](media/flyout.png)

## Download and install

There are two ways to get Lumenix. Both are the same app; install only one of them.

### Microsoft Store (recommended)

Open [Lumenix in the Microsoft Store](https://apps.microsoft.com/detail/9NJ3MNNX6399) and click **Install**. The Store keeps it up to date.

### GitHub

1. Open [Releases](https://github.com/Dannyz15/lumenix/releases/latest) and get the latest version.
2. Download **`lumenix_<version>_x64-setup.exe`**. This is the installer most people want. It installs for your user only and needs no admin rights.
3. Or download **`lumenix_<version>_x64_en-US.msi`** if you prefer a Windows Installer package. It contains the same app.

The GitHub installers aren't code-signed yet, so Windows SmartScreen may say "Windows protected your PC" the first time. Click **More info** → **Run anyway** if you trust the download. You can check the file against `SHA256SUMS.txt` from the same release and verify its build provenance:

```powershell
Get-FileHash .\lumenix_<version>_x64-setup.exe -Algorithm SHA256

# Verify the build provenance (needs the GitHub CLI)
gh attestation verify .\lumenix_<version>_x64-setup.exe --repo Dannyz15/lumenix
```

## First start

When Lumenix starts, it stays in the notification area (the system tray) instead of opening the flyout. Look for the Lumenix icon there; if you don't see it, click the chevron for hidden icons.

Left-click the tray icon to open the flyout. Lumenix runs as a single instance: starting it again while it is already running exits at once. Right-click the icon for its menu. Settings and remembered values are kept in `%APPDATA%\Lumenix\config.toml`.

## The tray icon and flyout

Left-click the tray icon to open the flyout above it. Left-click again, press **Esc**, or click anywhere else to hide it. Right-click the icon for **Open Lumenix**, **Profiles**, **Check for updates**, **Settings.**, **Start with Windows** and **Quit**. While an update is ready, an **Install update v...** item also appears in the menu.

The flyout header shows only the centred Lumenix logo and name. Below it is one card per screen, and the bottom bar has the profile menu on the left with **Link screens** and **Settings** on the right:

- **Monitor card:** the screen's name and a badge for how Lumenix controls it, such as **DDC**, **Laptop**, **USB**, **Software** or **Fake** (in `--fake` mode).
- **Brightness slider:** drag it to change that screen's brightness. The card shows the value the monitor reports back. While linked brightness is on, each screen card hides this slider and the **All screens** card above the bottom bar moves every screen together.
- **SDR brightness:** when Windows HDR is on for an external screen, an **SDR brightness** slider appears under the normal brightness slider. If Windows makes the setting read-only, the card's **ⓘ** note says "SDR content brightness: change it in Windows HDR settings" and has an **Open Windows HDR settings** link.
- **Colour:** click **Colour** to expand it. It has **Contrast**, **Presets** and **Red**, **Green** and **Blue** gain sliders when the monitor supports them. RGB gains apply in the **Custom** preset; moving a gain switches the monitor to **Custom** first if it offers that preset.
- **Picture:** click **Picture** to expand it. Monitors that offer picture controls show a dropdown for list controls such as display mode and brand modes, and sliders for controls such as sharpness and gamma.
- **Notes and links:** notes such as connection limitations, a DDC/CI tip or a USB monitor, and their links, are hidden behind a small **ⓘ** button in the card header. The button only appears when the card has a note or links; click it, or press **Tab** to reach it and **Enter** or **Space** to open it, to show a compact note area under the header. It is closed by default. A screen with a problem can show **Report this monitor**. A screen that doesn't answer DDC/CI, such as one behind a blocking hub or on a DisplayLink dock, shows **Hubs that work** and **Report my hub** instead.

The controls on a card depend on what the monitor actually supports and on the switches in **Settings → Features**. For example, **Input & power** is off by default; when it is on, cards whose monitor reports an input or power mode also show an **Input** picker and a power button.

With at least two screens, a **Link screens** link icon appears in the flyout bottom bar next to the **Settings** button when every screen uses hardware brightness control. Click it to turn linked brightness on or off; it is purple when on and grey when off. While it is on, an **All screens** card sits above the bottom bar with a 0-100 slider that moves every screen together and keeps the gaps between them, and each screen card hides its own brightness slider. The icon and card are hidden while any screen uses software dimming.

## Settings

Open Settings with the **Settings** button in the flyout bottom bar or **Settings.** in the tray menu. It opens a normal Windows 11 window with a sidebar:

- **General:** **Theme** (Follow Windows, Light or Dark), **Accent colour** (Lumenix violet or Windows accent), **Start with Windows** and **Start hidden in the tray**.
- **Hotkeys:** change the keys for brightness, profiles, input and power, turn them off or reset them, and switch **Use global hotkeys** on or off.
- **Profiles:** apply, rename, delete, reorder and save profiles, and manage **Per-app profiles** rules.
- **Monitors:** what Lumenix knows about each screen, with **Probe again**, **Report my monitor** and **Report my hub**.
- **Auto brightness:** the switch and the full setup for sunrise/sunset and schedule mode.
- **Features:** every optional feature with its own switch, plus options for **Tray scroll** and **Idle dimming**.
- **About:** the version, updates, the built-in **Changelog** with every version's release notes, links, third-party licences and the **Built with Slint** card at the bottom.

Closing Settings hides the window while Lumenix keeps running in the tray. **Ctrl+W** or **Alt+F4** closes it; **Esc** leaves it open.

## Start with Windows

Turn on **Start with Windows** in **Settings → General** or from the tray menu. It is a per-user setting, so it needs no admin rights: it writes `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Lumenix` with the app path and `--tray`, and removes that value when turned off. With it on, Lumenix starts in the notification area when you sign in to Windows.

The **Start hidden in the tray** switch in **Settings → General** keeps the flyout closed at startup. It is on by default.

## Updates

Lumenix checks for a new version once at startup and then every 24 hours. When one is ready, a slim notice at the top of the flyout says **Lumenix vX.Y.Z is available** with **Install**, **Later**, **Skip this version** and **What's new**. Nothing is downloaded or installed until you click **Install**. Lumenix checks the release signature before installing and refuses a tampered or unsigned update.

**Settings → About** shows the version and update status. Use **Check for updates** to check yourself, even when automatic checks are off, and switch **Check for updates automatically** on or off. When a new version is ready, **Install** appears there too. **Check for updates** reports **Lumenix is up to date** when there is nothing new. The built-in **Changelog** section shows the release notes of every version. **Check for updates** and **Install update v...** are also in the tray menu.

The Microsoft Store version has none of these update controls, because the Store updates it.

![Settings → About with the update check and Changelog](media/settings-about.png)

## Uninstall

Uninstall Lumenix from Windows **Settings → Apps**. The recommended installer's uninstaller also removes the **Start with Windows** entry.

Your settings, profiles and quirks overrides stay in `%APPDATA%\Lumenix`. Delete that folder by hand if you want to remove them too.
