# Lumenix branding

**Logo: "Combo"**, an eclipse orb inside a light-dial ring (dim → bright, and "you control the light"). Chosen 2026-12-11.

| File | Use |
|---|---|
| `lumenix-logo.svg` | Main logo, 48 px and up: README, website, installer, About page |
| `lumenix-small.svg` | Small app-icon sizes (16–32 px), favicon. Eclipse only, no dial ticks |
| `lumenix-tray-light.svg` / `lumenix-tray-dark.svg` | Monochrome tray icons for light / dark taskbars (16 px) |
| `concepts/` | The four original concepts and their preview page (history) |
| `preview-final.html` | Preview of the final assets at real sizes |
| `generated/` | Windows icon files and PNG sizes generated from the SVGs (see below) |

## Palette (violet / neon)

| Name | Hex |
|---|---|
| Violet (primary) | `#7C3AED` |
| Purple → Indigo → Neon cyan (signature gradient) | `#A855F7` → `#6366F1` → `#22D3EE` |
| Night (dark surfaces) | `#0B0B14` |
| Mist (light surfaces) | `#F5F3FF` |

## Generated files

`generated/` is committed so the app, installer and website can use the icons
without a build step. Do not edit these files by hand.

| File | Sizes | Use |
|---|---|---|
| `generated/lumenix.ico` | 16, 20, 24, 32, 40, 48, 64, 128, 256 px | App and installer icon. Small sizes use `lumenix-small.svg`; 48 px and up use `lumenix-logo.svg` |
| `generated/tray-light.ico` | 16, 20, 24, 32 px | Tray on a light taskbar (dark glyph from `lumenix-tray-light.svg`) |
| `generated/tray-dark.ico` | 16, 20, 24, 32 px | Tray on a dark taskbar (light glyph from `lumenix-tray-dark.svg`) |
| `generated/lumenix-256.png` | 256 x 256 px | README, installer, website |
| `generated/lumenix-512.png` | 512 x 512 px | README, installer, website |
| `../packaging/msix/Assets/` | Square44x44Logo 44–176 px and targetsize 16–256 px (plus unplated), Square150x150Logo 150–600 px, Wide310x150Logo 310×150–1240×600 px, StoreLogo 50–200 px | Microsoft Store MSIX package icons |

Regenerate everything after changing an SVG:

```powershell
cargo run --manifest-path tools/gen-icons/Cargo.toml
```

The tool lives in `tools/gen-icons/`, has its own Cargo files, and prints the
sizes it writes. Its output is deterministic, so regenerating without changing
the SVGs should leave `generated/` unchanged.
