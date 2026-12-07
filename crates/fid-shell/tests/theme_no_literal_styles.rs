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

/// Strips `#[cfg(test)]` tail blocks and line/block comments so only production code lines are audited.
fn production_source(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_block_comment = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed == "#[cfg(test)]" {
            break;
        }
        let bytes = line.as_bytes();
        let mut i = 0;
        let mut clean = String::new();
        while i < bytes.len() {
            if in_block_comment {
                if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    in_block_comment = false;
                    i += 2;
                } else {
                    i += 1;
                }
            } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
                break;
            } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                in_block_comment = true;
                i += 2;
            } else {
                clean.push(bytes[i] as char);
                i += 1;
            }
        }
        out.push_str(&clean);
        out.push('\n');
    }
    out
}

fn contains_hex_color_literal(line: &str) -> bool {
    let bytes = line.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'#' && i + 7 <= bytes.len() {
            let six_hex = bytes[i + 1..i + 7].iter().all(|b| b.is_ascii_hexdigit());
            let next_is_hex = bytes.get(i + 7).is_some_and(u8::is_ascii_hexdigit);
            if six_hex && !next_is_hex {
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

#[test]
fn no_literal_colors_outside_theme_map_rs() {
    let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let map_path = src_dir.join("theme").join("map.rs");
    assert!(map_path.is_file(), "expected isolated token mapping module at {}", map_path.display());

    let mut files = Vec::new();
    collect_rs_files(&src_dir, &mut files);
    assert!(files.len() >= 8, "expected all fid-shell modules under {}", src_dir.display());

    let forbidden = ["Color32::from_rgb", "Rgb8 {", "Rgb8{", "Rgba {", "Rgba{"];
    let mut violations = Vec::new();

    for path in files {
        if path == map_path {
            continue;
        }
        let raw = fs::read_to_string(&path).expect("read rust source");
        let prod = production_source(&raw);
        for (idx, line) in prod.lines().enumerate() {
            for pat in forbidden {
                if contains_ident_pattern(line, pat) {
                    violations.push(format!("{}:{}: forbidden literal style token `{pat}`", path.display(), idx + 1));
                }
            }
            if contains_hex_color_literal(line) {
                violations.push(format!("{}:{}: forbidden #rrggbb hex color literal", path.display(), idx + 1));
            }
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
    assert!(!contains_hex_color_literal("let s = \"#1c1d1f00\";"));
}
