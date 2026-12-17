# Profiles

A profile is a named set of screen values that you can switch back to. Lumenix saves brightness in every profile. You can optionally include colour and picture settings too. Profiles are stored in your settings file, so they survive restarts.

<!-- screenshot: profile dropdown open in the flyout bottom bar with saved profiles and "Save current as…" -->

## Saving a profile

You can save a profile from two places:

- Click the profile button in the flyout bottom bar and choose **Save current as…**.
- Open **Settings → Profiles** and click **Save current as…** in the **My profiles** card header.

The save panel asks for a **Profile name** and has an **Include colour settings** checkbox. Leave the box unticked to save brightness only.

- **Brightness only:** saves each connected screen's current brightness.
- **Brightness + colour:** also saves contrast, the colour preset, the RGB gains and the picture controls the monitor offers.

A profile name cannot be empty and can be up to 40 characters long. Names are unique ignoring case and surrounding spaces. If you use a name that already exists, Lumenix asks **A profile with this name already exists. Replace it?** with **Replace** and **Cancel** buttons.

Values are recorded per monitor device, not by its position in the list. If a monitor didn't report a value, that value is left out of the profile. Saving a profile makes it the active profile.

## Switching profiles

- **Flyout:** click the profile button in the bottom bar. The dropdown lists your profiles, with a check mark on the active one, and clicking a profile applies it. It also has **Save current as…**, **Rename…** and **Delete…** for the active profile.
- **Tray menu:** right-click the Lumenix tray icon and open the **Profiles** submenu. It lists the same profiles with a check mark on the active one. When there are none it says **No profiles yet**.
- **Hotkey:** the default **Next profile** hotkey is `Ctrl+Alt+P`. It applies the next profile in your list order, wrapping around at the end. If no profile is active, it applies the first one. With no saved profiles it does nothing. You can change the key in **Settings → Hotkeys**.

When a profile is applied, Lumenix only writes values to monitors that are connected now and support the saved control. A monitor in the profile that is unplugged is skipped, and a connected screen that is not in the profile is left alone. Maximum values are clamped to what the monitor reports. In a **Brightness + colour** profile, the RGB gains are only written when the saved colour preset is Custom.

Applying a profile shows the on-screen popup on each changed screen and counts as a manual brightness change for auto brightness. See [Auto brightness](auto-brightness.md) and [Hotkeys, tray scroll and the on-screen popup](hotkeys.md).

After a profile is applied, changing a slider or using a brightness hotkey changes the profile button to **Custom** while that profile is active. The values no longer match the profile, but Lumenix still remembers that profile as the starting point for the next-profile hotkey.

## Managing profiles in Settings

**Settings → Profiles** has two cards: **My profiles** and **Per-app profiles**.

**My profiles** has **Save current as…** in its card header. Each profile row shows a star (**★**) on the active profile, its name, **Colour ✓** when it also saves colour and picture settings or **Colour —** when it saves brightness only, and these controls:

- **Apply** switches to that profile.
- The pencil (**✎**) opens the rename panel. The same name rules apply.
- The bin (**🗑**) asks `Delete "<name>"? This can't be undone.` before removing it.
- **↑** and **↓** move the profile up or down the list.

When there are no profiles yet, the card shows one line: set your screens the way you like, then click **Save current as…**. A small footer line shows the next-profile hotkey (by default **Ctrl+Alt+P**, or your key from **Settings → Hotkeys**) and that it cycles through this order.

The order in this list is the order the next-profile hotkey cycles through. Every change appears in the flyout dropdown and the tray menu right away. Renaming a profile also updates the active profile name and any per-app rules that use it. Deleting the active profile clears the active selection.

## Per-app profiles

**Per-app profiles** applies a profile while a chosen app is in front, and puts back what was there before when you leave the app. The feature is off by default. Turn on the **Per-app profiles** switch in the **Per-app profiles** card under **Settings → Profiles**; it is the same setting as **Per-app profiles** in **Settings → Features**.

The card has an **Add rule** area that works in two ways:

- **Running app:** click **Refresh** to update the list of running apps, choose an app under **Running app**, choose a profile, then click **Add**.
- **Type an app name:** type the app's file name only, ending in `.exe` and with no folders, choose a profile, then click **Add**.

Each rule row shows the app name, an arrow, a profile dropdown to change which profile it uses, and a bin button to remove it. Changes save as soon as you make them. When **Per-app profiles** is off, the card stays visible and the rules area is dimmed with the line "Turn this on to use these rules.", but the rules stay editable until you turn the feature on. When there are no profiles yet, the card shows one line: "Save a profile first."

Matching uses the executable file name only, ignoring case and any folder path. A profile can be renamed without breaking its rules, because renaming updates every rule that uses it. If a rule's profile was deleted, the rule is ignored until you choose another profile.

While a rule app is in front, Lumenix applies its profile. When you leave the app, Lumenix puts back the profile that was active before, or the brightness levels from before if no profile was active. Switching straight from one rule app to another applies the second app's profile and still returns to the original state when you leave. Turning **Per-app profiles** off restores the previous state at once and stops watching the app in front.

Lumenix reads only the file name of the app in front to match your rules. It is not logged, saved as a history, or sent anywhere.

<!-- screenshot: Settings → Profiles showing the My profiles and Per-app profiles cards -->

## Restore after sleep and replug

**Restore after sleep** is separate from profiles, but it uses the values Lumenix remembers for each monitor rather than a saved profile. It is on by default under **Settings → Features**.

When your PC wakes from sleep or hibernate, the display layout changes, or a monitor is plugged back in, Lumenix puts each monitor's last remembered values back:

- brightness,
- contrast,
- colour preset,
- RGB gains.

It waits about two seconds for the burst of Windows messages to settle, then retries a few times while DDC/CI wakes up. Values that already match are not written, and monitors with no remembered values are left alone. Only controls the monitor reports are restored, clamped to their maximum. Afterwards, auto brightness takes over again if it is on.

See [Settings reference](settings.md) for the feature switch and the settings file.
