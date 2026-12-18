# Troubleshooting

If a screen is missing or a control doesn't appear, start with **Settings → Monitors**. It lists each screen with its connection, backend, HDR state, working controls, picture controls, read-only **Monitor details** and quirks entry.

<!-- screenshot: monitor card with the Software badge and the DDC/CI tip behind the ⓘ button -->

## A monitor is missing or has no brightness slider

- Check that the monitor is on, connected and visible in Windows display settings. Lumenix lists the screens Windows reports as active.
- For an external monitor, Lumenix needs **DDC/CI** enabled in the monitor's own on-screen menu. See [Turn on DDC/CI in the monitor menu](#turn-on-ddcci-in-the-monitor-menu).
- If **DDC/CI** is off or blocked, the screen can still appear with a **Software** badge and a brightness slider while **Software dimming** is on. It is on by default; check **Settings → Features → Software dimming**.
- If the screen is connected through a USB-C hub, dock or adapter, the hub may be blocking DDC/CI. See [USB-C hubs, docks and DisplayLink](#usb-c-hubs-docks-and-displaylink) and [USB hubs, docks and adapters](hubs.md).
- In **Settings → Monitors**, click **Probe again** on a hardware-controlled screen to re-check its controls without restarting Lumenix. If the screen is currently shown as **Software**, it has no hardware controls to probe; unplug and reconnect it or restart Lumenix so it is scanned again.
- Run the [command line check](#command-line-check) to see whether Windows lists the screen and whether DDC/CI answers.

## Turn on DDC/CI in the monitor menu

Most external monitors need **DDC/CI** switched on before they answer Lumenix. This is a setting in the monitor's own menu, not in Windows. The menu name varies by brand; look under *System*, *Setup*, *OSD*, *Other* or *Display* and turn on **DDC/CI** (some monitors call it *DDC/CI Support* or just *DDC*).

After you turn it on, try **Probe again** in **Settings → Monitors** for a hardware-controlled screen. If the screen is shown as **Software**, unplug and reconnect it or restart Lumenix so it is scanned again. Also check that the cable, hub or adapter passes DDC/CI through.

## The Software badge and software dimming

A screen that can't change brightness in hardware gets a **Software** badge on its card and a brightness-only slider when **Software dimming** is on (the default). This happens when the monitor doesn't answer DDC/CI, when DDC/CI is turned off in its menu, when a hub or dock blocks DDC/CI, or on a DisplayLink dock.

Software dimming makes the screen darker in software:

- It scales the display's gamma ramp first. When Windows refuses the ramp, such as on a DisplayLink dock or while HDR is on, Lumenix uses a dark click-through overlay instead.
- The screen never dims below 20 %, so it stays readable.
- The original gamma ramp is put back when brightness returns to 100 %, when **Software dimming** is turned off, or when Lumenix exits. If Lumenix crashed while a ramp was dimmed, it restores the ramp on the next start.
- Software controls are brightness only. Colour, picture, input and power controls stay hidden on that screen. Brightness hotkeys, profiles, idle dimming, auto brightness and restore after sleep still work.
- The **Link screens** icon in the flyout bottom bar is hidden while any screen uses software dimming, because linked brightness needs hardware brightness control on every screen.

The badge is not a fault: it tells you Lumenix is using its fallback. If you turn **Software dimming** off in **Settings → Features**, Lumenix stops using software backends and restores any dimmed screen at once; screens without hardware brightness control then have no brightness slider.

## USB-C hubs, docks and DisplayLink

Some USB-C hubs, docks and adapters pass DDC/CI through; others only pass the picture. Lumenix checks every screen itself, so you don't need to look up your hub to use the app.

- If DDC/CI gets through, you get the normal hardware controls.
- If DDC/CI is blocked, the screen gets a **Software** badge and software dimming. Its card has an **ⓘ** button in the header whose note may say "No DDC/CI answer. A USB-C hub, dock or adapter may be blocking it, or DDC/CI is off in the monitor menu." Cards for screens behind a blocking hub or a DisplayLink dock also show **Hubs that work** and **Report my hub** in that note area.
- A **DisplayLink** dock or adapter always blocks DDC/CI, because DisplayLink sends the picture over USB as data. Lumenix detects it, labels the connection **DisplayLink dock** and uses software dimming.

If a screen shows **Software**, try a direct cable from the computer to the monitor. If hardware control works then, the hub is blocking DDC/CI. See [USB hubs, docks and adapters](hubs.md) for the tested hub list, tips and how to add your hub.

## Laptop panels

Built-in laptop panels are controlled through Windows WMI (WMI stands for Windows Management Instrumentation). They need no DDC/CI and get a **Laptop** badge, with brightness only. They don't offer contrast, colour, picture, input or power controls.

Brightness changes made in Windows, such as Quick Settings, the laptop's brightness keys or adaptive brightness, show on the laptop card straight away without Lumenix writing anything back. Lumenix only lists a laptop panel when Windows reports one through WMI; if Windows itself has no brightness control for the panel, Lumenix can't offer one either.

## HDR and SDR brightness

When Windows HDR is on, Windows has its own **SDR content brightness** setting under **Settings → System → Display → HDR**. Lumenix reads the same 0-100 value (80-480 nits, four nits per step).

- On an external screen with HDR on, the card shows an **SDR brightness** slider under the normal brightness slider.
- Built-in laptop panels never show this slider, because Windows uses the normal brightness slider there while HDR is on.
- If Windows allows it, Lumenix changes the setting, clamped to 0-100. If Windows refuses the change, the slider is replaced by a note and link behind the **ⓘ** button in the card header: "SDR content brightness: change it in Windows HDR settings" with **Open Windows HDR settings**. Lumenix remembers that screen as read-only and doesn't retry the write.
- Screens without HDR are left alone; no HDR control is shown and no write is sent.

To hide the control and stop HDR reads, turn **HDR SDR brightness** off in **Settings → Features**.

## After sleep, wake or a monitor plug-in

**Restore after sleep** is on by default under **Settings → Features**. It puts each monitor's last brightness, contrast, colour preset and RGB gains back after sleep or hibernate, when the display layout changes, or when a monitor is plugged back in.

It waits about two seconds for the burst of Windows messages to settle, then retries a few times while DDC/CI wakes up. Values that already match are not written, monitors with no remembered values are left alone, and auto brightness takes over again afterwards.

## Probe again

**Settings → Monitors** has a **Probe again** button on every screen. It re-checks that screen's safe controls on the worker thread and updates the cached result for that monitor model, so later starts don't probe the same model again.

The probe reads brightness, contrast, colour preset, sharpness and gamma, writes back the value it just read and reads it again. Input, power mode, display mode and brand-specific picture codes are read only. Factory reset is never sent, and any value that changed during the probe is put back. Controls that fail are hidden.

**Probe again** needs a hardware-controlled screen. A screen shown as **Software** has no hardware controls to check.

![Settings → Monitors with Probe again, Report my monitor and Report my hub](media/settings-monitors.png)

## Report my monitor

When a screen has a problem (no working controls, a Software fallback or a failed probe), its card can show a **Report this monitor** link behind the **ⓘ** button in the header. Screens that show hub links use **Report my hub** instead. Every row in **Settings → Monitors** has **Report my monitor**.

1. Click the button. Lumenix builds a plain-text report and shows it in a read-only **Report preview** first.
2. Click **Copy** to put it on the clipboard, or **Open GitHub issue** to open the monitor report form in your browser.
3. In the GitHub form, say what works and what doesn't, then submit the issue yourself. Lumenix never uploads anything by itself.

The report has the model name (including the brand and EDID name when Windows only reports a generic screen name), EDID maker code and product code, capabilities string, probe result, connection, backend, Lumenix version and Windows version. It also includes the **Monitor details** block: type, reported model, DDC/CI version, firmware version, usage hours, display technology, known reported controls in plain words, and any other codes the monitor reports (including brand-specific codes `0xE0`–`0xFF`) with their current values. Lumenix only reads these codes and never changes them; a monitor that doesn't answer a read leaves that row out. Serial fields are removed, and the report has no device path, user folder or user name. If the GitHub link would be too long (about 8000 characters), the report is left out of the link and copied to the clipboard so you can paste it into the **Report data** box.

## Report my hub

Cards for screens behind a blocking hub or a DisplayLink dock show **Report my hub** next to **Hubs that work** when you open the note behind the **ⓘ** button in the card header. Every row in **Settings → Monitors** also has **Report my hub**.

Click it to build a hub report and show it in the **Report preview**. **Copy** puts it on the clipboard, and **Open GitHub issue** opens the hub report form in your browser. The report has the monitor's connection, Windows output technology, whether DDC/CI answers, the backend, versions, and only the friendly names and `VID_xxxx&PID_yyyy` IDs of present USB hubs, USB Billboard devices and DisplayLink devices. Device instance paths and serial numbers never appear in it.

In the GitHub form, type the hub's brand and model, choose the port and result, say whether brightness works without the hub, and submit the issue yourself. See [USB hubs, docks and adapters](hubs.md).

## Command line check

Lumenix can list monitors from a terminal. The recommended installer puts `lumenix.exe` in `%LOCALAPPDATA%\Lumenix`. In PowerShell, pipe the output so the shell waits for it:

```powershell
& "$env:LOCALAPPDATA\Lumenix\lumenix.exe" --list | Out-String
```

`--list` shows each screen with its number, name and badge, device ID, brightness as current/max, and the VCP codes it supports. A screen that doesn't answer DDC/CI is listed with `DDC/CI: not answering (software dimming in the app)`.

Add `--fake` to try the command with simulated monitors instead of real hardware:

```powershell
& "$env:LOCALAPPDATA\Lumenix\lumenix.exe" --fake --list | Out-String
```

In cmd, pipe it the same way:

```bat
"%LOCALAPPDATA%\Lumenix\lumenix.exe" --list | more
```
