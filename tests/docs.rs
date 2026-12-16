//! Documentation checks.
//!
//! Keeps `docs/supported-monitors.md` in step with the built-in quirks files in
//! `quirks/*.toml`, so a new per-model entry can't be added without listing it
//! in the user guide.

use std::error::Error;
use std::fs;
use std::path::PathBuf;

type TestResult = Result<(), Box<dyn Error>>;

#[test]
fn every_builtin_quirk_is_listed_in_supported_monitors() -> TestResult {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let page = fs::read_to_string(root.join("docs").join("supported-monitors.md"))?;

    let quirks_dir = root.join("quirks");
    let mut files: Vec<PathBuf> = fs::read_dir(&quirks_dir)?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "toml")
                && path.file_name().is_some_and(|name| name != "fake.toml")
        })
        .collect();
    files.sort();
    assert!(
        !files.is_empty(),
        "no quirks files found in {}",
        quirks_dir.display()
    );

    let mut entries_checked = 0usize;
    for path in files {
        let text = fs::read_to_string(&path)?;
        let parsed: toml::Value = toml::from_str(&text)?;
        let entries = parsed
            .get("quirks")
            .and_then(toml::Value::as_array)
            .ok_or_else(|| {
                std::io::Error::other(format!("{} has no [[quirks]] array", path.display()))
            })?;
        for (index, entry) in entries.iter().enumerate() {
            let table = entry.as_table().ok_or_else(|| {
                std::io::Error::other(format!(
                    "{} entry {} is not a table",
                    path.display(),
                    index + 1
                ))
            })?;
            let display_name = table
                .get("display_name")
                .and_then(toml::Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty());
            let model = table
                .get("model")
                .and_then(toml::Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty());
            let name = display_name.or(model).ok_or_else(|| {
                std::io::Error::other(format!(
                    "{} entry {} has no display_name or model",
                    path.display(),
                    index + 1
                ))
            })?;
            assert!(
                page.contains(name),
                "docs/supported-monitors.md is missing the quirks entry {name:?} from {}",
                path.display()
            );
            entries_checked += 1;
        }
    }

    assert!(
        entries_checked > 0,
        "no quirks entries were checked in {}",
        quirks_dir.display()
    );
    Ok(())
}
