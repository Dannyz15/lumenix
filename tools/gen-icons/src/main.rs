//! Regenerates Lumenix's Windows icon files from the SVGs in `branding/`.
//!
//! Run it from anywhere in the repository:
//!
//! ```text
//! cargo run --manifest-path tools/gen-icons/Cargo.toml
//! ```
//!
//! The output is deterministic: running the tool twice writes byte-identical
//! files, so `branding/generated/` can stay committed.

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

    /// Renders the SVG at `size` x `size` pixels with straight (not
    /// premultiplied) RGBA data.
    fn render(&self, size: u32) -> Result<ico::IconImage> {
        let viewport = self.tree.size();
        let width = viewport.width();
        let height = viewport.height();
        if width <= 0.0 || height <= 0.0 {
            return Err(io::Error::other("SVG has an empty viewport").into());
        }

        let transform = tiny_skia::Transform::from_scale(size as f32 / width, size as f32 / height);
        let mut pixmap = tiny_skia::Pixmap::new(size, size).ok_or_else(|| {
            io::Error::other(format!("could not allocate a {size}x{size} pixmap"))
        })?;
        resvg::render(&self.tree, transform, &mut pixmap.as_mut());

        Ok(ico::IconImage::from_rgba_data(
            size,
            size,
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

    println!("all icons regenerated in {}", generated.display());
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
}
