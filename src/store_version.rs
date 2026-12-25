//! Version conversion for the Microsoft Store MSIX package.
//!
//! MSIX manifests require four numeric version parts (`MAJOR.MINOR.PATCH.0`),
//! while Cargo uses semantic versions such as `1.0.0-rc5`. The packaging script
//! (`scripts/build-msix.ps1`) applies the same rule.

/// Converts a semantic version into the four-part version that MSIX requires.
///
/// Pre-release and build suffixes are stripped, the fourth component is always
/// `0`, and every component must fit in the 16-bit field MSIX allows
/// (`0..=65535`). Returns `None` for anything that is not a valid
/// `MAJOR.MINOR.PATCH` semantic version.
///
/// # Examples
///
/// ```
/// assert_eq!(lumenix::store_version::msix_version("1.0.0"), Some("1.0.0.0".into()));
/// assert_eq!(lumenix::store_version::msix_version("1.0.0-rc5"), Some("1.0.0.0".into()));
/// assert_eq!(lumenix::store_version::msix_version("not a version"), None);
/// ```
pub fn msix_version(semver: &str) -> Option<String> {
    let core = match semver.find(['-', '+']) {
        Some(index) => {
            if index + 1 == semver.len() {
                return None;
            }
            &semver[..index]
        }
        None => semver,
    };

    let mut parts = core.split('.');
    let major = parse_component(parts.next()?)?;
    let minor = parse_component(parts.next()?)?;
    let patch = parse_component(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }

    Some(format!("{major}.{minor}.{patch}.0"))
}

fn parse_component(component: &str) -> Option<u16> {
    if component.is_empty() {
        return None;
    }
    if component.len() > 1 && component.starts_with('0') {
        return None;
    }
    if !component.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    component.parse::<u16>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{error::Error, fs, path::PathBuf};

    #[test]
    fn converts_release_versions() {
        assert_eq!(msix_version("1.0.0"), Some("1.0.0.0".to_owned()));
        assert_eq!(msix_version("10.20.30"), Some("10.20.30.0".to_owned()));
        assert_eq!(msix_version("0.0.1"), Some("0.0.1.0".to_owned()));
        assert_eq!(msix_version("65535.1.2"), Some("65535.1.2.0".to_owned()));
    }

    #[test]
    fn strips_prerelease_and_build_suffixes() {
        assert_eq!(msix_version("1.2.3-rc1"), Some("1.2.3.0".to_owned()));
        assert_eq!(msix_version("1.0.0-rc5"), Some("1.0.0.0".to_owned()));
        assert_eq!(msix_version("1.2.3+build.7"), Some("1.2.3.0".to_owned()));
        assert_eq!(
            msix_version("1.2.3-beta.1+exp.sha.5114f85"),
            Some("1.2.3.0".to_owned())
        );
    }

    #[test]
    fn rejects_invalid_versions() {
        assert_eq!(msix_version(""), None);
        assert_eq!(msix_version("abc"), None);
        assert_eq!(msix_version("1"), None);
        assert_eq!(msix_version("1.2"), None);
        assert_eq!(msix_version("1.2.3.4"), None);
        assert_eq!(msix_version("1.2.x"), None);
        assert_eq!(msix_version("01.2.3"), None);
        assert_eq!(msix_version("1.2.3-"), None);
        assert_eq!(msix_version("-1.2.3"), None);
        assert_eq!(msix_version("65536.0.0"), None);
        assert_eq!(msix_version(" 1.2.3"), None);
    }

    #[test]
    fn appx_manifest_has_store_identity_and_assets() -> Result<(), Box<dyn Error>> {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let manifest =
            fs::read_to_string(root.join("packaging").join("msix").join("AppxManifest.xml"))?;

        for expected in [
            r#"Name="Dannyz15.Lumenix""#,
            r#"Publisher="CN=DC1B6860-235F-493E-90E8-8AE3C7064780""#,
            r#"ProcessorArchitecture="x64""#,
            r#"Version="{VERSION}""#,
            "<DisplayName>Lumenix</DisplayName>",
            "<PublisherDisplayName>Dannyz15</PublisherDisplayName>",
            r#"<Logo>Assets\StoreLogo.png</Logo>"#,
            r#"Name="Windows.Desktop""#,
            r#"MinVersion="10.0.19041.0""#,
            r#"MaxVersionTested="10.0.26100.0""#,
            r#"<Resource Language="en-us""#,
            r#"Id="Lumenix""#,
            r#"Executable="lumenix.exe""#,
            r#"EntryPoint="Windows.FullTrustApplication""#,
            r#"BackgroundColor="transparent""#,
            r#"Square150x150Logo="Assets\Square150x150Logo.png""#,
            r#"Square44x44Logo="Assets\Square44x44Logo.png""#,
            r#"Wide310x150Logo="Assets\Wide310x150Logo.png""#,
            r#"TaskId="LumenixStartup""#,
            r#"Enabled="false""#,
            r#"Name="runFullTrust""#,
            r#"Name="location""#,
        ] {
            assert!(
                manifest.contains(expected),
                "AppxManifest.xml is missing {expected}"
            );
        }

        let cargo_toml = fs::read_to_string(root.join("Cargo.toml"))?;
        let parsed: toml::Value = toml::from_str(&cargo_toml)?;
        let description = parsed
            .get("package")
            .and_then(|package| package.get("description"))
            .and_then(toml::Value::as_str)
            .ok_or("Cargo.toml has no package description")?;
        assert!(
            manifest.contains(&format!(r#"Description="{description}""#)),
            "AppxManifest.xml does not use the Cargo.toml description"
        );

        let assets = manifest_asset_paths(&manifest);
        assert!(!assets.is_empty(), "AppxManifest.xml names no assets");
        let msix_dir = root.join("packaging").join("msix");
        for asset in assets {
            let relative = asset.replace('\\', "/");
            let path = msix_dir.join(&relative);
            assert!(
                resolved_asset_exists(&path),
                "asset named in AppxManifest.xml does not exist: {asset}"
            );
        }
        Ok(())
    }

    fn manifest_asset_paths(manifest: &str) -> Vec<String> {
        let mut assets = Vec::new();
        let mut rest = manifest;
        while let Some(start) = rest.find("Assets\\") {
            rest = &rest[start..];
            let end = rest
                .find(|character: char| {
                    !(character.is_ascii_alphanumeric()
                        || matches!(character, '.' | '-' | '_' | '\\'))
                })
                .unwrap_or(rest.len());
            assets.push(rest[..end].to_owned());
            rest = &rest[end..];
        }
        assets
    }

    /// Manifest paths omit the resource qualifier (`Assets\StoreLogo.png`),
    /// while the package ships the scale-100 (or targetsize) file next to it.
    fn resolved_asset_exists(path: &std::path::Path) -> bool {
        if path.is_file() {
            return true;
        }
        let (Some(stem), Some(parent)) = (
            path.file_stem().and_then(|stem| stem.to_str()),
            path.parent(),
        ) else {
            return false;
        };
        for qualifier in ["scale-100", "targetsize-16"] {
            if parent.join(format!("{stem}.{qualifier}.png")).is_file() {
                return true;
            }
        }
        false
    }
}
