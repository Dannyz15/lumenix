# USB hubs, docks and adapters

Lumenix changes a monitor's own brightness and colour over **DDC/CI**, a small control channel inside the video cable. Some USB-C hubs, docks and adapters pass that channel through; others only pass the picture.

Lumenix checks every screen itself when it starts, so **you don't need to look your hub up here for Lumenix to work**:

- **DDC/CI gets through:** you get full hardware control (brightness, contrast, colour, input).
- **DDC/CI is blocked:** the screen still appears, with **software dimming** and a **Software** badge on its card. The **Link screens** icon in the flyout bottom bar is hidden while a screen uses software dimming.

This list helps you choose a hub, and explains what you'll get with the one you have. Windows can't tell Lumenix the brand and model of a hub (many brands use the same chips), so the list is built from people's reports, not detected automatically.

## Known hubs and docks

| Hub, dock or adapter | Port used | DDC/CI | Tested with | Notes |
|---|---|---|---|---|
| TP-Link UH6120C V1 (USB-C 6-in-1) | HDMI | ❌ Blocked | MSI PRO MP251, Windows 11 | Picture works; Lumenix uses software dimming. The same monitor has full control over a direct HDMI cable. |
| Any **DisplayLink** dock or adapter | any | ❌ Always blocked | — | DisplayLink sends the picture over USB as data, so there is no DDC/CI channel. Lumenix detects DisplayLink and says so on the card. |

## Add your hub

1. Connect your monitor through the hub and open Lumenix.
2. Click **Report my hub** on the monitor's card, or in **Settings → Monitors**.
3. Type the hub's brand and model, check the details, and submit the GitHub issue. Lumenix never sends anything by itself.

Reports that say whether brightness works **without** the hub too are the most useful, because they show whether the hub or the monitor is the reason.

## Tips

- If a screen shows **Software**, first try a **direct cable** from the computer to the monitor. If hardware control works then, the hub is blocking DDC/CI.
- Check that **DDC/CI** is turned on in the monitor's own menu, if it has that option.
- Two hubs that look the same can contain different chips, so check the exact model and version in the list, or test it yourself.
