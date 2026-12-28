# Lumenix

[![CI](https://github.com/Dannyz15/lumenix/actions/workflows/ci.yml/badge.svg)](https://github.com/Dannyz15/lumenix/actions/workflows/ci.yml) [![Latest release](https://img.shields.io/github/v/release/Dannyz15/lumenix)](https://github.com/Dannyz15/lumenix/releases/latest) [![Licence: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#licence)

**One app to control all your displays.**

Lumenix is a free display control app for Windows. It controls brightness, colour, picture, input and HDR for monitors of any brand, from a small Windows 11 style flyout in the taskbar corner.

<p align="center"><img src="docs/media/flyout.png" alt="The Lumenix flyout with an MSI monitor and a laptop screen" width="360"></p>

## Features

- **Brightness for every screen:** external monitors (DDC/CI), laptop panels and USB monitors, with software dimming for screens that can't do it themselves
- **Link screens:** one **All screens** slider moves every screen and keeps their gaps
- **Colour and picture:** contrast, colour presets, RGB gains, picture modes, colour temperature, sharpness, gamma and more, whatever each monitor supports
- **Profiles:** save your screens and switch with one click, a hotkey, or automatically when an app is in front
- **Auto brightness:** follow sunrise and sunset, or your own schedule
- **Idle dimming, input switching and power off** for monitors that support them
- **HDR:** the Windows SDR brightness slider on HDR screens, where Windows allows it
- **Hotkeys, tray scroll and an on-screen popup** for quick changes
- **Monitor details:** see everything your monitor reports, and send a report to help add support
- **Signed updates** you choose to install; no telemetry, no account

## Screenshots

| Features | Monitors | About |
|---|---|---|
| ![Settings, Features page](docs/media/settings-features.png) | ![Settings, Monitors page](docs/media/settings-monitors.png) | ![Settings, About page](docs/media/settings-about.png) |

## Download

**[Get Lumenix from the Microsoft Store](https://apps.microsoft.com/detail/9NJ3MNNX6399)** (recommended): free, with no security warning, and the Store keeps it up to date.

Or get the installer from [GitHub Releases](https://github.com/Dannyz15/lumenix/releases/latest). It's the same app with its own signed updates. Install only one of the two.

- **`lumenix_<version>_x64-setup.exe`**: installs for your user only, no admin needed.
- **`lumenix_<version>_x64_en-US.msi`**: the same app as a Windows Installer package.

The GitHub installers aren't code-signed yet, so Windows SmartScreen may say "Windows protected your PC" the first time. Click **More info → Run anyway** if you trust the download. To check it first:

```powershell
Get-FileHash .\lumenix_<version>_x64-setup.exe -Algorithm SHA256        # compare with SHA256SUMS.txt
gh attestation verify .\lumenix_<version>_x64-setup.exe --repo Dannyz15/lumenix
```

**Requirements:** Windows 10 or 11. For hardware control of an external monitor, turn on **DDC/CI** in the monitor's own menu (if it has that option).

## What's new

Click a version to read its release notes, or see [all release notes](CHANGELOG.md).

| Version | Date | In short |
|---|---|---|
| [**1.0.1**](CHANGELOG.md#101---2026-12-29) | 29 Dec 2026 | Closes straight away when you uninstall it, the Store updates it, or Windows shuts down |
| [**1.0.0**](CHANGELOG.md#100---2026-12-27) | 27 Dec 2026 | First stable version: Microsoft Store, new flyout layout, more picture controls, user guide |
| [**0.4.0**](CHANGELOG.md#040---2026-12-16) | 16 Dec 2026 | More monitor brands, software dimming, HDR, USB monitors and picture modes |
| [**0.3.0**](CHANGELOG.md#030---2026-12-14) | 14 Dec 2026 | Settings window, per-app profiles, idle dimming, linked brightness and tray scroll |
| [**0.2.0**](CHANGELOG.md#020---2026-12-13) | 13 Dec 2026 | Profiles, hotkeys, auto brightness and signed updates |
| [**0.1.0**](CHANGELOG.md#010---2026-12-12) | 12 Dec 2026 | First public version |

## Quick start

1. Install Lumenix and find its icon in the taskbar corner (it may be under **^**, the hidden icons).
2. Click the icon to open the flyout and move a slider.
3. Open **⚙ Settings** for profiles, hotkeys, auto brightness and every other option.

## Learn more

The [User guide](docs/README.md) explains everything step by step:

- [Getting started](docs/getting-started.md) · [Troubleshooting](docs/troubleshooting.md) · [FAQ and privacy](docs/faq.md)
- [Supported monitors](docs/supported-monitors.md) · [USB hubs, docks and adapters](docs/hubs.md)
- [Colour and picture](docs/colour-and-picture.md) · [Profiles](docs/profiles.md) · [Auto brightness](docs/auto-brightness.md) · [Hotkeys](docs/hotkeys.md) · [Settings](docs/settings.md)

## Privacy

Lumenix has no telemetry, no analytics and no account. **The update check is the only network request**: an HTTPS request for the [latest release](https://github.com/Dannyz15/lumenix/releases/latest) manifest, with no personal data. You can switch it off in **Settings → About**; the Microsoft Store version doesn't make it at all. Updates are installed only when you click **Install**, and only if their signature is valid. Monitor reports are shown to you first and never uploaded by Lumenix. Details: [FAQ and privacy](docs/faq.md) and [Privacy policy](docs/privacy.md).

## Command line

```powershell
lumenix --list                 # monitors, brightness and supported controls
lumenix --get 1 0x10           # read brightness of monitor 1
lumenix --set 1 0x10 40        # set it (factory reset 0x04 is always refused)
lumenix --fake --show          # try the app with simulated monitors
```

More in [Troubleshooting](docs/troubleshooting.md).

## Building from source

You need [Rust](https://rustup.rs) (stable, MSVC toolchain).

```powershell
git clone https://github.com/Dannyz15/lumenix
cd lumenix
cargo run -- --show            # start with the flyout open
```

See [Architecture](docs/architecture.md) for how the app is put together.

## Contributing

Contributions are welcome; see [CONTRIBUTING.md](CONTRIBUTING.md). If Lumenix doesn't work well with your monitor or hub, use **Report my monitor** or **Report my hub** in **Settings → Monitors**.

## Licence

Lumenix is dual-licensed under the [MIT licence](LICENSE-MIT) or the [Apache License 2.0](LICENSE-APACHE), at your option. Unless you explicitly state otherwise, any contribution you intentionally submit for inclusion in Lumenix is dual-licensed as above, without any additional terms or conditions.

The UI is built with [Slint](https://slint.dev), used under its Royalty-free licence.

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-whitebg.png)](https://slint.dev)
