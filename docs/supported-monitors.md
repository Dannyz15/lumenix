# Supported monitors

Lumenix doesn't keep a list of allowed brands. It works with a monitor when Windows and the monitor offer a control channel Lumenix can use.

## How support works

### External monitors over DDC/CI

Any external monitor that answers **DDC/CI** works, whatever its brand. DDC/CI must be turned on in the monitor's own menu (often under *System*, *Setup* or *Settings*), and the cable, hub or adapter must pass it through.

Lumenix reads each monitor's capabilities string and builds its card from what the screen really supports. Auto-detect checks a monitor model once, remembers the result in `%APPDATA%\Lumenix\config.toml` and hides controls that fail. **Settings → Monitors** has **Probe again** to re-check one screen. The built-in quirks entries below add friendly names and per-model fixes; a monitor doesn't need an entry to work.

If a screen doesn't answer DDC/CI (for example because DDC/CI is off or a hub blocks it), **Software dimming** (on by default) can still give it a brightness-only slider and a **Software** badge on its card. See [Troubleshooting](troubleshooting.md).

### Laptop panels

Built-in laptop panels are controlled through Windows WMI, with brightness only. They need no DDC/CI and show a **Laptop** badge. Brightness changes made in Windows Quick Settings, with the laptop's brightness keys or with adaptive brightness show on the card straight away.

### USB monitors

Some USB-C / Thunderbolt monitors don't speak DDC/CI and expose brightness as a USB HID feature report instead. Lumenix supports these models:

- **Apple Studio Display**
- **Apple Pro Display XDR**
- **LG UltraFine** (4K and 5K models)

These USB monitors are brightness only and show a small **USB monitor** note on the card. Their support is **untested on real hardware**: the protocol is implemented from published documentation and covered by simulated tests, but not yet verified on physical USB monitors. Please [send a report](#send-a-report) if you have one, and turn **USB monitors** off under **Settings → Features** to stop USB enumeration.

### USB hubs, docks and adapters

A USB-C hub, dock or adapter can block DDC/CI even when the monitor supports it. Lumenix detects this per screen and uses software dimming when it happens. See [USB hubs, docks and adapters](hubs.md) for the tested hub list and how to add yours.

## Built-in quirks entries

Lumenix compiles a small per-model quirks database into the app from `quirks/*.toml`. An entry matches a monitor by EDID manufacturer ID and product code first, then by model name (ignoring case and surrounding spaces). Entries add a friendly display name, VCP code fixes, friendly value names, brand-specific picture controls, per-code maximum overrides, a write delay, a `software_brightness` mode or notes.

These are the built-in entries (the test-only `fake.toml` entry is not listed here):

| Brand | Model / display name | What the entry does |
| --- | --- | --- |
| AOC | AOC 24G2 | Sets the friendly display name. Matched by model name until its EDID product code is confirmed. |
| ASUS | ASUS VG248QE | Sets the friendly display name. Matched by model name until its EDID product code is confirmed. |
| BenQ | BenQ GW2480 | Sets the friendly display name. Matched by model name until its EDID product code is confirmed. |
| Dell | Dell P2419H | Sets the friendly display name. Matched by model name until its EDID product code is confirmed. |
| LG | LG 27GP850 | Sets the friendly display name. Matched by model name until its EDID product code is confirmed. |
| MSI | MSI PRO MP251 | Matches EDID `CND` / `0x60D2` or the model name. Sets the friendly display name, names colour preset values (`0x04` Warm, `0x05` Normal, `0x08` Cool, `0x0B` Custom) and input values (`0x01` VGA, `0x11` HDMI), and adds notes about the model's capabilities string. |
| Samsung | Samsung Odyssey G7 | Sets the friendly display name. Matched by model name until its EDID product code is confirmed. |

## Add your own entry

To add a model or override a built-in entry, create `%APPDATA%\Lumenix\quirks.toml`. It uses the same schema as the built-in `quirks/*.toml` files and is loaded when Lumenix starts, so restart the app after editing it. A missing file is fine; an invalid file is logged and ignored, and never stops Lumenix starting. Your entry wins over a built-in entry for the same model or EDID.

Every field is optional, but an entry needs a model name or both EDID fields. Codes and value-map keys are hexadecimal strings, and value-map values must be 0-255. For example:

```toml
[[quirks]]
model = "Example Monitor 27"       # or omit and use the EDID pair
display_name = "Example 27"
hide_codes = ["0xDC"]
add_codes = ["0x87"]
write_delay_ms = 40
software_brightness = false
notes = "Optional note"

[quirks.value_maps."0x14"]
"0x04" = "Warm"
"0x05" = "Normal"

[quirks.vendor_codes."0xE3"]
label = "Blue light"
values = { 0 = "Off", 1 = "Low", 2 = "High" }

[quirks.max_overrides]
"0x10" = 100
```

The fields are:

- `model`: the model name Windows reports, matched without regard to case or surrounding spaces.
- `edid_manufacturer` and `edid_product`: the three-letter EDID manufacturer ID and 16-bit product code, for example `CND` and `0x60D2`. Both are required together. You can see the values in **Settings → Monitors** or a monitor report.
- `display_name`: the friendly name shown on the card and in **Settings → Monitors**.
- `hide_codes`: VCP codes to hide from the monitor's capabilities.
- `add_codes`: VCP codes to add when the monitor forgot to list them. Factory reset (`0x04`) can't be added.
- `value_maps`: friendly names for VCP values, keyed by VCP code and hex value.
- `vendor_codes`: brand-specific picture controls in `0xE0`-`0xFF`, with a `label` and optional `values` names. Leave out `values` for a continuous slider.
- `max_overrides`: per-code maximum values.
- `write_delay_ms`: delay between writes for monitors that need time to settle.
- `software_brightness`: `true` sends only brightness through software dimming while the rest of the card stays on DDC/CI.
- `notes`: a free-form note about the model.

## Send a report

Reports help us add entries for more monitors and hubs. Lumenix builds reports on your PC and shows a preview first; it never uploads them.

- **Monitor:** in **Settings → Monitors**, click **Report my monitor** (or **Report this monitor** on a card with a problem), check the preview, then click **Copy** or **Open GitHub issue**. Fill in what works and what doesn't and submit the issue yourself. Serial fields are stripped, and the report has no device path, user folder or user name.
- **Hub or dock:** click **Report my hub** on the card or in **Settings → Monitors**, check the preview, then copy it or open the pre-filled GitHub hub report form. Add the hub's brand and model, the port, the result and whether brightness works without the hub.

See [FAQ and privacy](faq.md#privacy) for what the reports contain and how your data stays private.
