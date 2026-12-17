//! Monitor maker and model names read from the monitor's EDID.
//!
//! Windows names an external screen after its display driver, which is often
//! just "Generic PnP Monitor". The EDID itself carries a three-letter PnP
//! maker code and usually the monitor name. Windows exposes both through WMI
//! `root\wmi` `WmiMonitorID` (`ManufacturerName` and `UserFriendlyName`),
//! matched to a DDC/CI monitor by its device instance path.
//!
//! This module turns those values into the name shown in the app and reports.
//! [`wmi_identities`] reads them on the worker thread during enumeration;
//! failures return an empty map so the app falls back to its old names.
//! Everything else is pure logic.

use std::collections::HashMap;

/// Maker code and name stored in a monitor's EDID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdidIdentity {
    /// Three-letter PnP maker code, e.g. `CND` or `DEL`.
    pub maker_code: String,
    /// Monitor name from the EDID, e.g. `MP251 E14L`. Empty when it has none.
    pub name: String,
}

impl EdidIdentity {
    /// The display name built from the EDID: brand and name, or just the name
    /// when the maker code is unknown or the name already starts with the
    /// brand.
    pub fn display_name(&self) -> Option<String> {
        name_from_edid(&self.maker_code, &self.name)
    }
}

/// Windows descriptions that only name the display driver.
const GENERIC_DESCRIPTIONS: [&str; 3] = [
    "Generic PnP Monitor",
    "Generic Non-PnP Monitor",
    "Default Monitor",
];

/// Prefix shared by Windows' generic display driver descriptions.
const GENERIC_PREFIX: &str = "Generic ";

/// Whether Windows only gave a generic display-driver description.
///
/// Matching ignores surrounding spaces and case. Any description starting
/// with `Generic ` counts as well.
pub fn is_generic_description(description: &str) -> bool {
    let description = description.trim();
    GENERIC_DESCRIPTIONS
        .iter()
        .any(|generic| description.eq_ignore_ascii_case(generic))
        || description
            .get(..GENERIC_PREFIX.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(GENERIC_PREFIX))
}

/// Whether a Windows description is empty or generic, so the EDID name should
/// be used instead.
pub fn needs_edid_name(description: &str) -> bool {
    let description = description.trim();
    description.is_empty() || is_generic_description(description)
}

/// Brand for a three-letter EDID PnP maker code, when it is in the built-in
/// table.
pub fn brand_for_maker(maker_code: &str) -> Option<&'static str> {
    match maker_code.trim().to_ascii_uppercase().as_str() {
        "CND" | "MSI" => Some("MSI"),
        "DEL" => Some("Dell"),
        "SAM" | "SEC" => Some("Samsung"),
        "GSM" => Some("LG"),
        "ACR" => Some("Acer"),
        "AUS" => Some("ASUS"),
        "HWP" | "HPN" => Some("HP"),
        "LEN" => Some("Lenovo"),
        "AOC" => Some("AOC"),
        "PHL" => Some("Philips"),
        "BNQ" => Some("BenQ"),
        "VSC" => Some("ViewSonic"),
        "GBT" => Some("Gigabyte"),
        "IVM" => Some("iiyama"),
        "NEC" => Some("NEC"),
        "SNY" => Some("Sony"),
        "APP" => Some("Apple"),
        "XMI" => Some("Xiaomi"),
        "HKC" => Some("HKC"),
        "KOS" => Some("KOORUI"),
        _ => None,
    }
}

/// Build the display name from the EDID maker code and monitor name.
///
/// An empty name yields `None`, so the caller keeps its numbered fallback. An
/// unknown maker code gives just the EDID name, and a name that already starts
/// with the brand is not prefixed again.
pub fn name_from_edid(maker_code: &str, edid_name: &str) -> Option<String> {
    let name = edid_name.trim();
    if name.is_empty() {
        return None;
    }
    if let Some(brand) = brand_for_maker(maker_code)
        && !starts_with_brand(name, brand)
    {
        return Some(format!("{brand} {name}"));
    }
    Some(name.to_owned())
}

fn starts_with_brand(name: &str, brand: &str) -> bool {
    name.get(..brand.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(brand))
}

/// The name to show for a monitor.
///
/// A quirk's friendly name wins over everything. Otherwise a good Windows
/// description is used as it is; an empty or generic one is replaced with the
/// brand and name from the EDID. `None` means the caller should use its
/// numbered fallback.
///
/// The worker applies quirk names after enumeration as well, so DDC/CI
/// enumeration passes `None` here and the worker still lets a matching quirk
/// win.
pub fn display_name(
    windows_description: &str,
    edid: Option<&EdidIdentity>,
    quirk_name: Option<&str>,
) -> Option<String> {
    if let Some(name) = quirk_name.map(str::trim).filter(|name| !name.is_empty()) {
        return Some(name.to_owned());
    }
    let description = windows_description.trim();
    if !description.is_empty() && !is_generic_description(description) {
        return Some(description.to_owned());
    }
    edid.and_then(EdidIdentity::display_name)
}

/// Decode a WMI character array (UTF-16 code units, NUL padded) into a trimmed
/// string.
pub fn decode_wmi_text(units: &[u16]) -> String {
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end]).trim().to_owned()
}

/// Build an [`EdidIdentity`] from the `WmiMonitorID` character arrays.
///
/// Returns `None` when both values are empty, such as for a row that has no
/// identity at all.
pub fn identity_from_wmi(
    manufacturer: Option<&[u16]>,
    user_friendly_name: Option<&[u16]>,
) -> Option<EdidIdentity> {
    let maker_code = manufacturer.map(decode_wmi_text).unwrap_or_default();
    let name = user_friendly_name.map(decode_wmi_text).unwrap_or_default();
    (!maker_code.is_empty() || !name.is_empty()).then(|| EdidIdentity {
        maker_code: maker_code.to_ascii_uppercase(),
        name,
    })
}

/// A normalized device instance key that matches a DDC/CI device path with a
/// WMI instance name.
///
/// For example `\\?\DISPLAY#CND60D2#5&249ec5&0&UID4354#{guid}` and
/// `DISPLAY\CND60D2\5&249ec5&0&UID4354_0` share the key
/// `DISPLAY\CND60D2\5&249EC5&0&UID4354`. The interface GUID, WMI's trailing
/// `_0` and letter case are ignored.
pub fn monitor_instance_key(text: &str) -> Option<String> {
    let trimmed = text.trim();
    let path = trimmed.strip_prefix(r"\\?\").unwrap_or(trimmed);
    let path = path.find("#{").map_or(path, |guid| &path[..guid]);
    let path = path.replace('#', "\\");
    let path = path.strip_suffix("_0").unwrap_or(&path);
    let key = path.trim().to_ascii_uppercase();
    (!key.is_empty()).then_some(key)
}

/// Read every monitor's maker code and EDID name through WMI `WmiMonitorID`,
/// keyed by [`monitor_instance_key`].
///
/// This talks to WMI, so call it on the worker thread, never the UI thread.
/// Any failure returns an empty map so naming silently falls back to the
/// Windows description.
#[cfg(windows)]
pub fn wmi_identities() -> HashMap<String, EdidIdentity> {
    use serde::Deserialize;
    use wmi::WMIConnection;

    #[derive(Deserialize)]
    #[serde(rename = "WmiMonitorID")]
    #[serde(rename_all = "PascalCase")]
    struct Row {
        instance_name: String,
        #[serde(default)]
        manufacturer_name: Option<Vec<u16>>,
        #[serde(default)]
        user_friendly_name: Option<Vec<u16>>,
    }

    let Ok(connection) = WMIConnection::with_namespace_path("ROOT\\WMI") else {
        return HashMap::new();
    };
    let Ok(rows) = connection.raw_query::<Row>(
        "SELECT InstanceName, ManufacturerName, UserFriendlyName FROM WmiMonitorID",
    ) else {
        return HashMap::new();
    };
    let mut identities = HashMap::new();
    for row in rows {
        let Some(key) = monitor_instance_key(&row.instance_name) else {
            continue;
        };
        let Some(identity) = identity_from_wmi(
            row.manufacturer_name.as_deref(),
            row.user_friendly_name.as_deref(),
        ) else {
            continue;
        };
        identities.insert(key, identity);
    }
    identities
}

/// WMI is only available on Windows, so there are no EDID identities here.
#[cfg(not(windows))]
pub fn wmi_identities() -> HashMap<String, EdidIdentity> {
    HashMap::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitors::quirks::{EdidId, QuirkDb};

    fn identity(maker_code: &str, name: &str) -> EdidIdentity {
        EdidIdentity {
            maker_code: maker_code.to_owned(),
            name: name.to_owned(),
        }
    }

    fn wmi_units(text: &str) -> Vec<u16> {
        let mut units: Vec<u16> = text.encode_utf16().collect();
        units.resize(16, 0);
        units
    }

    #[test]
    fn generic_descriptions_are_detected_ignoring_case_and_spaces() {
        assert!(is_generic_description("Generic PnP Monitor"));
        assert!(is_generic_description("generic pnp monitor"));
        assert!(is_generic_description("  Generic Non-PnP Monitor "));
        assert!(is_generic_description("DEFAULT MONITOR"));
        assert!(is_generic_description("GENERIC Any Driver Name"));
        assert!(is_generic_description("generic something"));

        assert!(!is_generic_description("MSI PRO MP251"));
        assert!(!is_generic_description("Dell P2422H"));
        assert!(!is_generic_description("Generic"));
        assert!(!is_generic_description(""));
    }

    #[test]
    fn maker_codes_map_to_brands() {
        let cases = [
            ("CND", "MSI"),
            ("MSI", "MSI"),
            ("del", "Dell"),
            ("SAM", "Samsung"),
            ("SEC", "Samsung"),
            ("GSM", "LG"),
            ("ACR", "Acer"),
            ("AUS", "ASUS"),
            ("HWP", "HP"),
            ("HPN", "HP"),
            ("LEN", "Lenovo"),
            ("AOC", "AOC"),
            ("PHL", "Philips"),
            ("BNQ", "BenQ"),
            ("VSC", "ViewSonic"),
            ("GBT", "Gigabyte"),
            ("IVM", "iiyama"),
            ("NEC", "NEC"),
            ("SNY", "Sony"),
            ("APP", "Apple"),
            ("XMI", "Xiaomi"),
            ("HKC", "HKC"),
            ("KOS", "KOORUI"),
        ];
        for (code, brand) in cases {
            assert_eq!(brand_for_maker(code), Some(brand), "maker code {code}");
        }
        assert_eq!(brand_for_maker(" XYZ "), None);
        assert_eq!(brand_for_maker(""), None);
    }

    #[test]
    fn edid_names_join_brand_without_doubling_it() {
        assert_eq!(
            name_from_edid("CND", "MP251 E14L").as_deref(),
            Some("MSI MP251 E14L")
        );
        assert_eq!(
            name_from_edid("DEL", "P2422H").as_deref(),
            Some("Dell P2422H")
        );
        assert_eq!(
            name_from_edid("DEL", "Dell P2422H").as_deref(),
            Some("Dell P2422H")
        );
        assert_eq!(
            name_from_edid("DEL", "DELL P2422H").as_deref(),
            Some("DELL P2422H")
        );
        assert_eq!(
            name_from_edid("XYZ", "Generic Model 27").as_deref(),
            Some("Generic Model 27")
        );
        assert_eq!(
            name_from_edid("CND", "  MSI PRO MP251  ").as_deref(),
            Some("MSI PRO MP251")
        );
        assert_eq!(name_from_edid("DEL", "   "), None);
        assert_eq!(name_from_edid("DEL", ""), None);
    }

    #[test]
    fn empty_and_generic_descriptions_use_the_edid_name_with_fallbacks() {
        let msi = identity("CND", "MP251 E14L");
        let expected = Some("MSI MP251 E14L".to_owned());
        assert_eq!(display_name("", Some(&msi), None), expected);
        assert_eq!(
            display_name("Generic PnP Monitor", Some(&msi), None),
            expected
        );
        assert_eq!(display_name("Default Monitor", Some(&msi), None), expected);

        // A good Windows description is kept as it is.
        assert_eq!(
            display_name("MSI PRO MP251 E14L", Some(&msi), None).as_deref(),
            Some("MSI PRO MP251 E14L")
        );

        // No EDID name keeps the caller's numbered fallback.
        assert_eq!(display_name("Generic PnP Monitor", None, None), None);
        assert_eq!(display_name("", None, None), None);
        let no_name = identity("CMN", "");
        assert_eq!(
            display_name("Generic PnP Monitor", Some(&no_name), None),
            None
        );
        assert_eq!(display_name("", Some(&no_name), None), None);
        assert!(needs_edid_name(""));
        assert!(needs_edid_name("Generic PnP Monitor"));
        assert!(!needs_edid_name("Laptop screen"));
    }

    #[test]
    fn quirk_display_name_wins_over_windows_and_edid_names() {
        let edid = identity("CND", "MP251 E14L");
        let db = QuirkDb::builtin();
        let quirk_name = db
            .lookup(Some(EdidId::new("CND", 0x60D2)), "MSI MP251 E14L")
            .and_then(|quirk| quirk.display_name.as_deref());
        assert_eq!(quirk_name, Some("MSI PRO MP251"));

        assert_eq!(
            display_name("Generic PnP Monitor", Some(&edid), quirk_name).as_deref(),
            Some("MSI PRO MP251")
        );
        assert_eq!(
            display_name("MSI MP251 E14L", Some(&edid), Some("Friendly name")).as_deref(),
            Some("Friendly name")
        );
        assert_eq!(
            display_name("Generic PnP Monitor", Some(&edid), Some("  ")).as_deref(),
            Some("MSI MP251 E14L")
        );
    }

    #[test]
    fn wmi_character_arrays_decode_to_maker_and_name() {
        let maker = wmi_units("CND");
        let name = wmi_units("MP251 E14L");
        assert_eq!(decode_wmi_text(&maker), "CND");
        assert_eq!(decode_wmi_text(&name), "MP251 E14L");
        assert_eq!(
            decode_wmi_text(&[b'S' as u16, b'N' as u16, 0, b'X' as u16]),
            "SN"
        );
        assert_eq!(decode_wmi_text(&[]), "");

        let msi = identity_from_wmi(Some(&maker), Some(&name));
        assert_eq!(msi, Some(identity("CND", "MP251 E14L")));
        assert_eq!(
            msi.as_ref().and_then(EdidIdentity::display_name).as_deref(),
            Some("MSI MP251 E14L")
        );

        // The maintainer's laptop panel has a maker code but no friendly name.
        let laptop = identity_from_wmi(Some(&wmi_units("CMN")), None);
        assert_eq!(laptop, Some(identity("CMN", "")));
        assert_eq!(laptop.as_ref().and_then(EdidIdentity::display_name), None);
        assert_eq!(identity_from_wmi(None, Some(&[])), None);
    }

    #[test]
    fn ddc_device_paths_and_wmi_instance_names_share_a_key() {
        let ddc = r"\\?\DISPLAY#CND60D2#5&249ec5&0&UID4354#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
        let wmi = r"DISPLAY\CND60D2\5&249ec5&0&UID4354_0";
        let expected = Some(r"DISPLAY\CND60D2\5&249EC5&0&UID4354".to_owned());
        assert_eq!(monitor_instance_key(ddc), expected);
        assert_eq!(monitor_instance_key(wmi), expected);
        assert_eq!(monitor_instance_key("  "), None);
    }
}
