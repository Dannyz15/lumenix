//! MCCS capabilities string parser.
//!
//! A DDC/CI monitor describes itself with a string like
//! `(prot(monitor)type(LCD)model(CND)vcp(04 10 12 14(04 05 08 0B) 16 18 1A)mccs_ver(2.2))`.
//! [`parse`] turns it into [`Capabilities`]: which VCP codes are supported and,
//! for some codes, which values are allowed.
//!
//! Implemented in milestone 1 (see the GitHub issue "M1: capabilities string parser").

use std::collections::BTreeMap;

use super::{Error, Result, VcpCode};

/// Parsed capabilities of a monitor.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Capabilities {
    /// Monitor type, e.g. `LCD`.
    pub kind: Option<String>,
    /// Model as reported (often a short vendor code, e.g. `CND`).
    pub model: Option<String>,
    /// MCCS version, e.g. `2.2`.
    pub mccs_version: Option<String>,
    /// Supported VCP codes. The value lists the allowed values for codes that
    /// declare them (e.g. `0x14 -> [0x04, 0x05, 0x08, 0x0B]`); empty means
    /// "any value up to the monitor's maximum".
    pub vcp: BTreeMap<VcpCode, Vec<u16>>,
}

impl Capabilities {
    /// Whether a VCP code is listed as supported.
    pub fn supports(&self, code: VcpCode) -> bool {
        self.vcp.contains_key(&code)
    }

    /// Allowed values for a code, if the monitor declared any.
    pub fn allowed_values(&self, code: VcpCode) -> Option<&[u16]> {
        self.vcp
            .get(&code)
            .map(Vec::as_slice)
            .filter(|v| !v.is_empty())
    }
}

/// Parse an MCCS capabilities string.
///
/// Must be tolerant: real monitors send strings with missing outer
/// parentheses, odd spacing, lowercase hex, or trailing garbage.
pub fn parse(_caps: &str) -> Result<Capabilities> {
    Err(Error::NotImplemented("capabilities parser (milestone 1)"))
}
