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
enum SkipState {
    None,
    /// Just saw `#[cfg(test)]`: skip following attributes/signatures until the item ends at `;`
    /// (top-level) or enters its balanced `{ ... }` body.
    AwaitingItem {
        bracket_depth: usize,
        paren_depth: usize,
    },
    /// Skipping a balanced `{ ... }` item/module body annotated by `#[cfg(test)]`.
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
    let prev_is_ident = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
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

/// Checks whether `raw[i..]` begins a Rust char/byte-char literal (`'a'`, `'\''`, `'\u{7d}'`),
/// returning the index just past the closing `'`. Lifetimes (`'a`, `'static`) return `None`.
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
        let mut j = i + 2;
        while j < bytes.len() {
            if bytes[j] == b'\n' || bytes[j] == b'\r' {
                return None;
            }
            if bytes[j] == b'\\' {
                j = (j + 2).min(bytes.len());
                continue;
            }
            if bytes[j] == b'\'' {
                return Some(j + 1);
            }
            j += 1;
        }
        return None;
    }
    let ch = raw[i + 1..].chars().next()?;
    let after_ch = i + 1 + ch.len_utf8();
    if bytes.get(after_ch) == Some(&b'\'') {
        Some(after_ch + 1)
    } else {
        None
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
/// and strips ONLY the single balanced item/module annotated by each `#[cfg(test)]`, preserving
/// newline positions so reported violation line numbers stay exact.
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
            } else {
                out.push_str(&raw[i..end]);
            }
            i = end;
            continue;
        }

        // 5. Char / byte-char literal (`'{'`, `'"'`, `'\''`, `'\u{7d}'`), leaving lifetimes intact.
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

        // 6. Outer `#[cfg(test)]` attribute starts single-item skip when not already skipping.
        if !skipping {
            if let Some(end) = match_cfg_test_attr(bytes, i) {
                emit_newlines(&mut out, &raw[i..end]);
                skip = SkipState::AwaitingItem { bracket_depth: 0, paren_depth: 0 };
                i = end;
                continue;
            }
        }

        // 7. Regular code token: advance by one UTF-8 scalar and update skip state.
        let ch = raw[i..].chars().next().expect("valid utf-8");
        let next_i = i + ch.len_utf8();
        match skip {
            SkipState::None => out.push(ch),
            SkipState::AwaitingItem { mut bracket_depth, mut paren_depth } => {
                if ch == '\n' {
                    out.push('\n');
                }
                match ch {
                    '[' => bracket_depth += 1,
                    ']' => bracket_depth = bracket_depth.saturating_sub(1),
                    '(' => paren_depth += 1,
                    ')' => paren_depth = paren_depth.saturating_sub(1),
                    '{' if bracket_depth == 0 && paren_depth == 0 => {
                        skip = SkipState::InBraces(1);
                        i = next_i;
                        continue;
                    }
                    ';' if bracket_depth == 0 && paren_depth == 0 => {
                        skip = SkipState::None;
                        i = next_i;
                        continue;
                    }
                    _ => {}
                }
                skip = SkipState::AwaitingItem { bracket_depth, paren_depth };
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
                skip = if depth == 0 { SkipState::None } else { SkipState::InBraces(depth) };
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
    let bytes = line.as_bytes();
    let mut start = 0usize;
    while let Some(rel) = line[start..].find(pat) {
        let idx = start + rel;
        let preceded_by_ident = idx > 0 && {
            let prev = bytes[idx - 1];
            prev.is_ascii_alphanumeric() || prev == b'_'
        };
        if !preceded_by_ident {
            return true;
        }
        start = idx + 1;
    }
    false
}

fn scan_source_for_violations(raw: &str) -> Vec<(usize, String)> {
    let forbidden = ["Color32::from_rgb", "Rgb8 {", "Rgb8{", "Rgba {", "Rgba{"];
    let prod = production_source(raw);
    let mut out = Vec::new();
    for (idx, line) in prod.lines().enumerate() {
        for pat in forbidden {
            if contains_ident_pattern(line, pat) {
                out.push((idx + 1, format!("forbidden literal style token `{pat}`")));
            }
        }
        if contains_hex_color_literal(line) {
            out.push((idx + 1, "forbidden #rrggbb/#rrggbbaa hex color literal".to_string()));
        }
    }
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
