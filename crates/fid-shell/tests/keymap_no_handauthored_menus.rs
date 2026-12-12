//! Static single-source menu lint (`VIZ.SHELL.PALETTE.KEYMAP` `REQ-001`).
//!
//! Scans all production Rust source files under `crates/fid-shell/src/` (skipping comments,
//! string/char literal bodies, `#[cfg(test)]` items/blocks, and the sole authoritative menu
//! generator `src/palette/keymap.rs`) and fails naming exact `path:line` if any code:
//! 1. Instantiates `MenuEntry { ... }`, `MenuItem { ... }`, `MenuGroup { ... }`, or `MenuBar { ... }`;
//! 2. Calls `.set_menu_bar(...)` in production code (must use `set_generated_menu_bar(MenuBar::generate(...))`); or
//! 3. Emits `AxRole::MenuBar`, `AxRole::Menu`, or `AxRole::MenuItem` outside `src/dock/host.rs`,
//!    `src/a11y/tree.rs`, and `src/palette/keymap.rs`.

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

fn scan_quoted_string_end(raw: &str, quote_idx: usize) -> usize {
    let bytes = raw.as_bytes();
    let mut j = quote_idx + 1;
    while j < bytes.len() {
        if bytes[j] == b'\\' {
            j += 1;
            if let Some(ch) = raw.get(j..).and_then(|s| s.chars().next()) {
                j += ch.len_utf8();
            }
            continue;
        }
        if bytes[j] == b'"' {
            return j + 1;
        }
        if let Some(ch) = raw.get(j..).and_then(|s| s.chars().next()) {
            j += ch.len_utf8();
        } else {
            break;
        }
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
        if escaped == b'\n' || escaped == b'\r' || !escaped.is_ascii() {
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
    let ch = raw.get(i + 1..)?.chars().next()?;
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
            if let Some(rest) = raw.get(end..) {
                for ch in rest.chars() {
                    if ch.is_alphanumeric() || ch == '_' {
                        end += ch.len_utf8();
                    } else {
                        break;
                    }
                }
            }
            return Some(end);
        }
    }
    let first = raw.get(i..)?.chars().next()?;
    if !(first.is_alphabetic() || first == '_') {
        return None;
    }
    let mut end = i + first.len_utf8();
    if let Some(rest) = raw.get(end..) {
        for ch in rest.chars() {
            if ch.is_alphanumeric() || ch == '_' {
                end += ch.len_utf8();
            } else {
                break;
            }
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

fn scan_line_comment_end(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i] != b'\n' {
        i += 1;
    }
    i
}

fn scan_block_comment_end(bytes: &[u8], i: usize) -> usize {
    let mut j = i + 2;
    let mut depth = 1usize;
    while j + 1 < bytes.len() && depth > 0 {
        if bytes[j] == b'/' && bytes[j + 1] == b'*' {
            depth += 1;
            j += 2;
        } else if bytes[j] == b'*' && bytes[j + 1] == b'/' {
            depth -= 1;
            j += 2;
        } else {
            j += 1;
        }
    }
    if depth > 0 {
        bytes.len()
    } else {
        j
    }
}

fn strip_comments_in_slice(slice: &str) -> String {
    let bytes = slice.as_bytes();
    let mut out = String::with_capacity(slice.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'/') {
            i = scan_line_comment_end(bytes, i + 2);
            continue;
        }
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i = scan_block_comment_end(bytes, i);
            out.push(' ');
            continue;
        }
        if let Some(ch) = slice.get(i..).and_then(|s| s.chars().next()) {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn strip_balanced_call<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    let trimmed = s.trim();
    let rest = trimmed.strip_prefix(name)?;
    let rest = rest.trim_start();
    let after_open = rest.strip_prefix('(')?;
    let bytes = after_open.as_bytes();
    let mut depth = 1usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some((start, hashes)) = match_raw_string_open(bytes, i) {
            i = scan_raw_string_end(bytes, start, hashes);
            continue;
        }
        if bytes[i] == b'"' {
            i = scan_quoted_string_end(after_open, i);
            continue;
        }
        if bytes[i] == b'(' {
            depth += 1;
        } else if bytes[i] == b')' {
            depth -= 1;
            if depth == 0 {
                return if after_open.get(i + 1..).is_some_and(|tail| tail.trim().is_empty()) {
                    after_open.get(..i)
                } else {
                    None
                };
            }
        }
        if let Some(ch) = after_open.get(i..).and_then(|sub| sub.chars().next()) {
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    None
}

fn split_top_level_cfg_args(s: &str) -> Option<Vec<&str>> {
    let bytes = s.as_bytes();
    let mut args = Vec::new();
    let mut start = 0usize;
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some((rstart, hashes)) = match_raw_string_open(bytes, i) {
            i = scan_raw_string_end(bytes, rstart, hashes);
            continue;
        }
        if bytes[i] == b'"' {
            i = scan_quoted_string_end(s, i);
            continue;
        }
        match bytes[i] {
            b'(' => depth += 1,
            b')' => {
                if depth == 0 {
                    return None;
                }
                depth -= 1;
            }
            b',' if depth == 0 => {
                args.push(s.get(start..i)?.trim());
                start = i + 1;
            }
            _ => {}
        }
        if let Some(ch) = s.get(i..).and_then(|sub| sub.chars().next()) {
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    if depth != 0 {
        return None;
    }
    let tail = s.get(start..)?.trim();
    if !tail.is_empty() {
        args.push(tail);
    }
    Some(args)
}

fn is_cfg_test_predicate(expr: &str, depth: usize) -> bool {
    if depth > 16 {
        return false;
    }
    let trimmed = expr.trim();
    if trimmed == "test" {
        return true;
    }
    if let Some(inner) = strip_balanced_call(trimmed, "all") {
        if let Some(args) = split_top_level_cfg_args(inner) {
            return args.into_iter().any(|arg| is_cfg_test_predicate(arg, depth + 1));
        }
    }
    false
}

fn match_cfg_test_attr(raw: &str, hash_idx: usize) -> Option<usize> {
    let bytes = raw.as_bytes();
    if bytes.get(hash_idx) != Some(&b'#') {
        return None;
    }
    let mut open = hash_idx + 1;
    while bytes.get(open).is_some_and(u8::is_ascii_whitespace) {
        open += 1;
    }
    if bytes.get(open) != Some(&b'[') {
        return None;
    }
    let mut j = open + 1;
    let mut depth = 1usize;
    while j < bytes.len() && depth > 0 {
        if bytes[j] == b'/' && bytes.get(j + 1) == Some(&b'/') {
            j = scan_line_comment_end(bytes, j + 2);
            continue;
        }
        if bytes[j] == b'/' && bytes.get(j + 1) == Some(&b'*') {
            j = scan_block_comment_end(bytes, j);
            continue;
        }
        if let Some((start, hashes)) = match_raw_string_open(bytes, j) {
            j = scan_raw_string_end(bytes, start, hashes);
            continue;
        }
        if bytes[j] == b'"' {
            j = scan_quoted_string_end(raw, j);
            continue;
        }
        if bytes[j] == b'\'' {
            if let Some(end) = match_char_literal_end(raw, j) {
                j = end;
                continue;
            }
        }
        match bytes[j] {
            b'[' => depth += 1,
            b']' => depth -= 1,
            _ => {}
        }
        if let Some(ch) = raw.get(j..).and_then(|s| s.chars().next()) {
            j += ch.len_utf8();
        } else {
            break;
        }
    }
    if depth != 0 {
        return None;
    }
    let inner = strip_comments_in_slice(raw.get(open + 1..j - 1)?);
    let cfg_body = strip_balanced_call(&inner, "cfg")?;
    if is_cfg_test_predicate(cfg_body, 0) {
        Some(j)
    } else {
        None
    }
}

fn production_source(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0usize;
    let mut skip = SkipState::None;

    while i < bytes.len() {
        let skipping = skip != SkipState::None;

        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'/') {
            i = scan_line_comment_end(bytes, i + 2);
            continue;
        }
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let end = scan_block_comment_end(bytes, i);
            if let Some(slice) = raw.get(i..end) {
                emit_newlines(&mut out, slice);
            }
            if !skipping {
                out.push(' ');
            }
            i = end;
            continue;
        }
        if let Some((start, hashes)) = match_raw_string_open(bytes, i) {
            let end = scan_raw_string_end(bytes, start, hashes);
            if skipping {
                if let Some(slice) = raw.get(i..end) {
                    emit_newlines(&mut out, slice);
                }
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
                out.push('"');
                if let Some(slice) = raw.get(i..end) {
                    emit_newlines(&mut out, slice);
                }
                out.push('"');
            }
            i = end;
            continue;
        }
        if bytes[i] == b'"' {
            let end = scan_quoted_string_end(raw, i);
            if skipping {
                if let Some(slice) = raw.get(i..end) {
                    emit_newlines(&mut out, slice);
                }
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
                out.push('"');
                if let Some(slice) = raw.get(i..end) {
                    emit_newlines(&mut out, slice);
                }
                out.push('"');
            }
            i = end;
            continue;
        }
        if bytes[i] == b'\'' {
            if let Some(end) = match_char_literal_end(raw, i) {
                if skipping {
                    if let Some(slice) = raw.get(i..end) {
                        emit_newlines(&mut out, slice);
                    }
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
                    out.push_str("' '");
                }
                i = end;
                continue;
            }
        }
        if !skipping {
            if let Some(end) = match_cfg_test_attr(raw, i) {
                if let Some(slice) = raw.get(i..end) {
                    emit_newlines(&mut out, slice);
                }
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
                if let Some(ident) = raw.get(i..ident_end) {
                    let next_kind =
                        classify_prefix_ident(ident, saw_const, saw_extern, saw_union, saw_macro_rules, saw_fn);
                    skip =
                        SkipState::AwaitingItem { kind: next_kind, brace_depth: 0, bracket_depth: 0, paren_depth: 0 };
                    i = ident_end;
                    continue;
                }
            }
        }

        let Some(ch) = raw.get(i..).and_then(|s| s.chars().next()) else {
            break;
        };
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
                    '{' => depth = depth.saturating_add(1),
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

fn line_number_at(src: &str, byte_idx: usize) -> usize {
    src.as_bytes().get(..byte_idx.min(src.len())).map_or(1, |s| s.iter().filter(|&&b| b == b'\n').count() + 1)
}

fn normalize_rel_path(rel_path: &str) -> String {
    rel_path.replace('\\', "/")
}

fn strip_leading_dot_slash(s: &str) -> &str {
    let mut cur = s;
    while let Some(rest) = cur.strip_prefix("./") {
        cur = rest;
    }
    cur
}

fn is_generator_path(norm: &str) -> bool {
    matches!(
        strip_leading_dot_slash(norm),
        "palette/keymap.rs"
            | "src/palette/keymap.rs"
            | "fid-shell/src/palette/keymap.rs"
            | "crates/fid-shell/src/palette/keymap.rs"
    )
}

fn is_host_path(norm: &str) -> bool {
    matches!(
        strip_leading_dot_slash(norm),
        "dock/host.rs" | "src/dock/host.rs" | "fid-shell/src/dock/host.rs" | "crates/fid-shell/src/dock/host.rs"
    )
}

fn is_a11y_path(norm: &str) -> bool {
    matches!(
        strip_leading_dot_slash(norm),
        "a11y/tree.rs" | "src/a11y/tree.rs" | "fid-shell/src/a11y/tree.rs" | "crates/fid-shell/src/a11y/tree.rs"
    )
}

fn strip_raw_ident(raw: &str) -> &str {
    raw.strip_prefix("r#").unwrap_or(raw)
}

fn is_forbidden_menu_type(name: &str) -> bool {
    matches!(name, "MenuEntry" | "MenuItem" | "MenuGroup" | "MenuBar")
}

fn is_forbidden_ax_role(name: &str) -> bool {
    matches!(name, "MenuBar" | "Menu" | "MenuItem")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokenKind<'a> {
    Ident(&'a str),
    DoubleColon,
    Literal,
    Punct(char),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Token<'a> {
    kind: TokenKind<'a>,
    byte_pos: usize,
}

impl<'a> Token<'a> {
    fn ident(self) -> Option<&'a str> {
        match self.kind {
            TokenKind::Ident(raw) => Some(strip_raw_ident(raw)),
            _ => None,
        }
    }

    fn raw_keyword(self) -> Option<&'a str> {
        match self.kind {
            TokenKind::Ident(raw) => Some(raw),
            _ => None,
        }
    }
}

fn tokenize_prod(prod: &str) -> Vec<Token<'_>> {
    let bytes = prod.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if bytes[i] == b'"' {
            let end = scan_quoted_string_end(prod, i);
            tokens.push(Token { kind: TokenKind::Literal, byte_pos: i });
            i = end;
            continue;
        }
        if bytes[i] == b'\'' {
            if let Some(end) = match_char_literal_end(prod, i) {
                tokens.push(Token { kind: TokenKind::Literal, byte_pos: i });
                i = end;
                continue;
            }
        }
        if bytes[i] == b':' && bytes.get(i + 1) == Some(&b':') {
            tokens.push(Token { kind: TokenKind::DoubleColon, byte_pos: i });
            i += 2;
            continue;
        }
        if let Some(end) = scan_ident_end(prod, i) {
            if let Some(slice) = prod.get(i..end) {
                tokens.push(Token { kind: TokenKind::Ident(slice), byte_pos: i });
                i = end;
                continue;
            }
        }
        let Some(ch) = prod.get(i..).and_then(|s| s.chars().next()) else {
            break;
        };
        tokens.push(Token { kind: TokenKind::Punct(ch), byte_pos: i });
        i += ch.len_utf8();
    }
    tokens
}

fn prev_keyword_before_path<'a>(tokens: &[Token<'a>], idx: usize) -> Option<&'a str> {
    let mut cur = idx;
    while cur >= 2
        && tokens[cur - 1].kind == TokenKind::DoubleColon
        && matches!(tokens[cur - 2].kind, TokenKind::Ident(_))
    {
        cur -= 2;
    }
    if cur >= 1 && tokens[cur - 1].kind == TokenKind::DoubleColon {
        cur -= 1;
    }
    if cur == 0 {
        return None;
    }
    tokens[cur - 1].raw_keyword()
}

fn scan_source_for_handauthored_menus(raw: &str, rel_path: &str) -> Vec<(usize, String)> {
    let norm = normalize_rel_path(rel_path);
    if is_generator_path(&norm) {
        return Vec::new();
    }
    let is_host = is_host_path(&norm);
    let is_host_or_a11y = is_host || is_a11y_path(&norm);

    let prod = production_source(raw);
    let tokens = tokenize_prod(&prod);
    let mut out: Vec<(usize, String)> = Vec::new();

    for t in 0..tokens.len() {
        let tok = tokens[t];

        if let Some(name) = tok.ident() {
            if is_forbidden_menu_type(name) {
                if tokens.get(t + 1).map(|tk| tk.kind) == Some(TokenKind::Punct('{')) {
                    let prev = prev_keyword_before_path(&tokens, t);
                    if !matches!(prev, Some("struct" | "enum" | "trait" | "impl" | "for")) {
                        out.push((
                            line_number_at(&prod, tok.byte_pos),
                            format!(
                                "hand-authored `{name} {{ ... }}` outside palette::keymap generator (REQ-VIZ.SHELL.PALETTE.KEYMAP-001)"
                            ),
                        ));
                    }
                } else if tokens.get(t + 1).and_then(|tk| tk.raw_keyword()) == Some("as") {
                    out.push((
                        line_number_at(&prod, tok.byte_pos),
                        format!(
                            "hand-authored alias `{name} as ...` outside palette::keymap generator (REQ-VIZ.SHELL.PALETTE.KEYMAP-001)"
                        ),
                    ));
                }
            }
        }

        if tok.raw_keyword() == Some("type") {
            let mut k = t + 1;
            let mut eq_pos: Option<usize> = None;
            let mut paren = 0usize;
            let mut bracket = 0usize;
            let mut brace = 0usize;
            while k < tokens.len() {
                match tokens[k].kind {
                    TokenKind::Punct('(') => paren += 1,
                    TokenKind::Punct(')') => paren = paren.saturating_sub(1),
                    TokenKind::Punct('[') => bracket += 1,
                    TokenKind::Punct(']') => bracket = bracket.saturating_sub(1),
                    TokenKind::Punct('{') if paren == 0 && bracket == 0 && brace == 0 => break,
                    TokenKind::Punct('{') => brace += 1,
                    TokenKind::Punct('}') => brace = brace.saturating_sub(1),
                    TokenKind::Punct(';') if paren == 0 && bracket == 0 && brace == 0 => break,
                    TokenKind::Punct('=') if paren == 0 && bracket == 0 && brace == 0 => {
                        eq_pos = Some(k);
                        break;
                    }
                    _ => {}
                }
                k += 1;
            }
            if let Some(eq_idx) = eq_pos {
                let mut m = eq_idx + 1;
                let mut r_paren = 0usize;
                let mut r_bracket = 0usize;
                let mut r_brace = 0usize;
                while m < tokens.len() {
                    match tokens[m].kind {
                        TokenKind::Punct('(') => r_paren += 1,
                        TokenKind::Punct(')') => r_paren = r_paren.saturating_sub(1),
                        TokenKind::Punct('[') => r_bracket += 1,
                        TokenKind::Punct(']') => r_bracket = r_bracket.saturating_sub(1),
                        TokenKind::Punct('{') => r_brace += 1,
                        TokenKind::Punct('}') => {
                            if r_brace == 0 {
                                break;
                            }
                            r_brace -= 1;
                        }
                        TokenKind::Punct(';') if r_paren == 0 && r_bracket == 0 && r_brace == 0 => break,
                        _ => {}
                    }
                    if let Some(rhs_name) = tokens[m].ident() {
                        if is_forbidden_menu_type(rhs_name) {
                            out.push((
                                line_number_at(&prod, tokens[m].byte_pos),
                                format!(
                                    "hand-authored type alias referencing `{rhs_name}` outside palette::keymap generator (REQ-VIZ.SHELL.PALETTE.KEYMAP-001)"
                                ),
                            ));
                        } else if !is_host_or_a11y && rhs_name == "AxRole" {
                            out.push((
                                line_number_at(&prod, tokens[m].byte_pos),
                                "hand-authored type alias referencing `AxRole` outside dock/host.rs and a11y/tree.rs (REQ-VIZ.SHELL.PALETTE.KEYMAP-001)".to_string(),
                            ));
                        }
                    }
                    m += 1;
                }
            }
        }

        if tok.ident().is_some_and(|m| m != "macro_rules")
            && tokens.get(t + 1).map(|tk| tk.kind) == Some(TokenKind::Punct('!'))
        {
            if let Some((open_ch, close_ch)) = match tokens.get(t + 2).map(|tk| tk.kind) {
                Some(TokenKind::Punct('(')) => Some(('(', ')')),
                Some(TokenKind::Punct('[')) => Some(('[', ']')),
                Some(TokenKind::Punct('{')) => Some(('{', '}')),
                _ => None,
            } {
                let mut depth = 1usize;
                let mut k = t + 3;
                while k < tokens.len() && depth > 0 {
                    if tokens[k].kind == TokenKind::Punct(open_ch) {
                        depth += 1;
                    } else if tokens[k].kind == TokenKind::Punct(close_ch) {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    } else if let Some(arg_name) = tokens[k].ident() {
                        if is_forbidden_menu_type(arg_name) {
                            let is_role_variant = k >= 2
                                && tokens[k - 1].kind == TokenKind::DoubleColon
                                && matches!(tokens[k - 2].ident(), Some("AxRole" | "AccessKitRole" | "Self"));
                            let handled_directly = tokens.get(k + 1).map(|tk| tk.kind) == Some(TokenKind::Punct('{'))
                                || tokens.get(k + 1).and_then(|tk| tk.raw_keyword()) == Some("as");
                            if !is_role_variant && !handled_directly {
                                out.push((
                                    line_number_at(&prod, tokens[k].byte_pos),
                                    format!(
                                        "hand-authored macro argument `{arg_name}` outside palette::keymap generator (REQ-VIZ.SHELL.PALETTE.KEYMAP-001)"
                                    ),
                                ));
                            }
                        }
                    }
                    k += 1;
                }
            }
        }

        if !is_host_or_a11y && tok.ident() == Some("AxRole") {
            if tokens.get(t + 1).and_then(|tk| tk.raw_keyword()) == Some("as") {
                out.push((
                    line_number_at(&prod, tok.byte_pos),
                    "hand-authored alias `AxRole as ...` outside dock/host.rs and a11y/tree.rs (REQ-VIZ.SHELL.PALETTE.KEYMAP-001)".to_string(),
                ));
            } else if tokens.get(t + 1).map(|tk| tk.kind) == Some(TokenKind::DoubleColon) {
                match tokens.get(t + 2) {
                    Some(&next_tok) if next_tok.ident().is_some_and(is_forbidden_ax_role) => {
                        if let Some(role) = next_tok.ident() {
                            out.push((
                                line_number_at(&prod, tok.byte_pos),
                                format!(
                                    "hand-authored `AxRole::{role}` menu node outside dock/host.rs and palette::keymap (REQ-VIZ.SHELL.PALETTE.KEYMAP-001)"
                                ),
                            ));
                        }
                    }
                    Some(Token { kind: TokenKind::Punct('*'), .. }) => {
                        out.push((
                            line_number_at(&prod, tok.byte_pos),
                            "hand-authored wildcard `AxRole::*` import outside dock/host.rs and a11y/tree.rs (REQ-VIZ.SHELL.PALETTE.KEYMAP-001)".to_string(),
                        ));
                    }
                    Some(Token { kind: TokenKind::Punct('{'), .. }) => {
                        let mut depth = 1usize;
                        let mut k = t + 3;
                        let mut matched: Vec<&str> = Vec::new();
                        while k < tokens.len() && depth > 0 {
                            match tokens[k].kind {
                                TokenKind::Punct('{') => depth += 1,
                                TokenKind::Punct('}') => {
                                    depth -= 1;
                                    if depth == 0 {
                                        break;
                                    }
                                }
                                TokenKind::Punct('*') => {
                                    if !matched.contains(&"*") {
                                        matched.push("*");
                                    }
                                }
                                _ => {
                                    if let Some(item) = tokens[k].ident() {
                                        if is_forbidden_ax_role(item) && !matched.contains(&item) {
                                            matched.push(item);
                                        }
                                    }
                                }
                            }
                            k += 1;
                        }
                        if !matched.is_empty() {
                            out.push((
                                line_number_at(&prod, tok.byte_pos),
                                format!(
                                    "hand-authored grouped `AxRole::{{{}}}` menu import outside dock/host.rs and a11y/tree.rs (REQ-VIZ.SHELL.PALETTE.KEYMAP-001)",
                                    matched.join(", ")
                                ),
                            ));
                        }
                    }
                    _ => {}
                }
            }
        }

        if tok.ident() == Some("set_menu_bar") {
            let is_allowed_def = is_host
                && t > 0
                && tokens[t - 1].raw_keyword() == Some("fn")
                && tokens.get(t + 1).map(|tk| tk.kind) == Some(TokenKind::Punct('('));
            if !is_allowed_def {
                out.push((
                    line_number_at(&prod, tok.byte_pos),
                    "direct `set_menu_bar` reference/call outside tests; use DockHost::set_generated_menu_bar(MenuBar::generate(...)) (REQ-VIZ.SHELL.PALETTE.KEYMAP-001)".to_string(),
                ));
            }
        }
    }

    out.sort_by_key(|(line_no, _)| *line_no);
    out.dedup();
    out
}

#[test]
fn req001_no_handauthored_menus_in_fid_shell_production_sources() {
    let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let keymap_path = src_dir.join("palette").join("keymap.rs");
    assert!(keymap_path.is_file(), "expected single-source menu generator at {}", keymap_path.display());

    let mut files = Vec::new();
    collect_rs_files(&src_dir, &mut files);
    assert!(files.len() >= 12, "expected all fid-shell modules under {}", src_dir.display());

    let mut violations = Vec::new();
    for path in files {
        let rel = path.strip_prefix(&src_dir).unwrap_or(&path);
        let rel_str = rel.display().to_string();
        let raw = fs::read_to_string(&path).expect("read rust source");
        for (line_no, msg) in scan_source_for_handauthored_menus(&raw, &rel_str) {
            violations.push(format!("{}:{}: {msg}", path.display(), line_no));
        }
    }

    assert!(
        violations.is_empty(),
        "REQ-VIZ.SHELL.PALETTE.KEYMAP-001 hand-authored menu violations found:\n{}",
        violations.join("\n")
    );
}

#[test]
fn req001_lint_rejects_handauthored_menu_entries_and_ignores_comments_and_cfg_test() {
    let bad_src = r##"
// Comment: MenuEntry { id: "a", title: b, command: c };
/* Block comment: host.set_menu_bar(vec![]); */
#[cfg(test)]
fn test_only(host: &mut DockHost) {
    let _ = MenuEntry { id: "ok".into(), title, command };
    host.set_menu_bar(vec![]);
}

fn bad_prod(host: &mut DockHost) {
    let _lit = "MenuEntry { fake } host.set_menu_bar() AxRole::MenuItem";
    let e = MenuEntry { id: "x".into(), title, command };
    host.set_menu_bar(vec![e]);
    let _n = AxNodeSpec::new("shell.menu_bar/x", AxRole::MenuItem, name);
}
"##;

    let hits = scan_source_for_handauthored_menus(bad_src, "custom/panel.rs");
    assert_eq!(hits.len(), 3, "expected exactly lines 12, 13, 14 to fail, got {hits:?}");
    assert_eq!(hits[0].0, 12);
    assert!(hits[0].1.contains("MenuEntry"));
    assert_eq!(hits[1].0, 13);
    assert!(hits[1].1.contains("set_menu_bar"));
    assert_eq!(hits[2].0, 14);
    assert!(hits[2].1.contains("AxRole::MenuItem"));

    // Even inside dock/host.rs, `pub struct MenuEntry {` is allowed while `MenuEntry { ... }` instantiation fails.
    let dock_bad = r#"
pub struct MenuEntry { pub id: String }
fn sneak() -> MenuEntry { MenuEntry { id: "bad".into() } }
"#;
    let dock_hits = scan_source_for_handauthored_menus(dock_bad, "dock/host.rs");
    assert_eq!(dock_hits.len(), 1, "expected line 3 instantiation caught inside dock/host.rs, got {dock_hits:?}");
    assert_eq!(dock_hits[0].0, 3);
}

#[test]
fn wave2_scanner_utf8_safe_cfg_test_delimiters_bypasses_and_impl_for_exemption() {
    // 1. Reviewer Major #1: non-ASCII chars after #[cfg(test)] and malformed escapes never panic.
    for sample in [
        "#[cfg(test)] \u{2022}\n",
        "#[cfg(test)] \u{1F680}\n",
        "#[cfg(test)] \u{00B1}\n",
        "#[cfg(test)] \u{2014}\n",
        "let s = \"\\\u{2022}",
    ] {
        let hits = scan_source_for_handauthored_menus(sample, "custom/utf8.rs");
        assert!(hits.is_empty(), "expected 0 findings and 0 panics on {sample:?}, got {hits:?}");
    }

    // 2. Reviewer Major #2: #[cfg(test)] struct field (with comma and without trailing comma) must not swallow next fn.
    let probe1 = concat!(
        "pub struct S { #[cfg(test)] pub f: bool, pub x: bool }\n",
        "pub fn bad(h: &mut DockHost) { let e = MenuEntry { id: \"\".into(), title, command }; h.set_menu_bar(vec![e]); let _ = AxNodeSpec::new(\"a\", AxRole::MenuItem, n); }\n",
    );
    let p1_hits = scan_source_for_handauthored_menus(probe1, "custom/p1.rs");
    assert_eq!(p1_hits.len(), 3, "Probe 1 must catch all 3 violations on line 2, got {p1_hits:?}");
    assert!(p1_hits.iter().all(|(line, _)| *line == 2));

    let probe1_no_comma =
        "pub struct S { #[cfg(test)] pub f: bool }\npub fn bad(h: &mut DockHost) { h.set_menu_bar(vec![]); }\n";
    let p1b_hits = scan_source_for_handauthored_menus(probe1_no_comma, "custom/p1b.rs");
    assert_eq!(p1b_hits.len(), 1, "trailing-brace #[cfg(test)] field must not swallow next fn: {p1b_hits:?}");

    // 3. Challenger NEW #4 (#4): numeric #[cfg(test)] match arm must not swallow production `_` arm.
    let match_arm = r#"
fn f(x: u32, h: &mut DockHost) -> u32 {
    match x {
        #[cfg(test)]
        0 => 1,
        _ => {
            let e = MenuEntry { id: "x".into() };
            h.set_menu_bar(vec![e]);
            2
        }
    }
}
"#;
    let arm_hits = scan_source_for_handauthored_menus(match_arm, "custom/arm.rs");
    assert_eq!(arm_hits.len(), 2, "numeric #[cfg(test)] match arm must not blind `_` arm: {arm_hits:?}");

    // 4. Reviewer Minor #6a: #[cfg(all(test, unix))] stripped; #[cfg(not(test))] & #[cfg(any(test, unix))] NOT stripped.
    let compound_cfg = r#"
#[cfg(all(test, unix))]
fn ok_test_helper(h: &mut DockHost) { h.set_menu_bar(vec![]); }

#[cfg(not(test))]
fn prod_only(h: &mut DockHost) { h.set_menu_bar(vec![]); }

#[cfg(any(test, unix))]
fn unix_prod(h: &mut DockHost) { let _ = AxRole::MenuItem; }
"#;
    let cfg_hits = scan_source_for_handauthored_menus(compound_cfg, "custom/cfg.rs");
    assert_eq!(cfg_hits.len(), 2, "only not(test) and any(test, unix) must fire, got {cfg_hits:?}");
    assert_eq!(cfg_hits[0].0, 6);
    assert_eq!(cfg_hits[1].0, 9);

    // 5. Reviewer Major #3 + Challenger NEW #4: UFCS, fn pointer, r# raw idents, aliases, type aliases, macros, wildcards.
    let bypasses = r#"
use crate::a11y::AxRole::{Menu, MenuItem};
use crate::a11y::AxRole::*;
use crate::a11y::AxRole as R;
use crate::dock::MenuEntry as ME;
type MyMenu = crate::dock::MenuEntry;
type MyRole = crate::a11y::AxRole;
fn bad(h: &mut DockHost) {
    DockHost::set_menu_bar(h, vec![]);
    let f: fn(&mut DockHost, Vec<MenuEntry>) = DockHost::set_menu_bar;
    h.r#set_menu_bar(vec![]);
    let _ = AxRole::r#MenuItem;
    mk_menu!(MenuEntry);
}
"#;
    let b_hits = scan_source_for_handauthored_menus(bypasses, "custom/bypasses.rs");
    assert_eq!(b_hits.len(), 11, "all 11 bypass patterns must be flagged, got {b_hits:?}");

    // 6. Challenger NEW #4 (#5): other_crate/src/palette/keymap.rs is NOT exempted.
    let evil_other = "fn bad(h: &mut DockHost) { let e = MenuEntry { id: \"x\".into() }; h.set_menu_bar(vec![e]); let _ = AxRole::MenuItem; }\n";
    assert_eq!(scan_source_for_handauthored_menus(evil_other, "other_crate/src/palette/keymap.rs").len(), 3);
    assert_eq!(scan_source_for_handauthored_menus(evil_other, "other_crate/src/dock/host.rs").len(), 3);
    assert_eq!(scan_source_for_handauthored_menus(evil_other, "other_crate/src/a11y/tree.rs").len(), 3);
    assert!(scan_source_for_handauthored_menus(evil_other, "palette/keymap.rs").is_empty());
    assert!(scan_source_for_handauthored_menus(evil_other, "crates/fid-shell/src/palette/keymap.rs").is_empty());

    // 7. Challenger NEW #8: `impl Display for MenuEntry { ... }` is NOT a false positive.
    let valid_impl = r#"
impl std::fmt::Display for MenuEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { Ok(()) }
}
impl std::fmt::Display for crate::dock::MenuEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { Ok(()) }
}
"#;
    let impl_hits = scan_source_for_handauthored_menus(valid_impl, "custom/fmt.rs");
    assert!(impl_hits.is_empty(), "impl Trait for MenuEntry must not false-positive, got {impl_hits:?}");
}
