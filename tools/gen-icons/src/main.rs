//! Regenerates Lumenix's Windows icon files from the SVGs in `branding/`.
//!
//! Run it from anywhere in the repository:
//!
//! ```text
//! cargo run --manifest-path tools/gen-icons/Cargo.toml
//! ```
//!
//! It writes the app/tray icons to `branding/generated/` and the Microsoft Store
//! package assets to `packaging/msix/Assets/`. The output is deterministic:
//! running the tool twice writes byte-identical files, so both folders can stay
//! committed.

use std::{
    error::Error,
    fs, io,
    path::{Path, PathBuf},
};

use resvg::{tiny_skia, usvg};

/// App/installer icon sizes. The simple small logo is used up to 40 px; the
/// full logo with the dial ticks is used from 48 px.
const APP_SIZES: &[u32] = &[16, 20, 24, 32, 40, 48, 64, 128, 256];
const APP_SMALL_MAX: u32 = 40;

/// Tray icon sizes. `light` has a dark glyph for a light taskbar, `dark` has a
/// light glyph for a dark taskbar.
const TRAY_SIZES: &[u32] = &[16, 20, 24, 32];

/// Extra PNG sizes used by the README, installer and website.
const PNG_SIZES: &[u32] = &[256, 512];

/// MSIX package logo scales (percent) and target sizes.
const MSIX_SCALES: &[u32] = &[100, 125, 150, 200, 400];
const MSIX_TARGET_SIZES: &[u32] = &[16, 24, 32, 48, 256];

/// Tile logos are inset to about 60% of the tile (width for square tiles,
/// height for wide tiles).
const MSIX_TILE_LOGO_PERCENT: u32 = 60;

/// Sizes below this use the simple small logo; this and above use the full logo.
const MSIX_SMALL_MAX: u32 = 47;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// A parsed SVG that can be rendered at any size.
struct Source {
    tree: usvg::Tree,
}

impl Source {
    fn load(path: &Path) -> Result<Self> {
        let data = fs::read(path).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", path.display()))
        })?;
        let options = usvg::Options {
            resources_dir: path.parent().map(Path::to_path_buf),
            ..usvg::Options::default()
        };
        let tree = usvg::Tree::from_data(&data, &options, &usvg::Resolvers::default())
            .map_err(|error| io::Error::other(format!("{}: {error}", path.display())))?;
        Ok(Self { tree })
    }

    fn viewport(&self) -> Result<(f32, f32)> {
        let size = self.tree.size();
        if size.width() <= 0.0 || size.height() <= 0.0 {
            return Err(io::Error::other("SVG has an empty viewport").into());
        }
        Ok((size.width(), size.height()))
    }

    /// Renders the SVG at `size` x `size` pixels with straight (not
    /// premultiplied) RGBA data.
    fn render(&self, size: u32) -> Result<ico::IconImage> {
        let (source_width, source_height) = self.viewport()?;
        self.render_on(
            size,
            size,
            size as f32 / source_width,
            size as f32 / source_height,
            0.0,
            0.0,
        )
    }

    /// Renders the SVG centred on a transparent `width` x `height` canvas, with
    /// the artwork scaled to fit a `logo_size` x `logo_size` square.
    fn render_centered(&self, width: u32, height: u32, logo_size: u32) -> Result<ico::IconImage> {
        let (source_width, source_height) = self.viewport()?;
        let scale_x = logo_size as f32 / source_width;
        let scale_y = logo_size as f32 / source_height;
        let offset_x = (width as f32 - source_width * scale_x) / 2.0;
        let offset_y = (height as f32 - source_height * scale_y) / 2.0;
        self.render_on(width, height, scale_x, scale_y, offset_x, offset_y)
    }

    fn render_on(
        &self,
        width: u32,
        height: u32,
        scale_x: f32,
        scale_y: f32,
        offset_x: f32,
        offset_y: f32,
    ) -> Result<ico::IconImage> {
        let transform =
            tiny_skia::Transform::from_row(scale_x, 0.0, 0.0, scale_y, offset_x, offset_y);
        let mut pixmap = tiny_skia::Pixmap::new(width, height).ok_or_else(|| {
            io::Error::other(format!("could not allocate a {width}x{height} pixmap"))
        })?;
        resvg::render(&self.tree, transform, &mut pixmap.as_mut());

        Ok(ico::IconImage::from_rgba_data(
            width,
            height,
            pixmap.take_demultiplied(),
        ))
    }
}

fn repo_root() -> Result<PathBuf> {
    match Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2) {
        Some(root) => Ok(root.to_path_buf()),
        None => Err(io::Error::other("tools/gen-icons is not inside the repository").into()),
    }
}

/// Builds an ICO in memory. Entries are written in the order given, so callers
/// pass sizes from smallest to largest.
fn build_ico(entries: &[(u32, &Source)]) -> Result<Vec<u8>> {
    let mut icon_dir = ico::IconDir::new(ico::ResourceType::Icon);
    for &(size, source) in entries {
        icon_dir.add_entry(ico::IconDirEntry::encode(&source.render(size)?)?);
    }

    let mut bytes = Vec::new();
    icon_dir.write(&mut bytes)?;
    Ok(bytes)
}

fn app_entries<'a>(small: &'a Source, logo: &'a Source) -> Vec<(u32, &'a Source)> {
    APP_SIZES
        .iter()
        .map(|&size| {
            let source = if size <= APP_SMALL_MAX { small } else { logo };
            (size, source)
        })
        .collect()
}

fn tray_entries(source: &Source) -> Vec<(u32, &Source)> {
    TRAY_SIZES.iter().map(|&size| (size, source)).collect()
}

/// One PNG asset in `packaging/msix/Assets/`.
struct MsixAsset {
    file_name: String,
    width: u32,
    height: u32,
    logo_size: u32,
}

impl MsixAsset {
    fn square(file_name: String, size: u32) -> Self {
        Self {
            file_name,
            width: size,
            height: size,
            logo_size: size,
        }
    }

    fn tile(file_name: String, width: u32, height: u32, logo_size: u32) -> Self {
        Self {
            file_name,
            width,
            height,
            logo_size,
        }
    }
}

/// Rounds `value * percent / 100` to the nearest whole pixel.
fn rounded_percent(value: u32, percent: u32) -> u32 {
    (value * percent + 50) / 100
}

fn msix_assets() -> Vec<MsixAsset> {
    let mut assets = Vec::new();

    for &scale in MSIX_SCALES {
        let size = rounded_percent(44, scale);
        assets.push(MsixAsset::square(
            format!("Square44x44Logo.scale-{scale}.png"),
            size,
        ));
    }

    for &size in MSIX_TARGET_SIZES {
        assets.push(MsixAsset::square(
            format!("Square44x44Logo.targetsize-{size}.png"),
            size,
        ));
        assets.push(MsixAsset::square(
            format!("Square44x44Logo.targetsize-{size}_altform-unplated.png"),
            size,
        ));
    }

    for &scale in MSIX_SCALES {
        let side = rounded_percent(150, scale);
        let logo_size = rounded_percent(side, MSIX_TILE_LOGO_PERCENT);
        assets.push(MsixAsset::tile(
            format!("Square150x150Logo.scale-{scale}.png"),
            side,
            side,
            logo_size,
        ));
    }

    for &scale in MSIX_SCALES {
        let width = rounded_percent(310, scale);
        let height = rounded_percent(150, scale);
        let logo_size = rounded_percent(height, MSIX_TILE_LOGO_PERCENT);
        assets.push(MsixAsset::tile(
            format!("Wide310x150Logo.scale-{scale}.png"),
            width,
            height,
            logo_size,
        ));
    }

    for &scale in MSIX_SCALES {
        let size = rounded_percent(50, scale);
        assets.push(MsixAsset::square(
            format!("StoreLogo.scale-{scale}.png"),
            size,
        ));
    }

    assets
}

fn msix_source<'a>(logo_size: u32, small: &'a Source, logo: &'a Source) -> &'a Source {
    if logo_size <= MSIX_SMALL_MAX {
        small
    } else {
        logo
    }
}

fn write_msix_png(
    path: &Path,
    source: &Source,
    width: u32,
    height: u32,
    logo_size: u32,
) -> Result<()> {
    let mut bytes = Vec::new();
    source
        .render_centered(width, height, logo_size)?
        .write_png(&mut bytes)?;
    write_file(path, &bytes)?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();
    println!("wrote {name} ({width}x{height} px)");
    Ok(())
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<()> {
    fs::write(path, bytes)
        .map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", path.display())))?;
    Ok(())
}

fn write_ico(path: &Path, entries: &[(u32, &Source)]) -> Result<()> {
    write_file(path, &build_ico(entries)?)?;
    let sizes = entries
        .iter()
        .map(|(size, _)| size.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();
    println!("wrote {name} ({sizes} px)");
    Ok(())
}

fn write_png(path: &Path, source: &Source, size: u32) -> Result<()> {
    let mut bytes = Vec::new();
    source.render(size)?.write_png(&mut bytes)?;
    write_file(path, &bytes)?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();
    println!("wrote {name} ({size}x{size} px)");
    Ok(())
}

fn main() -> Result<()> {
    let root = repo_root()?;
    let branding = root.join("branding");
    let generated = branding.join("generated");
    fs::create_dir_all(&generated)?;

    let logo = Source::load(&branding.join("lumenix-logo.svg"))?;
    let small = Source::load(&branding.join("lumenix-small.svg"))?;
    let tray_light = Source::load(&branding.join("lumenix-tray-light.svg"))?;
    let tray_dark = Source::load(&branding.join("lumenix-tray-dark.svg"))?;

    let app_entries = app_entries(&small, &logo);
    write_ico(&generated.join("lumenix.ico"), &app_entries)?;

    let tray_light_entries = tray_entries(&tray_light);
    write_ico(&generated.join("tray-light.ico"), &tray_light_entries)?;

    let tray_dark_entries = tray_entries(&tray_dark);
    write_ico(&generated.join("tray-dark.ico"), &tray_dark_entries)?;

    for &size in PNG_SIZES {
        let name = format!("lumenix-{size}.png");
        write_png(&generated.join(&name), &logo, size)?;
    }

    let msix_assets_dir = root.join("packaging").join("msix").join("Assets");
    fs::create_dir_all(&msix_assets_dir)?;
    for asset in msix_assets() {
        let source = msix_source(asset.logo_size, &small, &logo);
        write_msix_png(
            &msix_assets_dir.join(&asset.file_name),
            source,
            asset.width,
            asset.height,
            asset.logo_size,
        )?;
    }

    println!("all icons regenerated in {}", generated.display());
    println!("all MSIX assets written in {}", msix_assets_dir.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rendering_is_deterministic() -> Result<()> {
        let root = repo_root()?;
        let source = Source::load(&root.join("branding/lumenix-small.svg"))?;

        let first = source.render(16)?;
        let second = source.render(16)?;
        assert_eq!(first.width(), 16);
        assert_eq!(first.height(), 16);
        assert_eq!(first.rgba_data(), second.rgba_data());
        Ok(())
    }

    #[test]
    fn ico_is_deterministic_and_contains_all_tray_sizes() -> Result<()> {
        let root = repo_root()?;
        let source = Source::load(&root.join("branding/lumenix-tray-light.svg"))?;
        let entries = tray_entries(&source);

        let first = build_ico(&entries)?;
        let second = build_ico(&entries)?;
        assert_eq!(first, second);

        let icon_dir = ico::IconDir::read(io::Cursor::new(first))?;
        let sizes: Vec<u32> = icon_dir
            .entries()
            .iter()
            .map(|entry| entry.width())
            .collect();
        assert_eq!(sizes, TRAY_SIZES);
        Ok(())
    }

    #[test]
    fn app_ico_contains_all_listed_sizes() -> Result<()> {
        let root = repo_root()?;
        let logo = Source::load(&root.join("branding/lumenix-logo.svg"))?;
        let small = Source::load(&root.join("branding/lumenix-small.svg"))?;
        let entries = app_entries(&small, &logo);

        let icon_dir = ico::IconDir::read(io::Cursor::new(build_ico(&entries)?))?;
        let sizes: Vec<u32> = icon_dir
            .entries()
            .iter()
            .map(|entry| entry.width())
            .collect();
        assert_eq!(sizes, APP_SIZES);
        Ok(())
    }

    #[test]
    fn msix_assets_cover_all_required_names_and_sizes() -> Result<()> {
        let assets = msix_assets();
        assert_eq!(assets.len(), 30);

        let find = |name: &str| -> Result<&MsixAsset> {
            assets
                .iter()
                .find(|asset| asset.file_name == name)
                .ok_or_else(|| io::Error::other(format!("missing MSIX asset {name}")).into())
        };

        assert_eq!(find("Square44x44Logo.scale-100.png")?.width, 44);
        assert_eq!(find("Square44x44Logo.scale-400.png")?.width, 176);
        assert_eq!(find("Square44x44Logo.targetsize-16.png")?.width, 16);
        assert_eq!(
            find("Square44x44Logo.targetsize-256_altform-unplated.png")?.width,
            256
        );
        assert_eq!(find("Square150x150Logo.scale-125.png")?.width, 188);
        assert_eq!(find("Square150x150Logo.scale-400.png")?.width, 600);
        assert_eq!(find("Wide310x150Logo.scale-125.png")?.width, 388);
        assert_eq!(find("Wide310x150Logo.scale-125.png")?.height, 188);
        assert_eq!(find("Wide310x150Logo.scale-400.png")?.width, 1240);
        assert_eq!(find("Wide310x150Logo.scale-400.png")?.height, 600);
        assert_eq!(find("StoreLogo.scale-100.png")?.width, 50);
        assert_eq!(find("StoreLogo.scale-400.png")?.width, 200);

        for scale in MSIX_SCALES {
            for prefix in [
                "Square44x44Logo",
                "Square150x150Logo",
                "Wide310x150Logo",
                "StoreLogo",
            ] {
                find(&format!("{prefix}.scale-{scale}.png"))?;
            }
        }
        for size in MSIX_TARGET_SIZES {
            find(&format!("Square44x44Logo.targetsize-{size}.png"))?;
            find(&format!(
                "Square44x44Logo.targetsize-{size}_altform-unplated.png"
            ))?;
        }
        Ok(())
    }

    #[test]
    fn small_msix_sizes_use_small_logo_and_larger_use_full_logo() -> Result<()> {
        let root = repo_root()?;
        let logo = Source::load(&root.join("branding/lumenix-logo.svg"))?;
        let small = Source::load(&root.join("branding/lumenix-small.svg"))?;

        assert!(std::ptr::eq(msix_source(44, &small, &logo), &small));
        assert!(std::ptr::eq(msix_source(47, &small, &logo), &small));
        assert!(std::ptr::eq(msix_source(48, &small, &logo), &logo));
        assert!(std::ptr::eq(msix_source(176, &small, &logo), &logo));
        Ok(())
    }

    #[test]
    fn tile_rendering_is_centred_on_a_transparent_canvas() -> Result<()> {
        let root = repo_root()?;
        let logo = Source::load(&root.join("branding/lumenix-logo.svg"))?;
        let image = logo.render_centered(310, 150, 90)?;

        assert_eq!(image.width(), 310);
        assert_eq!(image.height(), 150);
        let pixels = image.rgba_data();
        assert_eq!(pixels.len(), 310 * 150 * 4);
        let corner_alpha = pixels[3];
        assert_eq!(corner_alpha, 0, "tile corner should be transparent");
        let centre = (75 * 310 + 155) * 4;
        assert!(pixels[centre + 3] > 0, "logo centre should be visible");
        Ok(())
    }
}
