//! Per-model monitor quirks and friendly names.
//!
//! Some monitors forget to list a VCP code in their capabilities string, claim
//! a control they don't really implement, need more time between writes, or
//! use values with nicer names than the MCCS defaults. [`Quirk`] describes
//! those fixes for one model. Built-in entries live in `quirks/*.toml` and are
//! compiled into the app with `include_str!`; a user file at
//! `%APPDATA%\Lumenix\quirks.toml` uses the same schema and wins over a
//! built-in entry for the same model or EDID.
//!
//! Matching tries the EDID manufacturer ID and product code first, then the
//! model name (case-insensitive, with surrounding spaces ignored). [`apply`]
//! is pure: it turns parsed [`Capabilities`] plus a quirk into
//! [`EffectiveControls`] without talking to a monitor.
//!
//! The database is loaded at startup. The worker looks up each monitor's
//! quirk when it builds the card on refresh.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::Deserialize;

use super::caps::Capabilities;
use super::{VcpCode, vcp};

/// Built-in quirk files compiled into the app: `(file name, file text)`.
///
/// One file per brand or model, under the repository's `quirks/` folder.
pub const BUILTIN_FILES: &[(&str, &str)] = &[
    ("msi.toml", include_str!("../../quirks/msi.toml")),
    ("dell.toml", include_str!("../../quirks/dell.toml")),
    ("lg.toml", include_str!("../../quirks/lg.toml")),
    ("samsung.toml", include_str!("../../quirks/samsung.toml")),
    ("asus.toml", include_str!("../../quirks/asus.toml")),
    ("benq.toml", include_str!("../../quirks/benq.toml")),
    ("aoc.toml", include_str!("../../quirks/aoc.toml")),
    ("fake.toml", include_str!("../../quirks/fake.toml")),
];

/// EDID identification of a monitor: three-letter manufacturer ID and product
/// code, e.g. `CND` and `0x60D2` for an MSI PRO MP251.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EdidId {
    /// EDID manufacturer ID (PNP ID), e.g. `DEL` or `CND`.
    pub manufacturer: String,
    /// 16-bit EDID product code.
    pub product: u16,
}

impl EdidId {
    /// Build an EDID id, trimming and upper-casing the manufacturer ID.
    pub fn new(manufacturer: impl Into<String>, product: u16) -> Self {
        Self {
            manufacturer: manufacturer.into().trim().to_ascii_uppercase(),
            product,
        }
    }

    /// Read the EDID id from a Windows monitor path such as
    /// `DISPLAY\CND60D2\...` or `\\?\DISPLAY#CND60D2#...`.
    pub fn from_monitor_id(id: &super::MonitorId) -> Option<Self> {
        let key = super::probe::edid_key(&id.0)?;
        Self::from_key(&key)
    }

    /// Parse a seven-character model key, three letters plus four hex digits.
    pub fn from_key(key: &str) -> Option<Self> {
        let key = key.trim();
        let bytes = key.as_bytes();
        if bytes.len() != 7
            || !bytes[..3].iter().all(u8::is_ascii_alphabetic)
            || !bytes[3..].iter().all(u8::is_ascii_hexdigit)
        {
            return None;
        }
        let product = u16::from_str_radix(&key[3..], 16).ok()?;
        Some(Self::new(&key[..3], product))
    }
}

/// One brand-specific picture control (VCP `0xE0`-`0xFF`) declared by a quirk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorCode {
    /// Friendly label shown on the card, e.g. `Blue light`.
    pub label: String,
    /// Named values for a list control. Empty means a continuous range.
    pub values: BTreeMap<u16, String>,
}

/// Whether a VCP code is in the manufacturer-specific range `0xE0`-`0xFF`.
pub fn is_vendor_code(code: VcpCode) -> bool {
    (0xE0..=0xFF).contains(&code.0)
}

/// Why a quirks file could not be read or did not match the schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuirkError(String);

impl fmt::Display for QuirkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for QuirkError {}

/// One model's quirks. Every field except the matching keys is optional.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Quirk {
    /// Model name as Windows reports it (matched case-insensitively, trimmed).
    pub model: Option<String>,
    /// EDID manufacturer ID, paired with [`Self::edid_product`].
    pub edid_manufacturer: Option<String>,
    /// EDID product code, paired with [`Self::edid_manufacturer`].
    pub edid_product: Option<u16>,
    /// Friendly name to show instead of the name Windows reports.
    pub display_name: Option<String>,
    /// VCP codes the monitor's capabilities string lists but that should not
    /// be offered.
    pub hide_codes: Vec<VcpCode>,
    /// VCP codes the monitor supports even though its capabilities string
    /// forgot them.
    pub add_codes: Vec<VcpCode>,
    /// Friendly names for VCP values: `code -> (value -> label)`.
    pub value_maps: BTreeMap<VcpCode, BTreeMap<u16, String>>,
    /// Brand-specific picture controls (`0xE0`-`0xFF`) this model offers.
    pub vendor_codes: BTreeMap<VcpCode, VendorCode>,
    /// Per-code maximum overrides: `code -> max`.
    pub max_overrides: BTreeMap<VcpCode, u16>,
    /// Delay needed between writes, in milliseconds.
    pub write_delay_ms: Option<u32>,
    /// Brightness should be done in software, not over DDC/CI.
    pub software_brightness: bool,
    /// Free-form notes about this model.
    pub notes: Option<String>,
}

impl Quirk {
    fn matches_edid(&self, edid: &EdidId) -> bool {
        match (&self.edid_manufacturer, self.edid_product) {
            (Some(manufacturer), Some(product)) => {
                product == edid.product
                    && manufacturer
                        .trim()
                        .eq_ignore_ascii_case(edid.manufacturer.trim())
            }
            _ => false,
        }
    }

    fn matches_model(&self, model: &str) -> bool {
        let model = model.trim();
        !model.is_empty()
            && self
                .model
                .as_deref()
                .is_some_and(|candidate| candidate.trim().eq_ignore_ascii_case(model))
    }

    /// Whether `self` targets the same model or EDID as `other`.
    fn same_target(&self, other: &Quirk) -> bool {
        let same_model = match (self.model.as_deref(), other.model.as_deref()) {
            (Some(left), Some(right)) => left.trim().eq_ignore_ascii_case(right.trim()),
            _ => false,
        };
        let same_edid = match (
            &self.edid_manufacturer,
            self.edid_product,
            &other.edid_manufacturer,
            other.edid_product,
        ) {
            (Some(left_m), Some(left_p), Some(right_m), Some(right_p)) => {
                left_p == right_p && left_m.trim().eq_ignore_ascii_case(right_m.trim())
            }
            _ => false,
        };
        same_model || same_edid
    }
}

/// Capabilities and quirks ready for the monitor card: hidden codes removed,
/// forgotten codes added, plus friendly names and per-code settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EffectiveControls {
    /// Capabilities after quirk additions and hides.
    pub capabilities: Capabilities,
    /// Friendly display name from the quirk, when set.
    pub display_name: Option<String>,
    /// Friendly names for VCP values, when set.
    pub value_maps: BTreeMap<VcpCode, BTreeMap<u16, String>>,
    /// Brand-specific picture controls (`0xE0`-`0xFF`), when set.
    pub vendor_codes: BTreeMap<VcpCode, VendorCode>,
    /// Per-code maximum overrides, when set.
    pub max_overrides: BTreeMap<VcpCode, u16>,
    /// Delay needed between writes, in milliseconds, when set.
    pub write_delay_ms: Option<u32>,
    /// Whether brightness should use software dimming instead of DDC/CI.
    pub software_brightness: bool,
    /// Free-form notes about this model.
    pub notes: Option<String>,
}

impl EffectiveControls {
    /// Whether the effective capabilities support a VCP code.
    pub fn supports(&self, code: VcpCode) -> bool {
        self.capabilities.supports(code)
    }

    /// Allowed values the monitor declared for a VCP code.
    pub fn allowed_values(&self, code: VcpCode) -> Option<&[u16]> {
        self.capabilities.allowed_values(code)
    }

    /// Friendly name for a VCP value from the quirk's value maps.
    pub fn value_name(&self, code: VcpCode, value: u16) -> Option<&str> {
        self.value_maps
            .get(&code)
            .and_then(|values| values.get(&value))
            .map(String::as_str)
    }

    /// The quirk's maximum for a code, or the reported maximum when none is set.
    pub fn max_for(&self, code: VcpCode, reported: u16) -> u16 {
        self.max_overrides.get(&code).copied().unwrap_or(reported)
    }
}

/// Apply a quirk to parsed capabilities.
///
/// Hidden codes are removed, forgotten codes are added with no value list, and
/// the quirk's names and settings are copied onto the result. Factory reset
/// (`0x04`) is never added, even if a hand-built quirk asks for it.
pub fn apply(caps: &Capabilities, quirk: &Quirk) -> EffectiveControls {
    let mut capabilities = caps.clone();

    // Vendor codes declared by the quirk add the code when the capabilities
    // string forgot it, and supply the allowed values for the control's list.
    for (&code, vendor) in &quirk.vendor_codes {
        if code == vcp::FACTORY_RESET || !is_vendor_code(code) {
            continue;
        }
        let entry = capabilities.vcp.entry(code).or_default();
        if entry.is_empty() && !vendor.values.is_empty() {
            *entry = vendor.values.keys().copied().collect();
        }
    }
    for &code in &quirk.add_codes {
        if code != vcp::FACTORY_RESET {
            capabilities.vcp.entry(code).or_default();
        }
    }
    for &code in &quirk.hide_codes {
        capabilities.vcp.remove(&code);
    }

    let mut value_maps = quirk.value_maps.clone();
    for (&code, vendor) in &quirk.vendor_codes {
        let names = value_maps.entry(code).or_default();
        for (&value, label) in &vendor.values {
            names.entry(value).or_insert_with(|| label.clone());
        }
    }

    EffectiveControls {
        capabilities,
        display_name: quirk.display_name.clone(),
        value_maps,
        vendor_codes: quirk.vendor_codes.clone(),
        max_overrides: quirk.max_overrides.clone(),
        write_delay_ms: quirk.write_delay_ms,
        software_brightness: quirk.software_brightness,
        notes: quirk.notes.clone(),
    }
}

/// A collection of quirks with a deterministic lookup order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuirkDb {
    entries: Vec<Quirk>,
}

impl QuirkDb {
    /// Build a database from already parsed entries.
    pub fn new(entries: Vec<Quirk>) -> Self {
        Self { entries }
    }

    /// The quirks compiled into the app.
    pub fn builtin() -> Self {
        let mut entries = Vec::new();
        for (_, text) in BUILTIN_FILES {
            if let Ok(mut parsed) = parse_file(text) {
                entries.append(&mut parsed);
            }
        }
        Self { entries }
    }

    /// Built-in quirks plus overrides from `path`.
    ///
    /// A missing file adds nothing. A bad file is logged and ignored, so it can
    /// never stop the app from starting.
    pub fn with_user_file(path: impl AsRef<Path>) -> Self {
        let path = path.as_ref();
        let mut db = Self::builtin();
        match load_user_file(path) {
            Ok(user) => db.add_user_overrides(user),
            Err(error) => {
                eprintln!("lumenix: ignoring quirks file {}: {error}", path.display());
            }
        }
        db
    }

    /// Make user entries win over built-in entries targeting the same model or
    /// EDID.
    fn add_user_overrides(&mut self, user: Vec<Quirk>) {
        self.entries
            .retain(|builtin| !user.iter().any(|entry| entry.same_target(builtin)));
        self.entries.extend(user);
    }

    /// Find the quirk for a monitor: EDID first, then model name.
    pub fn lookup(&self, edid: Option<EdidId>, model: &str) -> Option<&Quirk> {
        if let Some(edid) = &edid
            && let Some(found) = self.entries.iter().find(|entry| entry.matches_edid(edid))
        {
            return Some(found);
        }
        self.entries.iter().find(|entry| entry.matches_model(model))
    }
}

/// Load a user quirks file. A missing file is not an error and yields no
/// entries; a bad file is an error for the caller to log and ignore.
pub fn load_user_file(path: impl AsRef<Path>) -> Result<Vec<Quirk>, QuirkError> {
    let path = path.as_ref();
    match fs::read_to_string(path) {
        Ok(text) => parse_file(&text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(QuirkError(format!(
            "cannot read {}: {error}",
            path.display()
        ))),
    }
}

/// Parse a quirks TOML file.
///
/// The file has a `[[quirks]]` array; each entry matches the schema checked by
/// the quirks DB test. Unknown fields, out-of-range value keys and incomplete
/// match keys are errors.
pub fn parse_file(text: &str) -> Result<Vec<Quirk>, QuirkError> {
    let file: QuirkFile = toml::from_str(text)
        .map_err(|error| QuirkError(format!("does not match the quirks schema: {error}")))?;

    let mut quirks = Vec::with_capacity(file.quirks.len());
    let mut models = BTreeSet::new();
    let mut edids = BTreeSet::new();

    for (number, raw) in file.quirks.into_iter().enumerate() {
        let quirk = raw.into_quirk(number + 1)?;

        if let Some(model) = &quirk.model {
            let key = model.trim().to_ascii_lowercase();
            if !models.insert(key) {
                return Err(QuirkError(format!(
                    "duplicate model key {model:?} in the same file"
                )));
            }
        }
        if let (Some(manufacturer), Some(product)) = (&quirk.edid_manufacturer, quirk.edid_product)
        {
            let key = (manufacturer.trim().to_ascii_uppercase(), product);
            if !edids.insert(key) {
                return Err(QuirkError(format!(
                    "duplicate EDID key {} 0x{product:04X} in the same file",
                    manufacturer.trim()
                )));
            }
        }

        quirks.push(quirk);
    }

    Ok(quirks)
}

/// Path of the user override file, `%APPDATA%\Lumenix\quirks.toml`.
pub fn user_path() -> Option<PathBuf> {
    crate::config::path().map(|path| path.with_file_name("quirks.toml"))
}

static DATABASE: OnceLock<QuirkDb> = OnceLock::new();

/// Load the built-in database and the user overrides now.
///
/// Called at startup. [`lookup`] also loads on first use, so the database is
/// never missing.
pub fn init() {
    let _ = database();
}

fn database() -> &'static QuirkDb {
    DATABASE.get_or_init(|| match user_path() {
        Some(path) => QuirkDb::with_user_file(path),
        None => QuirkDb::builtin(),
    })
}

/// Look up a monitor's quirk in the loaded database.
///
/// Matching tries EDID manufacturer ID and product code first, then the model
/// name (case-insensitive, trimmed).
pub fn lookup(edid: Option<EdidId>, model: &str) -> Option<&'static Quirk> {
    database().lookup(edid, model)
}

/// A copy of the loaded quirk database (built-ins plus user overrides).
///
/// The worker keeps its own copy so refreshes never touch the file system.
pub fn loaded_db() -> QuirkDb {
    database().clone()
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct QuirkFile {
    #[serde(default)]
    quirks: Vec<RawQuirk>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum CodeRepr {
    Text(String),
    Number(u64),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawQuirk {
    model: Option<String>,
    edid_manufacturer: Option<String>,
    edid_product: Option<u16>,
    display_name: Option<String>,
    #[serde(default)]
    hide_codes: Vec<CodeRepr>,
    #[serde(default)]
    add_codes: Vec<CodeRepr>,
    #[serde(default)]
    value_maps: BTreeMap<String, BTreeMap<String, String>>,
    #[serde(default)]
    vendor_codes: BTreeMap<String, RawVendorCode>,
    #[serde(default)]
    max_overrides: BTreeMap<String, u16>,
    write_delay_ms: Option<u32>,
    #[serde(default)]
    software_brightness: bool,
    notes: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawVendorCode {
    label: String,
    #[serde(default)]
    values: BTreeMap<String, String>,
}

impl RawQuirk {
    fn into_quirk(self, number: usize) -> Result<Quirk, QuirkError> {
        let model = normalize_match_text(self.model, &format!("entry {number}: model"))?;
        let edid_manufacturer = normalize_match_text(
            self.edid_manufacturer,
            &format!("entry {number}: edid_manufacturer"),
        )?
        .map(|value| value.to_ascii_uppercase());
        let edid_product = self.edid_product;

        match (&edid_manufacturer, edid_product) {
            (Some(_), None) => {
                return Err(QuirkError(format!(
                    "entry {number}: edid_manufacturer needs edid_product"
                )));
            }
            (None, Some(_)) => {
                return Err(QuirkError(format!(
                    "entry {number}: edid_product needs edid_manufacturer"
                )));
            }
            _ => {}
        }
        if model.is_none() && edid_manufacturer.is_none() {
            return Err(QuirkError(format!(
                "entry {number}: needs model or both edid_manufacturer and edid_product"
            )));
        }

        let mut quirk = Quirk {
            model,
            edid_manufacturer,
            edid_product,
            display_name: normalize_optional_text(self.display_name),
            hide_codes: Vec::new(),
            add_codes: Vec::new(),
            value_maps: BTreeMap::new(),
            vendor_codes: BTreeMap::new(),
            max_overrides: BTreeMap::new(),
            write_delay_ms: self.write_delay_ms,
            software_brightness: self.software_brightness,
            notes: normalize_optional_text(self.notes),
        };

        for code in self.hide_codes {
            let code = code_from_repr(code, number, "hide_codes")?;
            push_unique(&mut quirk.hide_codes, code);
        }
        for code in self.add_codes {
            let code = code_from_repr(code, number, "add_codes")?;
            if code == vcp::FACTORY_RESET {
                return Err(QuirkError(format!(
                    "entry {number}: factory reset (0x04) cannot be added"
                )));
            }
            push_unique(&mut quirk.add_codes, code);
        }

        for (code_text, values) in self.value_maps {
            let code = parse_vcp_code(&code_text)
                .map_err(|error| QuirkError(format!("entry {number}: value_maps: {error}")))?;
            let mut map = BTreeMap::new();
            for (value_text, label) in values {
                let value = parse_hex_u16(&value_text).map_err(|error| {
                    QuirkError(format!("entry {number}: value_maps for {code}: {error}"))
                })?;
                if value > 255 {
                    return Err(QuirkError(format!(
                        "entry {number}: value_maps for {code}: value 0x{value:X} is outside 0-255"
                    )));
                }
                let label = label.trim();
                if label.is_empty() {
                    return Err(QuirkError(format!(
                        "entry {number}: value_maps for {code}: empty label for value 0x{value:02X}"
                    )));
                }
                map.insert(value, label.to_owned());
            }
            quirk.value_maps.insert(code, map);
        }

        for (code_text, raw) in self.vendor_codes {
            let code = parse_vcp_code(&code_text)
                .map_err(|error| QuirkError(format!("entry {number}: vendor_codes: {error}")))?;
            if !is_vendor_code(code) {
                return Err(QuirkError(format!(
                    "entry {number}: vendor_codes: code {code} is outside 0xE0-0xFF"
                )));
            }
            let label = raw.label.trim();
            if label.is_empty() {
                return Err(QuirkError(format!(
                    "entry {number}: vendor_codes for {code}: empty label"
                )));
            }
            let mut values = BTreeMap::new();
            for (value_text, value_label) in raw.values {
                let value = parse_hex_u16(&value_text).map_err(|error| {
                    QuirkError(format!("entry {number}: vendor_codes for {code}: {error}"))
                })?;
                if value > 255 {
                    return Err(QuirkError(format!(
                        "entry {number}: vendor_codes for {code}: value 0x{value:X} is outside 0-255"
                    )));
                }
                let value_label = value_label.trim();
                if value_label.is_empty() {
                    return Err(QuirkError(format!(
                        "entry {number}: vendor_codes for {code}: empty label for value 0x{value:02X}"
                    )));
                }
                values.insert(value, value_label.to_owned());
            }
            quirk.vendor_codes.insert(
                code,
                VendorCode {
                    label: label.to_owned(),
                    values,
                },
            );
        }

        for (code_text, max) in self.max_overrides {
            let code = parse_vcp_code(&code_text)
                .map_err(|error| QuirkError(format!("entry {number}: max_overrides: {error}")))?;
            quirk.max_overrides.insert(code, max);
        }

        Ok(quirk)
    }
}

fn normalize_match_text(value: Option<String>, field: &str) -> Result<Option<String>, QuirkError> {
    match value {
        None => Ok(None),
        Some(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                Err(QuirkError(format!("{field} cannot be empty")))
            } else {
                Ok(Some(trimmed.to_owned()))
            }
        }
    }
}

fn normalize_optional_text(value: Option<String>) -> Option<String> {
    value
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

fn push_unique(codes: &mut Vec<VcpCode>, code: VcpCode) {
    if !codes.contains(&code) {
        codes.push(code);
    }
}

fn code_from_repr(repr: CodeRepr, number: usize, field: &str) -> Result<VcpCode, QuirkError> {
    match repr {
        CodeRepr::Text(text) => parse_vcp_code(&text)
            .map_err(|error| QuirkError(format!("entry {number}: {field}: {error}"))),
        CodeRepr::Number(value) => u8::try_from(value).map(VcpCode).map_err(|_| {
            QuirkError(format!(
                "entry {number}: {field}: code {value} is outside 0-255"
            ))
        }),
    }
}

fn parse_vcp_code(text: &str) -> Result<VcpCode, String> {
    let value = parse_hex_u16(text)?;
    u8::try_from(value)
        .map(VcpCode)
        .map_err(|_| format!("code {text:?} is outside 0-255"))
}

fn parse_hex_u16(text: &str) -> Result<u16, String> {
    let trimmed = text.trim();
    let digits = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    if digits.is_empty() {
        return Err(format!("invalid hex value {text:?}"));
    }
    u16::from_str_radix(digits, 16).map_err(|_| format!("invalid hex value {text:?}"))
}

#[cfg(test)]
mod tests {
    use std::error::Error as StdError;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;
    use crate::monitors::caps;
    use crate::monitors::fake::MSI_MP251_CAPS;

    type TestResult<T = ()> = std::result::Result<T, Box<dyn StdError>>;

    fn parse(text: &str) -> TestResult<Vec<Quirk>> {
        parse_file(text).map_err(|error| Box::new(error) as Box<dyn StdError>)
    }

    fn parsed_caps(text: &str) -> TestResult<Capabilities> {
        caps::parse(text).map_err(|error| Box::new(error) as Box<dyn StdError>)
    }

    fn all_builtin_quirks() -> TestResult<Vec<Quirk>> {
        let mut all = Vec::new();
        for (name, text) in BUILTIN_FILES {
            let mut parsed = parse_file(text).map_err(|error| {
                io::Error::new(io::ErrorKind::InvalidData, format!("{name}: {error}"))
            })?;
            all.append(&mut parsed);
        }
        Ok(all)
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> io::Result<Self> {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "lumenix-quirks-{}-{}-{name}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path)?;
            Ok(Self(path))
        }

        fn file(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn user_quirks() -> &'static str {
        r#"
[[quirks]]
model = "MSI PRO MP251"
display_name = "My MSI"
software_brightness = true
"#
    }

    #[test]
    fn every_builtin_quirks_file_parses_and_matches_the_schema() -> TestResult {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("quirks");
        let mut disk_files = BTreeSet::new();

        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("toml") {
                continue;
            }
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| io::Error::other("invalid file name"))?
                .to_owned();
            let text = fs::read_to_string(&path)?;
            let parsed = parse_file(&text).map_err(|error| {
                io::Error::new(io::ErrorKind::InvalidData, format!("{name}: {error}"))
            })?;
            assert!(
                !parsed.is_empty(),
                "quirks/{name} should contain at least one entry"
            );
            disk_files.insert(name);
        }

        let compiled: BTreeSet<String> = BUILTIN_FILES
            .iter()
            .map(|(name, _)| (*name).to_owned())
            .collect();
        assert_eq!(
            disk_files, compiled,
            "every quirks/*.toml file must be compiled in with include_str!"
        );
        assert!(!disk_files.is_empty());

        let mut models = BTreeMap::new();
        let mut edids = BTreeSet::new();
        for quirk in all_builtin_quirks()? {
            if let Some(model) = &quirk.model {
                let key = model.trim().to_ascii_lowercase();
                assert!(
                    models.insert(key, model.clone()).is_none(),
                    "duplicate model key {model:?}"
                );
            }
            if let (Some(manufacturer), Some(product)) =
                (&quirk.edid_manufacturer, quirk.edid_product)
            {
                let key = (manufacturer.trim().to_ascii_uppercase(), product);
                assert!(
                    edids.insert(key),
                    "duplicate EDID key {manufacturer} 0x{product:04X}"
                );
            }
            for (code, values) in &quirk.value_maps {
                for (&value, label) in values {
                    assert!(value <= 255, "{code} value 0x{value:X} is outside 0-255");
                    assert!(!label.trim().is_empty(), "{code} has an empty label");
                }
            }
            for (code, vendor) in &quirk.vendor_codes {
                assert!(
                    is_vendor_code(*code),
                    "vendor code {code} is outside 0xE0-0xFF"
                );
                assert!(!vendor.label.trim().is_empty(), "{code} has an empty label");
                for (&value, label) in &vendor.values {
                    assert!(value <= 255, "{code} value 0x{value:X} is outside 0-255");
                    assert!(!label.trim().is_empty(), "{code} has an empty label");
                }
            }
        }
        assert!(models.len() >= 7, "expected the MSI and six brand entries");

        Ok(())
    }

    #[test]
    fn matching_checks_edid_before_model_name_case_insensitively_and_trimmed() -> TestResult {
        let entries = parse(
            r#"
[[quirks]]
model = "Shared Model"
display_name = "By name"

[[quirks]]
model = "Something Else"
edid_manufacturer = "DEL"
edid_product = 0x0A1B
display_name = "By EDID"
"#,
        )?;
        let db = QuirkDb::new(entries);

        let by_edid = db
            .lookup(
                Some(EdidId {
                    manufacturer: " del ".into(),
                    product: 0x0A1B,
                }),
                "  shared model  ",
            )
            .ok_or("should match by EDID")?;
        assert_eq!(by_edid.display_name.as_deref(), Some("By EDID"));

        let by_name = db
            .lookup(
                Some(EdidId {
                    manufacturer: "DEL".into(),
                    product: 0xFFFF,
                }),
                "  SHARED model  ",
            )
            .ok_or("should fall back to the model name")?;
        assert_eq!(by_name.display_name.as_deref(), Some("By name"));

        assert!(db.lookup(None, "Shared Model").is_some());
        assert!(db.lookup(None, "Not A Monitor").is_none());
        Ok(())
    }

    #[test]
    fn user_override_wins_over_a_builtin_entry() -> TestResult {
        let dir = TempDir::new("override")?;
        let path = dir.file("quirks.toml");
        fs::write(&path, user_quirks())?;

        let db = QuirkDb::with_user_file(&path);
        let quirk = db
            .lookup(Some(EdidId::new("CND", 0x60D2)), "  msi pro mp251 ")
            .ok_or("the user override should match the MSI")?;

        assert_eq!(quirk.display_name.as_deref(), Some("My MSI"));
        assert!(quirk.software_brightness);
        Ok(())
    }

    #[test]
    fn missing_and_bad_user_files_are_ignored() -> TestResult {
        let dir = TempDir::new("bad-user")?;
        let missing = dir.file("missing.toml");
        let db = QuirkDb::with_user_file(&missing);
        assert!(
            db.lookup(Some(EdidId::new("CND", 0x60D2)), "MSI PRO MP251")
                .is_some()
        );

        for bad in [
            "this is not [valid toml",
            "[[quirks]]\nmodel = \"X\"\nunknown_field = true\n",
            "[[quirks]]\nmodel = \"X\"\n[quirks.value_maps.\"0x14\"]\n\"0x100\" = \"Too high\"\n",
            "[[quirks]]\nedid_manufacturer = \"CND\"\n",
        ] {
            let path = dir.file("bad.toml");
            fs::write(&path, bad)?;
            assert!(
                load_user_file(&path).is_err(),
                "bad file should be rejected"
            );
            let db = QuirkDb::with_user_file(&path);
            let quirk = db
                .lookup(Some(EdidId::new("CND", 0x60D2)), "MSI PRO MP251")
                .ok_or("built-ins should still work after a bad user file")?;
            assert_eq!(quirk.display_name.as_deref(), Some("MSI PRO MP251"));
        }
        Ok(())
    }

    #[test]
    fn apply_hides_adds_and_renames_values() -> TestResult {
        let base = parsed_caps("type(LCD)vcp(10 12 14(04 05) 60(01 11))")?;
        let quirk = parse(
            r#"
[[quirks]]
model = "Test Monitor"
display_name = "Test Friendly Name"
hide_codes = ["0x12"]
add_codes = ["0xDC"]
write_delay_ms = 45
software_brightness = true
notes = "Needs a pause between writes."

[quirks.value_maps."0x14"]
"0x05" = "Normal (6500K)"

[quirks.value_maps."0x60"]
"0x11" = "HDMI 1"

[quirks.max_overrides]
"0x10" = 80
"#,
        )?;
        let quirk = quirk.into_iter().next().ok_or("quirk should parse")?;

        let effective = apply(&base, &quirk);

        assert!(effective.supports(vcp::BRIGHTNESS));
        assert!(!effective.supports(vcp::CONTRAST), "0x12 should be hidden");
        assert!(effective.supports(vcp::INPUT_SOURCE));
        assert!(
            effective.supports(vcp::DISPLAY_MODE),
            "0xDC should be added"
        );
        assert_eq!(effective.allowed_values(vcp::DISPLAY_MODE), None);
        assert_eq!(
            effective.allowed_values(vcp::COLOR_PRESET),
            Some(&[0x04u16, 0x05][..])
        );

        assert_eq!(
            effective.display_name.as_deref(),
            Some("Test Friendly Name")
        );
        assert_eq!(
            effective.value_name(vcp::COLOR_PRESET, 0x05),
            Some("Normal (6500K)")
        );
        assert_eq!(
            effective.value_name(vcp::INPUT_SOURCE, 0x11),
            Some("HDMI 1")
        );
        assert_eq!(effective.value_name(vcp::COLOR_PRESET, 0x04), None);
        assert_eq!(effective.max_for(vcp::BRIGHTNESS, 100), 80);
        assert_eq!(effective.max_for(vcp::CONTRAST, 100), 100);
        assert_eq!(effective.write_delay_ms, Some(45));
        assert!(effective.software_brightness);
        assert_eq!(
            effective.notes.as_deref(),
            Some("Needs a pause between writes.")
        );
        Ok(())
    }

    #[test]
    fn vendor_codes_parse_add_codes_and_values() -> TestResult {
        let quirk = parse(
            r#"
[[quirks]]
model = "Vendor Monitor"

[quirks.vendor_codes."0xE3"]
label = "Blue light"
values = { 0 = "Off", 1 = "Low", 2 = "High" }

[quirks.vendor_codes."0xE4"]
label = "Overdrive"
"#,
        )?
        .into_iter()
        .next()
        .ok_or("quirk should parse")?;

        assert_eq!(
            quirk.vendor_codes.get(&VcpCode(0xE3)),
            Some(&VendorCode {
                label: "Blue light".into(),
                values: BTreeMap::from([
                    (0, "Off".to_owned()),
                    (1, "Low".to_owned()),
                    (2, "High".to_owned()),
                ]),
            })
        );
        assert_eq!(
            quirk.vendor_codes.get(&VcpCode(0xE4)),
            Some(&VendorCode {
                label: "Overdrive".into(),
                values: BTreeMap::new(),
            })
        );

        let effective = apply(&Capabilities::default(), &quirk);
        assert!(effective.supports(VcpCode(0xE3)));
        assert!(effective.supports(VcpCode(0xE4)));
        assert_eq!(
            effective.allowed_values(VcpCode(0xE3)),
            Some(&[0u16, 1, 2][..])
        );
        assert_eq!(effective.allowed_values(VcpCode(0xE4)), None);
        assert_eq!(effective.value_name(VcpCode(0xE3), 1), Some("Low"));
        Ok(())
    }

    #[test]
    fn vendor_codes_reject_bad_codes_labels_and_values() {
        for bad in [
            "[[quirks]]\nmodel = \"X\"\n[quirks.vendor_codes.\"0xDC\"]\nlabel = \"Nope\"\n",
            "[[quirks]]\nmodel = \"X\"\n[quirks.vendor_codes.\"0xE3\"]\nlabel = \"  \"\n",
            "[[quirks]]\nmodel = \"X\"\n[quirks.vendor_codes.\"0xE3\"]\nlabel = \"X\"\nvalues = { 0 = \"  \" }\n",
            "[[quirks]]\nmodel = \"X\"\n[quirks.vendor_codes.\"0xE3\"]\nlabel = \"X\"\nvalues = { \"0x100\" = \"Too high\" }\n",
            "[[quirks]]\nmodel = \"X\"\n[quirks.vendor_codes.\"0xE3\"]\nlabel = \"X\"\nunknown = true\n",
        ] {
            assert!(
                parse_file(bad).is_err(),
                "bad vendor code quirk should be rejected: {bad}"
            );
        }
    }

    #[test]
    fn factory_reset_cannot_be_added_by_a_quirk() -> TestResult {
        let text = "[[quirks]]\nmodel = \"X\"\nadd_codes = [\"0x04\"]\n";
        assert!(parse_file(text).is_err());

        let mut quirk = Quirk::default();
        quirk.add_codes.push(vcp::FACTORY_RESET);
        let effective = apply(&Capabilities::default(), &quirk);
        assert!(!effective.supports(vcp::FACTORY_RESET));
        Ok(())
    }

    #[test]
    fn msi_builtin_matches_by_edid_and_names_its_real_values() -> TestResult {
        let db = QuirkDb::builtin();
        let quirk = db
            .lookup(Some(EdidId::new("CND", 0x60D2)), "ignored")
            .ok_or("MSI quirk should match by EDID")?;
        assert_eq!(quirk.model.as_deref(), Some("MSI PRO MP251"));

        let caps = parsed_caps(MSI_MP251_CAPS)?;
        let effective = apply(&caps, quirk);
        assert_eq!(effective.display_name.as_deref(), Some("MSI PRO MP251"));
        assert_eq!(
            effective.value_name(vcp::COLOR_PRESET, 0x05),
            Some("Normal")
        );
        assert_eq!(effective.value_name(vcp::INPUT_SOURCE, 0x11), Some("HDMI"));
        assert!(!effective.supports(vcp::DISPLAY_MODE));
        Ok(())
    }

    #[test]
    fn free_lookup_uses_the_loaded_database() {
        init();
        assert!(lookup(Some(EdidId::new("CND", 0x60D2)), "MSI PRO MP251").is_some());
    }

    #[test]
    fn edid_ids_parse_from_windows_monitor_paths() {
        let windows = crate::monitors::MonitorId(r"DISPLAY\CND60D2\5&249ec5&0&UID4352".into());
        let interface =
            crate::monitors::MonitorId(r"\\?\DISPLAY#DELA0F1#5&249ec5&0&UID4352#{e6f07b5f}".into());

        assert_eq!(
            EdidId::from_monitor_id(&windows),
            Some(EdidId::new("CND", 0x60D2))
        );
        assert_eq!(
            EdidId::from_monitor_id(&interface),
            Some(EdidId::new("DEL", 0xA0F1))
        );
        assert_eq!(
            EdidId::from_monitor_id(&crate::monitors::MonitorId("MON-1".into())),
            None
        );
    }
}
