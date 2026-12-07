//! Day-1 `VIZ.SHELL.THEME.TOKENS` AC-5 hygiene guard: verifies that zero literal color values
//! (`Color32::from_rgb`, `Rgb8 {`, `Rgba {`, or `#rrggbb` hex literals) exist anywhere in
//! `crates/fid-shell/src/` outside the single isolated mapping module `src/theme/map.rs`.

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TargetKind {
    /// Reading optional chained `#[...]` outer attributes and visibility/item modifiers
    /// (`pub`, `pub(...)`, `default`, `async`, `unsafe`, `auto`, `extern`, `const`, `union`,
    /// `macro_rules`, `fn`) before seeing the decisive target token.
    Prefix {
        after_hash: bool,
        after_pub: bool,
        saw_const: bool,
        saw_extern: bool,
        saw_union: bool,
        saw_macro_rules: bool,
        saw_fn: bool,
    },
    /// Item that terminates either with a balanced `{ ... }` body or a depth-0 `;`
    /// (`mod`, `fn <ident>`, `struct`, `enum`, `union`, `trait`, `impl`, `const fn <ident>`, `macro_rules!`).
    BraceOrSemicolon,
    /// Item or statement that terminates at a depth-0 `;`, tracking nested `{ ... }`
    /// initializers/use-trees (`const` non-`fn`, `static`, `type`, `use`, `let`, `extern crate`).
    Semicolon,
    /// Non-item target (struct field, enum variant, fn parameter, array/tuple element, match arm,
    /// expression/macro invocation): terminates at depth-0 `,`, `;`, closing delimiter, or `{ ... }`.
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
    /// Just saw `#[cfg(test)]`: classify and skip the single annotated target while honoring
    /// enclosing delimiter boundaries.
    AwaitingItem {
        kind: TargetKind,
        brace_depth: usize,
        bracket_depth: usize,
        paren_depth: usize,
    },
    /// Skipping a balanced `{ ... }` item/module/block body annotated by `#[cfg(test)]`.
    InBraces(usize),
}

fn emit_newlines(out: &mut String, slice: &str) {
    for b in slice.bytes() {
        if b == b'\n' {
            out.push('\n');
        }
    }
}

/// Checks whether `raw[i..]` begins a raw string (`r"..."`, `r#"..."#`, `br#"..."#`, `cr#"..."#`),
/// returning `(open_end, hash_count)` where `open_end` points just past the opening `"`.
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

/// Scans past a raw string whose opening `"` ended at `body_start` with `hashes` trailing `#`s.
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

/// Scans past a normal string literal whose opening `"` is at `quote_idx`.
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

/// Checks whether `raw[i..]` begins a Rust char/byte-char literal (`'a'`, `'−'`, `'\''`, `'\\'`,
/// `'\x27'`, `'\u{7d}'`), returning the index just past the closing `'`. Lifetimes (`'a`, `'static`)
/// return `None`.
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

/// Scans a Rust identifier (including raw identifiers like `r#type`) starting at byte index `i`.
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

/// Matches `#[cfg(test)]` (allowing arbitrary ASCII whitespace inside), returning end byte index.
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

/// Strips Rust line/block comments (with full string, raw-string, and char literal awareness)
/// and strips ONLY the single balanced item/field/variant/expression annotated by each
/// `#[cfg(test)]`, preserving newline positions so reported violation line numbers stay exact.
fn production_source(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0usize;
    let mut skip = SkipState::None;

    while i < bytes.len() {
        let skipping = skip != SkipState::None;

        // 1. Line comment: `// ...` until `\n` (not inside string/char literals).
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'/') {
            let start = i;
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            emit_newlines(&mut out, &raw[start..i]);
            continue;
        }

        // 2. Nested block comment: `/* ... */` (not inside string/char literals).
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

        // 3. Raw string literal (`r"..."`, `r#"..."#`, `br#"..."#`, `cr#"..."#`).
        if let Some((body_start, hashes)) = match_raw_string_open(bytes, i) {
            let end = scan_raw_string_end(bytes, body_start, hashes);
            if skipping {
                emit_newlines(&mut out, &raw[i..end]);
                if let SkipState::AwaitingItem {
                    kind: TargetKind::Prefix { saw_const, saw_extern, .. },
                    brace_depth: 0,
                    bracket_depth: 0,
                    paren_depth: 0,
                } = skip
                {
                    let next_kind = if saw_extern && bytes[i] == b'r' {
                        TargetKind::Prefix {
                            after_hash: false,
                            after_pub: false,
                            saw_const,
                            saw_extern: false,
                            saw_union: false,
                            saw_macro_rules: false,
                            saw_fn: false,
                        }
                    } else {
                        TargetKind::NonItem
                    };
                    skip =
                        SkipState::AwaitingItem { kind: next_kind, brace_depth: 0, bracket_depth: 0, paren_depth: 0 };
                }
            } else {
                out.push_str(&raw[i..end]);
            }
            i = end;
            continue;
        }

        // 4. Normal / byte / c string literal (`"..."`, `b"..."`, `c"..."`).
        if bytes[i] == b'"' {
            let end = scan_quoted_string_end(bytes, i);
            if skipping {
                emit_newlines(&mut out, &raw[i..end]);
                if let SkipState::AwaitingItem {
                    kind: TargetKind::Prefix { saw_const, saw_extern, .. },
                    brace_depth: 0,
                    bracket_depth: 0,
                    paren_depth: 0,
                } = skip
                {
                    let next_kind = if saw_extern {
                        TargetKind::Prefix {
                            after_hash: false,
                            after_pub: false,
                            saw_const,
                            saw_extern: false,
                            saw_union: false,
                            saw_macro_rules: false,
                            saw_fn: false,
                        }
                    } else {
                        TargetKind::NonItem
                    };
                    skip =
                        SkipState::AwaitingItem { kind: next_kind, brace_depth: 0, bracket_depth: 0, paren_depth: 0 };
                }
            } else {
                out.push_str(&raw[i..end]);
            }
            i = end;
            continue;
        }

        // 5. Char / byte-char literal (`'{'`, `'−'`, `'\''`, `'\\'`, `'\x27'`, `'\u{7d}'`),
        // leaving lifetimes (`'a`, `'static`) intact.
        if bytes[i] == b'\'' {
            if let Some(end) = match_char_literal_end(raw, i) {
                if skipping {
                    emit_newlines(&mut out, &raw[i..end]);
                    if let SkipState::AwaitingItem {
                        kind: TargetKind::Prefix { .. },
                        brace_depth: 0,
                        bracket_depth: 0,
                        paren_depth: 0,
                    } = skip
                    {
                        skip = SkipState::AwaitingItem {
                            kind: TargetKind::NonItem,
                            brace_depth: 0,
                            bracket_depth: 0,
                            paren_depth: 0,
                        };
                    }
                } else {
                    out.push_str(&raw[i..end]);
                }
                i = end;
                continue;
            }
        }

        // 6. Outer `#[cfg(test)]` attribute starts single-target skip when not already skipping.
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

        // 7. Regular code token: advance by identifier (when classifying prefix) or one UTF-8 scalar.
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
                            // Invariant (a): never leak out of an enclosing `[ ... ]`.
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
                            // Invariant (a): never leak out of an enclosing `( ... )`.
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
                            // Invariant (a): never leak out of an enclosing `{ ... }`.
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

/// Detects both 6-digit `#rrggbb` and 8-digit `#rrggbbaa` hex color literals (not followed by
/// another ASCII hex digit).
fn contains_hex_color_literal(line: &str) -> bool {
    let bytes = line.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'#' {
            let mut hex_len = 0usize;
            while i + 1 + hex_len < bytes.len() && bytes[i + 1 + hex_len].is_ascii_hexdigit() {
                hex_len += 1;
            }
            if hex_len == 6 || hex_len == 8 {
                return true;
            }
        }
    }
    false
}

fn contains_ident_pattern(line: &str, pat: &str) -> bool {
    let mut start = 0usize;
    while let Some(rel) = line[start..].find(pat) {
        let idx = start + rel;
        if !is_ident_char_before(line, idx) {
            return true;
        }
        let step = line[idx..].chars().next().map_or(1, char::len_utf8);
        start = idx + step;
    }
    false
}

fn is_ident_char_before(s: &str, idx: usize) -> bool {
    s[..idx].chars().next_back().is_some_and(|ch| ch.is_alphanumeric() || ch == '_')
}

/// Scans across the stripped production source buffer (including across newlines and whitespace)
/// for word-bounded `Rgb8 {`, `Rgba {`, `Color32 :: from_rgb*` / `from_rgba*`, and
/// `Duration :: from_{millis,secs,secs_f32,secs_f64,micros,nanos}` constructor patterns while
/// preserving exact 1-based line numbers.
fn scan_constructor_patterns(prod: &str, out: &mut Vec<(usize, String)>) {
    let bytes = prod.as_bytes();
    let skip_ws = |mut idx: usize| -> usize {
        while bytes.get(idx).is_some_and(u8::is_ascii_whitespace) {
            idx += 1;
        }
        idx
    };

    let mut line_no = 1usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            line_no += 1;
            i += 1;
            continue;
        }
        if !is_ident_char_before(prod, i) {
            let rest = &bytes[i..];
            if rest.starts_with(b"Rgb8") {
                if bytes.get(skip_ws(i + 4)) == Some(&b'{') {
                    out.push((line_no, "forbidden literal style token `Rgb8 {`".to_string()));
                }
            } else if rest.starts_with(b"Rgba") {
                if bytes.get(skip_ws(i + 4)) == Some(&b'{') {
                    out.push((line_no, "forbidden literal style token `Rgba {`".to_string()));
                }
            } else if rest.starts_with(b"Color32") {
                let after_ident = skip_ws(i + 7);
                if bytes.get(after_ident..).is_some_and(|s| s.starts_with(b"::")) {
                    let after_colons = skip_ws(after_ident + 2);
                    if bytes.get(after_colons..).is_some_and(|s| s.starts_with(b"from_rgba")) {
                        out.push((line_no, "forbidden literal style token `Color32::from_rgba*`".to_string()));
                    } else if bytes.get(after_colons..).is_some_and(|s| s.starts_with(b"from_rgb")) {
                        out.push((line_no, "forbidden literal style token `Color32::from_rgb`".to_string()));
                    }
                }
            } else if rest.starts_with(b"Duration") {
                let after_ident = skip_ws(i + 8);
                if bytes.get(after_ident..).is_some_and(|s| s.starts_with(b"::")) {
                    let after_colons = skip_ws(after_ident + 2);
                    let duration_methods: [&[u8]; 6] = [
                        b"from_millis",
                        b"from_secs_f32",
                        b"from_secs_f64",
                        b"from_secs",
                        b"from_micros",
                        b"from_nanos",
                    ];
                    if let Some(matched) = duration_methods.iter().find(|m| {
                        bytes.get(after_colons..).is_some_and(|s| {
                            s.starts_with(m) && !s.get(m.len()).is_some_and(|&b| b.is_ascii_alphanumeric() || b == b'_')
                        })
                    }) {
                        let name = std::str::from_utf8(matched).unwrap_or("from_*");
                        out.push((line_no, format!("forbidden literal motion token `Duration::{name}`")));
                    }
                }
            }
        }
        let ch = prod[i..].chars().next().expect("valid utf-8");
        i += ch.len_utf8();
    }
}

fn scan_source_for_violations(raw: &str) -> Vec<(usize, String)> {
    let prod = production_source(raw);
    let mut out = Vec::new();
    scan_constructor_patterns(&prod, &mut out);
    for (idx, line) in prod.lines().enumerate() {
        if contains_hex_color_literal(line) {
            out.push((idx + 1, "forbidden #rrggbb/#rrggbbaa hex color literal".to_string()));
        }
    }
    out.sort_by_key(|(line_no, _)| *line_no);
    out
}

#[test]
fn no_literal_colors_outside_theme_map_rs() {
    let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let map_path = src_dir.join("theme").join("map.rs");
    assert!(map_path.is_file(), "expected isolated token mapping module at {}", map_path.display());

    let mut files = Vec::new();
    collect_rs_files(&src_dir, &mut files);
    assert!(files.len() >= 8, "expected all fid-shell modules under {}", src_dir.display());

    let mut violations = Vec::new();
    for path in files {
        if path == map_path {
            continue;
        }
        let raw = fs::read_to_string(&path).expect("read rust source");
        for (line_no, msg) in scan_source_for_violations(&raw) {
            violations.push(format!("{}:{}: {msg}", path.display(), line_no));
        }
    }

    assert!(violations.is_empty(), "AC-5 literal style violations found:\n{}", violations.join("\n"));
}

#[test]
fn literal_style_detector_catches_real_color_literals() {
    assert!(contains_ident_pattern("let c = Color32::from_rgb(1, 2, 3);", "Color32::from_rgb"));
    assert!(contains_ident_pattern("let c = Rgb8 { r: 1, g: 2, b: 3 };", "Rgb8 {"));
    assert!(contains_ident_pattern("let c = gpui::Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };", "Rgba {"));
    assert!(!contains_ident_pattern("PresentedFrame::SoftwareRgba { rgba, size }", "Rgba {"));
    assert!(contains_hex_color_literal("let s = \"#1c1d1f\";"));
    assert!(contains_hex_color_literal("let s = \"#1c1d1f00\";"));
    assert!(!contains_hex_color_literal("let s = \"#1c1d1\";"));
    assert!(!contains_hex_color_literal("let s = \"#1c1d1f009\";"));
}

#[test]
fn production_source_scans_code_after_inline_cfg_test_and_handles_comment_like_strings() {
    // (a) Code AFTER an inline `#[cfg(test)] fn helper() { ... }` MUST still be audited.
    let src_after_cfg_test = r##"
fn before() {}

#[cfg(test)]
fn helper() {
    let ok_in_test = "#1c1d1f";
    let tricky_brace = "}";
    let tricky_char = '}';
}

fn production_after_helper() {
    let leak = "#ff0000";
}
"##;
    let hits = scan_source_for_violations(src_after_cfg_test);
    assert_eq!(hits.len(), 1, "expected exactly 1 violation after inline #[cfg(test)], got {hits:?}");
    assert_eq!(hits[0].0, 12, "line number of production leak must be preserved");

    // (b) `"https://example.com"` followed by `#ff0000` on the same line MUST be flagged,
    // and `"/*"` inside a string literal MUST NOT swallow subsequent lines.
    let src_url_and_block = r##"
fn urls_and_strings() {
    let url = "https://example.com"; let bad = "#ff0000";
    let open = "/*";
    let also_bad = "#1c1d1f00";
}
"##;
    let hits2 = scan_source_for_violations(src_url_and_block);
    assert_eq!(hits2.len(), 2, "expected both #ff0000 after https:// and #1c1d1f00 after \"/*\", got {hits2:?}");
    assert_eq!(hits2[0].0, 3);
    assert_eq!(hits2[1].0, 5);

    // (c) Real comments containing hex literals MUST stay ignored.
    let src_comment_only = r##"
// Comment mentioning #ff0000 and #1c1d1f00
/* Nested /* block #aabbcc */ comment #11223344 */
fn clean() -> &'static str { "https://example.com" }
"##;
    assert!(scan_source_for_violations(src_comment_only).is_empty());
}

#[test]
fn char_literal_escapes_and_unicode_do_not_corrupt_lexer() {
    // Direct unit checks for `match_char_literal_end`.
    assert_eq!(match_char_literal_end("'a'", 0), Some(3));
    assert_eq!(match_char_literal_end("'\\''", 0), Some(4));
    assert_eq!(match_char_literal_end("'\\\\'", 0), Some(4));
    assert_eq!(match_char_literal_end("'\\n'", 0), Some(4));
    assert_eq!(match_char_literal_end("'\\r'", 0), Some(4));
    assert_eq!(match_char_literal_end("'\\t'", 0), Some(4));
    assert_eq!(match_char_literal_end("'\\0'", 0), Some(4));
    assert_eq!(match_char_literal_end("'\\\"'", 0), Some(4));
    assert_eq!(match_char_literal_end("b'\\''", 1), Some(5));
    assert_eq!(match_char_literal_end("b'\\\\'", 1), Some(5));
    assert_eq!(match_char_literal_end("'\\x27'", 0), Some(6));
    assert_eq!(match_char_literal_end("b'\\xff'", 1), Some(7));
    assert_eq!(match_char_literal_end("'\\u{27}'", 0), Some(8));
    assert_eq!(match_char_literal_end("'\\u{10_FFFF}'", 0), Some(13));
    assert_eq!(match_char_literal_end("'\\u{1_2_3_4_5_6}'", 0), Some(17));
    assert_eq!(match_char_literal_end("'−'", 0), Some(5));
    assert_eq!(match_char_literal_end("'±'", 0), Some(4));
    assert_eq!(match_char_literal_end("'Ø'", 0), Some(4));

    // Lifetimes and malformed escapes MUST return `None`.
    assert_eq!(match_char_literal_end("'a ", 0), None);
    assert_eq!(match_char_literal_end("'static", 0), None);
    assert_eq!(match_char_literal_end("'_", 0), None);
    assert_eq!(match_char_literal_end("'\\x2'", 0), None);
    assert_eq!(match_char_literal_end("'\\xZZ'", 0), None);
    assert_eq!(match_char_literal_end("'\\u{}'", 0), None);
    assert_eq!(match_char_literal_end("'\\u{_27}'", 0), None);
    assert_eq!(match_char_literal_end("'\\u{1234567}'", 0), None);
    assert_eq!(match_char_literal_end("'\\\n'", 0), None);

    // Fake block-comment attacks paired with `'\\'`, `b'\\'`, `'\''`, `b'\''`, `'\x27'`,
    // `'\u{27}'`, and multi-byte UTF-8 char literals (`'−'`, `'±'`, `'Ø'`).
    let cases = [
        (
            "atk01_backslash_char_fake_block_comment",
            r##"pub fn atk01() -> &'static str {
    let _bs = '\\'; let _s = "x'/*"; let bad = "#ff0000"; let _end = "*/";
    bad
}"##,
            2,
        ),
        (
            "atk02_byte_backslash_char_fake_block_comment",
            r##"pub fn atk02() -> &'static str {
    let _bs = b'\\'; let _s = "x'/*"; let bad = "#ff0000"; let _end = "*/";
    bad
}"##,
            2,
        ),
        (
            "atk03_escaped_single_quote_pair_fake_block_comment",
            r##"pub fn atk03() -> &'static str {
    let _q = ('\'','"'); let _s = "/*"; let bad = "#ff0000"; let _end = "*/";
    bad
}"##,
            2,
        ),
        (
            "e5_byte_escaped_quote_pair_fake_block_comment",
            r##"pub fn e5() -> &'static str {
    let _q = (b'\'',b'"'); let _s = "/*"; let bad = "#ff0000"; let _end = "*/";
    bad
}"##,
            2,
        ),
        (
            "hex_escape_quote_pair_fake_block_comment",
            r##"pub fn hex_esc() -> &'static str {
    let _q = ('\x27','"'); let _s = "/*"; let bad = "#ff0000"; let _end = "*/";
    bad
}"##,
            2,
        ),
        (
            "unicode_escape_quote_pair_fake_block_comment",
            r##"pub fn uni_esc() -> &'static str {
    let _q = ('\u{27}','"'); let _s = "/*"; let bad = "#ff0000"; let _end = "*/";
    bad
}"##,
            2,
        ),
        (
            "multibyte_utf8_char_literals_fake_block_comment",
            r##"pub fn utf8_chars() -> &'static str {
    let _m = ('−', '±', 'Ø'); let _s = "x'/*"; let bad = "#ff0000"; let _end = "*/";
    bad
}"##,
            2,
        ),
        (
            "cfg_test_backslash_and_quote_with_brace_char",
            r##"#[cfg(test)]
fn test_helper() {
    let _a = ['\'', '\\', '{'];
    let _ok = "#00ff00";
}
pub fn prod_after<'a>(_s: &'a str) -> &'static str {
    "#ff0000"
}"##,
            7,
        ),
    ];

    for (name, src, expected_line) in cases {
        let hits = scan_source_for_violations(src);
        assert_eq!(hits.len(), 1, "case `{name}` must detect exact 1 violation, got {hits:?}");
        assert_eq!(hits[0].0, expected_line, "case `{name}` line number mismatch: got {hits:?}");
    }
}

#[test]
fn cfg_test_non_item_and_item_targets_do_not_swallow_production_code() {
    // Realistic struct field followed by impl block (must catch BOTH leaks on exact lines).
    let realistic_struct_field_then_impl = r##"pub struct PanelState {
    pub title: &'static str,
    #[cfg(test)]
    pub test_counter: usize,
}

impl PanelState {
    pub fn render_bad_color(&self) -> &'static str {
        "#ff0000"
    }
    pub fn render_bad_alpha(&self) -> &'static str {
        "#1c1d1f00"
    }
}"##;
    let hits = scan_source_for_violations(realistic_struct_field_then_impl);
    assert_eq!(hits.len(), 2, "expected 2 leaks in impl after #[cfg(test)] field, got {hits:?}");
    assert_eq!(hits[0].0, 9);
    assert_eq!(hits[1].0, 12);

    let single_hit_cases = [
        (
            "atk04_struct_field_then_fn",
            r##"pub struct S {
    #[cfg(test)]
    pub x: usize,
}
pub fn bad() -> &'static str {
    "#ff0000"
}"##,
            6,
        ),
        (
            "e3_last_struct_field_no_comma_then_impl",
            r##"pub struct S {
    pub title: &'static str,
    #[cfg(test)]
    pub test_counter: usize
}
impl S {
    pub fn bad(&self) -> &'static str {
        "#ff0000"
    }
}"##,
            8,
        ),
        (
            "struct_pub_crate_btreemap_field_then_impl",
            r##"use std::collections::BTreeMap;
pub struct S {
    #[cfg(test)]
    pub(crate) field: BTreeMap<String, usize>,
    #[cfg(test)]
    pub r#type: usize,
    #[cfg(test)]
    pub union: usize,
    #[cfg(test)]
    pub default: usize,
}
impl S {
    pub fn bad(&self) -> &'static str {
        "#ff0000"
    }
}"##,
            14,
        ),
        (
            "atk05_enum_unit_tuple_struct_variants_then_fn",
            r##"pub enum E {
    #[cfg(test)]
    Unit,
    #[cfg(test)]
    Tuple(u32, u32),
    #[cfg(test)]
    Struct { x: u32, y: u32 },
    #[cfg(test)]
    LastNoComma
}
pub fn bad() -> &'static str {
    "#ff0000"
}"##,
            12,
        ),
        (
            "e4_cfg_test_fn_param_with_comma",
            r##"pub fn f(
    a: usize,
    #[cfg(test)]
    _test_param: usize,
) -> &'static str {
    let _ = a;
    "#ff0000"
}"##,
            7,
        ),
        (
            "e4_cfg_test_fn_param_without_comma",
            r##"pub fn f(
    a: usize,
    #[cfg(test)]
    _test_param: usize
) -> &'static str {
    let _ = a;
    "#ff0000"
}"##,
            7,
        ),
        (
            "atk06_array_element_with_comma",
            r##"pub const ARR: &[&str] = &[
    #[cfg(test)]
    "#00ff00",
    "#ff0000",
];"##,
            4,
        ),
        (
            "atk06_last_array_element_without_comma",
            r##"pub const ARR: &[&str] = &[
    "ok",
    #[cfg(test)]
    "#00ff00"
];
pub const BAD: &str = "#ff0000";"##,
            6,
        ),
        (
            "match_guard_comparison_does_not_swallow_sibling",
            r##"pub fn cmp_match(a: usize, b: usize) -> &'static str {
    match (a, b) {
        #[cfg(test)]
        (x, y) if x < y => "#00ff00",
        _ => "#ff0000",
    }
}"##,
            5,
        ),
        (
            "tuple_elements_with_and_without_comma",
            r##"pub fn tup() -> &'static str {
    let _a = (
        #[cfg(test)]
        "#00ff00",
        "ok",
    );
    let _b = (
        "ok",
        #[cfg(test)]
        "#112233"
    );
    "#ff0000"
}"##,
            12,
        ),
        (
            "atk07_match_arm_expr_and_block",
            r##"pub fn f(x: u8) -> &'static str {
    match x {
        #[cfg(test)]
        1 => "#00ff00",
        #[cfg(test)]
        2 => {
            "#112233"
        }
        _ => "#ff0000",
    }
}"##,
            9,
        ),
        (
            "match_last_arm_no_comma_then_prod_fn",
            r##"pub fn clean(x: u8) -> &'static str {
    match x {
        0 => "ok",
        #[cfg(not(test))]
        _ => "fallback",
        #[cfg(test)]
        _ => "#00ff00"
    }
}
pub fn prod_bad() -> &'static str {
    "#ff0000"
}"##,
            11,
        ),
        (
            "cfg_test_const_fn_and_const_unsafe_fn",
            r##"#[cfg(test)]
pub const fn test_const_fn() -> &'static str {
    "#00ff00"
}
#[cfg(test)]
pub const unsafe fn test_const_unsafe_fn() -> &'static str {
    "#112233"
}
pub fn prod_bad() -> &'static str {
    "#ff0000"
}"##,
            10,
        ),
        (
            "atk11_const_struct_init_and_tuple_pair",
            r##"pub struct T { pub a: u32 }
#[cfg(test)]
pub const S: T = T { a: 1 };
#[cfg(test)]
pub const PAIR: (T, &str) = (T { a: 1 }, "#00ff00");
pub fn prod_bad() -> &'static str {
    "#ff0000"
}"##,
            7,
        ),
        (
            "atk10_cfg_test_macro_invocations",
            r##"macro_rules! my_macro {
    ($a:expr, $b:expr) => { let _ = ($a, $b); };
}
pub fn f() -> &'static str {
    #[cfg(test)]
    my_macro!("#00ff00", "#112233");
    #[cfg(test)]
    my_macro! { "#223344", "#556677" }
    "#ff0000"
}"##,
            9,
        ),
        (
            "atk15_cfg_test_unit_struct",
            r##"#[cfg(test)]
pub struct Unit;
pub fn prod_bad() -> &'static str {
    "#ff0000"
}"##,
            4,
        ),
        (
            "atk16_cfg_test_tuple_struct",
            r##"#[cfg(test)]
pub struct Tuple(pub u32, pub u32);
pub fn prod_bad() -> &'static str {
    "#ff0000"
}"##,
            4,
        ),
        (
            "cfg_test_union_extern_use_let_and_macro_rules",
            r##"#[cfg(test)]
use std::collections::{BTreeMap, BTreeSet};
#[cfg(test)]
pub union TestUnion {
    pub a: u32,
    pub b: f32,
}
#[cfg(test)]
extern "C" {
    fn dummy_ext();
}
#[cfg(test)]
macro_rules! test_only_mac {
    () => { "#00ff00" };
}
pub struct Holder { pub v: &'static str }
pub fn f() -> &'static str {
    #[cfg(test)]
    let _h = Holder { v: "#00ff00" };
    "#ff0000"
}"##,
            20,
        ),
        (
            "stacked_attrs_const_array_raw_string_and_lifetimes",
            r##"#[cfg(test)]
#[allow(dead_code)]
#[doc = "{"]
pub const ARR: [&str; 2] = ["#00ff00", r#"}"#];
#[cfg(test)]
fn with_lifetimes<'a>(_x: &'a str) -> &'static str {
    let _r = br#"}"#;
    "#00ff00"
}
pub fn prod_bad<'a>(_x: &'a str) -> &'static str {
    "#ff0000"
}"##,
            11,
        ),
    ];

    for (name, src, expected_line) in single_hit_cases {
        let case_hits = scan_source_for_violations(src);
        assert_eq!(case_hits.len(), 1, "case `{name}` must detect exact 1 violation, got {case_hits:?}");
        assert_eq!(case_hits[0].0, expected_line, "case `{name}` line number mismatch: got {case_hits:?}");
    }
}

#[test]
fn whitespace_split_color_constructors_are_caught_without_false_positives() {
    let positive_cases = [
        (
            "multiline_rgb8",
            "pub struct Color { pub r: u8, pub g: u8, pub b: u8 }\npub type Rgb8 = Color;\npub fn bad() -> Color {\n    Rgb8\n    { r: 255, g: 0, b: 0 }\n}",
            vec![4],
        ),
        (
            "double_space_rgb8",
            "pub struct Color { pub r: u8, pub g: u8, pub b: u8 }\npub type Rgb8 = Color;\npub fn bad() -> Color {\n    Rgb8  { r: 255, g: 0, b: 0 }\n}",
            vec![4],
        ),
        (
            "multiline_rgba",
            "pub struct ColorF { pub r: f32, pub g: f32, pub b: f32, pub a: f32 }\npub type Rgba = ColorF;\npub fn bad() -> ColorF {\n    Rgba\n    { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }\n}",
            vec![4],
        ),
        (
            "crlf_tab_rgba",
            "pub struct ColorF { pub r: f32, pub g: f32, pub b: f32, pub a: f32 }\r\npub type Rgba = ColorF;\r\npub fn bad() -> ColorF {\r\n    Rgba\r\n\t{ r: 1.0, g: 0.0, b: 0.0, a: 1.0 }\r\n}",
            vec![4],
        ),
        (
            "spaced_color32_from_rgb",
            "pub struct Color32;\nimpl Color32 { pub fn from_rgb(_: u8, _: u8, _: u8) {} }\npub fn bad() {\n    Color32 :: from_rgb(255, 0, 0);\n}",
            vec![4],
        ),
        (
            "multiline_color32_from_rgb",
            "pub struct Color32;\nimpl Color32 { pub fn from_rgb(_: u8, _: u8, _: u8) {} }\npub fn bad() {\n    Color32\n        ::\n        from_rgb(255, 0, 0);\n}",
            vec![4],
        ),
        (
            "comment_split_constructors",
            "pub struct Color { pub r: u8, pub g: u8, pub b: u8 }\npub type Rgb8 = Color;\npub struct Color32;\nimpl Color32 { pub fn from_rgb(_: u8, _: u8, _: u8) {} }\npub fn bad() {\n    let _ = Rgb8 /* gap */ { r: 1, g: 2, b: 3 };\n    Color32 /* a */ :: /* b */ from_rgb(1, 2, 3);\n}",
            vec![6, 7],
        ),
    ];

    for (name, src, expected_lines) in positive_cases {
        let hits = scan_source_for_violations(src);
        let actual_lines: Vec<usize> = hits.iter().map(|(line, _)| *line).collect();
        assert_eq!(actual_lines, expected_lines, "case `{name}` constructor detection mismatch: got {hits:?}");
    }

    // Negative check: word boundary MUST prevent false positives on `SoftwareRgba` and prefixed types.
    let clean = r##"pub enum PresentedFrame<'a> {
    SoftwareRgba { rgba: &'a [u8], size: (u32, u32) },
}
pub fn clean(f: PresentedFrame<'_>) -> usize {
    match f {
        PresentedFrame::SoftwareRgba
        { rgba, size } => rgba.len() + size.0 as usize,
    }
}
pub struct MyRgb8 { pub r: u8 }
pub fn also_clean() -> MyRgb8 {
    MyRgb8 { r: 1 }
}
pub struct MyColor32;
impl MyColor32 { pub fn from_rgb(_: u8, _: u8, _: u8) {} }
pub fn also_clean_color32() {
    MyColor32::from_rgb(1, 2, 3);
}"##;
    let clean_hits = scan_source_for_violations(clean);
    assert!(
        clean_hits.is_empty(),
        "word-bounded constructor check must not falsely flag SoftwareRgba/MyRgb8/MyColor32, got {clean_hits:?}"
    );
}

#[test]
fn ac5_exact_line_reporting_duration_literals_and_wave3_hardening_nits() {
    // Explicit VIZ.SHELL.THEME.TOKENS AC-5 negative test: `Color32::from_rgb(255,0,0)` on line 3.
    let ac5_bad = "pub fn demo_panel() {\n    let _ok = 1;\n    let _bad = Color32::from_rgb(255,0,0);\n}\n";
    let ac5_hits = scan_source_for_violations(ac5_bad);
    assert_eq!(ac5_hits.len(), 1, "AC-5 must detect Color32::from_rgb(255,0,0), got {ac5_hits:?}");
    assert_eq!(ac5_hits[0].0, 3, "AC-5 must name exact line 3, got {ac5_hits:?}");

    // Extended color & motion literals (`REQ-VIZ.SHELL.THEME.TOKENS-001`): `Color32::from_rgba*` and `Duration::from_*`.
    let ext_bad = r##"use std::time::Duration;
pub fn bad_styles() {
    let _c = Color32::from_rgba_unmultiplied(255, 0, 0, 128);
    let _d1 = Duration::from_millis(150);
    let _d2 = Duration :: from_secs(2);
    let _d3 = Duration::from_secs_f32(0.2);
}
"##;
    let ext_hits = scan_source_for_violations(ext_bad);
    let ext_lines: Vec<usize> = ext_hits.iter().map(|(l, _)| *l).collect();
    assert_eq!(ext_lines, vec![3, 4, 5, 6], "expected Color32::from_rgba* & Duration::from_* hits, got {ext_hits:?}");

    // Wave-3 nit 1: underscore-padded unicode char escape `'\u{27__________}'` must NOT desync lexer.
    let nit1 = "pub fn f() -> &'static str {\n    let _c = '\\u{27__________}';\n    \"#ff0000\"\n}\n";
    let nit1_hits = scan_source_for_violations(nit1);
    assert_eq!(nit1_hits.len(), 1, "nit 1 failed: {nit1_hits:?}");
    assert_eq!(nit1_hits[0].0, 3, "nit 1 line mismatch: {nit1_hits:?}");

    // Wave-3 nit 2: `#[cfg(test)] union if ... => ...` match-arm guard must NOT swallow sibling arms.
    let nit2 = r##"pub fn match_arm_union(union: bool) -> &'static str {
    match union {
        #[cfg(test)]
        union if union => "#00ff00",
        _ => "#ff0000",
    }
}
"##;
    let nit2_hits = scan_source_for_violations(nit2);
    assert_eq!(nit2_hits.len(), 1, "nit 2 failed: {nit2_hits:?}");
    assert_eq!(nit2_hits[0].0, 5, "nit 2 must detect sibling arm on line 5: {nit2_hits:?}");

    // Wave-3 nit 3: tuple-struct `#[cfg(test)] pub fn()` pointer field must NOT swallow next field or prod fn.
    let nit3 = r##"pub struct S(
    #[cfg(test)] pub fn(),
    pub &'static str,
);
pub fn after_tuple() -> &'static str {
    "#ff0000"
}
"##;
    let nit3_hits = scan_source_for_violations(nit3);
    assert_eq!(nit3_hits.len(), 1, "nit 3 failed: {nit3_hits:?}");
    assert_eq!(nit3_hits[0].0, 6, "nit 3 must detect production code on line 6: {nit3_hits:?}");

    // Also verify `#[cfg(test)] pub fn real_test_fn() { "#00ff00" }` is STILL skipped cleanly!
    let nit3_fn_item = r##"#[cfg(test)]
pub fn helper_fn() -> &'static str {
    "#00ff00"
}
pub fn prod_fn() -> &'static str {
    "#ff0000"
}
"##;
    let nit3_fn_hits = scan_source_for_violations(nit3_fn_item);
    assert_eq!(nit3_fn_hits.len(), 1, "nit 3 fn item check failed: {nit3_fn_hits:?}");
    assert_eq!(nit3_fn_hits[0].0, 6);

    // Wave-3 nit 4: multi-byte UTF-8 before identifier pattern in `contains_ident_pattern` must not panic
    // and must respect Unicode identifier boundaries (`αRgb8` is one identifier, `α Rgb8` is separate).
    assert!(!contains_ident_pattern("let x = αRgb8 { r: 1 };", "Rgb8 {"));
    assert!(contains_ident_pattern("let x = α /* */ + Rgb8 { r: 1 };", "Rgb8 {"));
    assert!(contains_ident_pattern("let x = \"−\" ; Rgb8 { r: 1 }", "Rgb8 {"));
}
