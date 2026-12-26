//! JSON parsing, schema validation and raw external identity rejection for the Access Ledger
//! (`schema/access-ledger-entry.schema.json`, spec node `CORE.JRN.STREAM.LEDGER`).
//!
//! Every rule here mirrors `schema/access-ledger-entry.schema.json` one-for-one, and the
//! `schema_matches_rust_constants` integration test keeps the schema and Rust constants in lockstep.

use super::shape::{
    LEDGER_CLIENT_SHAPE, LEDGER_EGRESS_SHAPE, LEDGER_ENTRY_SHAPE, LEDGER_MANIFESTS_SHAPE, LEDGER_PRINCIPAL_SHAPE,
    LEDGER_TIME_SHAPE,
};
use super::{
    EgressRecord, LedgerDecision, LedgerDraft, LedgerEntry, LedgerError, Pseudonym, SelfAsserted, ACCESS_LEDGER_KIND,
    ACCESS_LEDGER_STREAM, LEDGER_SCHEMA_VERSION, MAX_CLIENT_FIELD_BYTES, MAX_LEDGER_VALUE_DEPTH,
};
use crate::entry::{
    parse_digest, AiAssistance, EntryTime, Manifests, ObjectShape, PrincipalCommit, PrincipalKind, TOMBSTONE,
};
use core::net::{Ipv4Addr, Ipv6Addr};
use fid_canon::{digest_bytes, to_canonical_bytes, CValue, Digest};
use fid_types::text::is_forbidden_char;
use fid_types::{CommandId, Untrusted};
use std::collections::BTreeMap;

type Obj = BTreeMap<String, CValue>;

// ------------------------------------------------------------------ schema constants

/// `$defs/pseudonym`: `hmac-sha256:` followed by 64 lowercase hex digits.
pub const PSEUDONYM_PATTERN: &str = "^hmac-sha256:[0-9a-f]{64}$";
/// `$defs/tool`: MCP/external tool name (`CONSTITUTION §3`).
pub const TOOL_PATTERN: &str = "^[a-z0-9_]{1,64}$";
/// `$defs/command_ref`: registry command ID `name@major` without leading zeros on multi-digit majors.
pub const COMMAND_REF_PATTERN: &str = "^[a-z0-9]([a-z0-9_.]*[a-z0-9])?@(0|[1-9][0-9]{0,4})$";
/// `$defs/trace_id`: bounded request correlation identifier.
pub const TRACE_ID_PATTERN: &str = "^[A-Za-z0-9._:-]{1,128}$";

/// Maximum UTF-8 byte length of `branch` in an Access Ledger entry.
pub const MAX_BRANCH_BYTES: usize = 256;
/// Maximum UTF-8 byte length of `tool`.
pub const MAX_TOOL_BYTES: usize = 64;
/// Maximum UTF-8 byte length of `inner_command`.
pub const MAX_COMMAND_REF_BYTES: usize = 200;
/// Maximum UTF-8 byte length of `consent_ref` or `approval_ref`.
pub const MAX_REF_BYTES: usize = 256;
/// Maximum UTF-8 byte length of `egress.destination`.
pub const MAX_DESTINATION_BYTES: usize = 512;
/// Maximum UTF-8 byte length of `trace_id`.
pub const MAX_TRACE_ID_BYTES: usize = 128;
/// Maximum UTF-8 byte length of `time.sync` or `human_assertion`.
pub const MAX_TEXT_BYTES: usize = 1024;
/// Maximum UTF-8 byte length of detachable `reason`.
pub const MAX_REASON_BYTES: usize = 4096;

// ------------------------------------------------------------------ raw external identity guard

const IDENTITY_SCHEMES: [&[u8]; 10] =
    [b"mailto:", b"acct:", b"sip:", b"sips:", b"tel:", b"ldap:", b"ldaps:", b"oidc:", b"saml:", b"urn:oid:"];

const IDENTITY_KV_NAMES: [&[u8]; 6] = [b"email", b"upn", b"sub", b"uid", b"cn", b"user"];

fn starts_with_ascii_ci(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.get(..needle.len()).is_some_and(|prefix| prefix.eq_ignore_ascii_case(needle))
}

fn has_identity_scheme(s: &str) -> bool {
    let bytes = s.as_bytes();
    for i in 0..bytes.len() {
        let boundary = i == 0 || bytes.get(i - 1).is_some_and(|&prev| !prev.is_ascii_alphanumeric());
        if !boundary {
            continue;
        }
        let Some(tail) = bytes.get(i..) else {
            continue;
        };
        if IDENTITY_SCHEMES.iter().any(|scheme| starts_with_ascii_ci(tail, scheme)) {
            return true;
        }
    }
    false
}

fn has_url_userinfo(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut pos = 0usize;
    while let Some(rel) = s.get(pos..).and_then(|tail| tail.find("//")) {
        let idx = pos.saturating_add(rel);
        let auth_start = idx.saturating_add(2);
        let is_scheme = idx > 0 && bytes.get(idx - 1) == Some(&b':');
        let is_scheme_relative = idx == 0
            || bytes.get(idx - 1).is_some_and(|&prev| !prev.is_ascii_alphanumeric() && prev != b'/' && prev != b':');
        if !is_scheme && !is_scheme_relative {
            pos = auth_start;
            continue;
        }
        let mut auth_end = auth_start;
        while let Some(&b) = bytes.get(auth_end) {
            if matches!(b, b'/' | b'?' | b'#' | b' ' | b'\t' | b'\r' | b'\n' | b')' | b'>' | b'"' | b'\'' | b',' | b';')
            {
                break;
            }
            auth_end = auth_end.saturating_add(1);
        }
        if let Some(auth) = bytes.get(auth_start..auth_end) {
            if let (Some(first_user), Some(last_host)) = (
                auth.iter().position(|&b| b != b'@'),
                auth.iter().rposition(|b| b.is_ascii_alphanumeric() || *b == b'['),
            ) {
                if first_user < last_host
                    && auth.get(first_user.saturating_add(1)..last_host).is_some_and(|mid| mid.contains(&b'@'))
                {
                    return true;
                }
            }
        }
        pos = auth_end;
    }
    false
}

fn is_email_local_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(
            c,
            '!' | '#'
                | '$'
                | '%'
                | '&'
                | '\''
                | '*'
                | '+'
                | '-'
                | '.'
                | '/'
                | '='
                | '?'
                | '^'
                | '_'
                | '`'
                | '{'
                | '|'
                | '}'
                | '~'
        )
        || (!c.is_ascii() && c.is_alphanumeric())
}

fn is_domain_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '-') || (!c.is_ascii() && c.is_alphanumeric())
}

fn count_preceding_backslashes(bytes: &[u8], idx: usize) -> usize {
    let mut n = 0usize;
    let mut j = idx;
    while j > 0 {
        j -= 1;
        if bytes.get(j) == Some(&b'\\') {
            n = n.saturating_add(1);
        } else {
            break;
        }
    }
    n
}

fn has_quoted_email_local(before: &str) -> bool {
    let bytes = before.as_bytes();
    let Some(close_idx) = bytes.len().checked_sub(1) else {
        return false;
    };
    if bytes.get(close_idx) != Some(&b'"') {
        return false;
    }
    if count_preceding_backslashes(bytes, close_idx) % 2 != 0 {
        return false;
    }
    let mut i = close_idx;
    while i > 0 {
        i -= 1;
        match bytes.get(i) {
            Some(&b'\r' | &b'\n') => return false,
            Some(&b'"') if count_preceding_backslashes(bytes, i) % 2 == 0 => {
                // Both `i` and `close_idx` point to ASCII `'"'` bytes, so `i + 1..close_idx`
                // is guaranteed to lie on valid UTF-8 char boundaries.
                let Some(inner) = before.get(i.saturating_add(1)..close_idx) else {
                    return false;
                };
                return inner.chars().any(char::is_alphanumeric);
            }
            _ => {}
        }
    }
    false
}

fn is_ip_literal_domain(after: &str) -> bool {
    let bytes = after.as_bytes();
    if bytes.first() != Some(&b'[') {
        return false;
    }
    let mut end = 1usize;
    while let Some(&b) = bytes.get(end) {
        if b == b']' {
            let Some(inner) = after.get(1..end) else {
                return false;
            };
            if inner.is_empty() || inner.len() > 64 {
                return false;
            }
            if inner.parse::<Ipv4Addr>().is_ok() || inner.parse::<Ipv6Addr>().is_ok() {
                return true;
            }
            if inner.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("ipv6:")) {
                if let Some(addr) = inner.get(5..) {
                    return addr.parse::<Ipv6Addr>().is_ok();
                }
            }
            return false;
        }
        if !(b.is_ascii_alphanumeric() || matches!(b, b'.' | b':' | b'-')) {
            return false;
        }
        end = end.saturating_add(1);
        if end > 65 {
            return false;
        }
    }
    false
}

fn has_dotted_email_domain(after: &str) -> bool {
    let dend = after.char_indices().find(|&(_, c)| !is_domain_char(c)).map_or(after.len(), |(idx, _)| idx);
    let Some(domain_raw) = after.get(..dend) else {
        return false;
    };
    let domain = domain_raw.trim_end_matches('.');
    if !domain.contains('.') {
        return false;
    }
    let mut last_label = "";
    let mut count = 0usize;
    for label in domain.split('.') {
        count = count.saturating_add(1);
        if label.is_empty() || label.starts_with('-') || label.ends_with('-') {
            return false;
        }
        last_label = label;
    }
    if count < 2 {
        return false;
    }
    let min_alpha_len = if count >= 3 { 1 } else { 2 };
    let is_alpha_tld = last_label.chars().count() >= min_alpha_len && last_label.chars().all(char::is_alphabetic);
    let is_punycode_tld = last_label.len() >= 4
        && last_label.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("xn--"))
        && last_label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    is_alpha_tld || is_punycode_tld
}

fn has_email_address(s: &str) -> bool {
    for (at, ch) in s.char_indices() {
        if ch != '@' {
            continue;
        }
        let Some(before) = s.get(..at) else {
            continue;
        };
        let Some(after) = s.get(at.saturating_add(1)..) else {
            continue;
        };
        let local_ok = if before.ends_with('"') {
            has_quoted_email_local(before)
        } else {
            let lstart = before
                .char_indices()
                .rev()
                .take_while(|&(_, c)| is_email_local_char(c))
                .last()
                .map_or(at, |(idx, _)| idx);
            before.get(lstart..).is_some_and(|local| !local.is_empty() && local.chars().any(char::is_alphanumeric))
        };
        if !local_ok {
            continue;
        }
        if is_ip_literal_domain(after) || has_dotted_email_domain(after) {
            return true;
        }
    }
    false
}

fn is_kv_value_delimiter(b: u8) -> bool {
    matches!(
        b,
        b' ' | b'\t' | b'\r' | b'\n' | b',' | b';' | b'&' | b'?' | b'/' | b'|' | b')' | b']' | b'}' | b'"' | b'\''
    )
}

// The payload may contain numeric assignments such as sub=1, cn=0.5 or user=0.001mm.
// Keep those distinct from text claims such as user=alice. Header text has no such exemption.
fn numeric_key(key: &[u8]) -> bool {
    matches!(key, b"sub" | b"cn" | b"user")
}

fn numeric_assignment(key: &[u8], token: &str) -> bool {
    if !numeric_key(key) {
        return false;
    }
    let number = ["mm", "µm", "nm", "m", "rad", "deg", "K", "Pa", "s"]
        .iter()
        .find_map(|suffix| token.strip_suffix(*suffix))
        .unwrap_or(token);
    number.parse::<f64>().is_ok_and(f64::is_finite)
}

fn payload_assignment(key: &[u8], value: &[u8]) -> bool {
    let Some(bytes) = value.split(|&b| is_kv_value_delimiter(b)).next() else {
        return false;
    };
    std::str::from_utf8(bytes).is_ok_and(|token| numeric_assignment(key, token) || Pseudonym::parse(token).is_ok())
}

fn has_identity_kv_claim(s: &str, payload: bool) -> bool {
    let bytes = s.as_bytes();
    for i in 0..bytes.len() {
        let boundary = i == 0 || bytes.get(i - 1).is_some_and(|&prev| !prev.is_ascii_alphanumeric());
        if !boundary {
            continue;
        }
        let Some(tail) = bytes.get(i..) else {
            continue;
        };
        for key in IDENTITY_KV_NAMES {
            if !starts_with_ascii_ci(tail, key) {
                continue;
            }
            let mut k = key.len();
            while matches!(tail.get(k), Some(b' ' | b'\t')) {
                k = k.saturating_add(1);
            }
            if tail.get(k) != Some(&b'=') {
                continue;
            }
            k = k.saturating_add(1);
            while matches!(tail.get(k), Some(b' ' | b'\t')) {
                k = k.saturating_add(1);
            }
            if let Some(&next) = tail.get(k) {
                if payload && tail.get(k..).is_some_and(|v| payload_assignment(key, v)) {
                    continue;
                }
                if !is_kv_value_delimiter(next) {
                    return true;
                }
                if matches!(next, b'"' | b'\'') {
                    if let Some(&quoted_first) = tail.get(k.saturating_add(1)) {
                        if !is_kv_value_delimiter(quoted_first) {
                            return true;
                        }
                    }
                }
            }
        }
    }
    false
}

/// Rejects any string appearing to contain a raw external identity
/// (`REQ-CORE.JRN.STREAM.LEDGER-006`, `AC-4`).
pub(crate) fn reject_raw_identity(at: &str, value: &str) -> Result<(), LedgerError> {
    check_identity_markers(at, value, false)
}

fn check_identity_markers(at: &str, value: &str, payload: bool) -> Result<(), LedgerError> {
    let why = if has_identity_scheme(value) {
        Some("identity URI scheme")
    } else if has_url_userinfo(value) {
        Some("URL userinfo")
    } else if has_email_address(value) {
        Some("e-mail address")
    } else if has_identity_kv_claim(value, payload) {
        Some("identity claim")
    } else {
        None
    };
    if let Some(kind) = why {
        return Err(err(at, &format!("must not contain a raw external identity ({kind})")));
    }
    Ok(())
}

/// Checks iteratively (without recursion) that `value` has container nesting depth at most
/// `max_depth` (0 for scalars, 1 for `[]`/`{}`, `d` for `d` nested arrays/objects).
#[cfg(feature = "store")]
pub(crate) fn value_depth_within(value: &CValue, max_depth: usize) -> bool {
    let mut stack: Vec<(usize, &CValue)> = Vec::new();
    stack.push((0, value));
    while let Some((depth, cur)) = stack.pop() {
        match cur {
            CValue::Arr(items) => {
                let Some(next_depth) = depth.checked_add(1) else {
                    return false;
                };
                if next_depth > max_depth {
                    return false;
                }
                for item in items.iter().rev() {
                    stack.push((next_depth, item));
                }
            }
            CValue::Obj(map) => {
                let Some(next_depth) = depth.checked_add(1) else {
                    return false;
                };
                if next_depth > max_depth {
                    return false;
                }
                for item in map.values().rev() {
                    stack.push((next_depth, item));
                }
            }
            CValue::Null
            | CValue::Bool(_)
            | CValue::Str(_)
            | CValue::I64(_)
            | CValue::U64(_)
            | CValue::F64Bits(_)
            | CValue::Num(_) => {}
        }
    }
    true
}

/// Validates a detachable `args` or `result` JSON value in one stack-safe iterative pass:
///
/// - container nesting depth is strictly at most [`MAX_LEDGER_VALUE_DEPTH`] (`127`, so the
///   wrapped `LedgerPayload` object stays within `fid_canon::MAX_DEPTH` = `128`),
/// - every floating-point number is finite (rejecting `NaN` / infinity with
///   [`LedgerError::NonFiniteNumber`]), and
/// - every string leaf and object key is free of high-precision raw external identity markers
///   (e-mail addresses, identity URI schemes, URL userinfo and identity claims, REQ-006).
pub fn validate_ledger_payload_value(field: &str, value: &CValue) -> Result<(), LedgerError> {
    let mut stack: Vec<(usize, &CValue)> = Vec::new();
    stack.push((0, value));
    while let Some((depth, cur)) = stack.pop() {
        match cur {
            CValue::Null | CValue::Bool(_) | CValue::I64(_) | CValue::U64(_) => {}
            CValue::Num(f) | CValue::F64Bits(f) => {
                if !f.is_finite() {
                    return Err(LedgerError::NonFiniteNumber);
                }
            }
            CValue::Str(s) => {
                check_identity_markers(field, s, true)?;
            }
            CValue::Arr(items) => {
                let Some(next_depth) = depth.checked_add(1) else {
                    return Err(err(field, &format!("nesting depth exceeds limit of {MAX_LEDGER_VALUE_DEPTH}")));
                };
                if next_depth > MAX_LEDGER_VALUE_DEPTH {
                    return Err(err(field, &format!("nesting depth exceeds limit of {MAX_LEDGER_VALUE_DEPTH}")));
                }
                for item in items.iter().rev() {
                    stack.push((next_depth, item));
                }
            }
            CValue::Obj(map) => {
                let Some(next_depth) = depth.checked_add(1) else {
                    return Err(err(field, &format!("nesting depth exceeds limit of {MAX_LEDGER_VALUE_DEPTH}")));
                };
                if next_depth > MAX_LEDGER_VALUE_DEPTH {
                    return Err(err(field, &format!("nesting depth exceeds limit of {MAX_LEDGER_VALUE_DEPTH}")));
                }
                for (k, v) in map.iter().rev() {
                    check_identity_markers(field, k, true)?;
                    let claim = IDENTITY_KV_NAMES.into_iter().find(|key| k.as_bytes().eq_ignore_ascii_case(key));
                    if let Some(key) = claim {
                        // Only a scalar can stand for one identity. A nested value must
                        // not discard the context of its enclosing identity field.
                        let valid = match v {
                            CValue::Null => true,
                            CValue::Str(s) => s.is_empty() || numeric_assignment(key, s) || Pseudonym::parse(s).is_ok(),
                            CValue::Num(_) | CValue::I64(_) | CValue::U64(_) => numeric_key(key),
                            CValue::F64Bits(_) | CValue::Bool(_) | CValue::Arr(_) | CValue::Obj(_) => false,
                        };
                        if !valid {
                            return Err(err(field, "raw external identity claim"));
                        }
                    }
                    stack.push((next_depth, v));
                }
            }
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ shared field validators

pub(crate) fn err(at: &str, msg: &str) -> LedgerError {
    LedgerError::Schema(format!("{at}: {msg}"))
}

pub(crate) fn reject_forbidden_chars(at: &str, value: &str) -> Result<(), LedgerError> {
    if let Some(bad) = value.chars().find(|&c| is_forbidden_char(c)) {
        return Err(err(at, &format!("contains forbidden control or display character U+{:04X}", u32::from(bad))));
    }
    Ok(())
}

pub(crate) fn validate_client_field(at: &str, value: &str) -> Result<(), LedgerError> {
    if value.len() > MAX_CLIENT_FIELD_BYTES {
        return Err(err(at, &format!("{} UTF-8 bytes exceeds limit of {MAX_CLIENT_FIELD_BYTES} bytes", value.len())));
    }
    reject_forbidden_chars(at, value)?;
    reject_raw_identity(at, value)?;
    Ok(())
}

pub(crate) fn validate_bounded_text(at: &str, value: &str, max_bytes: usize) -> Result<(), LedgerError> {
    if value.is_empty() {
        return Err(err(at, "must not be empty"));
    }
    if value.len() > max_bytes {
        return Err(err(at, &format!("{} UTF-8 bytes exceeds limit of {max_bytes} bytes", value.len())));
    }
    reject_forbidden_chars(at, value)?;
    reject_raw_identity(at, value)?;
    Ok(())
}

/// Validates detachable `reason` text: non-empty, at most [`MAX_REASON_BYTES`] UTF-8 bytes,
/// free of forbidden control/bidi characters, and free of raw external identities.
pub fn validate_reason_text(value: &str) -> Result<(), LedgerError> {
    validate_bounded_text("ledger.reason", value, MAX_REASON_BYTES)
}

pub(crate) fn is_branch(s: &str) -> bool {
    if s.is_empty() || s.len() > MAX_BRANCH_BYTES {
        return false;
    }
    let mut b = s.bytes();
    matches!(b.next(), Some(c) if c.is_ascii_alphanumeric())
        && b.all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'/' | b'-'))
}

pub(crate) fn validate_branch(at: &str, value: &str) -> Result<(), LedgerError> {
    if !is_branch(value) {
        return Err(err(at, "expected a branch name of at most 256 bytes"));
    }
    reject_raw_identity(at, value)?;
    Ok(())
}

pub(crate) fn is_utc(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() < 20 || b.last() != Some(&b'Z') {
        return false;
    }
    for (i, c) in b"dddd-dd-ddTdd:dd:dd".iter().enumerate() {
        let Some(&got) = b.get(i) else {
            return false;
        };
        let ok = if *c == b'd' { got.is_ascii_digit() } else { got == *c };
        if !ok {
            return false;
        }
    }
    let Some(frac) = b.get(19..b.len().saturating_sub(1)) else {
        return false;
    };
    frac.is_empty()
        || (frac.first() == Some(&b'.')
            && (2..=10).contains(&frac.len())
            && frac.get(1..).is_some_and(|digits| digits.iter().all(u8::is_ascii_digit)))
}

pub(crate) fn validate_utc(at: &str, value: &str) -> Result<(), LedgerError> {
    if !is_utc(value) {
        return Err(err(at, "expected an RFC 3339 UTC instant ending in Z"));
    }
    Ok(())
}

pub(crate) fn is_tool(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_TOOL_BYTES
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

pub(crate) fn validate_tool(at: &str, value: &str) -> Result<(), LedgerError> {
    if !is_tool(value) {
        return Err(err(at, "expected a lowercase tool name [a-z0-9_]{1,64}"));
    }
    reject_raw_identity(at, value)?;
    Ok(())
}

pub(crate) fn is_command_ref(s: &str) -> bool {
    if s.len() > MAX_COMMAND_REF_BYTES || !CommandId::is_valid(s) {
        return false;
    }
    // The ledger's wire schema additionally forbids leading zeroes in multi-digit majors.
    s.split_once('@').is_some_and(|(_, major)| major == "0" || !major.starts_with('0'))
}

pub(crate) fn validate_command_ref(at: &str, value: &str) -> Result<(), LedgerError> {
    if !is_command_ref(value) {
        return Err(err(at, "expected a registry command ID name@major of at most 200 bytes"));
    }
    reject_raw_identity(at, value)?;
    Ok(())
}

pub(crate) fn is_trace_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_TRACE_ID_BYTES
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
}

pub(crate) fn validate_trace_id(at: &str, value: &str) -> Result<(), LedgerError> {
    if !is_trace_id(value) {
        return Err(err(at, "expected a trace ID matching [A-Za-z0-9._:-]{1,128}"));
    }
    reject_raw_identity(at, value)?;
    Ok(())
}

// ------------------------------------------------------------------ JSON helpers

fn obj<'a>(v: &'a CValue, at: &str) -> Result<&'a Obj, LedgerError> {
    match v {
        CValue::Obj(o) => Ok(o),
        _ => Err(err(at, "expected an object")),
    }
}

fn fields(o: &Obj, at: &str, required: &[&str], optional: &[&str]) -> Result<(), LedgerError> {
    for r in required {
        if !o.contains_key(*r) {
            return Err(err(at, &format!("missing field {r}")));
        }
    }
    for k in o.keys() {
        if !required.contains(&k.as_str()) && !optional.contains(&k.as_str()) {
            return Err(err(at, "unknown field"));
        }
    }
    Ok(())
}

fn shaped(o: &Obj, at: &str, shape: &ObjectShape) -> Result<(), LedgerError> {
    fields(o, at, shape.required, shape.optional)
}

fn get<'a>(o: &'a Obj, k: &str, at: &str) -> Result<&'a CValue, LedgerError> {
    o.get(k).ok_or_else(|| err(at, &format!("missing field {k}")))
}

fn as_str<'a>(v: &'a CValue, at: &str) -> Result<&'a str, LedgerError> {
    match v {
        CValue::Str(s) => Ok(s),
        _ => Err(err(at, "expected a string")),
    }
}

fn string<'a>(o: &'a Obj, k: &str, at: &str) -> Result<&'a str, LedgerError> {
    as_str(get(o, k, at)?, &format!("{at}.{k}"))
}

fn digest_value(v: &CValue, at: &str) -> Result<Digest, LedgerError> {
    parse_digest(as_str(v, at)?).ok_or_else(|| err(at, "expected sha256: and 64 lowercase hex digits"))
}

fn digest(o: &Obj, k: &str, at: &str) -> Result<Digest, LedgerError> {
    digest_value(get(o, k, at)?, &format!("{at}.{k}"))
}

fn opt_digest(o: &Obj, k: &str, at: &str) -> Result<Option<Digest>, LedgerError> {
    match o.get(k) {
        Some(v) => digest_value(v, &format!("{at}.{k}")).map(Some),
        None => Ok(None),
    }
}

fn non_zero_digest_or_null(o: &Obj, k: &str, at: &str) -> Result<Option<Digest>, LedgerError> {
    let here = format!("{at}.{k}");
    match get(o, k, at)? {
        CValue::Null => Ok(None),
        v => {
            let d = digest_value(v, &here)?;
            if d == TOMBSTONE {
                return Err(err(&here, "use null, not the zero digest"));
            }
            Ok(Some(d))
        }
    }
}

fn opt_non_zero_digest(o: &Obj, k: &str, at: &str) -> Result<Option<Digest>, LedgerError> {
    let here = format!("{at}.{k}");
    match o.get(k) {
        None => Ok(None),
        Some(v) => {
            let d = digest_value(v, &here)?;
            if d == TOMBSTONE {
                return Err(err(&here, "must not be the zero digest"));
            }
            Ok(Some(d))
        }
    }
}

fn u64_field(o: &Obj, k: &str, at: &str) -> Result<u64, LedgerError> {
    let here = format!("{at}.{k}");
    match get(o, k, at)? {
        CValue::U64(n) => Ok(*n),
        CValue::Str(s) => {
            let canonical = !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) && (s == "0" || !s.starts_with('0'));
            match s.parse::<u64>() {
                Ok(n) if canonical => Ok(n),
                _ => Err(err(&here, "expected a decimal string of a 64-bit unsigned integer")),
            }
        }
        _ => Err(err(&here, "expected a decimal string")),
    }
}

fn seq_field(o: &Obj, at: &str) -> Result<u64, LedgerError> {
    match u64_field(o, "seq", at)? {
        0 => Err(err(&format!("{at}.seq"), "sequences start at 1")),
        n => Ok(n),
    }
}

fn parse_time(o: &Obj, at: &str) -> Result<EntryTime, LedgerError> {
    let here = format!("{at}.time");
    let t = obj(get(o, "time", at)?, &here)?;
    shaped(t, &here, &LEDGER_TIME_SHAPE)?;
    let utc = string(t, "utc", &here)?;
    validate_utc(&format!("{here}.utc"), utc)?;
    let mono_ns = u64_field(t, "mono_ns", &here)?;
    let sync = string(t, "sync", &here)?;
    validate_bounded_text(&format!("{here}.sync"), sync, MAX_TEXT_BYTES)?;
    Ok(EntryTime { utc: utc.to_string(), mono_ns, sync: sync.to_string() })
}

fn parse_manifests(o: &Obj, at: &str) -> Result<Manifests, LedgerError> {
    let here = format!("{at}.manifests");
    let m = obj(get(o, "manifests", at)?, &here)?;
    shaped(m, &here, &LEDGER_MANIFESTS_SHAPE)?;
    Ok(Manifests { registry: digest(m, "registry", &here)?, kernel: digest(m, "kernel", &here)? })
}

fn parse_client(o: &Obj, at: &str) -> Result<Untrusted<SelfAsserted>, LedgerError> {
    let here = format!("{at}.client");
    let c = obj(get(o, "client", at)?, &here)?;
    shaped(c, &here, &LEDGER_CLIENT_SHAPE)?;
    let read = |key: &str| -> Result<Option<String>, LedgerError> {
        let Some(value) = c.get(key) else { return Ok(None) };
        let path = format!("{here}.{key}");
        let text = as_str(value, &path)?;
        validate_client_field(&path, text)?;
        Ok(Some(text.to_string()))
    };
    Ok(Untrusted::new(SelfAsserted {
        client_name: read("client_name")?,
        client_version: read("client_version")?,
        model_name: read("model_name")?,
    }))
}

fn parse_egress(o: &Obj, at: &str) -> Result<Option<EgressRecord>, LedgerError> {
    let Some(raw) = o.get("egress") else {
        return Ok(None);
    };
    let here = format!("{at}.egress");
    let e = obj(raw, &here)?;
    shaped(e, &here, &LEDGER_EGRESS_SHAPE)?;
    let artifact = digest(e, "artifact", &here)?;
    let dest = string(e, "destination", &here)?;
    validate_bounded_text(&format!("{here}.destination"), dest, MAX_DESTINATION_BYTES)?;
    Ok(Some(EgressRecord { artifact, destination: dest.to_string() }))
}

fn parse_principal_kind(s: &str, at: &str) -> Result<PrincipalKind, LedgerError> {
    PrincipalKind::parse(s).map_err(|_| err(at, "unknown principal kind"))
}

fn parse_ai_assistance(s: &str, at: &str) -> Result<AiAssistance, LedgerError> {
    AiAssistance::parse(s).map_err(|_| err(at, "unknown ai_assistance"))
}

// ------------------------------------------------------------------ ledger entry validation

/// Validates a JSON value against every rule of `schema/access-ledger-entry.schema.json`
/// plus UTF-8 byte caps, forbidden-character rejection, and raw external identity rejection
/// (`REQ-CORE.JRN.STREAM.LEDGER-001..-003, -006`).
pub fn validate_ledger_entry_value(v: &CValue) -> Result<(), LedgerError> {
    let at = "ledger";
    let o = obj(v, at)?;
    shaped(o, at, &LEDGER_ENTRY_SHAPE)?;
    match get(o, "schema_version", at)? {
        CValue::Num(n) if *n == f64::from(LEDGER_SCHEMA_VERSION) => {}
        _ => return Err(err("ledger.schema_version", "must be 1")),
    }
    if string(o, "kind", at)? != ACCESS_LEDGER_KIND {
        return Err(err("ledger.kind", "must be \"access_ledger\""));
    }
    if string(o, "stream", at)? != ACCESS_LEDGER_STREAM {
        return Err(err("ledger.stream", "must be \"access_ledger\""));
    }
    seq_field(o, at)?;
    digest(o, "prev", at)?;
    validate_branch("ledger.branch", string(o, "branch", at)?)?;
    non_zero_digest_or_null(o, "logical_parent", at)?;
    parse_time(o, at)?;

    let pat = "ledger.principal";
    let p = obj(get(o, "principal", at)?, pat)?;
    shaped(p, pat, &LEDGER_PRINCIPAL_SHAPE)?;
    parse_principal_kind(string(p, "kind", pat)?, "ledger.principal.kind")?;
    digest(p, "commit", pat)?;
    opt_digest(p, "on_behalf_of_commit", pat)?;

    parse_ai_assistance(string(o, "ai_assistance", at)?, "ledger.ai_assistance")?;
    parse_manifests(o, at)?;
    opt_digest(o, "reason_commit", at)?;
    if let Some(v) = o.get("human_assertion") {
        let s = as_str(v, "ledger.human_assertion")?;
        validate_bounded_text("ledger.human_assertion", s, MAX_TEXT_BYTES)?;
    }
    Pseudonym::parse(string(o, "principal_pseudonym", at)?)
        .map_err(|_| err("ledger.principal_pseudonym", "expected hmac-sha256: and 64 lowercase hex digits"))?;
    parse_client(o, at)?;
    validate_tool("ledger.tool", string(o, "tool", at)?)?;
    validate_command_ref("ledger.inner_command", string(o, "inner_command", at)?)?;
    digest(o, "args_commit", at)?;
    digest(o, "result_commit", at)?;
    LedgerDecision::parse(string(o, "decision", at)?)?;
    if let Some(v) = o.get("consent_ref") {
        let s = as_str(v, "ledger.consent_ref")?;
        validate_bounded_text("ledger.consent_ref", s, MAX_REF_BYTES)?;
    }
    if let Some(v) = o.get("approval_ref") {
        let s = as_str(v, "ledger.approval_ref")?;
        validate_bounded_text("ledger.approval_ref", s, MAX_REF_BYTES)?;
    }
    parse_egress(o, at)?;
    validate_trace_id("ledger.trace_id", string(o, "trace_id", at)?)?;
    opt_non_zero_digest(o, "linked_entry", at)?;
    digest(o, "hash", at)?;
    Ok(())
}

/// Validates an Access Ledger entry header and checks that `hash` equals SHA-256 of the
/// RFC 8785 canonical JSON object with `hash` omitted. Returns the verified hash.
pub fn verify_ledger_entry_value(v: &CValue) -> Result<Digest, LedgerError> {
    validate_ledger_entry_value(v)?;
    let mut o = obj(v, "ledger")?.clone();
    let recorded = match o.remove("hash") {
        Some(h) => digest_value(&h, "ledger.hash")?,
        None => return Err(err("ledger", "missing field hash")),
    };
    if digest_bytes(&to_canonical_bytes(&CValue::Obj(o))?) == recorded {
        Ok(recorded)
    } else {
        Err(LedgerError::HashMismatch)
    }
}

/// Parses and verifies a [`LedgerEntry`] from JSON, confirming canonical round-trip fidelity.
pub(super) fn ledger_entry_from_value(v: &CValue) -> Result<LedgerEntry, LedgerError> {
    let hash = verify_ledger_entry_value(v)?;
    let at = "ledger";
    let o = obj(v, at)?;
    let pat = "ledger.principal";
    let p = obj(get(o, "principal", at)?, pat)?;
    let principal = PrincipalCommit {
        kind: parse_principal_kind(string(p, "kind", pat)?, "ledger.principal.kind")?,
        commit: digest(p, "commit", pat)?,
        on_behalf_of_commit: opt_digest(p, "on_behalf_of_commit", pat)?,
    };
    let human_assertion =
        o.get("human_assertion").map(|v| as_str(v, "ledger.human_assertion").map(str::to_string)).transpose()?;
    let consent_ref = o.get("consent_ref").map(|v| as_str(v, "ledger.consent_ref").map(str::to_string)).transpose()?;
    let approval_ref =
        o.get("approval_ref").map(|v| as_str(v, "ledger.approval_ref").map(str::to_string)).transpose()?;

    let entry = LedgerEntry {
        stream: string(o, "stream", at)?.to_string(),
        seq: seq_field(o, at)?,
        prev: digest(o, "prev", at)?,
        branch: string(o, "branch", at)?.to_string(),
        logical_parent: non_zero_digest_or_null(o, "logical_parent", at)?,
        time: parse_time(o, at)?,
        principal,
        ai_assistance: parse_ai_assistance(string(o, "ai_assistance", at)?, "ledger.ai_assistance")?,
        manifests: parse_manifests(o, at)?,
        reason_commit: opt_digest(o, "reason_commit", at)?,
        human_assertion,
        principal_pseudonym: Pseudonym::parse(string(o, "principal_pseudonym", at)?)?,
        client: parse_client(o, at)?,
        tool: string(o, "tool", at)?.to_string(),
        inner_command: string(o, "inner_command", at)?.to_string(),
        args_commit: digest(o, "args_commit", at)?,
        result_commit: digest(o, "result_commit", at)?,
        decision: LedgerDecision::parse(string(o, "decision", at)?)?,
        consent_ref,
        approval_ref,
        egress: parse_egress(o, at)?,
        trace_id: string(o, "trace_id", at)?.to_string(),
        linked_entry: opt_non_zero_digest(o, "linked_entry", at)?,
        hash,
    };
    if to_canonical_bytes(&entry.to_value())? != to_canonical_bytes(v)? {
        return Err(err(at, "the ledger entry does not read back to the same bytes"));
    }
    Ok(entry)
}

/// Parses a [`LedgerDraft`] from JSON, enforcing pseudonym format, untrusted client byte caps,
/// and raw external identity rejection (`REQ-CORE.JRN.STREAM.LEDGER-002, -003, -006`).
pub(super) fn ledger_draft_from_value(v: &CValue) -> Result<LedgerDraft, LedgerError> {
    let at = "ledger_draft";
    let o = obj(v, at)?;
    let required = [
        "branch",
        "logical_parent",
        "time",
        "principal_kind",
        "principal_pseudonym",
        "ai_assistance",
        "manifests",
        "client",
        "tool",
        "inner_command",
        "args",
        "result",
        "decision",
        "trace_id",
    ];
    let optional = [
        "stream",
        "on_behalf_of_pseudonym",
        "reason",
        "human_assertion",
        "consent_ref",
        "approval_ref",
        "egress",
        "linked_entry",
    ];
    fields(o, at, &required, &optional)?;

    if let Some(sv) = o.get("stream") {
        let s = as_str(sv, "ledger_draft.stream")?;
        if s != ACCESS_LEDGER_STREAM {
            return Err(err("ledger_draft.stream", "must be \"access_ledger\""));
        }
    }
    let branch = string(o, "branch", at)?;
    validate_branch("ledger_draft.branch", branch)?;
    let logical_parent = non_zero_digest_or_null(o, "logical_parent", at)?;
    let time = parse_time(o, at)?;
    let principal_kind = parse_principal_kind(string(o, "principal_kind", at)?, "ledger_draft.principal_kind")?;
    let principal_pseudonym = Pseudonym::parse(string(o, "principal_pseudonym", at)?)
        .map_err(|_| err("ledger_draft.principal_pseudonym", "expected hmac-sha256: and 64 lowercase hex digits"))?;
    let on_behalf_of_pseudonym = match o.get("on_behalf_of_pseudonym") {
        None => None,
        Some(v) => Some(Pseudonym::parse(as_str(v, "ledger_draft.on_behalf_of_pseudonym")?).map_err(|_| {
            err("ledger_draft.on_behalf_of_pseudonym", "expected hmac-sha256: and 64 lowercase hex digits")
        })?),
    };
    let ai_assistance = parse_ai_assistance(string(o, "ai_assistance", at)?, "ledger_draft.ai_assistance")?;
    let manifests = parse_manifests(o, at)?;
    let reason = match o.get("reason") {
        None => None,
        Some(v) => {
            let s = as_str(v, "ledger_draft.reason")?;
            validate_bounded_text("ledger_draft.reason", s, MAX_REASON_BYTES)?;
            Some(s.to_string())
        }
    };
    let human_assertion = match o.get("human_assertion") {
        None => None,
        Some(v) => {
            let s = as_str(v, "ledger_draft.human_assertion")?;
            validate_bounded_text("ledger_draft.human_assertion", s, MAX_TEXT_BYTES)?;
            Some(s.to_string())
        }
    };
    let client = parse_client(o, at)?;
    let tool = string(o, "tool", at)?;
    validate_tool("ledger_draft.tool", tool)?;
    let inner_command = string(o, "inner_command", at)?;
    validate_command_ref("ledger_draft.inner_command", inner_command)?;
    let args_ref = get(o, "args", at)?;
    validate_ledger_payload_value("ledger_draft.args", args_ref)?;
    let result_ref = get(o, "result", at)?;
    validate_ledger_payload_value("ledger_draft.result", result_ref)?;
    let args = args_ref.clone();
    let result = result_ref.clone();
    let decision = LedgerDecision::parse(string(o, "decision", at)?)?;
    let consent_ref = match o.get("consent_ref") {
        None => None,
        Some(v) => {
            let s = as_str(v, "ledger_draft.consent_ref")?;
            validate_bounded_text("ledger_draft.consent_ref", s, MAX_REF_BYTES)?;
            Some(s.to_string())
        }
    };
    let approval_ref = match o.get("approval_ref") {
        None => None,
        Some(v) => {
            let s = as_str(v, "ledger_draft.approval_ref")?;
            validate_bounded_text("ledger_draft.approval_ref", s, MAX_REF_BYTES)?;
            Some(s.to_string())
        }
    };
    let egress = parse_egress(o, at)?;
    let trace_id = string(o, "trace_id", at)?;
    validate_trace_id("ledger_draft.trace_id", trace_id)?;
    let linked_entry = opt_non_zero_digest(o, "linked_entry", at)?;

    Ok(LedgerDraft {
        branch: branch.to_string(),
        logical_parent,
        time,
        principal_kind,
        principal_pseudonym,
        on_behalf_of_pseudonym,
        ai_assistance,
        manifests,
        reason,
        human_assertion,
        client,
        tool: tool.to_string(),
        inner_command: inner_command.to_string(),
        args,
        result,
        decision,
        consent_ref,
        approval_ref,
        egress,
        trace_id: trace_id.to_string(),
        linked_entry,
    })
}
