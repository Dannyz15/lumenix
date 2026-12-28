# FAQ and privacy

## Frequently asked questions

### Which monitors does Lumenix support?

Any external monitor that answers DDC/CI, built-in laptop panels through Windows WMI, and the USB monitors listed in [Supported monitors](supported-monitors.md). The built-in quirks entries add friendly names and per-model fixes, and you can add your own in `%APPDATA%\Lumenix\quirks.toml`. When Windows only calls a screen "Generic PnP Monitor", Lumenix reads the brand and model from the monitor's EDID, so the card shows a real name such as **Dell P2422H** instead. See [USB hubs, docks and adapters](hubs.md) if you use a hub or dock.

### Why does Windows show "Windows protected your PC"?

The GitHub installers aren't code-signed yet, so Windows SmartScreen may show that warning the first time. Click **More info** → **Run anyway** if you trust the download. You can compare the file's SHA256 hash with `SHA256SUMS.txt` from the same release and run `gh attestation verify` to check the build provenance, as shown in [Getting started](getting-started.md#download-and-install). The [Microsoft Store version](https://apps.microsoft.com/detail/9NJ3MNNX6399) doesn't show this warning.

### Does Lumenix change my monitor settings permanently?

Lumenix changes a monitor setting when you change it in the app, use a hotkey or profile, or turn on a feature that adjusts it (auto brightness, idle dimming, per-app profiles or restore after sleep). Those changes go to the monitor over DDC/CI, WMI or USB, and the monitor keeps them after Lumenix closes, just like changes made with its own buttons.

Lumenix remembers values in `%APPDATA%\Lumenix\config.toml`, but it doesn't reapply remembered brightness or colour on ordinary startup. **Restore after sleep** (on by default) puts last brightness and colour back after sleep, hibernate, a display layout change or a monitor being plugged back in. Auto-detect only writes back the value it just read and puts back any value that changed. Software dimming is temporary and restores the original gamma ramp when brightness returns to 100 %, when the feature is turned off or when Lumenix exits (and after a crash, on the next start).

### Does Lumenix ever send a factory reset?

No. Factory reset (`0x04`) is refused by every backend and by the command line, is never sent automatically, and can't be added by a quirks entry. Every DDC/CI write stays within the range the monitor allows.

### Can I use Lumenix with multiple monitors?

Yes. You get one card per screen, and monitors are identified by device ID rather than their position in a list. Controls appear only on screens that support them.

When you have at least two screens and all of them use hardware brightness control, a **Link screens** link icon appears in the flyout bottom bar next to the **Settings** button. Click it to turn linked brightness on or off; it is purple when on and grey when off. While it is on, an **All screens** card above the bottom bar has a slider that moves the screens together and keeps the gaps between them, and each screen card hides its own brightness slider. The icon and card are hidden while any screen uses software dimming.

### What happens when I uninstall Lumenix?

Uninstall it from Windows **Settings → Apps**. The recommended installer's uninstaller also removes the **Start with Windows** entry.

Your settings, profiles, remembered values and any quirks overrides stay in `%APPDATA%\Lumenix` (`config.toml` and `quirks.toml`). Delete that folder by hand to remove them completely.

## Privacy

Lumenix runs fully on your PC. It has no account, no telemetry and no analytics, and it doesn't collect or send personal data. See the [Privacy policy](privacy.md) for the full statement.

- **Updates:** the update check is the only network request. It is a normal HTTPS GET for the `latest.json` release manifest from Lumenix Releases, with no personal data and no special headers. Lumenix checks once at startup and then every 24 hours. Turn it off with **Check for updates automatically** in **Settings → About** or `check_automatically = false` in the `[updates]` table of `%APPDATA%\Lumenix\config.toml`; then no automatic request is made. A manual **Check for updates** in **Settings → About** or the tray still works. An update is only downloaded and installed when you click **Install**, and every download is signature-checked; a tampered or unsigned update is refused. The Microsoft Store version doesn't make this check; the Store updates it.
- **Reports:** Lumenix never uploads a report. **Report my monitor** and **Report my hub** build a plain-text report on your PC and show it to you first. **Copy** puts it on the clipboard; **Open GitHub issue** opens your browser with the report pre-filled only when you click it; the text is part of the link, so GitHub receives it when the page opens. You review the issue and submit it yourself on GitHub. Serial fields are stripped, and reports never contain a device path, user folder or user name. Hub reports include only the friendly names and `VID_xxxx&PID_yyyy` IDs of present USB hubs, USB Billboard devices and DisplayLink devices, never device instance paths or serial numbers.
- **Location:** only sunrise/sunset mode asks Windows for an approximate location, rounds it to about 1 km and keeps it on the PC. It asks when it has none and refreshes it once a week.
- **Apps in front:** while **Per-app profiles** is on, Lumenix reads the foreground app's file name only to match your rules. The name is never saved to the settings file and never sent anywhere. The watch stops when the switch is turned off.
