# Auto brightness

Auto brightness changes your screens gradually through the day, either following sunrise and sunset or using a schedule you set. There is no auto brightness card in the flyout: set it up in **Settings → Auto brightness**, or turn it on and off with its switch on **Settings → Features**.

<!-- screenshot: Settings → Auto brightness in Sun mode with day, night and fade sliders -->

## Turning it on

Use the **Auto brightness** switch at the top of **Settings → Auto brightness**. It is off by default. The line under the switch shows what is happening, for example:

- `Off`
- `Auto: following the sun (day)` or `Auto: following the sun (night)`
- `Auto: waiting for location`
- `Auto: 19:00 schedule`
- `Auto: add a schedule point`
- `Paused until 14:05` or `Paused`

The same switch is under **Settings → Features → Automation**. Both switches control the same setting.

## Sun mode

**Sun** follows sunrise and sunset at your approximate location. It is the default mode.

Under **Levels** you can set:

- **Day** level, default 80 %.
- **Night** level, default 30 %.
- **Fade (min)**, default 45 minutes, from 0 to 180 minutes in 5-minute steps. This is the width of the smooth fade around sunrise and sunset.

### Approximate location

While Sun mode is on and auto brightness is enabled, Lumenix asks Windows for an approximate location when it has none and refreshes it once a week. The location is rounded to about 1 km and kept on your PC in the settings file.

The **Approximate location** row shows the date the saved position was updated. **Refresh location** asks Windows again and shows the new date when it answers.

If Windows location is off or Lumenix can't get a location, the page shows the reason and offers a **Use time schedule** button. That button switches to Schedule mode so you can use auto brightness without location.

## Schedule mode

**Schedule** fades between the times and levels you add. The default schedule is:

- `07:00` at 80 %
- `19:00` at 40 %
- `23:00` at 20 %

Under **Schedule points** you can:

- edit a point's time as `HH:MM` in 24-hour time,
- drag its level slider from 0 to 100 %,
- click **Remove** to delete it,
- click **Add point** to add another, up to eight points.

Times must be valid and not repeated; Lumenix sorts the list into time order and shows a message if a time can't be used. Lumenix fades between neighbouring points and wraps around midnight, so the last point of the day fades into the first point of the next morning. With one point, the screens stay at that point's level. With no points, the page asks you to add one.

## Smooth changes

Lumenix moves each monitor about 1 % of its range every two seconds. A change is a smooth ramp rather than a jump, and the sliders and remembered values follow along. If **Linked brightness** is on, auto brightness moves the linked master so the gaps between screens stay the same and the **All screens** slider follows along.

Auto brightness settings are stored in `%APPDATA%\Lumenix\config.toml` and survive a restart. A pause is only kept for the current run.

## When you change brightness yourself

Under **When I change brightness myself**, choose what happens when you change brightness by hand while auto brightness is on: a brightness slider, a brightness hotkey, applying a profile, or scrolling over the tray icon.

- **Pause for 1 hour** (default): auto brightness pauses for 60 minutes, then resumes. The status line shows `Paused until HH:MM`.
- **Pause until the next change**: pauses until the next sunrise or sunset in Sun mode, or the next schedule point in Schedule mode. If there is no next change, it stays paused until you switch mode or turn auto brightness off and on.
- **Turn auto brightness off**: switches auto brightness off.

While paused, your manual brightness is kept. The pause lasts for the current run only and is not saved across a restart. Turning auto brightness off stops its ramps and releases its brightness changes.

## Idle dimming

**Idle dimming** is a separate feature. It is off by default. Turn it on in **Settings → Features → Automation**. The two controls directly under its switch are:

- **Idle dimming wait**: minutes without activity before the screens start to fade, default 5 minutes, from 1 to 60 minutes.
- **Idle dimming level**: how bright the screens stay while you are away, default 10 %, from 0 to 100 %.

After the wait with no mouse or keyboard input, Lumenix fades the screens down to the chosen level using the same smooth ramp. The moment you move the mouse or press a key, the exact levels from before the fade come back at once, with no slow fade. A manual brightness change counts as activity and leaves your new level in place.

Lumenix does not dim while a full-screen app such as a video or a game is in front. A maximised window is not treated as full-screen; it only counts when it covers the whole screen. Turning **Idle dimming** off brings the screens straight back.

The settings live in the `[idle]` table of `%APPDATA%\Lumenix\config.toml`. See [Settings reference](settings.md).

## Brightness priority

When more than one part of Lumenix wants to set a screen's brightness, one arbiter decides per screen. From highest to lowest priority:

1. **Manual** changes: a slider, hotkey, profile or tray scroll.
2. **Idle dimming**.
3. **Per-app profiles**.
4. **Auto brightness**.

A manual change wins, so auto brightness cannot overrule it while it is paused. Idle dimming wins over per-app profiles and auto brightness. Turning a feature off releases its requests, and the next highest one takes over.
