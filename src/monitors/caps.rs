//! MCCS capabilities string parser.
//!
//! A DDC/CI monitor describes itself with a string like
//! `(prot(monitor)type(LCD)model(CND)vcp(04 10 12 14(04 05 08 0B) 16 18 1A)mccs_ver(2.2))`.
//! [`parse`] turns it into [`Capabilities`]: which VCP codes are supported and,
//! for some codes, which values are allowed.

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
/// Reads `type`, `model`, `mccs_ver` and `vcp`. Parsing is deliberately
/// tolerant of the formatting differences seen in real monitors: the outer
/// parentheses may be missing, fields and values may be separated by any
/// whitespace, hex may be lowercase, and unknown fields (including nested
/// parentheses) are ignored. Only a missing `vcp(...)` section is an error.
pub fn parse(caps: &str) -> Result<Capabilities> {
    let mut parsed = Capabilities::default();
    let mut has_vcp = false;

    for (key, body) in top_level_fields(caps) {
        if key.eq_ignore_ascii_case("type") {
            parsed.kind = non_empty(body);
        } else if key.eq_ignore_ascii_case("model") {
            parsed.model = non_empty(body);
        } else if key.eq_ignore_ascii_case("mccs_ver") {
            parsed.mccs_version = non_empty(body);
        } else if key.eq_ignore_ascii_case("vcp") {
            has_vcp = true;
            parse_vcp(body, &mut parsed.vcp);
        }
    }

    if has_vcp {
        Ok(parsed)
    } else {
        Err(Error::Os(
            "invalid capabilities: no vcp(...) section".to_owned(),
        ))
    }
}

fn non_empty(body: &str) -> Option<String> {
    let value = body.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

/// Split the string into top-level `key(...)` fields.
///
/// Everything outside a key/value pair is skipped, and the body of an unknown
/// key is consumed as one balanced group so nested parentheses can't confuse
/// the scan.
fn top_level_fields(input: &str) -> Vec<(&str, &str)> {
    let bytes = input.as_bytes();
    let mut fields = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        if !is_key_start(bytes[i]) {
            i += 1;
            continue;
        }

        let key_start = i;
        while i < bytes.len() && is_key_byte(bytes[i]) {
            i += 1;
        }
        let key = &input[key_start..i];

        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i == bytes.len() || bytes[i] != b'(' {
            continue;
        }

        let body_start = i + 1;
        let (body_end, next) = balanced_group_end(input, i);
        fields.push((key, &input[body_start..body_end]));
        i = next;
    }

    fields
}

fn is_key_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

fn is_key_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Given the index of an opening `(`, return `(index of its matching ')',
/// index just past it)`.
///
/// An unclosed group runs to the end of the string, which keeps parsing
/// tolerant of truncated monitor replies.
fn balanced_group_end(input: &str, open: usize) -> (usize, usize) {
    let bytes = input.as_bytes();
    let mut depth = 0usize;
    let mut i = open;

    while i < bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return (i, i + 1);
                }
            }
            _ => {}
        }
        i += 1;
    }

    (bytes.len(), bytes.len())
}

fn parse_vcp(body: &str, out: &mut BTreeMap<VcpCode, Vec<u16>>) {
    let bytes = body.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
            i += 1;
        }
        if i == bytes.len() {
            break;
        }

        if bytes[i] == b'(' {
            let (_, next) = balanced_group_end(body, i);
            i = next;
            continue;
        }
        if bytes[i] == b')' {
            i += 1;
            continue;
        }

        let token_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'('
            && bytes[i] != b')'
            && bytes[i] != b','
        {
            i += 1;
        }
        let token = &body[token_start..i];

        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }

        let code = parse_hex_u8(token);
        if i < bytes.len() && bytes[i] == b'(' {
            let (values_end, next) = balanced_group_end(body, i);
            if let Some(code) = code {
                let values = parse_allowed_values(&body[i + 1..values_end]);
                out.entry(VcpCode(code)).or_insert(values);
            }
            i = next;
        } else if let Some(code) = code {
            out.entry(VcpCode(code)).or_default();
        }
    }
}

fn parse_allowed_values(body: &str) -> Vec<u16> {
    body.split_ascii_whitespace()
        .filter_map(|token| {
            let token = token.trim_matches(',');
            parse_hex_u16(token)
        })
        .collect()
}

fn hex_digits(token: &str) -> &str {
    token
        .strip_prefix("0x")
        .or_else(|| token.strip_prefix("0X"))
        .unwrap_or(token)
}

fn parse_hex_u8(token: &str) -> Option<u8> {
    u8::from_str_radix(hex_digits(token), 16).ok()
}

fn parse_hex_u16(token: &str) -> Option<u16> {
    u16::from_str_radix(hex_digits(token), 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitors::fake::MSI_MP251_CAPS;
    use crate::monitors::vcp;

    #[test]
    fn parses_msi_mp251_capabilities() -> Result<()> {
        let caps = parse(MSI_MP251_CAPS)?;

        assert_eq!(caps.kind.as_deref(), Some("LCD"));
        assert_eq!(caps.model.as_deref(), Some("CND"));
        assert_eq!(caps.mccs_version.as_deref(), Some("2.2"));
        assert_eq!(
            caps.vcp.keys().map(|code| code.0).collect::<Vec<_>>(),
            [0x04, 0x10, 0x12, 0x14, 0x16, 0x18, 0x1A, 0x60, 0xCC, 0xD6]
        );
        assert_eq!(
            caps.allowed_values(vcp::COLOR_PRESET),
            Some(&[0x04u16, 0x05, 0x08, 0x0B][..])
        );
        assert_eq!(
            caps.allowed_values(vcp::INPUT_SOURCE),
            Some(&[0x01u16, 0x11][..])
        );
        assert_eq!(caps.allowed_values(vcp::POWER_MODE), Some(&[0x05u16][..]));
        assert_eq!(caps.allowed_values(vcp::BRIGHTNESS), None);
        assert!(caps.supports(vcp::BRIGHTNESS));

        Ok(())
    }

    #[test]
    fn parses_without_outer_parentheses() -> Result<()> {
        let caps = parse("type(LCD)model(CND)mccs_ver(2.2)vcp(04 10 12)")?;

        assert_eq!(caps.kind.as_deref(), Some("LCD"));
        assert_eq!(caps.model.as_deref(), Some("CND"));
        assert_eq!(caps.mccs_version.as_deref(), Some("2.2"));
        assert_eq!(
            caps.vcp.keys().map(|code| code.0).collect::<Vec<_>>(),
            [0x04, 0x10, 0x12]
        );

        Ok(())
    }

    #[test]
    fn parses_lowercase_hex() -> Result<()> {
        let caps = parse("vcp(04 0a cc d6(05))")?;

        assert_eq!(
            caps.vcp.keys().map(|code| code.0).collect::<Vec<_>>(),
            [0x04, 0x0A, 0xCC, 0xD6]
        );
        assert_eq!(caps.allowed_values(VcpCode(0xD6)), Some(&[0x05u16][..]));

        Ok(())
    }

    #[test]
    fn tolerates_extra_whitespace() -> Result<()> {
        let caps =
            parse(" ( type ( LCD )\n model ( CND )\n mccs_ver ( 2.2 )\n vcp ( 04  10\t12 ) ) ")?;

        assert_eq!(caps.kind.as_deref(), Some("LCD"));
        assert_eq!(caps.model.as_deref(), Some("CND"));
        assert_eq!(caps.mccs_version.as_deref(), Some("2.2"));
        assert_eq!(
            caps.vcp.keys().map(|code| code.0).collect::<Vec<_>>(),
            [0x04, 0x10, 0x12]
        );

        Ok(())
    }

    #[test]
    fn skips_unknown_nested_keys() -> Result<()> {
        let caps = parse("cmds(01 02 (03))type(LCD)vcp(10)")?;

        assert_eq!(caps.kind.as_deref(), Some("LCD"));
        assert_eq!(
            caps.vcp.keys().map(|code| code.0).collect::<Vec<_>>(),
            [0x10]
        );

        Ok(())
    }

    #[test]
    fn ignores_trailing_garbage() -> Result<()> {
        let caps = parse("type(LCD)vcp(10 12)garbage(not parsed(()")?;

        assert_eq!(caps.kind.as_deref(), Some("LCD"));
        assert_eq!(
            caps.vcp.keys().map(|code| code.0).collect::<Vec<_>>(),
            [0x10, 0x12]
        );

        Ok(())
    }

    #[test]
    fn empty_or_missing_vcp_is_an_error() {
        for input in ["", "   ", "type(LCD)model(CND)", "vcp without a section"] {
            let error = parse(input);
            assert!(
                matches!(&error, Err(Error::Os(message)) if message.starts_with("invalid capabilities:")),
                "expected invalid-capabilities error for {input:?}, got {error:?}"
            );
        }
    }

    #[test]
    fn fixture_matches_fake_msi_capabilities() {
        let fixture = include_str!("../../tests/fixtures/caps/msi-mp251.txt");
        assert_eq!(fixture.trim(), MSI_MP251_CAPS);
    }
}
