//! Static literal-UI-text lint (`VIZ.SHELL.THEME.L10N` `REQ-001`, `AC-3`).
//!
//! Scans all production Rust source files under `crates/fid-shell/src/` (excluding the single
//! bundled English catalog module `src/theme/l10n.rs` and `#[cfg(test)]` items/blocks) and fails
//! naming exact `path:line` if any code:
//! 1. Passes a string literal, `format!(...)`, or `UntrustedText::from_content("...")` literal as
//!    the label argument of any `PanelUi` text helper;
//! 2. Smuggles a literal UI label via `UntrustedText::from_content("...")` in shell chrome; or
//! 3. Passes a literal UI display name directly to `AxTreeBuilder::new`, `AxTreeBuilder::with_capacity`,
//!    or `AxNodeSpec::new` inside `src/dock/` or `src/export.rs`.

#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::path::{Path, PathBuf};

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> =
        fs::read_dir(dir).expect("read src dir").map(|e| e.expect("dir entry").path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|s| s.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

// ------------------------------------------------------------------ Comment & #[cfg(test)]-aware Rust lexer

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TargetKind {
    Prefix {
        after_hash: bool,
        after_pub: bool,
        saw_const: bool,
        saw_extern: bool,
        saw_union: bool,
        saw_macro_rules: bool,
        saw_fn: bool,
    },
    BraceOrSemicolon,
    Semicolon,
    NonItem,
}

impl TargetKind {
    const fn prefix() -> Self {
        Self::Prefix {
            after_hash: false,
            after_pub: false,
            saw_const: false,
            saw_extern: false,
            saw_union: false,
            saw_macro_rules: false,
            saw_fn: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SkipState {
    None,
    AwaitingItem { kind: TargetKind, brace_depth: usize, bracket_depth: usize, paren_depth: usize },
    InBraces(usize),
}

fn emit_newlines(out: &mut String, slice: &str) {
    for b in slice.bytes() {
        if b == b'\n' {
            out.push('\n');
        }
    }
}

fn match_raw_string_open(bytes: &[u8], i: usize) -> Option<(usize, usize)> {
    let prev_is_ident = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_' || bytes[i - 1] >= 0x80);
    if prev_is_ident {
        return None;
    }
    let prefix_len = if bytes[i] == b'r' {
        1
    } else if (bytes[i] == b'b' || bytes[i] == b'c') && bytes.get(i + 1) == Some(&b'r') {
        2
    } else {
        return None;
    };
    let mut j = i + prefix_len;
    let mut hashes = 0usize;
    while bytes.get(j) == Some(&b'#') {
        hashes += 1;
        j += 1;
    }
    if bytes.get(j) == Some(&b'"') {
        Some((j + 1, hashes))
    } else {
        None
    }
}

fn scan_raw_string_end(bytes: &[u8], mut j: usize, hashes: usize) -> usize {
    while j < bytes.len() {
        if bytes[j] == b'"' {
            let mut k = 0usize;
            while k < hashes && bytes.get(j + 1 + k) == Some(&b'#') {
                k += 1;
            }
            if k == hashes {
                return j + 1 + hashes;
            }
        }
        j += 1;
    }
    bytes.len()
}

fn scan_quoted_string_end(bytes: &[u8], quote_idx: usize) -> usize {
    let mut j = quote_idx + 1;
    while j < bytes.len() {
        if bytes[j] == b'\\' {
            j = (j + 2).min(bytes.len());
            continue;
        }
        if bytes[j] == b'"' {
            return j + 1;
        }
        j += 1;
    }
    bytes.len()
}

fn match_char_literal_end(raw: &str, i: usize) -> Option<usize> {
    let bytes = raw.as_bytes();
    if bytes.get(i) != Some(&b'\'') {
        return None;
    }
    let next = *bytes.get(i + 1)?;
    if next == b'\n' || next == b'\r' || next == b'\'' {
        return None;
    }
    if next == b'\\' {
        let escaped = *bytes.get(i + 2)?;
        if escaped == b'\n' || escaped == b'\r' {
            return None;
        }
        if escaped == b'x' {
            let h1 = *bytes.get(i + 3)?;
            let h2 = *bytes.get(i + 4)?;
            return (h1.is_ascii_hexdigit() && h2.is_ascii_hexdigit() && bytes.get(i + 5) == Some(&b'\''))
                .then_some(i + 6);
        }
        if escaped == b'u' {
            if bytes.get(i + 3) != Some(&b'{') {
                return None;
            }
            let mut j = i + 4;
            let mut hex_digits = 0usize;
            while j < bytes.len() {
                let b = bytes[j];
                if b == b'}' {
                    let close = j + 1;
                    return (hex_digits >= 1 && bytes.get(close) == Some(&b'\'')).then_some(close + 1);
                }
                if b.is_ascii_hexdigit() {
                    hex_digits += 1;
                    if hex_digits > 6 {
                        return None;
                    }
                } else if b == b'_' {
                    if hex_digits == 0 {
                        return None;
                    }
                } else {
                    return None;
                }
                j += 1;
            }
            return None;
        }
        return (bytes.get(i + 3) == Some(&b'\'')).then_some(i + 4);
    }
    let ch = raw[i + 1..].chars().next()?;
    let after_ch = i + 1 + ch.len_utf8();
    if bytes.get(after_ch) == Some(&b'\'') {
        Some(after_ch + 1)
    } else {
        None
    }
}

fn scan_ident_end(raw: &str, i: usize) -> Option<usize> {
    let bytes = raw.as_bytes();
    if bytes.get(i) == Some(&b'r') && bytes.get(i + 1) == Some(&b'#') {
        let after_hash = raw.get(i + 2..)?;
        let first = after_hash.chars().next()?;
        if first.is_alphabetic() || first == '_' {
            let mut end = i + 2 + first.len_utf8();
            for ch in raw[end..].chars() {
                if ch.is_alphanumeric() || ch == '_' {
                    end += ch.len_utf8();
                } else {
                    break;
                }
            }
            return Some(end);
        }
    }
    let first = raw[i..].chars().next()?;
    if !(first.is_alphabetic() || first == '_') {
        return None;
    }
    let mut end = i + first.len_utf8();
    for ch in raw[end..].chars() {
        if ch.is_alphanumeric() || ch == '_' {
            end += ch.len_utf8();
        } else {
            break;
        }
    }
    Some(end)
}

fn is_strict_rust_keyword(ident: &str) -> bool {
    matches!(
        ident,
        "as" | "async"
            | "await"
            | "break"
            | "const"
            | "continue"
            | "crate"
            | "dyn"
            | "else"
            | "enum"
            | "extern"
            | "false"
            | "fn"
            | "for"
            | "if"
            | "impl"
            | "in"
            | "let"
            | "loop"
            | "match"
            | "mod"
            | "move"
            | "mut"
            | "pub"
            | "ref"
            | "return"
            | "self"
            | "Self"
            | "static"
            | "struct"
            | "super"
            | "trait"
            | "true"
            | "type"
            | "unsafe"
            | "use"
            | "where"
            | "while"
    )
}

fn classify_prefix_ident(
    ident: &str,
    saw_const: bool,
    saw_extern: bool,
    saw_union: bool,
    saw_macro_rules: bool,
    saw_fn: bool,
) -> TargetKind {
    if saw_fn {
        return TargetKind::BraceOrSemicolon;
    }
    if saw_union {
        return if is_strict_rust_keyword(ident) { TargetKind::NonItem } else { TargetKind::BraceOrSemicolon };
    }
    if saw_macro_rules {
        return TargetKind::NonItem;
    }
    if saw_const {
        return match ident {
            "fn" => TargetKind::Prefix {
                after_hash: false,
                after_pub: false,
                saw_const: false,
                saw_extern: false,
                saw_union: false,
                saw_macro_rules: false,
                saw_fn: true,
            },
            "unsafe" => TargetKind::Prefix {
                after_hash: false,
                after_pub: false,
                saw_const: true,
                saw_extern: false,
                saw_union: false,
                saw_macro_rules: false,
                saw_fn: false,
            },
            "extern" => TargetKind::Prefix {
                after_hash: false,
                after_pub: false,
                saw_const: true,
                saw_extern: true,
                saw_union: false,
                saw_macro_rules: false,
                saw_fn: false,
            },
            _ => TargetKind::Semicolon,
        };
    }
    if saw_extern {
        return match ident {
            "fn" => TargetKind::Prefix {
                after_hash: false,
                after_pub: false,
                saw_const: false,
                saw_extern: false,
                saw_union: false,
                saw_macro_rules: false,
                saw_fn: true,
            },
            "crate" => TargetKind::Semicolon,
            _ => TargetKind::NonItem,
        };
    }
    match ident {
        "pub" => TargetKind::Prefix {
            after_hash: false,
            after_pub: true,
            saw_const: false,
            saw_extern: false,
            saw_union: false,
            saw_macro_rules: false,
            saw_fn: false,
        },
        "default" | "async" | "unsafe" | "auto" => TargetKind::prefix(),
        "extern" => TargetKind::Prefix {
            after_hash: false,
            after_pub: false,
            saw_const: false,
            saw_extern: true,
            saw_union: false,
            saw_macro_rules: false,
            saw_fn: false,
        },
        "const" => TargetKind::Prefix {
            after_hash: false,
            after_pub: false,
            saw_const: true,
            saw_extern: false,
            saw_union: false,
            saw_macro_rules: false,
            saw_fn: false,
        },
        "union" => TargetKind::Prefix {
            after_hash: false,
            after_pub: false,
            saw_const: false,
            saw_extern: false,
            saw_union: true,
            saw_macro_rules: false,
            saw_fn: false,
        },
        "macro_rules" => TargetKind::Prefix {
            after_hash: false,
            after_pub: false,
            saw_const: false,
            saw_extern: false,
            saw_union: false,
            saw_macro_rules: true,
            saw_fn: false,
        },
        "fn" => TargetKind::Prefix {
            after_hash: false,
            after_pub: false,
            saw_const: false,
            saw_extern: false,
            saw_union: false,
            saw_macro_rules: false,
            saw_fn: true,
        },
        "mod" | "struct" | "enum" | "trait" | "impl" => TargetKind::BraceOrSemicolon,
        "static" | "type" | "use" | "let" => TargetKind::Semicolon,
        _ => TargetKind::NonItem,
    }
}

fn match_cfg_test_attr(bytes: &[u8], i: usize) -> Option<usize> {
    if bytes.get(i) != Some(&b'#') {
        return None;
    }
    let skip_ws = |mut idx: usize| -> usize {
        while bytes.get(idx).is_some_and(u8::is_ascii_whitespace) {
            idx += 1;
        }
        idx
    };
    let mut j = skip_ws(i + 1);
    if bytes.get(j) != Some(&b'[') {
        return None;
    }
    j = skip_ws(j + 1);
    if !bytes.get(j..)?.starts_with(b"cfg") {
        return None;
    }
    j = skip_ws(j + 3);
    if bytes.get(j) != Some(&b'(') {
        return None;
    }
    j = skip_ws(j + 1);
    if !bytes.get(j..)?.starts_with(b"test") {
        return None;
    }
    j = skip_ws(j + 4);
    if bytes.get(j) != Some(&b')') {
        return None;
    }
    j = skip_ws(j + 1);
    if bytes.get(j) != Some(&b']') {
        return None;
    }
    Some(j + 1)
}

fn production_source(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0usize;
    let mut skip = SkipState::None;

    while i < bytes.len() {
        let skipping = skip != SkipState::None;

        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'/') {
            let start = i;
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            emit_newlines(&mut out, &raw[start..i]);
            continue;
        }

        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let start = i;
            let mut nest = 1usize;
            i += 2;
            while i < bytes.len() && nest > 0 {
                if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                    nest += 1;
                    i += 2;
                } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                    nest -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            emit_newlines(&mut out, &raw[start..i]);
            if !skipping {
                out.push(' ');
            }
            continue;
        }

        if let Some((body_start, hashes)) = match_raw_string_open(bytes, i) {
            let end = scan_raw_string_end(bytes, body_start, hashes);
            if skipping {
                emit_newlines(&mut out, &raw[i..end]);
            } else {
                out.push_str(&raw[i..end]);
            }
            i = end;
            continue;
        }

        if bytes[i] == b'"' {
            let end = scan_quoted_string_end(bytes, i);
            if skipping {
                emit_newlines(&mut out, &raw[i..end]);
            } else {
                out.push_str(&raw[i..end]);
            }
            i = end;
            continue;
        }

        if bytes[i] == b'\'' {
            if let Some(end) = match_char_literal_end(raw, i) {
                if skipping {
                    emit_newlines(&mut out, &raw[i..end]);
                } else {
                    out.push_str(&raw[i..end]);
                }
                i = end;
                continue;
            }
        }

        if !skipping {
            if let Some(end) = match_cfg_test_attr(bytes, i) {
                emit_newlines(&mut out, &raw[i..end]);
                skip = SkipState::AwaitingItem {
                    kind: TargetKind::prefix(),
                    brace_depth: 0,
                    bracket_depth: 0,
                    paren_depth: 0,
                };
                i = end;
                continue;
            }
        }

        if let SkipState::AwaitingItem {
            kind: TargetKind::Prefix { saw_const, saw_extern, saw_union, saw_macro_rules, saw_fn, .. },
            brace_depth: 0,
            bracket_depth: 0,
            paren_depth: 0,
        } = skip
        {
            if let Some(ident_end) = scan_ident_end(raw, i) {
                let ident = &raw[i..ident_end];
                let next_kind = classify_prefix_ident(ident, saw_const, saw_extern, saw_union, saw_macro_rules, saw_fn);
                skip = SkipState::AwaitingItem { kind: next_kind, brace_depth: 0, bracket_depth: 0, paren_depth: 0 };
                i = ident_end;
                continue;
            }
        }

        let ch = raw[i..].chars().next().expect("valid utf-8");
        let next_i = i + ch.len_utf8();
        match skip {
            SkipState::None => out.push(ch),
            SkipState::AwaitingItem { mut kind, mut brace_depth, mut bracket_depth, mut paren_depth } => {
                if ch == '\n' {
                    out.push('\n');
                }
                let at_depth_zero = brace_depth == 0 && bracket_depth == 0 && paren_depth == 0;
                match ch {
                    '[' => {
                        if at_depth_zero {
                            if let TargetKind::Prefix { after_hash, .. } = kind {
                                kind = if after_hash { TargetKind::prefix() } else { TargetKind::NonItem };
                            }
                        }
                        bracket_depth += 1;
                    }
                    ']' => {
                        if bracket_depth > 0 {
                            bracket_depth -= 1;
                        } else if brace_depth == 0 && paren_depth == 0 {
                            out.push(']');
                            skip = SkipState::None;
                            i = next_i;
                            continue;
                        }
                    }
                    '(' => {
                        if at_depth_zero {
                            if let TargetKind::Prefix { after_pub, saw_fn, .. } = kind {
                                kind = if after_pub && !saw_fn { TargetKind::prefix() } else { TargetKind::NonItem };
                            }
                        }
                        paren_depth += 1;
                    }
                    ')' => {
                        if paren_depth > 0 {
                            paren_depth -= 1;
                        } else if brace_depth == 0 && bracket_depth == 0 {
                            out.push(')');
                            skip = SkipState::None;
                            i = next_i;
                            continue;
                        }
                    }
                    '{' => {
                        if at_depth_zero {
                            if matches!(kind, TargetKind::Semicolon) {
                                brace_depth = 1;
                            } else {
                                skip = SkipState::InBraces(1);
                                i = next_i;
                                continue;
                            }
                        } else {
                            brace_depth += 1;
                        }
                    }
                    '}' => {
                        if brace_depth > 0 {
                            brace_depth -= 1;
                        } else if bracket_depth == 0 && paren_depth == 0 {
                            out.push('}');
                            skip = SkipState::None;
                            i = next_i;
                            continue;
                        }
                    }
                    ';' if at_depth_zero => {
                        out.push(' ');
                        skip = SkipState::None;
                        i = next_i;
                        continue;
                    }
                    ',' if at_depth_zero && matches!(kind, TargetKind::Prefix { .. } | TargetKind::NonItem) => {
                        out.push(',');
                        skip = SkipState::None;
                        i = next_i;
                        continue;
                    }
                    '#' if at_depth_zero && matches!(kind, TargetKind::Prefix { .. }) => {
                        kind = TargetKind::Prefix {
                            after_hash: true,
                            after_pub: false,
                            saw_const: false,
                            saw_extern: false,
                            saw_union: false,
                            saw_macro_rules: false,
                            saw_fn: false,
                        };
                    }
                    '!' if at_depth_zero && matches!(kind, TargetKind::Prefix { saw_macro_rules: true, .. }) => {
                        kind = TargetKind::BraceOrSemicolon;
                    }
                    c if at_depth_zero && !c.is_ascii_whitespace() => {
                        if matches!(kind, TargetKind::Prefix { .. }) {
                            kind = TargetKind::NonItem;
                        }
                    }
                    _ => {}
                }
                skip = SkipState::AwaitingItem { kind, brace_depth, bracket_depth, paren_depth };
            }
            SkipState::InBraces(mut depth) => {
                if ch == '\n' {
                    out.push('\n');
                }
                match ch {
                    '{' => depth += 1,
                    '}' => depth = depth.saturating_sub(1),
                    _ => {}
                }
                if depth == 0 {
                    out.push(' ');
                    skip = SkipState::None;
                } else {
                    skip = SkipState::InBraces(depth);
                }
            }
        }
        i = next_i;
    }
    out
}

// ------------------------------------------------------------------ Literal UI text scanner

/// `(method_name, zero_based_label_arg_index)` for every `PanelUi` text helper.
const PANEL_UI_LABEL_METHODS: &[(&str, usize)] = &[
    ("heading", 1),
    ("text", 1),
    ("status_chip", 2),
    ("status_chip_with_pattern", 3),
    ("button", 1),
    ("button_sized", 1),
    ("viewport_slot", 1),
    ("viewport_slot_sized", 1),
    ("tree", 1),
    ("tree_item", 1),
    ("tree_item_sized", 1),
    ("table", 1),
    ("column_header", 1),
    ("row_header", 1),
    ("table_cell", 1),
    ("table_cell_styled", 1),
    ("ax_action", 1),
    ("ax_action_disabled", 1),
    ("ax_action_button", 1),
    ("ax_button_described", 1),
    ("ax_value_of_record", 1),
    ("ax_value_of_record_group", 1),
    ("ax_not_decidable", 1),
    ("ax_catalogued_state", 1),
    ("ax_explanation", 1),
    ("ax_status_chip", 2),
    ("ax_status_chip_described", 2),
    ("ax_basis_chip", 1),
    ("ax_text_field", 1),
    ("ax_text_field_described", 1),
    ("ax_checkbox", 1),
    ("ax_checkbox_described", 1),
    ("ax_combobox", 1),
    ("ax_combobox_described", 1),
    ("ax_group", 1),
    ("ax_list", 1),
    ("ax_list_item", 1),
    ("ax_list_item_described", 1),
    ("ax_live_status", 1),
    ("ax_tree_item", 1),
    ("ax_tree_item_container", 1),
    ("ax_table_row", 1),
];

fn line_number_at(s: &str, byte_idx: usize) -> usize {
    1 + s[..byte_idx].bytes().filter(|&b| b == b'\n').count()
}

fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
    while bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
        i += 1;
    }
    i
}

/// Extracts top-level comma-separated arguments inside `(...)` starting at `open_paren`.
fn extract_call_args(prod: &str, open_paren: usize) -> Option<Vec<(usize, &str)>> {
    let bytes = prod.as_bytes();
    if bytes.get(open_paren) != Some(&b'(') {
        return None;
    }
    let mut args = Vec::new();
    let mut i = open_paren + 1;
    let mut arg_start = i;
    let mut paren_depth = 1usize;
    let mut brace_depth = 0usize;
    let mut bracket_depth = 0usize;

    while i < bytes.len() {
        if let Some((body_start, hashes)) = match_raw_string_open(bytes, i) {
            i = scan_raw_string_end(bytes, body_start, hashes);
            continue;
        }
        if bytes[i] == b'"' {
            i = scan_quoted_string_end(bytes, i);
            continue;
        }
        if bytes[i] == b'\'' {
            if let Some(end) = match_char_literal_end(prod, i) {
                i = end;
                continue;
            }
        }
        match bytes[i] {
            b'(' => paren_depth += 1,
            b')' => {
                paren_depth -= 1;
                if paren_depth == 0 {
                    let trimmed_start = skip_ws(bytes, arg_start);
                    let slice = prod[trimmed_start..i].trim();
                    if !slice.is_empty() {
                        args.push((trimmed_start, slice));
                    }
                    return Some(args);
                }
            }
            b'{' => brace_depth += 1,
            b'}' => brace_depth = brace_depth.saturating_sub(1),
            b'[' => bracket_depth += 1,
            b']' => bracket_depth = bracket_depth.saturating_sub(1),
            b',' if paren_depth == 1 && brace_depth == 0 && bracket_depth == 0 => {
                let trimmed_start = skip_ws(bytes, arg_start);
                let slice = prod[trimmed_start..i].trim();
                args.push((trimmed_start, slice));
                arg_start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn starts_with_string_literal(expr: &str) -> bool {
    let t = expr.trim_start();
    if t.starts_with('"') {
        return true;
    }
    match_raw_string_open(t.as_bytes(), 0).is_some()
}

fn starts_with_format_macro(expr: &str) -> bool {
    let t = expr.trim_start();
    for prefix in ["format", "std::format", "::std::format", "alloc::format", "::alloc::format"] {
        if let Some(rest) = t.strip_prefix(prefix) {
            if rest.trim_start().starts_with('!') {
                return true;
            }
        }
    }
    false
}

fn is_forbidden_ui_text_expr(expr: &str) -> Option<&'static str> {
    let t = expr.trim();
    if starts_with_string_literal(t) {
        return Some("string literal passed directly as UI text");
    }
    if starts_with_format_macro(t) {
        return Some("format!(...) passed directly as UI text");
    }
    if let Some(idx) = t.find("from_content") {
        let after_ident = idx + "from_content".len();
        let valid_boundary = (idx == 0
            || !(t.as_bytes()[idx - 1].is_ascii_alphanumeric() || t.as_bytes()[idx - 1] == b'_'))
            && !t.as_bytes().get(after_ident).is_some_and(|&b| b.is_ascii_alphanumeric() || b == b'_');
        if valid_boundary {
            let after = skip_ws(t.as_bytes(), after_ident);
            if t.as_bytes().get(after) == Some(&b'(') {
                if let Some(inner) = extract_call_args(t, after) {
                    if let Some((_, a)) = inner.first() {
                        if starts_with_string_literal(a) {
                            return Some("literal UI text smuggled via UntrustedText::from_content(\"...\")");
                        }
                        if starts_with_format_macro(a) {
                            return Some("formatted UI text smuggled via UntrustedText::from_content(format!(...))");
                        }
                    }
                }
            }
        }
    }
    if let Some(idx) = t.find("LocalizedText") {
        let after_ident = idx + "LocalizedText".len();
        let valid_boundary = (idx == 0
            || !(t.as_bytes()[idx - 1].is_ascii_alphanumeric() || t.as_bytes()[idx - 1] == b'_'))
            && !t.as_bytes().get(after_ident).is_some_and(|&b| b.is_ascii_alphanumeric() || b == b'_');
        if valid_boundary {
            let after = skip_ws(t.as_bytes(), after_ident);
            if t.as_bytes().get(after..).is_some_and(|s| s.starts_with(b"::")) {
                let after_colons = skip_ws(t.as_bytes(), after + 2);
                if t.as_bytes().get(after_colons..).is_some_and(|s| s.starts_with(b"new")) {
                    let after_new = after_colons + "new".len();
                    if !t.as_bytes().get(after_new).is_some_and(|&b| b.is_ascii_alphanumeric() || b == b'_') {
                        let open = skip_ws(t.as_bytes(), after_new);
                        if t.as_bytes().get(open) == Some(&b'(') {
                            if let Some(inner) = extract_call_args(t, open) {
                                if let Some((_, a)) = inner.get(1) {
                                    if starts_with_string_literal(a) {
                                        return Some("literal UI text smuggled via LocalizedText::new(..., \"...\")");
                                    }
                                    if starts_with_format_macro(a) {
                                        return Some(
                                            "formatted UI text smuggled via LocalizedText::new(..., format!(...))",
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

fn scan_source_for_literal_ui_text(raw: &str, check_ax_constructors: bool) -> Vec<(usize, String)> {
    let prod = production_source(raw);
    let bytes = prod.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;

    while i < bytes.len() {
        // Skip string/raw-string/char literals so text inside strings never triggers false matches.
        if let Some((body_start, hashes)) = match_raw_string_open(bytes, i) {
            i = scan_raw_string_end(bytes, body_start, hashes);
            continue;
        }
        if bytes[i] == b'"' {
            i = scan_quoted_string_end(bytes, i);
            continue;
        }
        if bytes[i] == b'\'' {
            if let Some(end) = match_char_literal_end(&prod, i) {
                i = end;
                continue;
            }
        }

        // 1. Check `.method(...)` for every PanelUi text helper.
        if bytes[i] == b'.' {
            let ident_start = skip_ws(bytes, i + 1);
            if let Some(ident_end) = scan_ident_end(&prod, ident_start) {
                let method = &prod[ident_start..ident_end];
                if let Some(&(_, label_arg_idx)) = PANEL_UI_LABEL_METHODS.iter().find(|&&(m, _)| m == method) {
                    let open = skip_ws(bytes, ident_end);
                    if bytes.get(open) == Some(&b'(') {
                        if let Some(args) = extract_call_args(&prod, open) {
                            if let Some(&(arg_byte, arg_expr)) = args.get(label_arg_idx) {
                                if let Some(reason) = is_forbidden_ui_text_expr(arg_expr) {
                                    out.push((
                                        line_number_at(&prod, arg_byte),
                                        format!("PanelUi::{method}(): {reason}"),
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }

        // 2. Check `UntrustedText::from_content(<literal|format!>)` smuggling in production shell chrome.
        if bytes[i..].starts_with(b"UntrustedText")
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
        {
            let after = skip_ws(bytes, i + "UntrustedText".len());
            if bytes.get(after..).is_some_and(|s| s.starts_with(b"::")) {
                let after_colons = skip_ws(bytes, after + 2);
                if bytes.get(after_colons..).is_some_and(|s| s.starts_with(b"from_content")) {
                    let after_fn = after_colons + "from_content".len();
                    if !bytes.get(after_fn).is_some_and(|&b| b.is_ascii_alphanumeric() || b == b'_') {
                        let open = skip_ws(bytes, after_fn);
                        if bytes.get(open) == Some(&b'(') {
                            if let Some(args) = extract_call_args(&prod, open) {
                                if let Some(&(arg_byte, arg_expr)) = args.first() {
                                    if starts_with_string_literal(arg_expr) {
                                        out.push((
                                            line_number_at(&prod, arg_byte),
                                            "UntrustedText::from_content(\"...\") with string literal in shell chrome"
                                                .to_string(),
                                        ));
                                    } else if starts_with_format_macro(arg_expr) {
                                        out.push((
                                            line_number_at(&prod, arg_byte),
                                            "UntrustedText::from_content(format!(...)) with formatted literal in shell chrome"
                                                .to_string(),
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // 2b. Check `LocalizedText::new(..., <literal|format!>)` smuggling in production sources.
        if bytes[i..].starts_with(b"LocalizedText")
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
        {
            let after = skip_ws(bytes, i + "LocalizedText".len());
            if bytes.get(after..).is_some_and(|s| s.starts_with(b"::")) {
                let after_colons = skip_ws(bytes, after + 2);
                if bytes.get(after_colons..).is_some_and(|s| s.starts_with(b"new")) {
                    let after_new = after_colons + "new".len();
                    if !bytes.get(after_new).is_some_and(|&b| b.is_ascii_alphanumeric() || b == b'_') {
                        let open = skip_ws(bytes, after_new);
                        if bytes.get(open) == Some(&b'(') {
                            if let Some(args) = extract_call_args(&prod, open) {
                                if let Some(&(arg_byte, arg_expr)) = args.get(1) {
                                    if starts_with_string_literal(arg_expr) {
                                        out.push((
                                            line_number_at(&prod, arg_byte),
                                            "LocalizedText::new(..., \"...\") called with hardcoded string literal"
                                                .to_string(),
                                        ));
                                    } else if starts_with_format_macro(arg_expr) {
                                        out.push((
                                            line_number_at(&prod, arg_byte),
                                            "LocalizedText::new(..., format!(...)) called with formatted literal"
                                                .to_string(),
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // 3. In `src/dock/` and `src/export.rs`, forbid literal or formatted UI display names in AxNodeSpec/AxTreeBuilder.
        if check_ax_constructors && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_')) {
            if bytes[i..].starts_with(b"AxNodeSpec") {
                let after = skip_ws(bytes, i + "AxNodeSpec".len());
                if bytes.get(after..).is_some_and(|s| s.starts_with(b"::")) {
                    let after_colons = skip_ws(bytes, after + 2);
                    if bytes.get(after_colons..).is_some_and(|s| s.starts_with(b"new")) {
                        let after_new = after_colons + 3;
                        if !bytes.get(after_new).is_some_and(|&b| b.is_ascii_alphanumeric() || b == b'_') {
                            let open = skip_ws(bytes, after_new);
                            if bytes.get(open) == Some(&b'(') {
                                if let Some(args) = extract_call_args(&prod, open) {
                                    if let Some(&(arg_byte, arg_expr)) = args.get(2) {
                                        if starts_with_string_literal(arg_expr) {
                                            out.push((
                                                line_number_at(&prod, arg_byte),
                                                "AxNodeSpec::new() called with hardcoded literal UI name".to_string(),
                                            ));
                                        } else if starts_with_format_macro(arg_expr) {
                                            out.push((
                                                line_number_at(&prod, arg_byte),
                                                "AxNodeSpec::new() called with format!(...) UI name".to_string(),
                                            ));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            } else if bytes[i..].starts_with(b"AxTreeBuilder") {
                let after = skip_ws(bytes, i + "AxTreeBuilder".len());
                if bytes.get(after..).is_some_and(|s| s.starts_with(b"::")) {
                    let after_colons = skip_ws(bytes, after + 2);
                    let ctor_len = if bytes.get(after_colons..).is_some_and(|s| s.starts_with(b"with_capacity")) {
                        Some("with_capacity".len())
                    } else if bytes.get(after_colons..).is_some_and(|s| s.starts_with(b"new")) {
                        Some("new".len())
                    } else {
                        None
                    };
                    if let Some(clen) = ctor_len {
                        let after_ctor = after_colons + clen;
                        if !bytes.get(after_ctor).is_some_and(|&b| b.is_ascii_alphanumeric() || b == b'_') {
                            let open = skip_ws(bytes, after_ctor);
                            if bytes.get(open) == Some(&b'(') {
                                if let Some(args) = extract_call_args(&prod, open) {
                                    if let Some(&(arg_byte, arg_expr)) = args.first() {
                                        if starts_with_string_literal(arg_expr) {
                                            out.push((
                                                line_number_at(&prod, arg_byte),
                                                "AxTreeBuilder constructor called with hardcoded literal window title"
                                                    .to_string(),
                                            ));
                                        } else if starts_with_format_macro(arg_expr) {
                                            out.push((
                                                line_number_at(&prod, arg_byte),
                                                "AxTreeBuilder constructor called with format!(...) window title"
                                                    .to_string(),
                                            ));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        let ch = prod[i..].chars().next().expect("valid utf-8");
        i += ch.len_utf8();
    }

    out.sort_by_key(|(line_no, _)| *line_no);
    out.dedup();
    out
}

#[test]
fn no_literal_ui_text_in_fid_shell_production_sources() {
    let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let l10n_catalog_path = src_dir.join("theme").join("l10n.rs");
    assert!(l10n_catalog_path.is_file(), "expected bundled l10n catalog at {}", l10n_catalog_path.display());

    let mut files = Vec::new();
    collect_rs_files(&src_dir, &mut files);
    assert!(files.len() >= 10, "expected all fid-shell modules under {}", src_dir.display());

    let mut violations = Vec::new();
    for path in files {
        if path == l10n_catalog_path {
            continue;
        }
        let rel = path.strip_prefix(&src_dir).unwrap_or(&path);
        let check_ax = rel.starts_with("dock") || rel.starts_with("tree") || rel == Path::new("export.rs");
        let raw = fs::read_to_string(&path).expect("read rust source");
        for (line_no, msg) in scan_source_for_literal_ui_text(&raw, check_ax) {
            violations.push(format!("{}:{}: {msg}", path.display(), line_no));
        }
    }

    assert!(
        violations.is_empty(),
        "REQ-VIZ.SHELL.THEME.L10N-001 / AC-3 literal UI text violations found:\n{}",
        violations.join("\n")
    );
}

#[test]
fn ac3_lint_rejects_test_panel_with_hardcoded_ui_label_naming_file_and_line() {
    let synthetic_panel = r#"
fn render_bad_panel(ui: &mut PanelUi, id: MessageId, x: usize, rendered: &str) {
    let msg = MessageId::parse("panel.good.title").unwrap();
    ui.heading("ok_hdr", msg, None);
    ui.text("k", "Hardcoded label", UiStyleToken::TextPrimary, UiStyleToken::SurfaceBase);
    ui.button("btn", format!("Count: {}", 5), None, "enabled");
    ui.status_chip("st", "[OK]", "HARDCODED STATUS", UiStyleToken::StatusConforms, UiStyleToken::SurfaceBase);
    ui.button("smuggle", UntrustedText::from_content("Smuggled Chrome"), None, "enabled");
    let _ok_localized = LocalizedText::new(id.clone(), rendered);
    let _bad_loc_lit = LocalizedText::new(id.clone(), "Hardcoded");
    ui.button("loc_fmt", LocalizedText::new(id, format!("Hardcoded {}", x)), None, "enabled");
    ui.button("untrusted_fmt", UntrustedText::from_content(format!("Hi {}", x)), None, "enabled");
    let _bad_ax_spec = AxNodeSpec::new("shell.tb", AxRole::Toolbar, format!("Toolbar {}", x));
    let _bad_ax_new = AxTreeBuilder::new(format!("Window {}", x), AxBounds::ZERO);
    let _bad_ax_cap = AxTreeBuilder::with_capacity(format!("Window {}", x), AxBounds::ZERO, 8);
}
"#;

    let hits = scan_source_for_literal_ui_text(synthetic_panel, true);
    let formatted: Vec<String> = hits.iter().map(|(line, msg)| format!("test_bad_panel.rs:{line}: {msg}")).collect();

    assert!(
        formatted.iter().any(|s| s.starts_with("test_bad_panel.rs:5:") && s.contains("PanelUi::text")),
        "AC-3 must catch ui.text(\"k\", \"Hardcoded label\", ...) at line 5, got:\n{}",
        formatted.join("\n")
    );
    assert!(
        formatted.iter().any(|s| s.starts_with("test_bad_panel.rs:6:") && s.contains("format!")),
        "must catch format!(...) at line 6, got:\n{}",
        formatted.join("\n")
    );
    assert!(
        formatted.iter().any(|s| s.starts_with("test_bad_panel.rs:7:") && s.contains("PanelUi::status_chip")),
        "must catch status_chip literal at line 7, got:\n{}",
        formatted.join("\n")
    );
    assert!(
        formatted.iter().any(|s| s.starts_with("test_bad_panel.rs:8:") && s.contains("from_content")),
        "must catch UntrustedText::from_content literal smuggling at line 8, got:\n{}",
        formatted.join("\n")
    );
    assert!(
        !hits.iter().any(|(line, _)| *line == 4 || *line == 9),
        "valid MessageId call (line 4) and variable LocalizedText::new (line 9) must not trigger false positives, got:\n{}",
        formatted.join("\n")
    );
    assert!(
        formatted.iter().any(|s| s.starts_with("test_bad_panel.rs:10:") && s.contains("LocalizedText::new")),
        "must catch LocalizedText::new(id, \"Hardcoded\") at exact line 10, got:\n{}",
        formatted.join("\n")
    );
    assert!(
        formatted.iter().any(|s| s.starts_with("test_bad_panel.rs:11:") && s.contains("LocalizedText::new")),
        "must catch LocalizedText::new(id, format!(...)) at exact line 11, got:\n{}",
        formatted.join("\n")
    );
    assert!(
        formatted
            .iter()
            .any(|s| s.starts_with("test_bad_panel.rs:12:") && s.contains("from_content") && s.contains("format!")),
        "must catch UntrustedText::from_content(format!(\"Hi {{}}\", x)) at exact line 12, got:\n{}",
        formatted.join("\n")
    );
    assert!(
        formatted.iter().any(|s| s.starts_with("test_bad_panel.rs:13:") && s.contains("AxNodeSpec::new")),
        "must catch AxNodeSpec::new(..., format!(...)) at exact line 13, got:\n{}",
        formatted.join("\n")
    );
    assert!(
        formatted.iter().any(|s| s.starts_with("test_bad_panel.rs:14:") && s.contains("AxTreeBuilder")),
        "must catch AxTreeBuilder::new(format!(...), ...) at exact line 14, got:\n{}",
        formatted.join("\n")
    );
    assert!(
        formatted.iter().any(|s| s.starts_with("test_bad_panel.rs:15:") && s.contains("AxTreeBuilder")),
        "must catch AxTreeBuilder::with_capacity(format!(...), ...) at exact line 15, got:\n{}",
        formatted.join("\n")
    );
}

#[test]
fn lint_ignores_comments_and_cfg_test_but_catches_code_after_cfg_test() {
    let src = r##"
// Comment: ui.text("k", "Not code", a, b);
/* Block comment: ui.button("b", "Also not code", None, "enabled"); */
#[cfg(test)]
fn test_only_helper(ui: &mut PanelUi) {
    ui.text("ok_in_test", "Allowed in #[cfg(test)]", a, b);
    let _ = UntrustedText::from_content("Allowed in test");
}

fn prod_after_test(ui: &mut PanelUi, entity_name: &str) {
    ui.tree_item("ent", UntrustedText::from_content(entity_name), "ok", false);
    ui.heading("leak", r#"Raw Literal Heading"#, None);
    let _ = AxNodeSpec::new("shell.toolbar", AxRole::Toolbar, "Hardcoded Toolbar");
}
"##;

    let hits = scan_source_for_literal_ui_text(src, true);
    assert_eq!(hits.len(), 2, "expected exactly lines 12 and 13 to fail, got {hits:?}");
    assert_eq!(hits[0].0, 12);
    assert!(hits[0].1.contains("PanelUi::heading"));
    assert_eq!(hits[1].0, 13);
    assert!(hits[1].1.contains("AxNodeSpec::new"));
}
