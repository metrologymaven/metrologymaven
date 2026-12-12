//! Keymap completeness, 3-OS conflict/reserved safety, and single-source menu static lint
//! (`VIZ.SHELL.PALETTE.KEYMAP`, `REQ-001`, `REQ-002`, `AC-1`, `AC-2`).
//!
//! Verifies:
//! 1. Every GUI-visible command in a canonical `CORE.REG.MAN` manifest and every registered
//!    [`fid_shell::GuiAction`] has either a palette entry or a default key binding (`REQ-002`, `AC-1`, `AC-2`).
//! 2. Zero default key conflicts and zero OS-reserved collisions across Windows, macOS, and Linux,
//!    plus zero duplicate menu paths (`REQ-004`).
//! 3. Zero hand-authored menu entries in production Rust source trees outside the single menu
//!    generator (`palette/keymap.rs`) (`REQ-001`).

use fid_shell::{
    check_keymap_completeness, GuiActionRegistry, KeymapAuditFinding, KeymapCompletenessAudit, PaletteIndex,
    PaletteScope, MAX_MANIFEST_BYTES,
};
use std::fmt;
use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Path, PathBuf};

/// Maximum Rust source file size scanned during static hand-authored menu auditing (`4 MiB`).
pub const MAX_SOURCE_FILE_BYTES: usize = 4 * 1024 * 1024;
/// Maximum number of `.rs` files walked in one `--src-root` scan.
pub const MAX_SCANNED_FILES: usize = 10_000;

/// Typed errors returned by `keymap-check` when inputs cannot be read or fail manifest/IO checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeymapCheckError {
    /// Manifest or source file could not be read, was a symlink, or exceeded byte limits.
    Io(String),
    /// Registry manifest failed canonical validation or digest verification.
    InvalidManifest(String),
    /// JSON serialization error.
    Serialization(String),
}

impl KeymapCheckError {
    /// Stable machine-readable error code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Io(_) => "Io",
            Self::InvalidManifest(_) => "InvalidManifest",
            Self::Serialization(_) => "Serialization",
        }
    }
}

impl fmt::Display for KeymapCheckError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(msg) => write!(f, "Io: {msg}"),
            Self::InvalidManifest(msg) => write!(f, "InvalidManifest: {msg}"),
            Self::Serialization(msg) => write!(f, "Serialization: {msg}"),
        }
    }
}

impl std::error::Error for KeymapCheckError {}

fn read_regular_file_bounded(path: &Path, limit: usize) -> Result<Vec<u8>, KeymapCheckError> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| KeymapCheckError::Io(format!("cannot inspect {}: {e}", path.display())))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(KeymapCheckError::Io(format!("{} must be a regular file (symlinks refused)", path.display())));
    }
    if meta.len() > limit as u64 {
        return Err(KeymapCheckError::Io(format!(
            "{} ({} bytes) exceeds {} byte limit",
            path.display(),
            meta.len(),
            limit
        )));
    }
    let file = File::open(path).map_err(|e| KeymapCheckError::Io(format!("cannot open {}: {e}", path.display())))?;
    let mut buf = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0).min(limit));
    let mut reader = file.take((limit as u64).saturating_add(1));
    reader.read_to_end(&mut buf).map_err(|e| KeymapCheckError::Io(format!("cannot read {}: {e}", path.display())))?;
    if buf.len() > limit {
        return Err(KeymapCheckError::Io(format!("{} exceeded {} byte limit while reading", path.display(), limit)));
    }
    Ok(buf)
}

fn collect_rs_files_no_symlinks(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), KeymapCheckError> {
    let dir_meta = fs::symlink_metadata(dir)
        .map_err(|e| KeymapCheckError::Io(format!("cannot inspect {}: {e}", dir.display())))?;
    if dir_meta.file_type().is_symlink() || !dir_meta.is_dir() {
        return Err(KeymapCheckError::Io(format!("{} must be a regular directory (symlinks refused)", dir.display())));
    }
    let mut entries: Vec<PathBuf> = Vec::new();
    let rd = fs::read_dir(dir).map_err(|e| KeymapCheckError::Io(format!("cannot read {}: {e}", dir.display())))?;
    for entry in rd {
        let entry = entry.map_err(|e| KeymapCheckError::Io(format!("cannot read entry in {}: {e}", dir.display())))?;
        entries.push(entry.path());
    }
    entries.sort();
    for path in entries {
        let meta = fs::symlink_metadata(&path)
            .map_err(|e| KeymapCheckError::Io(format!("cannot inspect {}: {e}", path.display())))?;
        if meta.file_type().is_symlink() {
            return Err(KeymapCheckError::Io(format!("symbolic link refused during source scan: {}", path.display())));
        }
        if meta.is_dir() {
            collect_rs_files_no_symlinks(&path, out)?;
        } else if meta.is_file() && path.extension().and_then(|s| s.to_str()) == Some("rs") {
            if out.len() >= MAX_SCANNED_FILES {
                return Err(KeymapCheckError::Io(format!(
                    "source scan exceeded maximum of {MAX_SCANNED_FILES} Rust files"
                )));
            }
            out.push(path);
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ Comment & #[cfg(test)]-aware Rust Lexer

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

/// Strips comments, string/char literal bodies (keeping quotes), and `#[cfg(test)]` /
/// `#[cfg(all(test, ...))]` items/fields/arms/blocks while preserving exact line numbers (`\n`
/// positions) and never panicking on arbitrary UTF-8 input.
fn production_source(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0usize;
    let mut skip = SkipState::None;

    while i < bytes.len() {
        let skipping = skip != SkipState::None;

        // 1. Line comments
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'/') {
            let end = scan_line_comment_end(bytes, i + 2);
            i = end;
            continue;
        }
        // 2. Block comments (nested)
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
        // 3. Raw strings (blank interior, keep line count)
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
        // 4. Quoted strings (blank interior, keep line count)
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
        // 5. Char literals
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
        // 6. Outer `#[cfg(test)]` / `#[cfg(all(test, ...))]` attribute when not already skipping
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

        // 7. Regular code token: classify prefix identifier at depth 0, else advance by one UTF-8 scalar.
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
                            // Never leak out of an enclosing `[ ... ]`.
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
                            // Never leak out of an enclosing `( ... )`.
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
                            // Never leak out of an enclosing `{ ... }`.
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

/// Scans Rust production source (`raw`) at relative path `rel_path` (relative to `src/`) for any
/// hand-authored menu entry outside the single authoritative generator (`palette/keymap.rs`)
/// (`REQ-VIZ.SHELL.PALETTE.KEYMAP-001`).
///
/// Returns `(1-indexed line, message)` findings sorted by line number.
pub fn scan_source_for_handauthored_menus(raw: &str, rel_path: &str) -> Vec<(usize, String)> {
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

        // 1a/1b. Forbid `MenuEntry`/`MenuItem`/`MenuGroup`/`MenuBar` struct literals (exempting
        //        `struct`/`enum`/`trait`/`impl`/`for` declarations) and `use ... as <Alias>` aliases.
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

        // 1c/2e. Forbid `type <Alias> = ... (MenuEntry|MenuItem|MenuGroup|MenuBar|AxRole);`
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

        // 1d. Forbid macro invocations passing `MenuEntry`/`MenuItem`/`MenuGroup`/`MenuBar`
        //     (e.g. `mk_menu!(MenuEntry)`) outside the generator.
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

        // 2. Forbid `AxRole::MenuBar`, `AxRole::Menu`, `AxRole::MenuItem` (including `r#`),
        //    grouped `AxRole::{..., Menu*}`, wildcard `AxRole::*`, and `AxRole as <Alias>`
        //    outside `dock/host.rs`, `a11y/tree.rs`, and `palette/keymap.rs`.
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

        // 3. Forbid ANY `set_menu_bar` identifier (including `.`, `::`, `r#`, and function pointers)
        //    outside `dock/host.rs`'s `fn set_menu_bar(` definition.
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

/// Runs the complete `keymap-check` audit against a canonical `CORE.REG.MAN` manifest file,
/// optional production Rust source tree (`--src-root`), optional namespace filter, and optional
/// custom [`GuiActionRegistry`] (defaulting to [`GuiActionRegistry::built_in_shell`]).
pub fn run_keymap_check_on_file(
    manifest_path: &Path,
    src_root: Option<&Path>,
    scope_namespaces: Option<&[String]>,
    gui_actions: Option<&GuiActionRegistry>,
) -> Result<KeymapCompletenessAudit, KeymapCheckError> {
    let manifest_bytes = read_regular_file_bounded(manifest_path, MAX_MANIFEST_BYTES)?;
    run_keymap_check_on_bytes(&manifest_bytes, src_root, scope_namespaces, gui_actions)
}

/// Runs `keymap-check` against already-loaded canonical manifest bytes.
pub fn run_keymap_check_on_bytes(
    manifest_bytes: &[u8],
    src_root: Option<&Path>,
    scope_namespaces: Option<&[String]>,
    gui_actions: Option<&GuiActionRegistry>,
) -> Result<KeymapCompletenessAudit, KeymapCheckError> {
    let index = match scope_namespaces {
        Some(ns) => PaletteIndex::from_manifest_bytes(manifest_bytes, &PaletteScope::for_namespaces(ns))
            .map_err(|e| KeymapCheckError::InvalidManifest(e.to_string()))?,
        None => PaletteIndex::from_manifest_bytes_all_namespaces(manifest_bytes)
            .map_err(|e| KeymapCheckError::InvalidManifest(e.to_string()))?,
    };
    let built_in;
    let reg = match gui_actions {
        Some(custom) => custom,
        None => {
            built_in = GuiActionRegistry::built_in_shell();
            &built_in
        }
    };

    let mut audit = check_keymap_completeness(Some(&index), reg);

    if let Some(root) = src_root {
        let mut files = Vec::new();
        collect_rs_files_no_symlinks(root, &mut files)?;
        audit.files_scanned = files.len();
        for file_path in files {
            let bytes = read_regular_file_bounded(&file_path, MAX_SOURCE_FILE_BYTES)?;
            let raw = String::from_utf8(bytes)
                .map_err(|e| KeymapCheckError::Io(format!("{} is not valid UTF-8: {e}", file_path.display())))?;
            let rel = file_path.strip_prefix(root).unwrap_or(&file_path);
            let rel_str = normalize_rel_path(&rel.display().to_string());
            for (line_no, msg) in scan_source_for_handauthored_menus(&raw, &rel_str) {
                audit.findings.push(KeymapAuditFinding {
                    rule: "hand-authored-menu".to_string(),
                    action: format!("{rel_str}:{line_no}"),
                    detail: msg,
                    path: Some(rel_str.clone()),
                    line: Some(line_no),
                });
            }
        }
        audit.findings.sort_by(|a, b| {
            a.rule
                .cmp(&b.rule)
                .then_with(|| a.action.cmp(&b.action))
                .then_with(|| a.path.cmp(&b.path))
                .then_with(|| a.line.cmp(&b.line))
                .then_with(|| a.detail.cmp(&b.detail))
        });
        audit.passed = audit.findings.is_empty();
    }

    Ok(audit)
}
