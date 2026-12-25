# Microsoft Store listing text

Copy each field below into Partner Center. The Store limits are shown in brackets.

## Product name (≤ 256 chars)

Lumenix

## Short description (≤ 270 chars)

Control brightness, colour, picture, input and HDR for monitors of any brand from a small Windows 11 style flyout in the notification area.

## Description (≤ 10,000 chars)

Lumenix is a free display control app for Windows. It controls brightness, colour, picture, input and HDR for monitors of any brand from a small Windows 11 style flyout in the notification area.

### What it does

- **Brightness for every screen:** external monitors through DDC/CI, built-in laptop panels through Windows, and USB monitors, with software dimming for screens that can't do it themselves.
- **Link screens:** one **All screens** slider moves every screen together and keeps the gaps between them.
- **Colour and picture:** contrast, colour presets, RGB gains, picture modes, colour temperature, sharpness, gamma and more, whatever each monitor supports.
- **Profiles:** save your screens and switch with one click, a hotkey, or automatically when an app is in front.
- **Auto brightness:** follow sunrise and sunset, or set your own time schedule.
- **Idle dimming, input switching and power off** for monitors that support them.
- **HDR:** the Windows SDR brightness slider on HDR screens.
- **Hotkeys, tray scroll and an on-screen popup** for quick changes.
- **Monitor details:** see everything your monitor reports, and prepare a report to help add support for it. Nothing is sent unless you submit it yourself on GitHub.

Lumenix is for anyone who wants one place to control every screen on a Windows PC, whatever the brand. It shows only the controls each monitor actually supports.

### Privacy

Lumenix has no telemetry, no ads and no account. Settings stay on your PC, and the optional location used for sunrise and sunset is never sent anywhere. The GitHub download's optional update check contacts GitHub only; the Microsoft Store version is updated by the Store.

### Tip

If brightness or other controls don't appear for an external monitor, turn on **DDC/CI** in the monitor's own menu (sometimes under its OSD or setup settings). Many monitors ship with DDC/CI turned off.

### Requirements

Windows 10 (version 2004 or later) or Windows 11, 64-bit (x64). Hardware control of an external monitor needs a monitor with DDC/CI. Laptop screens, USB monitors and software dimming work without DDC/CI.

## What's new in this version (≤ 1,500 chars)

First Microsoft Store release of Lumenix (version 1.0.0).

Control brightness, colour, picture, input and HDR for monitors of any brand from the notification area. Brightness works with external monitors over DDC/CI, laptop screens, USB monitors, and software dimming as a fallback. Includes linked brightness, profiles, per-app profiles, auto brightness, idle dimming, hotkeys, tray scroll and monitor reports.

No telemetry, no ads and no account.

## Product features (up to 20 lines, each ≤ 200 chars)

- Brightness for every screen: external monitors (DDC/CI), laptop panels and USB monitors, with software dimming for screens that can't do it themselves
- Link screens: one All screens slider moves every screen and keeps their gaps
- Colour and picture: contrast, colour presets, RGB gains, picture modes, colour temperature, sharpness, gamma and more, whatever each monitor supports
- Profiles: save your screens and switch with one click, a hotkey, or automatically when an app is in front
- Auto brightness: follow sunrise and sunset, or your own schedule
- Idle dimming, input switching and power off for monitors that support them
- HDR: the Windows SDR brightness slider on HDR screens
- Hotkeys, tray scroll and an on-screen popup for quick changes
- Monitor details: see everything your monitor reports, and prepare a report to help add support
- No telemetry, no ads and no account

## Search terms (up to 7, each ≤ 30 chars)

1. `brightness`
2. `monitor brightness`
3. `DDC/CI`
4. `dimmer`
5. `display control`
6. `night brightness`
7. `HDR`

## Category and price

- **Category:** Utilities & tools
- **Price:** Free

## Copyright (≤ 200 chars)

© 2026 Dannyz15

## Privacy policy URL (URL)

https://github.com/Dannyz15/lumenix/blob/main/docs/privacy.md

## Website and support (URLs)

- **Website:** https://github.com/Dannyz15/lumenix
- **Support:** https://github.com/Dannyz15/lumenix/issues

## System requirements (plain text)

Windows 10 (version 2004 or later) or Windows 11, x64; a monitor with DDC/CI for hardware control.

## Screenshots plan (Store desktop screenshots must be at least 1366×768)

Use these images from `docs/media/` in this order. The maintainer will capture final Store versions at desktop size (at least 1366×768).

1. `docs/media/flyout.png` — The Lumenix flyout with an external monitor and a laptop screen.
2. `docs/media/settings-features.png` — Settings, Features page: turn optional features on or off.
3. `docs/media/settings-monitors.png` — Settings, Monitors page: connection, working controls and monitor details.
4. `docs/media/settings-about.png` — Settings, About page: version, updates, links and licences.

Each caption is under 200 characters.

## Notes for certification (plain text)

Lumenix lives in the notification area (tray). Click the tray icon to open the flyout. Hardware control needs a monitor with DDC/CI; otherwise Lumenix uses laptop brightness on laptop panels or software dimming. There is no account and no login. All features work offline except the optional GitHub update check in the GitHub download; the Store version updates through the Store.

## runFullTrust justification (one paragraph)

Lumenix talks to monitor hardware through DDC/CI (dxva2), controls laptop screen brightness through WMI, and supports USB HID monitors. It also needs a notification-area icon, global hotkeys and a mouse-wheel hook over its own tray icon. These desktop features need full desktop access, so the package requests the runFullTrust capability.
