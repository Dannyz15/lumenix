# Colour and picture

Lumenix shows the colour and picture controls that a monitor actually reports over its video cable (DDC/CI). Different monitors offer different controls, so a card only shows the ones that work on that screen. Laptop panels and screens using software dimming usually have no colour or picture controls.

<!-- screenshot: flyout monitor card with Colour expanded and Picture collapsed -->

## Colour

On a monitor card that offers colour controls, click **Colour** to open the section. It starts collapsed. The section is only there when the monitor reports contrast, colour presets or RGB gains.

### Contrast

The **Contrast** slider runs from 0 to the maximum your monitor reports.

### Colour presets

The **Presets** row shows the presets your monitor lists, in the order it lists them. Each preset has a name and a short detail underneath, using the standard MCCS values and meanings. Common examples are:

| Preset | Detail | Meaning |
| --- | --- | --- |
| **Warm** | `5000K` | Warm colour temperature |
| **Normal** | `6500K` | Standard daylight colour temperature |
| **Cool** | `9300K` | Cooler colour temperature |
| **Custom** | `R/G/B` | Your own red, green and blue gains |

Some monitors also report **sRGB** (`standard`) or **Neutral** (`7500K`). A model entry in Lumenix's quirks database can give a preset a friendlier name. Lumenix never invents a preset: if your monitor does not report any presets, the **Presets** row is not shown.

Click a preset to switch to it.

### Red, green and blue gains

When the monitor reports red, green and blue gain, three sliders appear: **Red**, **Green** and **Blue**.

Gains only take effect in the monitor's **Custom** (User) preset. Lumenix shows the gain sliders disabled in the other presets. Before writing a gain, Lumenix makes sure the monitor is on the Custom preset, switching to it first when the monitor offers it. That is because writing a gain on many monitors switches the preset to Custom anyway, and doing it first keeps the preset and the gains in a known state.

## Picture

Some monitors also offer picture controls. When they do, a collapsed **Picture** row appears on the card, below the **Colour** section when there is one. Click **Picture** to open it. A card with no picture controls has no **Picture** row.

A control is only offered when the monitor lists it and **Auto-detect** confirms it works. The section can contain:

- **Display mode** (MCCS `0xDC`), a dropdown with the monitor's modes such as **Standard/Default**, **Productivity**, **Mixed**, **Movie**, **User defined**, **Games** and **Sports**. A model quirk can rename these values or add other names.
- **Image mode** (MCCS `0xDB`), a dropdown with the values the monitor lists. A model quirk can give these values friendly names.
- **Colour temperature** (MCCS `0x0C`), a slider. When the monitor reports colour temperature in Kelvin, the slider moves in 100 K steps; otherwise it uses the monitor's raw scale.
- **Saturation** (MCCS `0x8A`) and **Hue** (MCCS `0x90`) sliders, when the monitor reports them.
- **Black level** (MCCS `0x6C`, `0x6E`, `0x70`). When a monitor reports all three channels, they share one **Black level** slider; otherwise each channel it reports has its own slider.
- **Sharpness** (MCCS `0x87`) and **Gamma** (MCCS `0x72`) sliders, when the monitor reports them.
- **Scaling** (MCCS `0x86`), a dropdown with the values from the monitor's capabilities and MCCS names such as **No scaling**, **Max image**, **Max vertical**, **Max horizontal** and **Max no distortion**.
- Brand-specific picture controls from Lumenix's quirks database, such as **Blue light**. A named brand mode uses a dropdown; a continuous one uses a slider.

Values the monitor reports that have no standard or quirk name show as **Mode N** (for example, **Mode 14**). List controls only accept values the monitor lists. Sliders are clamped to the monitor's maximum. **Auto-detect** reads list controls such as display mode, image mode and scaling without test-writing them; continuous picture sliders are checked by writing back the value just read. Changing a picture control goes through the worker thread, like every other monitor change, and marks the profile button **Custom** when a profile is active.

**Settings → Monitors** lists each screen's picture controls read-only. Turn **Picture modes** off in **Settings → Features** to hide the **Picture** section on every card and the picture controls on the Monitors page.

## Profiles and colour

Profiles save brightness only, unless you tick **Include colour settings** when saving. With that box ticked, the profile also saves contrast, the colour preset, the RGB gains and the monitor's present picture controls.

When the profile is applied, Lumenix writes brightness first, then the colour settings (preset before the RGB gains), then the picture controls. Values are only written to controls the monitor reports now, and the RGB gains are only written when the saved preset is Custom. A profile like this shows **Colour ✓** in **Settings → Profiles**; one saved without colour shows **Colour —**.

After you apply a profile, changing a colour or picture control changes the profile button to **Custom** when that profile is active. Lumenix still remembers that profile as the starting point for the next-profile hotkey. See [Profiles](profiles.md).

<!-- screenshot: Picture section open on a monitor card with a display mode dropdown and a sharpness slider -->
