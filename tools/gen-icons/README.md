# Lumenix icon generator

Standalone tool that renders the branding SVGs into the Windows icon files in
[`branding/generated/`](../../branding/generated/) and the Microsoft Store
package assets in [`packaging/msix/Assets/`](../../packaging/msix/Assets/).

It lives outside the application crate on purpose: Lumenix itself does not need
an SVG renderer or an ICO writer. The tool has its own `Cargo.toml` and
`Cargo.lock`, and the root Cargo files do not refer to it.

## Regenerate

From anywhere in the repository:

```powershell
cargo run --manifest-path tools/gen-icons/Cargo.toml
```

The tool prints every file it writes and the sizes inside it. The output is
deterministic: the same SVGs and crate versions produce byte-identical files,
so commit the regenerated files instead of building them in CI.

## Inputs and outputs

| Output | Sizes | Source | Used by |
|---|---|---|---|
| `lumenix.ico` | 16, 20, 24, 32, 40, 48, 64, 128, 256 px | `lumenix-small.svg` up to 40 px, `lumenix-logo.svg` from 48 px | App/installer icon |
| `tray-light.ico` | 16, 20, 24, 32 px | `lumenix-tray-light.svg` | Tray on a light taskbar (dark glyph) |
| `tray-dark.ico` | 16, 20, 24, 32 px | `lumenix-tray-dark.svg` | Tray on a dark taskbar (light glyph) |
| `lumenix-256.png` | 256 x 256 px | `lumenix-logo.svg` | README, installer, website |
| `lumenix-512.png` | 512 x 512 px | `lumenix-logo.svg` | README, installer, website |
| `../packaging/msix/Assets/` | `Square44x44Logo` scale 44–176 px and targetsize 16–256 px (plus `_altform-unplated`), `Square150x150Logo` 150–600 px, `Wide310x150Logo` 310×150–1240×600 px, `StoreLogo` 50–200 px | `lumenix-small.svg` under 48 px, `lumenix-logo.svg` from 48 px | Microsoft Store MSIX package icons; tile logos are centred at about 60 % of the tile |

The tray names describe the taskbar they are for: `light` is the dark glyph
shown on a light taskbar, and `dark` is the light glyph shown on a dark taskbar.

## Libraries

- [`resvg`](https://crates.io/crates/resvg) (Apache-2.0 OR MIT) parses and
  renders the SVGs with the tiny-skia rasteriser.
- [`ico`](https://crates.io/crates/ico) (MIT) assembles the multi-size `.ico`
  files and encodes the PNG output.

Both licences are compatible with Lumenix's `MIT OR Apache-2.0`.

## Tests

```powershell
cargo test --manifest-path tools/gen-icons/Cargo.toml
```

The tests check that rendering and ICO encoding are deterministic, that the app
ICO contains all nine sizes, that the tray ICO contains all four sizes, and
that the MSIX assets cover the expected names, sizes, centring and small/full
logo choice.
