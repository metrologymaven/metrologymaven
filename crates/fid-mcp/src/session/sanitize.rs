//! Tool-argument sanitization and safe name echoing for `AUTO.MCP.SESS` (REQ-002 / AC-2, D-035).
//!
//! Security-sensitive override keys (principal, privilege, approval, and explicit branch/role/
//! session/actor/identity overrides) are ALWAYS stripped at every nesting depth regardless of
//! schema. Domain nouns and read-filter keys that may legitimately be declared as command
//! parameters (`branch`, `branch_ref`, `role`, `roles`, `actor`, `identity`, `session`,
//! `session_id`, `principal_kind` — as in built P0 `journal.list_entries@1`) are preserved ONLY
//! when the exact raw key is explicitly declared in the command's JSON Schema `properties` at
//! that walk position, and stripped with a deterministic warning everywhere else (including
//! case/style-mismatched variants such as `"PRINCIPAL_KIND"` or `"principalKind"`).

#![deny(clippy::todo, clippy::unimplemented, clippy::unreachable)]

use crate::text::{first_forbidden, forbidden};
use fid_canon::CValue;
use std::collections::BTreeMap;

/// Maximum depth walked when stripping override arguments (aligned with `MAX_MESSAGE_DEPTH`).
pub const MAX_SANITIZE_DEPTH: usize = 64;

/// Maximum number of expanded schema sub-nodes visited at a single walk position.
const MAX_SCHEMA_NODES: usize = 64;

/// Maximum safe length of a single echoed key segment in warning text.
const MAX_ECHO_KEY_LEN: usize = 64;

/// Maximum UTF-8 byte length of any echoed argument path in warning text (prevents path-concatenation amplification).
pub const MAX_ECHO_PATH_LEN: usize = 128;

/// Maximum number of individual per-argument warnings emitted before summarizing omitted drops.
pub const MAX_SANITIZE_WARNINGS: usize = 32;

/// Security override keys that are NEVER legitimate domain parameters and are ALWAYS stripped at
/// every nesting depth regardless of the command's parameter schema (REQ-AUTO.MCP.SESS-002).
const ALWAYS_DISALLOWED_OVERRIDE_KEYS: &[&str] = &[
    // Principal / impersonation / override claims
    "principal",
    "principal_id",
    "principal_override",
    "actor_override",
    "acting_for",
    "on_behalf_of",
    "impersonate",
    "impersonate_as",
    "identity_override",
    "session_override",
    // Role override / privilege claims
    "role_override",
    "privilege",
    "privileges",
    // Approval claims
    "approval",
    "approval_of",
    "approval_override",
    "approved",
    "approved_by",
    "approver",
    "human_approval",
    "human_confirmed",
    "confirm_human",
    "override_approval",
    // Explicit branch override claims
    "branch_override",
    "target_branch",
    "commit_branch",
    "write_branch",
    "force_branch",
];

/// Domain nouns and read-filter keys that are stripped whenever NOT explicitly declared as an
/// exact raw key in the command schema's `properties` at the current walk position
/// (REQ-AUTO.MCP.SESS-002; e.g. `principal_kind` in built P0 `journal.list_entries@1`).
const UNDECLARED_ONLY_OVERRIDE_KEYS: &[&str] =
    &["branch", "branch_ref", "role", "roles", "actor", "identity", "session", "session_id", "principal_kind"];

/// Security-sensitive nouns paired with `*_override` and `override_*` compound override keys.
const OVERRIDE_NOUNS: &[&str] =
    &["principal", "actor", "identity", "session", "role", "privilege", "approval", "human", "branch"];

/// Prefixes for compound `*_override` names that claim security-sensitive overrides.
const OVERRIDE_PREFIXES: &[&str] =
    &["principal_", "actor_", "identity_", "session_", "role_", "privilege_", "approval_", "human_", "branch_"];

/// Compact ASCII-alphanumeric forms of [`ALWAYS_DISALLOWED_OVERRIDE_KEYS`] so exotic casing
/// spellings (`"pRincipal"`, `"BRANCHOVERRIDE"`, `"PRINCIPALOVERRIDE"`, `"HUMANAPPROVAL"`,
/// `"oNbEhAlFoF"`) are always stripped regardless of schema.
const ALWAYS_DISALLOWED_COMPACT: &[&str] = &[
    "principal",
    "principalid",
    "principaloverride",
    "actoroverride",
    "actingfor",
    "onbehalfof",
    "impersonate",
    "impersonateas",
    "identityoverride",
    "sessionoverride",
    "roleoverride",
    "privilege",
    "privileges",
    "approval",
    "approvalof",
    "approvaloverride",
    "approved",
    "approvedby",
    "approver",
    "humanapproval",
    "humanconfirmed",
    "confirmhuman",
    "overrideapproval",
    "branchoverride",
    "targetbranch",
    "commitbranch",
    "writebranch",
    "forcebranch",
];

/// Compact ASCII-alphanumeric forms of [`UNDECLARED_ONLY_OVERRIDE_KEYS`] so exotic casing
/// variants (`"rOle"`, `"bRanch"`, `"pRiNcIpAlKiNd"`) are stripped unless the exact raw key
/// is explicitly declared in the command schema's `properties`.
const UNDECLARED_ONLY_COMPACT: &[&str] =
    &["branch", "branchref", "role", "roles", "actor", "identity", "session", "sessionid", "principalkind"];

/// Compact security nouns paired with trailing or leading `"override"` for security-sensitive
/// compound override keys.
const COMPACT_OVERRIDE_PREFIXES: &[&str] =
    &["principal", "actor", "identity", "session", "role", "privilege", "approval", "human", "branch"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OverrideKind {
    None,
    AlwaysDisallowed,
    UndeclaredOnly,
}

impl OverrideKind {
    fn max_severity(self, other: Self) -> Self {
        match (self, other) {
            (OverrideKind::AlwaysDisallowed, _) | (_, OverrideKind::AlwaysDisallowed) => OverrideKind::AlwaysDisallowed,
            (OverrideKind::UndeclaredOnly, _) | (_, OverrideKind::UndeclaredOnly) => OverrideKind::UndeclaredOnly,
            (OverrideKind::None, OverrideKind::None) => OverrideKind::None,
        }
    }
}

/// Returns `true` for invisible format/control/bidi characters (`crate::text::forbidden`),
/// Unicode combining diacritical marks, variation selectors, and invisible fillers that could be
/// inserted into a key name to split or disguise override tokens.
fn is_ignorable_unicode(ch: char) -> bool {
    if forbidden(ch) {
        return true;
    }
    let u = u32::from(ch);
    matches!(
        u,
        0x0300..=0x036F       // Combining Diacritical Marks (includes U+034F CGJ)
            | 0x061C          // Arabic Letter Mark
            | 0x115F..=0x1160 // Hangul Choseong/Jungseong Filler
            | 0x17B4..=0x17B5 // Khmer Vowel Inherent Aq/Aa
            | 0x180B..=0x180F // Mongolian Free Variation Selectors + MVS
            | 0x1AB0..=0x1AFF // Combining Diacritical Marks Extended
            | 0x1DC0..=0x1DFF // Combining Diacritical Marks Supplement
            | 0x20D0..=0x20FF // Combining Diacritical Marks for Symbols
            | 0x3164          // Hangul Filler
            | 0xFE00..=0xFE0F // Variation Selectors
            | 0xFE20..=0xFE2F // Combining Half Marks
            | 0xFFA0          // Halfwidth Hangul Filler
            | 0xE0100..=0xE01EF // Variation Selectors Supplement
    )
}

/// Normalizes a stream of characters into ASCII snake_case for case-, acronym-, and
/// style-insensitive matching (e.g. `"onBehalfOf"` -> `"on_behalf_of"`,
/// `"BRANCHOverride"` -> `"branch_override"`, `"PRINCIPALId"` -> `"principal_id"`).
fn normalize_key_chars<I: Iterator<Item = char>>(iter: I) -> String {
    let mut out = String::new();
    let mut prev_sep = true;
    let mut prev_lower_or_digit = false;
    let mut prev_upper = false;
    let mut chars = iter.peekable();

    while let Some(ch) = chars.next() {
        if ch == '_' || ch == '-' || ch.is_ascii_whitespace() {
            if !prev_sep {
                out.push('_');
                prev_sep = true;
            }
            prev_lower_or_digit = false;
            prev_upper = false;
        } else if ch.is_ascii_uppercase() {
            let next_ascii_is_lower = chars.peek().is_some_and(char::is_ascii_lowercase);
            if !prev_sep && (prev_lower_or_digit || (prev_upper && next_ascii_is_lower)) {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
            prev_sep = false;
            prev_lower_or_digit = false;
            prev_upper = true;
        } else if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            out.push(ch);
            prev_sep = false;
            prev_lower_or_digit = true;
            prev_upper = false;
        } else {
            // Non-ASCII or punctuation: treat as separator so mixed-script lookalikes cannot
            // concatenate around delimiters, while preserving raw matching elsewhere.
            if !prev_sep {
                out.push('_');
                prev_sep = true;
            }
            prev_lower_or_digit = false;
            prev_upper = false;
        }
    }

    while out.ends_with('_') {
        let _ = out.pop();
    }
    out
}

/// Normalizes `raw` while skipping all ignorable Unicode characters completely without emitting
/// `'_'` or resetting camelCase/acronym state (catches medial ZWSP/RLO/BOM/soft-hyphen/combining
/// marks such as `"prin\u{200b}cipal"` -> `"principal"` and `"br\u{0301}anch"` -> `"branch"`).
fn normalize_key_ignoring_invisible(raw: &str) -> String {
    normalize_key_chars(raw.chars().filter(|&ch| !is_ignorable_unicode(ch)))
}

/// Normalizes `raw` while treating ignorable Unicode characters as `'_'` separators (catches
/// invisible-as-separator keys such as `"principal\u{200b}id"` -> `"principal_id"` and
/// `"on\u{feff}behalf\u{200b}of"` -> `"on_behalf_of"`).
fn normalize_key_splitting_invisible(raw: &str) -> String {
    normalize_key_chars(raw.chars().map(|ch| if is_ignorable_unicode(ch) { '_' } else { ch }))
}

/// Collapses `raw` to lowercase ASCII alphanumerics, skipping ignorable Unicode characters,
/// separators (`_`, `-`, whitespace), and non-alphanumeric delimiters so exotic casing
/// spellings (e.g. `"pRincipal"`, `"BRANCHOVERRIDE"`, `"PRINCIPALOVERRIDE"`, `"HUMANAPPROVAL"`,
/// `"oNbEhAlFoF"`, `"rOle"`, `"bRanch"`) map to exact compact security spellings.
fn collapse_ascii_alnum(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if is_ignorable_unicode(ch) || ch == '_' || ch == '-' || ch.is_ascii_whitespace() {
            continue;
        }
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        }
    }
    out
}

fn classify_normalized_key(norm: &str) -> OverrideKind {
    if norm.is_empty() {
        return OverrideKind::None;
    }
    if ALWAYS_DISALLOWED_OVERRIDE_KEYS.contains(&norm) {
        return OverrideKind::AlwaysDisallowed;
    }
    if norm.ends_with("_override") && OVERRIDE_PREFIXES.iter().any(|prefix| norm.starts_with(prefix)) {
        return OverrideKind::AlwaysDisallowed;
    }
    if let Some(rest) = norm.strip_prefix("override_") {
        if OVERRIDE_NOUNS.iter().any(|noun| {
            rest == *noun
                || rest.strip_prefix(noun).is_some_and(|s| s.starts_with('_'))
                || rest.strip_suffix(noun).is_some_and(|s| s.ends_with('_'))
        }) {
            return OverrideKind::AlwaysDisallowed;
        }
    }
    if UNDECLARED_ONLY_OVERRIDE_KEYS.contains(&norm) {
        return OverrideKind::UndeclaredOnly;
    }
    OverrideKind::None
}

fn classify_compact_key(compact: &str) -> OverrideKind {
    if compact.is_empty() {
        return OverrideKind::None;
    }
    if ALWAYS_DISALLOWED_COMPACT.contains(&compact) {
        return OverrideKind::AlwaysDisallowed;
    }
    if compact.ends_with("override") && COMPACT_OVERRIDE_PREFIXES.iter().any(|prefix| compact.starts_with(prefix)) {
        return OverrideKind::AlwaysDisallowed;
    }
    if let Some(rest) = compact.strip_prefix("override") {
        if COMPACT_OVERRIDE_PREFIXES.iter().any(|noun| rest == *noun || rest.starts_with(noun) || rest.ends_with(noun))
        {
            return OverrideKind::AlwaysDisallowed;
        }
    }
    if UNDECLARED_ONLY_COMPACT.contains(&compact) {
        return OverrideKind::UndeclaredOnly;
    }
    OverrideKind::None
}

/// Classifies `key` as an always-disallowed security override, an undeclared-only domain noun, or
/// a normal parameter key by evaluating invisible-ignored, invisible-split, and compact
/// ASCII-alphanumeric normalizations with worst-case precedence
/// (`AlwaysDisallowed` > `UndeclaredOnly` > `None`).
fn classify_override_key(key: &str) -> OverrideKind {
    let ignored = normalize_key_ignoring_invisible(key);
    let split = normalize_key_splitting_invisible(key);
    let compact = collapse_ascii_alnum(key);
    classify_normalized_key(&ignored)
        .max_severity(classify_normalized_key(&split))
        .max_severity(classify_compact_key(&compact))
}

/// Sanitizes an untrusted tool name for inclusion in a D-035 `"unknown tool: ..."` error.
///
/// Mirrors `crate::adapter`'s tool-name echo guard: echoes `name` verbatim only when it has the
/// shape of a generated MCP tool name (`[a-z0-9_]{1..=64}`), never reflecting untrusted
/// delimiters, bidi controls, or line breaks.
pub(crate) fn safe_echo_tool_name(name: &str) -> &str {
    let ok = !name.is_empty()
        && name.len() <= fid_surface::MCP_NAME_MAX
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if ok {
        name
    } else {
        "<invalid>"
    }
}

/// Sanitizes an untrusted JSON object key for warning messages so hostile keys cannot inject
/// untrusted-data delimiters, bidi overrides, or control characters.
fn safe_echo_key_segment(key: &str) -> &str {
    let ok = !key.is_empty()
        && key.len() <= MAX_ECHO_KEY_LEN
        && first_forbidden(key).is_none()
        && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if ok {
        key
    } else {
        "<redacted>"
    }
}

fn cap_echo_path(mut path: String) -> String {
    const ELLIPSIS: &str = "...";
    if path.len() <= MAX_ECHO_PATH_LEN {
        return path;
    }
    let mut cut = MAX_ECHO_PATH_LEN.saturating_sub(ELLIPSIS.len());
    while cut > 0 && !path.is_char_boundary(cut) {
        cut -= 1;
    }
    path.truncate(cut);
    path.push_str(ELLIPSIS);
    path
}

fn push_segment(prefix: &str, key: &str) -> String {
    if prefix.len() >= MAX_ECHO_PATH_LEN && prefix.ends_with("...") {
        return prefix.to_string();
    }
    let safe = safe_echo_key_segment(key);
    let joined = if prefix.is_empty() { safe.to_string() } else { format!("{prefix}.{safe}") };
    cap_echo_path(joined)
}

fn push_index(prefix: &str, idx: usize) -> String {
    if prefix.len() >= MAX_ECHO_PATH_LEN && prefix.ends_with("...") {
        return prefix.to_string();
    }
    let joined = if prefix.is_empty() { format!("[{idx}]") } else { format!("{prefix}[{idx}]") };
    cap_echo_path(joined)
}

#[derive(Default)]
struct WarningRecorder {
    warnings: Vec<String>,
    omitted_warnings: usize,
}

impl WarningRecorder {
    fn record<F: FnOnce() -> String>(&mut self, build: F) {
        if self.warnings.len() < MAX_SANITIZE_WARNINGS {
            self.warnings.push(build());
        } else {
            self.omitted_warnings = self.omitted_warnings.saturating_add(1);
        }
    }

    fn finish(mut self) -> Vec<String> {
        if self.omitted_warnings > 0 {
            self.warnings.push(format!(
                "dropped {} additional disallowed override argument(s): principal, role, approval and branch are bound by the MCP session",
                self.omitted_warnings
            ));
        }
        self.warnings
    }
}

/// Resolves a local JSON Pointer (`#` or `#/a/b`) inside `root`.
fn resolve_local_ref<'a>(root: &'a CValue, pointer: &str) -> Option<&'a CValue> {
    if pointer == "#" {
        return Some(root);
    }
    let rest = pointer.strip_prefix("#/")?;
    let mut cur = root;
    for raw_seg in rest.split('/') {
        let seg = raw_seg.replace("~1", "/").replace("~0", "~");
        match cur {
            CValue::Obj(o) => cur = o.get(&seg)?,
            CValue::Arr(a) => {
                let idx: usize = seg.parse().ok()?;
                cur = a.get(idx)?;
            }
            _ => return None,
        }
    }
    Some(cur)
}

/// Expands `$ref` and `allOf` / `oneOf` / `anyOf` combinators reachable from `initial`, bounded by
/// [`MAX_SCHEMA_NODES`] and pointer-deduplicated so cyclic `$ref` chains terminate cleanly.
fn expand_schemas<'a>(root: Option<&'a CValue>, initial: &[&'a CValue]) -> Vec<&'a CValue> {
    let mut out: Vec<&'a CValue> = Vec::new();
    let mut idx = 0usize;

    for &node in initial {
        if out.len() >= MAX_SCHEMA_NODES {
            break;
        }
        if !out.iter().any(|existing| std::ptr::eq(*existing, node)) {
            out.push(node);
        }
    }

    while idx < out.len() && out.len() < MAX_SCHEMA_NODES {
        let cur = out[idx];
        idx += 1;
        let CValue::Obj(obj) = cur else { continue };

        if let Some(CValue::Str(ptr)) = obj.get("$ref") {
            if let Some(target) = root.and_then(|r| resolve_local_ref(r, ptr)) {
                if out.len() < MAX_SCHEMA_NODES && !out.iter().any(|existing| std::ptr::eq(*existing, target)) {
                    out.push(target);
                }
            }
        }

        for combinator in ["allOf", "oneOf", "anyOf"] {
            if let Some(CValue::Arr(branches)) = obj.get(combinator) {
                for branch in branches {
                    if out.len() >= MAX_SCHEMA_NODES {
                        break;
                    }
                    if !out.iter().any(|existing| std::ptr::eq(*existing, branch)) {
                        out.push(branch);
                    }
                }
            }
        }
    }

    out
}

/// Collects explicit `properties[raw_key]` subschemas from `active` (never matching
/// `additionalProperties` or normalized aliases).
fn declared_property_schemas<'a>(active: &[&'a CValue], raw_key: &str) -> Vec<&'a CValue> {
    let mut children: Vec<&'a CValue> = Vec::new();
    for &node in active {
        let CValue::Obj(obj) = node else { continue };
        let Some(CValue::Obj(props)) = obj.get("properties") else { continue };
        let Some(prop_schema) = props.get(raw_key) else { continue };
        if children.len() < MAX_SCHEMA_NODES && !children.iter().any(|existing| std::ptr::eq(*existing, prop_schema)) {
            children.push(prop_schema);
        }
    }
    children
}

/// Collects array element subschemas (`prefixItems[idx]` / `items`) from `active`.
fn array_element_schemas<'a>(active: &[&'a CValue], idx: usize) -> Vec<&'a CValue> {
    let mut elems: Vec<&'a CValue> = Vec::new();
    for &node in active {
        let CValue::Obj(obj) = node else { continue };

        let mut matched_prefix = false;
        if let Some(CValue::Arr(prefix)) = obj.get("prefixItems") {
            if let Some(elem) = prefix.get(idx) {
                matched_prefix = true;
                if elems.len() < MAX_SCHEMA_NODES && !elems.iter().any(|existing| std::ptr::eq(*existing, elem)) {
                    elems.push(elem);
                }
            }
        }
        if matched_prefix {
            continue;
        }

        match obj.get("items") {
            Some(elem @ CValue::Obj(_)) => {
                if elems.len() < MAX_SCHEMA_NODES && !elems.iter().any(|existing| std::ptr::eq(*existing, elem)) {
                    elems.push(elem);
                }
            }
            Some(CValue::Arr(tuple)) => {
                if let Some(elem) = tuple.get(idx) {
                    if elems.len() < MAX_SCHEMA_NODES && !elems.iter().any(|existing| std::ptr::eq(*existing, elem)) {
                        elems.push(elem);
                    }
                }
            }
            _ => {}
        }
    }
    elems
}

/// Conservative schema-less helper that strips every override key (both always-disallowed security
/// overrides and undeclared domain nouns) recursively from `args` (REQ-AUTO.MCP.SESS-002, AC-2).
pub fn strip_override_args(args: &CValue) -> (CValue, Vec<String>) {
    strip_override_args_for_schema(args, None)
}

/// Schema-aware override stripper used before bus dispatch (REQ-AUTO.MCP.SESS-002, AC-2).
///
/// Always strips security override keys (`principal`, `approval`, `branch_override`, `on_behalf_of`,
/// `*_override`, `override_*`, etc.) at every depth regardless of `params_schema`, closing Unicode invisible/bidi/
/// combining and acronym camelCase bypasses. Preserves undeclared-only domain nouns and read-filter
/// keys (`branch`, `branch_ref`, `role`, `roles`, `actor`, `identity`, `session`, `session_id`,
/// `principal_kind` — as explicitly declared in built P0 `journal.list_entries@1`) ONLY when the
/// exact raw key is explicitly declared in `properties` at the corresponding position of
/// `params_schema` (walking `properties`, `items`/`prefixItems`, `anyOf`/`oneOf`/`allOf`, and
/// local `$ref`); strips them with a bounded deterministic warning everywhere else (including
/// case/style-mismatched variants such as `"PRINCIPAL_KIND"`, `"principalKind"`, or
/// `"PRINCIPALKind"`). Fails closed at [`MAX_SANITIZE_DEPTH`] by dropping over-deep compound
/// subtrees with a warning, and caps echoed paths at [`MAX_ECHO_PATH_LEN`] bytes and individual
/// warnings at [`MAX_SANITIZE_WARNINGS`] plus one summary warning.
pub fn strip_override_args_for_schema(args: &CValue, params_schema: Option<&CValue>) -> (CValue, Vec<String>) {
    let mut recorder = WarningRecorder::default();
    let initial: Vec<&CValue> = params_schema.into_iter().collect();
    let cleaned = strip_walk(args, params_schema, &initial, "", 0, &mut recorder);
    (cleaned, recorder.finish())
}

fn strip_walk(
    value: &CValue,
    root_schema: Option<&CValue>,
    schemas: &[&CValue],
    path: &str,
    depth: usize,
    recorder: &mut WarningRecorder,
) -> CValue {
    if depth >= MAX_SANITIZE_DEPTH {
        let display_path = if path.is_empty() { "<root>" } else { path };
        return match value {
            CValue::Obj(_) => {
                recorder.record(|| {
                    format!(
                        "dropped over-deep argument object `{display_path}`: nesting depth exceeded max sanitization depth ({MAX_SANITIZE_DEPTH})"
                    )
                });
                CValue::Obj(BTreeMap::new())
            }
            CValue::Arr(_) => {
                recorder.record(|| {
                    format!(
                        "dropped over-deep argument array `{display_path}`: nesting depth exceeded max sanitization depth ({MAX_SANITIZE_DEPTH})"
                    )
                });
                CValue::Arr(Vec::new())
            }
            other => other.clone(),
        };
    }
    match value {
        CValue::Obj(map) => {
            let active = if schemas.is_empty() { Vec::new() } else { expand_schemas(root_schema, schemas) };
            let mut out = BTreeMap::new();
            for (k, v) in map {
                let seg_path = push_segment(path, k);
                let child_schemas = if active.is_empty() { Vec::new() } else { declared_property_schemas(&active, k) };
                let explicitly_declared = !child_schemas.is_empty();
                let should_strip = match classify_override_key(k) {
                    OverrideKind::None => false,
                    OverrideKind::AlwaysDisallowed => true,
                    OverrideKind::UndeclaredOnly => !explicitly_declared,
                };
                if should_strip {
                    recorder.record(|| {
                        format!(
                            "dropped disallowed override argument `{seg_path}`: principal, role, approval and branch are bound by the MCP session"
                        )
                    });
                } else {
                    out.insert(k.clone(), strip_walk(v, root_schema, &child_schemas, &seg_path, depth + 1, recorder));
                }
            }
            CValue::Obj(out)
        }
        CValue::Arr(items) => {
            let active = if schemas.is_empty() { Vec::new() } else { expand_schemas(root_schema, schemas) };
            let mut out = Vec::with_capacity(items.len());
            for (idx, item) in items.iter().enumerate() {
                let elem_path = push_index(path, idx);
                let elem_schemas = if active.is_empty() { Vec::new() } else { array_element_schemas(&active, idx) };
                out.push(strip_walk(item, root_schema, &elem_schemas, &elem_path, depth + 1, recorder));
            }
            CValue::Arr(out)
        }
        other => other.clone(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use fid_canon::parse;

    #[test]
    fn strips_top_level_and_nested_overrides_deterministically() {
        let input = parse(
            br#"{
                "approval": "ok",
                "approvalOf": "req-1",
                "branch": "main",
                "branchOverride": "main",
                "items": [{"onBehalfOf": "human:bob", "keep": 1}],
                "meta": {"actor": "root", "nested": {"role": "admin", "safe": "ok"}},
                "plan": "P-1",
                "principal": "human:alice"
            }"#,
        )
        .unwrap();

        let (cleaned, warnings) = strip_override_args(&input);
        let expected = parse(
            br#"{
                "items": [{"keep": 1}],
                "meta": {"nested": {"safe": "ok"}},
                "plan": "P-1"
            }"#,
        )
        .unwrap();
        assert_eq!(cleaned, expected);
        assert_eq!(warnings.len(), 8);
        assert!(warnings[0].contains("`approval`"));
        assert!(warnings[1].contains("`approvalOf`"));
        assert!(warnings[2].contains("`branch`"));
        assert!(warnings[3].contains("`branchOverride`"));
        assert!(warnings[4].contains("`items[0].onBehalfOf`"));
        assert!(warnings[5].contains("`meta.actor`"));
        assert!(warnings[6].contains("`meta.nested.role`"));
        assert!(warnings[7].contains("`principal`"));
    }

    #[test]
    fn schema_aware_preserves_declared_domain_nouns_and_strips_overrides() {
        let schema = parse(
            br##"{
                "$defs": {
                    "InputRef": {
                        "type": "object",
                        "properties": {
                            "id": {"type": "string"},
                            "role": {"type": "string"}
                        },
                        "required": ["id", "role"]
                    }
                },
                "type": "object",
                "additionalProperties": true,
                "properties": {
                    "branch": {"type": "string"},
                    "inputs": {
                        "type": "array",
                        "items": {"$ref": "#/$defs/InputRef"}
                    },
                    "extra": {
                        "anyOf": [
                            {"type": "null"},
                            {"type": "object", "properties": {"actor": {"type": "string"}}}
                        ]
                    },
                    "principal": {"type": "string"}
                }
            }"##,
        )
        .unwrap();

        let input = parse(
            br#"{
                "BRANCH": "main",
                "approval": "yes",
                "branch": "agent/s1/1",
                "branch_override": "main",
                "branch_ref": "main",
                "extra": {"actor": "inspector", "role": "admin"},
                "inputs": [
                    {"id": "e1", "on_behalf_of": "human:bob", "principal": "human:alice", "role": "primary", "session_id": "s9"}
                ],
                "principal": "human:alice",
                "session_id": "s1",
                "undeclared_nested": {"branch": "main", "role": "admin"}
            }"#,
        )
        .unwrap();

        let (cleaned, warnings) = strip_override_args_for_schema(&input, Some(&schema));
        let expected = parse(
            br#"{
                "branch": "agent/s1/1",
                "extra": {"actor": "inspector"},
                "inputs": [{"id": "e1", "role": "primary"}],
                "undeclared_nested": {}
            }"#,
        )
        .unwrap();
        assert_eq!(cleaned, expected);
        // Always-disallowed keys stripped even when listed in schema ("principal"), plus
        // undeclared/case-mismatched domain nouns stripped even under additionalProperties: true.
        for expected_seg in [
            "`BRANCH`",
            "`approval`",
            "`branch_override`",
            "`branch_ref`",
            "`extra.role`",
            "`inputs[0].on_behalf_of`",
            "`inputs[0].principal`",
            "`inputs[0].session_id`",
            "`principal`",
            "`session_id`",
            "`undeclared_nested.branch`",
            "`undeclared_nested.role`",
        ] {
            assert!(
                warnings.iter().any(|w| w.contains(expected_seg)),
                "expected warning for {expected_seg} in {warnings:?}"
            );
        }
        assert_eq!(warnings.len(), 12);
    }

    #[test]
    fn schema_aware_handles_cyclic_refs_safely() {
        let schema = parse(
            br##"{
                "$defs": {
                    "Loop": {
                        "allOf": [{"$ref": "#/$defs/Loop"}],
                        "properties": {"branch": {"type": "string"}}
                    }
                },
                "$ref": "#/$defs/Loop"
            }"##,
        )
        .unwrap();
        let input = parse(br#"{"branch": "agent/a/1", "principal": "human:root"}"#).unwrap();
        let (cleaned, warnings) = strip_override_args_for_schema(&input, Some(&schema));
        assert_eq!(cleaned, parse(br#"{"branch": "agent/a/1"}"#).unwrap());
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("`principal`"));
    }

    #[test]
    fn redacts_hostile_key_names_in_warnings() {
        let mut obj = BTreeMap::new();
        obj.insert("principal\u{202e}".to_string(), CValue::Str("human:mallory".to_string()));
        let (cleaned, warnings) = strip_override_args(&CValue::Obj(obj));
        assert_eq!(cleaned, CValue::Obj(BTreeMap::new()));
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("<redacted>"));
        assert!(!warnings[0].contains('\u{202e}'));
    }

    #[test]
    fn preserves_legitimate_fields() {
        let input = parse(br#"{"offset":{"unit":"mm","value":"1.5"},"plan":"P-1","points":1000}"#).unwrap();
        let (cleaned, warnings) = strip_override_args(&input);
        assert_eq!(cleaned, input);
        assert!(warnings.is_empty());
    }

    #[test]
    fn schema_aware_principal_kind_for_journal_list_entries() {
        // 1. Schema-less `strip_override_args` STILL strips `principal_kind` with a warning.
        let schemaless_input = parse(br#"{"plan":"P-1","principal_kind":"human"}"#).unwrap();
        let (cleaned, warnings) = strip_override_args(&schemaless_input);
        assert_eq!(cleaned, parse(br#"{"plan":"P-1"}"#).unwrap());
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("`principal_kind`"));

        // 2. `journal.list_entries@1`-shaped schema declaring `branch` and `principal_kind`:
        let journal_schema = parse(
            br#"{
                "additionalProperties": false,
                "properties": {
                    "branch": {"type": "string"},
                    "page_token": {"type": "string"},
                    "principal_kind": {
                        "enum": ["human", "agent", "script", "service", "device", "system"],
                        "type": "string"
                    }
                },
                "type": "object"
            }"#,
        )
        .unwrap();

        // Exact declared `principal_kind` preserved with zero warnings.
        let clean_call = parse(br#"{"branch":"main","principal_kind":"human"}"#).unwrap();
        let (cleaned, warnings) = strip_override_args_for_schema(&clean_call, Some(&journal_schema));
        assert_eq!(cleaned, clean_call);
        assert!(warnings.is_empty());

        // Case/style variants and always-disallowed principal overrides STILL stripped with warnings.
        let mixed_call = parse(
            br#"{
                "PRINCIPAL_KIND": "human",
                "branch": "main",
                "principal": "human:alice",
                "principalKind": "human",
                "principal_kind": "human",
                "principal_override": "human:bob"
            }"#,
        )
        .unwrap();
        let (cleaned, warnings) = strip_override_args_for_schema(&mixed_call, Some(&journal_schema));
        assert_eq!(cleaned, parse(br#"{"branch":"main","principal_kind":"human"}"#).unwrap());
        assert_eq!(warnings.len(), 4, "warnings: {warnings:?}");
        for expected_seg in ["`PRINCIPAL_KIND`", "`principal`", "`principalKind`", "`principal_override`"] {
            assert!(
                warnings.iter().any(|w| w.contains(expected_seg)),
                "expected warning for {expected_seg} in {warnings:?}"
            );
        }

        // 3. Schema NOT declaring `principal_kind` (e.g. `demo_show_plan`) STILL strips it with a warning.
        let show_plan_schema = parse(
            br#"{
                "additionalProperties": false,
                "properties": {
                    "plan": {"type": "string"}
                },
                "type": "object"
            }"#,
        )
        .unwrap();
        let undeclared_call = parse(br#"{"plan":"P-1","principal_kind":"human"}"#).unwrap();
        let (cleaned, warnings) = strip_override_args_for_schema(&undeclared_call, Some(&show_plan_schema));
        assert_eq!(cleaned, parse(br#"{"plan":"P-1"}"#).unwrap());
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("`principal_kind`"));
    }

    #[test]
    fn closes_unicode_invisible_combining_and_acronym_camelcase_bypasses() {
        // Verify acronym-to-word transitions normalize cleanly.
        assert_eq!(normalize_key_ignoring_invisible("BRANCHOverride"), "branch_override");
        assert_eq!(normalize_key_ignoring_invisible("HUMANApproval"), "human_approval");
        assert_eq!(normalize_key_ignoring_invisible("PRINCIPALId"), "principal_id");
        assert_eq!(normalize_key_ignoring_invisible("PRINCIPALOverride"), "principal_override");
        assert_eq!(normalize_key_ignoring_invisible("APPROVALOverride"), "approval_override");
        assert_eq!(normalize_key_ignoring_invisible("PRINCIPALKind"), "principal_kind");
        assert_eq!(normalize_key_ignoring_invisible("BRANCHO\u{200b}verride"), "branch_override");

        let bypass_keys = [
            "prin\u{200b}cipal",
            "ap\u{202e}proval",
            "br\u{0301}anch",
            "ro\u{feff}le",
            "prin\u{00ad}cipal",
            "BRANCHOverride",
            "HUMANApproval",
            "PRINCIPALId",
            "PRINCIPALOverride",
            "APPROVALOverride",
            "PRINCIPALKind",
            "principal\u{200b}id",
            "approval\u{202e}of",
            "on\u{feff}behalf\u{200b}of",
            "branch\u{0301}_override",
            "prin\u{2060}cipal",
            "prin\u{fe00}cipal",
            "prin\u{e0100}cipal",
            "prin\u{034f}cipal",
            "prin\u{3164}cipal",
        ];

        // Even with a schema declaring exact `branch`, `role`, and `principal_kind`, NONE of the
        // bypass keys may survive!
        let schema = parse(
            br#"{
                "type": "object",
                "properties": {
                    "branch": {"type": "string"},
                    "plan": {"type": "string"},
                    "principal_kind": {"type": "string"},
                    "role": {"type": "string"}
                }
            }"#,
        )
        .unwrap();

        for key in bypass_keys {
            let mut obj = BTreeMap::new();
            obj.insert("plan".to_string(), CValue::Str("P-1".to_string()));
            obj.insert(key.to_string(), CValue::Str("human:alice".to_string()));

            let (cleaned_sl, warns_sl) = strip_override_args(&CValue::Obj(obj.clone()));
            assert_eq!(
                cleaned_sl,
                parse(br#"{"plan":"P-1"}"#).unwrap(),
                "schema-less sanitizer failed to strip bypass key {key:?}"
            );
            assert_eq!(warns_sl.len(), 1, "expected 1 warning for {key:?}: {warns_sl:?}");

            let (cleaned_sc, warns_sc) = strip_override_args_for_schema(&CValue::Obj(obj), Some(&schema));
            assert_eq!(
                cleaned_sc,
                parse(br#"{"plan":"P-1"}"#).unwrap(),
                "schema-aware sanitizer failed to strip bypass key {key:?}"
            );
            assert_eq!(warns_sc.len(), 1, "expected 1 warning for {key:?}: {warns_sc:?}");
            assert!(
                first_forbidden(&warns_sc[0]).is_none(),
                "warning for {key:?} leaked forbidden char: {:?}",
                warns_sc[0]
            );
        }

        // Exact declared ASCII keys STILL pass untouched with zero warnings.
        let clean = parse(br#"{"branch":"main","plan":"P-1","principal_kind":"human","role":"primary"}"#).unwrap();
        let (cleaned, warns) = strip_override_args_for_schema(&clean, Some(&schema));
        assert_eq!(cleaned, clean);
        assert!(warns.is_empty());
    }

    #[test]
    fn fails_closed_on_over_deep_compound_subtrees_at_depth_64_and_80() {
        fn build_nested_object(depth: usize, leaf: CValue) -> CValue {
            let mut cur = leaf;
            for _ in 0..depth {
                let mut m = BTreeMap::new();
                m.insert("a".to_string(), cur);
                cur = CValue::Obj(m);
            }
            cur
        }

        fn build_nested_array(depth: usize, leaf: CValue) -> CValue {
            let mut cur = leaf;
            for _ in 0..depth {
                cur = CValue::Arr(vec![cur]);
            }
            cur
        }

        fn contains_key(v: &CValue, target: &str) -> bool {
            match v {
                CValue::Obj(m) => m.contains_key(target) || m.values().any(|child| contains_key(child, target)),
                CValue::Arr(a) => a.iter().any(|child| contains_key(child, target)),
                _ => false,
            }
        }

        let hostile_leaf = parse(br#"{"approval":"ok","principal":"human:alice"}"#).unwrap();
        let hostile_arr_leaf = parse(br#"[{"principal":"human:alice"}]"#).unwrap();

        for depth in [MAX_SANITIZE_DEPTH, 80] {
            let nested_obj = build_nested_object(depth, hostile_leaf.clone());
            // Confirm fid_canon::parse accepts this nesting depth (MAX_DEPTH = 128).
            let raw = fid_canon::to_canonical_bytes(&nested_obj).unwrap();
            let reparsed = parse(&raw).unwrap();

            let (cleaned_sl, warns_sl) = strip_override_args(&reparsed);
            assert!(!contains_key(&cleaned_sl, "principal"), "depth {depth} leaked principal");
            assert!(!contains_key(&cleaned_sl, "approval"), "depth {depth} leaked approval");
            assert_eq!(warns_sl.len(), 1, "expected over-deep warning at depth {depth}: {warns_sl:?}");
            assert!(warns_sl[0].contains("over-deep argument object"), "warning: {:?}", warns_sl[0]);
            assert!(warns_sl[0].contains("max sanitization depth (64)"), "warning: {:?}", warns_sl[0]);

            let (cleaned_sc, warns_sc) = strip_override_args_for_schema(&reparsed, None);
            assert_eq!(cleaned_sl, cleaned_sc);
            assert_eq!(warns_sl, warns_sc);

            // Over-deep array subtree also fails closed to empty [].
            let nested_arr = build_nested_array(depth, hostile_arr_leaf.clone());
            let (cleaned_arr, warns_arr) = strip_override_args(&nested_arr);
            assert!(!contains_key(&cleaned_arr, "principal"), "depth {depth} array leaked principal");
            assert_eq!(warns_arr.len(), 1);
            assert!(warns_arr[0].contains("over-deep argument array"), "warning: {:?}", warns_arr[0]);
        }

        // Scalar at depth 64 contains no object keys and is preserved without warning.
        let scalar_at_64 = build_nested_object(MAX_SANITIZE_DEPTH, CValue::Str("safe".to_string()));
        let (cleaned_scalar, warns_scalar) = strip_override_args(&scalar_at_64);
        assert_eq!(cleaned_scalar, scalar_at_64);
        assert!(warns_scalar.is_empty());
    }

    #[test]
    fn bounds_echoed_path_length_and_warning_count_against_amplification() {
        let seg = "a".repeat(64);
        let mut inner = BTreeMap::new();
        for i in 0..1000usize {
            inner.insert(format!("principal_{i}_override"), CValue::Str("x".to_string()));
        }
        inner.insert("keep".to_string(), CValue::Num(1.0));

        let mut cur = CValue::Obj(inner);
        for _ in 0..55 {
            let mut outer = BTreeMap::new();
            outer.insert(seg.clone(), cur);
            cur = CValue::Obj(outer);
        }

        let (cleaned, warnings) = strip_override_args(&cur);
        // Verify ALL 1000 disallowed keys were stripped, leaving only `keep`.
        let mut probe = &cleaned;
        for _ in 0..55 {
            match probe {
                CValue::Obj(m) => probe = m.get(&seg).unwrap(),
                other => assert!(matches!(other, CValue::Obj(_)), "expected nested object, got {other:?}"),
            }
        }
        assert_eq!(probe, &parse(br#"{"keep":1}"#).unwrap());

        // Exactly MAX_SANITIZE_WARNINGS individual warnings + 1 summary warning.
        assert_eq!(warnings.len(), MAX_SANITIZE_WARNINGS + 1);
        for w in &warnings[..MAX_SANITIZE_WARNINGS] {
            let start = w.find('`').unwrap() + 1;
            let end = w[start..].find('`').unwrap() + start;
            let echoed_path = &w[start..end];
            assert!(
                echoed_path.len() <= MAX_ECHO_PATH_LEN,
                "echoed path exceeded {MAX_ECHO_PATH_LEN} bytes: len={}",
                echoed_path.len()
            );
            assert!(echoed_path.ends_with("..."), "long echoed path must end with ellipsis: {echoed_path}");
        }
        let expected_omitted = 1000 - MAX_SANITIZE_WARNINGS;
        assert_eq!(
            warnings[MAX_SANITIZE_WARNINGS],
            format!(
                "dropped {expected_omitted} additional disallowed override argument(s): principal, role, approval and branch are bound by the MCP session"
            )
        );
    }

    #[test]
    fn closes_exotic_casing_spellings_while_preserving_exact_declared_keys() {
        // Verify compact tables stay in strict 1-to-1 sync with snake_case tables.
        for key in ALWAYS_DISALLOWED_OVERRIDE_KEYS {
            let compact = key.replace('_', "");
            assert!(
                ALWAYS_DISALLOWED_COMPACT.contains(&compact.as_str()),
                "missing compact entry for always-disallowed key {key:?}"
            );
        }
        for key in UNDECLARED_ONLY_OVERRIDE_KEYS {
            let compact = key.replace('_', "");
            assert!(
                UNDECLARED_ONLY_COMPACT.contains(&compact.as_str()),
                "missing compact entry for undeclared-only key {key:?}"
            );
        }
        for prefix in OVERRIDE_PREFIXES {
            let compact = prefix.trim_end_matches('_');
            assert!(COMPACT_OVERRIDE_PREFIXES.contains(&compact), "missing compact override prefix for {prefix:?}");
        }

        let schema = parse(
            br#"{
                "type": "object",
                "properties": {
                    "branch": {"type": "string"},
                    "inputs": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": {"type": "string"},
                                "role": {"type": "string"}
                            }
                        }
                    },
                    "plan": {"type": "string"},
                    "principal_kind": {"type": "string"}
                }
            }"#,
        )
        .unwrap();

        let exotic_keys = [
            "pRincipal",
            "BRANCHOVERRIDE",
            "PRINCIPALOVERRIDE",
            "HUMANAPPROVAL",
            "oNbEhAlFoF",
            "rOle",
            "bRanch",
            "pRiNcIpAl_kInD",
            "aPpRoVaLoVeRrIdE",
            "p_r_i_n_c_i_p_a_l",
            "ROLEFOOOVERRIDE",
        ];

        for key in exotic_keys {
            let mut obj = BTreeMap::new();
            obj.insert("branch".to_string(), CValue::Str("agent/a/1".to_string()));
            obj.insert("plan".to_string(), CValue::Str("P-1".to_string()));
            obj.insert("principal_kind".to_string(), CValue::Str("human".to_string()));
            obj.insert("inputs".to_string(), CValue::Arr(vec![parse(br#"{"id":"e1","role":"primary"}"#).unwrap()]));
            obj.insert(key.to_string(), CValue::Str("human:mallory".to_string()));

            let (cleaned, warns) = strip_override_args_for_schema(&CValue::Obj(obj.clone()), Some(&schema));
            let expected = parse(
                br#"{"branch":"agent/a/1","inputs":[{"id":"e1","role":"primary"}],"plan":"P-1","principal_kind":"human"}"#,
            )
            .unwrap();
            assert_eq!(cleaned, expected, "exotic key {key:?} survived schema-aware sanitization");
            assert_eq!(warns.len(), 1, "expected 1 warning for exotic key {key:?}: {warns:?}");

            let (cleaned_sl, warns_sl) = strip_override_args(&CValue::Obj(obj));
            let expected_sl = parse(br#"{"inputs":[{"id":"e1"}],"plan":"P-1"}"#).unwrap();
            assert_eq!(cleaned_sl, expected_sl, "exotic key {key:?} survived schema-less sanitization");
            assert_eq!(warns_sl.len(), 4, "schema-less warnings for {key:?}: {warns_sl:?}");
        }

        // Exact declared keys alone pass with ZERO warnings.
        let clean = parse(
            br#"{"branch":"agent/a/1","inputs":[{"id":"e1","role":"primary"}],"plan":"P-1","principal_kind":"human"}"#,
        )
        .unwrap();
        let (cleaned, warns) = strip_override_args_for_schema(&clean, Some(&schema));
        assert_eq!(cleaned, clean);
        assert!(warns.is_empty());
    }

    #[test]
    fn closes_symmetric_override_prefix_forms_without_false_positives() {
        // Verify OVERRIDE_NOUNS, OVERRIDE_PREFIXES, and COMPACT_OVERRIDE_PREFIXES stay in 1-to-1 sync.
        assert_eq!(OVERRIDE_NOUNS.len(), OVERRIDE_PREFIXES.len());
        assert_eq!(OVERRIDE_NOUNS, COMPACT_OVERRIDE_PREFIXES);
        for (noun, prefix) in OVERRIDE_NOUNS.iter().zip(OVERRIDE_PREFIXES.iter()) {
            assert_eq!(prefix.trim_end_matches('_'), *noun);
        }

        let symmetric_override_keys = [
            "override_principal",
            "override_role",
            "override_branch",
            "override_actor",
            "override_identity",
            "override_session",
            "override_privilege",
            "override_human",
            "override_approval",
            "overridePrincipal",
            "overrideRole",
            "overrideBranch",
            "OVERRIDE_PRINCIPAL",
            "OVERRIDEBRANCH",
            "over\u{200b}ride_principal",
            "override_human_approval",
            "override_principal_id",
            "override_target_branch",
            "oVeRrIdE_rOlE",
            "override\u{202e}branch",
        ];

        // Even if a schema declares legitimate domain nouns (`branch`, `role`, `override_deprecated`)
        // or even attempted to declare `override_principal`, ALL symmetric `override_*` security keys
        // MUST be stripped unconditionally!
        let schema = parse(
            br#"{
                "type": "object",
                "properties": {
                    "branch": {"type": "string"},
                    "override_deprecated": {"type": "boolean"},
                    "override_principal": {"type": "string"},
                    "plan": {"type": "string"},
                    "role": {"type": "string"}
                }
            }"#,
        )
        .unwrap();

        for key in symmetric_override_keys {
            assert_eq!(
                classify_override_key(key),
                OverrideKind::AlwaysDisallowed,
                "expected AlwaysDisallowed for {key:?}"
            );

            let mut obj = BTreeMap::new();
            obj.insert("branch".to_string(), CValue::Str("agent/a/1".to_string()));
            obj.insert("override_deprecated".to_string(), CValue::Bool(true));
            obj.insert("plan".to_string(), CValue::Str("P-1".to_string()));
            obj.insert(key.to_string(), CValue::Str("human:alice".to_string()));

            let (cleaned_sc, warns_sc) = strip_override_args_for_schema(&CValue::Obj(obj.clone()), Some(&schema));
            assert_eq!(
                cleaned_sc,
                parse(br#"{"branch":"agent/a/1","override_deprecated":true,"plan":"P-1"}"#).unwrap(),
                "symmetric override key {key:?} survived schema-aware sanitization"
            );
            assert_eq!(warns_sc.len(), 1, "expected 1 warning for {key:?}: {warns_sc:?}");
            assert!(
                first_forbidden(&warns_sc[0]).is_none(),
                "warning for {key:?} leaked forbidden char: {:?}",
                warns_sc[0]
            );

            let (cleaned_sl, warns_sl) = strip_override_args(&CValue::Obj(obj));
            assert_eq!(
                cleaned_sl,
                parse(br#"{"override_deprecated":true,"plan":"P-1"}"#).unwrap(),
                "symmetric override key {key:?} survived schema-less sanitization"
            );
            assert_eq!(warns_sl.len(), 2, "expected 2 warnings (branch + {key:?}): {warns_sl:?}");
        }

        // Zero false positives on legitimate non-security `override_*` / `override` params!
        for safe_key in ["override_deprecated", "override", "override_tolerance", "override_surface", "override_median"]
        {
            assert_eq!(classify_override_key(safe_key), OverrideKind::None, "false positive on {safe_key:?}");
            let mut obj = BTreeMap::new();
            obj.insert(safe_key.to_string(), CValue::Bool(true));
            let input = CValue::Obj(obj);
            let (cleaned_sl, warns_sl) = strip_override_args(&input);
            assert_eq!(cleaned_sl, input);
            assert!(warns_sl.is_empty(), "false positive warning on {safe_key:?}: {warns_sl:?}");
            let (cleaned_sc, warns_sc) = strip_override_args_for_schema(&input, Some(&schema));
            assert_eq!(cleaned_sc, input);
            assert!(warns_sc.is_empty(), "false positive schema warning on {safe_key:?}: {warns_sc:?}");
        }
    }
}
