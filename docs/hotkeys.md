# Hotkeys, tray scroll and the on-screen popup

Global hotkeys and tray scroll let you change brightness and profiles without opening the flyout. They work while Lumenix is in the tray.

## Default hotkeys

| Action | Default key | What it does |
| --- | --- | --- |
| **Brightness up** | `Ctrl+Alt+Up` | Raises the brightness of every screen by 10, up to each monitor's maximum. |
| **Brightness down** | `Ctrl+Alt+Down` | Lowers the brightness of every screen by 10, down to 0. |
| **Next profile** | `Ctrl+Alt+P` | Applies the next saved profile in your profile list order, wrapping around at the end. |
| **Turn off all screens** | No key | Turns off every screen that reports a power-off control. |
| **Next input (screen under the mouse)** | No key | Switches the monitor under the mouse pointer to its next reported input. |

Brightness hotkeys change every screen by 10. With **Linked brightness** on, they move the linked master and keep the gaps between screens. They pause auto brightness according to the choice in **Settings → Auto brightness**, and mark the profile button as **Custom** when a profile is active.

**Turn off all screens** and **Next input (screen under the mouse)** have no default key because they change a screen in a way that is easy to notice. They only work while **Input & power** is turned on in **Settings → Features**. They use only the controls the monitor reports and never ask for confirmation, because you set the shortcut up on purpose. Screens Lumenix turned off wake on the next mouse move or key press (the click or press that turned them off does not count).

## Changing hotkeys

Open **Settings → Hotkeys**. The **Use global hotkeys** switch is the same setting as **Global hotkeys** on the Features page. It is on by default. Turning it off unregisters every key at once; your key choices stay saved and work again when you turn it back on.

To change a key:

1. Click the key box for the action. It changes to **Press the new keys…**.
2. Press the new combination. It works straight away and is saved.
3. Press **Esc** to cancel.

A global hotkey must include **Ctrl**, **Alt** or **Win**. Supported keys are A to Z, 0 to 9, F1 to F24, the arrow keys, PageUp and PageDown. The **✕** button turns that action off. **Reset** puts its default key back; for **Turn off all screens** and **Next input (screen under the mouse)**, which have no default key, Reset turns the action off.

If Windows refuses a key because another app already uses it, Lumenix shows the reason under that row and keeps the old key. If another Lumenix action already uses the same combination, the row names that action and asks you to choose another combination; the old key stays too.

The key strings are saved in `%APPDATA%\Lumenix\config.toml` under `[hotkeys]`: `brightness_up`, `brightness_down`, `next_profile`, `power_off_all` and `next_input`. An empty string turns that action off. Editing the file by hand is optional.

<!-- screenshot: Settings → Hotkeys with default keys and the Use global hotkeys switch -->

## Tray scroll

Scroll the mouse wheel over the Lumenix tray icon to change brightness. Each notch changes the chosen screens by 5 % by default, or 10 % if you pick that step. Rapid notches are combined so each screen is sent only the newest brightness, without waiting behind older writes. A scroll shows the same on-screen popup as a brightness hotkey, pauses auto brightness like a manual change, and marks the profile as **Custom** when a profile is active.

Find its options in **Settings → Features → App**, directly under **Tray scroll**:

- **Tray scroll target**: **All screens** (default) or **Screen with the taskbar**.
- **Tray scroll step**: **5%** (default) or **10%** per wheel notch.

Lumenix only listens for the wheel while the pointer is over its tray icon and stops as soon as the pointer leaves. Each wheel event is checked against the icon's position too, so scrolling in a Windows menu or another window never changes brightness. It also works for an icon in the hidden-icons flyout while that flyout is open. Small wheel movements from a precision touchpad add up until they make a whole notch, and a partial notch is forgotten when the pointer leaves.

If **Linked brightness** is on, scrolling always moves the linked master and keeps the gaps between screens, whatever the **Tray scroll target** is. With linked brightness off, the target decides which screens change; when Windows does not name a primary screen, the **Screen with the taskbar** target falls back to all screens.

The settings live in the `[tray_scroll]` table of `%APPDATA%\Lumenix\config.toml` (`target = "all"` or `"taskbar"`, `step = 5` or `10`). Turn the whole feature off with the **Tray scroll** switch or `tray_scroll = false` in `[features]`.

## On-screen popup

When a brightness hotkey, profile change or tray scroll changes a screen, a small pill appears near the bottom of that screen, above the taskbar. It shows:

- the monitor's name,
- the new brightness as a percentage,
- a progress bar.

The pill is click-through and never takes focus, so it doesn't interrupt what you are doing. It stays visible for about 1.5 seconds and then fades out. If another change arrives while it is visible, the same pill updates its brightness without replaying the fade-in and restarts the hide timer, so pills do not stack. Fast wheel notches are applied smoothly: each screen moves to the newest level without jumping back to an older one.

The popup does not appear for the brightness or colour sliders in the flyout and Settings, for the SDR brightness slider, or for auto brightness and idle dimming ramps.

Turn it off with the **On-screen popup** switch on **Settings → Features → App**, or set `osd = false` in `[features]` in `%APPDATA%\Lumenix\config.toml`.

See [Settings reference](settings.md) for the feature defaults.
