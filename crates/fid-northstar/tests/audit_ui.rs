//! Comprehensive library + out-of-process CLI integration test suite for
//! `fid-northstar audit-ui <artifact-dir>` (`PLAT.HW.SUITE.NSTAR`, Track C1).
//!
//! Covers all 26+ cases: 4x4 theme-by-scale matrix, per-theme WCAG/APCA floors (including `hc` 7:1
//! and `floor` 44px auto-enforcement), RGBA anti-gaming & OOB probes, 2D layout hygiene,
//! Machado (2009) CVD + non-color cues, all 3 AccessKit wire formats (canonical, `gpui-pre 0.3.15`
//! `window.debug_a11y_tree_json()`, raw `accesskit 0.25.2` `TreeUpdate` + flat tuple variant),
//! optional 3D callouts, path traversal / symlink containment, bounded JSON/RGBA caps, no-write
//! guarantee without `--out`, and D0 byte-exact determinism across repeated CLI invocations.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use fid_canon::{digest_bytes, parse, to_canonical_bytes, CValue};
use fid_northstar::audit_ui::{
    audit_ui_dir, audit_ui_report_to_canonical_json, A11yInputFormat, AuditUiOptions, ThemeId, MAX_AUDIT_JSON_BYTES,
};
use fid_northstar::p2_visual::{
    audit_status_cvd, Rect2d, Rgb8, RgbaImage, StatusCvdPair, MIN_CVD_DELTA_E_FLOOR, MIN_CVD_DELTA_E_MOONSHOT,
};

static NEXT_TEMP_ID: AtomicUsize = AtomicUsize::new(1);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let seq = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("fid-ns-audit-ui-{}-{seq}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp test dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn write(&self, rel: &str, bytes: &[u8]) {
        let full = self.path.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(&full, bytes).expect("write fixture file");
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fid-northstar")).args(args).output().expect("spawn fid-northstar binary")
}

fn exit_code(out: &Output) -> i32 {
    out.status.code().unwrap_or(-1)
}

fn theme_colors(theme: &str) -> (&'static str, Rgb8, Rgb8) {
    // High-contrast shipped-palette style colors: >= 75 Lc everywhere, hc >= 7:1 WCAG.
    match theme {
        "light" => ("#f8f9fa", Rgb8::new(248, 249, 250), Rgb8::new(17, 24, 39)),
        "dark" => ("#111318", Rgb8::new(17, 19, 24), Rgb8::new(241, 245, 249)),
        "hc" | "high-contrast" | "high_contrast" => ("#000000", Rgb8::new(0, 0, 0), Rgb8::new(255, 255, 255)),
        "floor" | "shop-floor" | "shop_floor" => ("#101820", Rgb8::new(16, 24, 32), Rgb8::new(250, 250, 250)),
        _ => ("#ffffff", Rgb8::new(255, 255, 255), Rgb8::new(0, 0, 0)),
    }
}

fn make_valid_rgba(width: u32, height: u32, bg: Rgb8, fg: Rgb8) -> Vec<u8> {
    let mut img = RgbaImage::solid(width, height, bg);
    // Large foreground block inside region [8..width-8, 8..height-8] leaving 1px+ bg padding at (8,8).
    img.fill_rect(Rect2d::new(16.0, 16.0, (width as f64) - 32.0, (height as f64) - 32.0), fg);
    img.pixels
}

fn valid_layout_json(kiosk: bool) -> String {
    let h = if kiosk { 48.0 } else { 28.0 };
    format!(
        r#"{{
  "schema": 1,
  "boxes": [
    {{
      "id": "panel.results",
      "parent_id": null,
      "rect": {{"x": 0, "y": 0, "w": 800, "h": 400}},
      "text_bounds": null,
      "interactive": false,
      "kiosk_mode": false,
      "decimal_column": null
    }},
    {{
      "id": "row.0.btn",
      "parent_id": "panel.results",
      "rect": {{"x": 12, "y": 12, "w": 220, "h": {h}}},
      "text_bounds": {{"x": 20, "y": 18, "w": 180, "h": 16}},
      "interactive": true,
      "kiosk_mode": {kiosk},
      "decimal_column": null
    }},
    {{
      "id": "row.0.val",
      "parent_id": "panel.results",
      "rect": {{"x": 250, "y": 12, "w": 160, "h": {h}}},
      "text_bounds": {{"x": 258, "y": 18, "w": 140, "h": 16}},
      "interactive": false,
      "kiosk_mode": false,
      "decimal_column": {{"column": "measured_mm", "x": 340.0}}
    }},
    {{
      "id": "row.1.val",
      "parent_id": "panel.results",
      "rect": {{"x": 250, "y": 72, "w": 160, "h": {h}}},
      "text_bounds": {{"x": 258, "y": 78, "w": 140, "h": 16}},
      "interactive": false,
      "kiosk_mode": false,
      "decimal_column": ["measured_mm", 340.0]
    }}
  ]
}}"#
    )
}

fn valid_canonical_a11y_json() -> &'static str {
    r#"{
  "schema": 1,
  "nodes": [
    {"id": "win.main", "parent_id": null, "role": "Window", "name": "Metrology Maven", "interactive": false, "keyboard_focusable": false, "state_summary": "active"},
    {"id": "viz.tree", "parent_id": "win.main", "role": "Tree", "name": "Element Tree", "interactive": true, "keyboard_focusable": true, "state_summary": "expanded"},
    {"id": "viz.tree/datum-a", "parent_id": "viz.tree", "role": "TreeItem", "name": "Datum A Plane", "interactive": true, "keyboard_focusable": true, "state_summary": "selected"},
    {"id": "viz.table", "parent_id": "win.main", "role": "Table", "name": "Characteristics", "interactive": false, "keyboard_focusable": false, "state_summary": "rows=10"},
    {"id": "viz.table/col-0", "parent_id": "viz.table", "role": "ColumnHeader", "name": "Measured (mm)", "interactive": false, "keyboard_focusable": false, "state_summary": "col=0"},
    {"id": "viz.table/row-0", "parent_id": "viz.table", "role": "RowHeader", "name": "CHAR-001", "interactive": false, "keyboard_focusable": false, "state_summary": "row=0"},
    {"id": "viz.table/cell-0-0", "parent_id": "viz.table", "role": "Cell", "name": "0.0500", "interactive": false, "keyboard_focusable": false, "state_summary": "readonly"}
  ]
}"#
}

fn valid_gpui_debug_a11y_json(rendered_at: &str) -> String {
    format!(
        r#"{{
  "root": "a",
  "gpui_focus": "c",
  "active_descendant_focus": null,
  "frame": {{
    "rendered_at": "{rendered_at}",
    "frame_number": 42,
    "window_title": "Metrology Maven",
    "node_count": 9,
    "tab_stop_count": 4,
    "viewport_size": {{"width": 1280.0, "height": 720.0}},
    "scale_factor": 1.0
  }},
  "nodes": {{
    "a": {{
      "accesskit_id": "1",
      "children": ["b", "d", "i"],
      "element_id": "root-win",
      "view": "MainShell",
      "aria": {{"role": "Window", "label": "Metrology Maven"}}
    }},
    "b": {{
      "accesskit_id": "2",
      "children": ["c"],
      "aria": {{"role": "Tree", "label": "Element Tree", "on_action": ["Focus"], "orientation": "Vertical", "size_of_set": 10000}}
    }},
    "c": {{
      "accesskit_id": "3",
      "aria": {{"role": "TreeItem", "label": "Datum A Plane", "on_action": ["Click", "Focus"], "expanded": true, "selected": true, "level": 1}}
    }},
    "d": {{
      "accesskit_id": "4",
      "children": ["e"],
      "aria": {{"role": "Table", "label": "Characteristic Results", "on_action": ["Focus"], "row_count": 100000, "column_count": 4}}
    }},
    "e": {{
      "accesskit_id": "5",
      "children": ["f", "g", "h"],
      "aria": {{"role": "Row", "row_index": 0}}
    }},
    "f": {{
      "accesskit_id": "6",
      "aria": {{"role": "ColumnHeader", "label": "Measured (mm)", "column_index": 1}}
    }},
    "g": {{
      "accesskit_id": "7",
      "aria": {{"role": "RowHeader", "label": "CHAR-001", "row_index": 0}}
    }},
    "h": {{
      "accesskit_id": "8",
      "aria": {{"role": "Cell", "label": "0.0500", "value": "0.0500", "row_index": 0, "column_index": 1}}
    }},
    "i": {{
      "accesskit_id": "9",
      "aria": {{"role": "Button", "label": "Export Package", "on_action": ["Click", "Focus"]}}
    }}
  }}
}}"#
    )
}

fn valid_status_pairs_json() -> &'static str {
    r##"[
    {
      "id": "light.conforms_vs_nonconforms",
      "theme": "light",
      "a_label": "conforms",
      "a_hex": "#004b61",
      "a_glyph": "check-circle",
      "a_text": "CONFORMS",
      "b_label": "nonconforms",
      "b_hex": "#a00013",
      "b_glyph": "x-octagon",
      "b_text": "NONCONFORMS"
    },
    {
      "id": "dark.conforms_vs_nonconforms",
      "theme": "dark",
      "a_label": "conforms",
      "a_hex": "#5ce1e6",
      "a_glyph": "check-circle",
      "a_text": "CONFORMS",
      "b_label": "nonconforms",
      "b_hex": "#ff5a6e",
      "b_glyph": "x-octagon",
      "b_text": "NONCONFORMS"
    }
  ]"##
}

fn write_single_frame_suite(dir: &TempDir, theme: &str, bg_hex: &str, bg: Rgb8, fg: Rgb8) {
    let pixels = make_valid_rgba(128, 64, bg, fg);
    dir.write("frames/main.rgba", &pixels);
    dir.write("layout.json", valid_layout_json(theme == "floor").as_bytes());
    dir.write("a11y.json", valid_canonical_a11y_json().as_bytes());
    let manifest = format!(
        r#"{{
  "schema": 1,
  "suite": "single-frame-demo",
  "layout_path": "layout.json",
  "a11y_path": "a11y.json",
  "frames": [
    {{
      "id": "frame-{theme}-100",
      "theme": "{theme}",
      "scale": 1.0,
      "width": 128,
      "height": 64,
      "bg_hex": "{bg_hex}",
      "rgba_path": "frames/main.rgba",
      "regions": [
        {{"id": "header", "tag": "text", "x": 8, "y": 8, "w": 112, "h": 48}}
      ]
    }}
  ]
}}"#
    );
    dir.write("manifest.json", manifest.as_bytes());
}

fn write_4x4_matrix_suite(dir: &TempDir, use_aliases: bool, drop_cell: Option<(&str, u16)>, gpui_ts: Option<&str>) {
    let themes: [&str; 4] =
        if use_aliases { ["light", "dark", "high-contrast", "shop_floor"] } else { ["light", "dark", "hc", "floor"] };
    let scales: [u16; 4] = [75, 100, 150, 200];

    let mut frames_json = Vec::new();
    for (t_idx, theme) in themes.iter().enumerate() {
        let canon_theme = ThemeId::parse(theme).unwrap().as_str();
        let (bg_hex, bg, fg) = theme_colors(theme);
        for (s_idx, &scale_pct) in scales.iter().enumerate() {
            if drop_cell == Some((canon_theme, scale_pct)) {
                continue;
            }
            let w = (128u32 * u32::from(scale_pct)) / 100;
            let h = (64u32 * u32::from(scale_pct)) / 100;
            let rgba_rel = format!("frames/{canon_theme}_{scale_pct}.rgba");
            let lay_rel = format!("layouts/{canon_theme}_{scale_pct}.json");
            dir.write(&rgba_rel, &make_valid_rgba(w, h, bg, fg));
            dir.write(&lay_rel, valid_layout_json(canon_theme == "floor").as_bytes());

            // Exercise all 3 accepted scale forms across the matrix!
            let scale_field = match (t_idx + s_idx) % 3 {
                0 => format!(r#""scale": {}"#, f64::from(scale_pct) / 100.0),
                1 => format!(r#""scale": "{scale_pct}%""#),
                _ => format!(r#""scale_pct": {scale_pct}"#),
            };
            let region_field = if s_idx % 2 == 0 {
                format!(r#"{{"id": "title", "tag": "text", "x": 8, "y": 8, "w": {}, "h": {}}}"#, w - 16, h - 16)
            } else {
                format!(
                    r#"{{"id": "title", "kind": "text", "rect": {{"x": 8, "y": 8, "w": {}, "h": {}}}}}"#,
                    w - 16,
                    h - 16
                )
            };
            frames_json.push(format!(
                r#"    {{
      "id": "{canon_theme}-{scale_pct}",
      "theme": "{theme}",
      {scale_field},
      "width": {w},
      "height": {h},
      "bg_hex": "{bg_hex}",
      "rgba_path": "{rgba_rel}",
      "layout_path": "{lay_rel}",
      "regions": [{region_field}]
    }}"#
            ));
        }
    }

    match gpui_ts {
        Some(ts) => dir.write("a11y.json", valid_gpui_debug_a11y_json(ts).as_bytes()),
        None => dir.write("a11y.json", valid_canonical_a11y_json().as_bytes()),
    }

    let manifest = format!(
        r#"{{
  "schema": 1,
  "suite": "gpui-4x4-matrix",
  "a11y_path": "a11y.json",
  "status_pairs": {},
  "frames": [
{}
  ]
}}"#,
        valid_status_pairs_json(),
        frames_json.join(",\n")
    );
    dir.write("manifest.json", manifest.as_bytes());
}

fn verify_self_digest(json_bytes: &[u8]) -> CValue {
    let parsed = parse(json_bytes).expect("report must be valid canonical JSON");
    let mut map = match parsed.clone() {
        CValue::Obj(m) => Some(m),
        _ => None,
    }
    .expect("report root must be object");
    let claimed = match map.remove("digest") {
        Some(CValue::Str(s)) => Some(s),
        _ => None,
    }
    .expect("report missing top-level 'digest'");
    assert!(claimed.starts_with("sha256:") && claimed.len() == 71, "bad digest format: {claimed}");
    let recomputed = digest_bytes(&to_canonical_bytes(&CValue::Obj(map)).unwrap()).to_string();
    assert_eq!(claimed, recomputed, "self-verifying top-level digest mismatch");
    parsed
}

// ================================================================== Test 1
#[test]
fn happy_path_4x4_matrix_passes() {
    let dir = TempDir::new("matrix-pass");
    let out = TempDir::new("matrix-out");
    write_4x4_matrix_suite(&dir, false, None, None);

    // Library API check
    let rep = audit_ui_dir(dir.path(), AuditUiOptions { require_matrix: true }).expect("4x4 matrix must pass");
    assert!(rep.passed);
    assert!(rep.matrix_complete);
    assert_eq!(rep.frames_audited, 16);
    assert_eq!(rep.frames.len(), 16);
    assert_eq!(rep.layouts_audited, 16);
    assert!((rep.a11y_completeness_pct - 100.0).abs() < 1e-6);
    assert!(rep.min_cvd_delta_e.unwrap() >= 35.0);
    assert!(rep.cvd_moonshot_35_met);
    assert!(rep.findings.is_empty());

    // Out-of-process CLI check
    let cli = run_cli(&[
        "audit-ui",
        dir.path().to_str().unwrap(),
        "--require-matrix",
        "--json",
        "--out",
        out.path().to_str().unwrap(),
    ]);
    assert_eq!(exit_code(&cli), 0, "stderr: {}", String::from_utf8_lossy(&cli.stderr));
    let stdout_trimmed = String::from_utf8(cli.stdout).unwrap();
    let stdout_bytes = stdout_trimmed.trim_end().as_bytes();
    let file_bytes = fs::read(out.path().join("audit-ui.json")).unwrap();
    assert_eq!(stdout_bytes, file_bytes.as_slice(), "stdout --json must equal audit-ui.json");
    verify_self_digest(&file_bytes);

    let md = fs::read_to_string(out.path().join("AUDIT-UI.md")).unwrap();
    assert!(md.contains("**PASS**"));
    assert!(md.contains("gpui-4x4-matrix"));
    assert!(md.contains("Zero findings."));
}

// ================================================================== Test 2
#[test]
fn happy_path_single_frame_passes_and_writes_nothing_without_out() {
    let dir = TempDir::new("single-pass");
    let (bg_hex, bg, fg) = theme_colors("dark");
    write_single_frame_suite(&dir, "dark", bg_hex, bg, fg);

    let before: Vec<String> =
        fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();

    let rep = audit_ui_dir(dir.path(), AuditUiOptions::default()).expect("single frame must pass");
    assert!(rep.passed);
    assert_eq!(rep.frames_audited, 1);
    assert!(!rep.matrix_complete);
    assert!(rep.findings.is_empty());

    let cli = run_cli(&["audit-ui", dir.path().to_str().unwrap(), "--json"]);
    assert_eq!(exit_code(&cli), 0, "stderr: {}", String::from_utf8_lossy(&cli.stderr));
    verify_self_digest(String::from_utf8(cli.stdout).unwrap().trim_end().as_bytes());

    let after: Vec<String> =
        fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(before, after, "audit-ui without --out must not write any files");
    assert!(!dir.path().join("audit-ui.json").exists());
    assert!(!dir.path().join("AUDIT-UI.md").exists());
}

// ================================================================== Test 3
#[test]
fn theme_aliases_normalize_and_dedup() {
    let dir = TempDir::new("aliases-pass");
    write_4x4_matrix_suite(&dir, true, None, None);
    let rep = audit_ui_dir(dir.path(), AuditUiOptions { require_matrix: true }).expect("aliased 4x4 must pass");
    assert!(rep.passed);
    assert!(rep.matrix_complete);
    assert!(rep.frames.iter().any(|f| f.theme == ThemeId::Hc));
    assert!(rep.frames.iter().any(|f| f.theme == ThemeId::Floor));

    // Duplicate canonical cell ("hc" + "high-contrast" both at 100%) -> NS-CONFIG
    let dup = TempDir::new("aliases-dup");
    let (bg_hex, bg, fg) = theme_colors("hc");
    dup.write("frames/a.rgba", &make_valid_rgba(128, 64, bg, fg));
    dup.write("layout.json", valid_layout_json(false).as_bytes());
    dup.write("a11y.json", valid_canonical_a11y_json().as_bytes());
    let manifest = format!(
        r#"{{
  "schema": 1,
  "suite": "dup-cell",
  "layout_path": "layout.json",
  "a11y_path": "a11y.json",
  "frames": [
    {{"id": "f1", "theme": "hc", "scale": 1.0, "width": 128, "height": 64, "bg_hex": "{bg_hex}", "rgba_path": "frames/a.rgba", "regions": [{{"id": "r", "x": 8, "y": 8, "w": 112, "h": 48}}]}},
    {{"id": "f2", "theme": "high-contrast", "scale": "100%", "width": 128, "height": 64, "bg_hex": "{bg_hex}", "rgba_path": "frames/a.rgba", "regions": [{{"id": "r", "x": 8, "y": 8, "w": 112, "h": 48}}]}}
  ]
}}"#
    );
    dup.write("manifest.json", manifest.as_bytes());
    let err = audit_ui_dir(dup.path(), AuditUiOptions::default()).expect_err("duplicate canonical cell must fail");
    assert_eq!(err.code, "NS-CONFIG");
}

// ================================================================== Test 4
#[test]
fn require_matrix_fails_on_missing_cell() {
    let dir = TempDir::new("missing-cell");
    write_4x4_matrix_suite(&dir, false, Some(("floor", 200)), None);
    let cli = run_cli(&["audit-ui", dir.path().to_str().unwrap(), "--require-matrix"]);
    assert_eq!(exit_code(&cli), 2);
    let stderr = String::from_utf8_lossy(&cli.stderr);
    assert!(stderr.contains("NS-ANTI-GAME"), "stderr: {stderr}");
    assert!(stderr.contains("floor") && stderr.contains("200%"), "stderr must name missing cell: {stderr}");

    // Also verify missing per-frame layout_path under --require-matrix without top-level layout_path.
    let dir2 = TempDir::new("missing-matrix-layout");
    write_4x4_matrix_suite(&dir2, false, None, None);
    let m = fs::read_to_string(dir2.path().join("manifest.json")).unwrap().replacen(
        r#""layout_path": "layouts/light_75.json","#,
        "",
        1,
    );
    dir2.write("manifest.json", m.as_bytes());
    let err = audit_ui_dir(dir2.path(), AuditUiOptions { require_matrix: true })
        .expect_err("missing frame layout under --require-matrix must fail");
    assert_eq!(err.code, "NS-ANTI-GAME");
}

// ================================================================== Test 5
#[test]
fn anti_game_blank_transparent_and_uniform_rgba() {
    let (bg_hex, bg, fg) = theme_colors("light");

    // (a) All-bg RGBA (0% coverage)
    let d1 = TempDir::new("ag-blank");
    write_single_frame_suite(&d1, "light", bg_hex, bg, fg);
    d1.write("frames/main.rgba", &RgbaImage::solid(128, 64, bg).pixels);
    let cli = run_cli(&["audit-ui", d1.path().to_str().unwrap()]);
    assert_eq!(exit_code(&cli), 2);
    assert!(String::from_utf8_lossy(&cli.stderr).contains("NS-ANTI-GAME"));

    // (b) All-transparent rgba(0, 0, 0, 0)
    let d2 = TempDir::new("ag-transparent");
    write_single_frame_suite(&d2, "light", bg_hex, bg, fg);
    d2.write("frames/main.rgba", &vec![0u8; 128 * 64 * 4]);
    let err = audit_ui_dir(d2.path(), AuditUiOptions::default()).expect_err("all-transparent must fail");
    assert_eq!(err.code, "NS-ANTI-GAME");

    // (c) 100% solid non-bg uniform red over white bg (< 2 distinct composited colors)
    let d3 = TempDir::new("ag-uniform-nonbg");
    write_single_frame_suite(&d3, "light", "#ffffff", Rgb8::new(255, 255, 255), fg);
    d3.write("frames/main.rgba", &RgbaImage::solid(128, 64, Rgb8::new(255, 0, 0)).pixels);
    let err = audit_ui_dir(d3.path(), AuditUiOptions::default()).expect_err("uniform solid frame must fail");
    assert_eq!(err.code, "NS-ANTI-GAME");

    // (d) Empty regions: []
    let d4 = TempDir::new("ag-empty-regions");
    write_single_frame_suite(&d4, "light", bg_hex, bg, fg);
    let manifest = r##"{
  "schema": 1, "suite": "empty-reg", "layout_path": "layout.json", "a11y_path": "a11y.json",
  "frames": [{"id": "f", "theme": "light", "scale": 1.0, "width": 128, "height": 64, "bg_hex": "#f8f9fa", "rgba_path": "frames/main.rgba", "regions": []}]
}"##;
    d4.write("manifest.json", manifest.as_bytes());
    let err = audit_ui_dir(d4.path(), AuditUiOptions::default()).expect_err("empty regions must fail");
    assert_eq!(err.code, "NS-ANTI-GAME");

    // (e) Empty frames: []
    let d5 = TempDir::new("ag-empty-frames");
    write_single_frame_suite(&d5, "light", bg_hex, bg, fg);
    d5.write(
        "manifest.json",
        br#"{"schema":1,"suite":"empty-f","layout_path":"layout.json","a11y_path":"a11y.json","frames":[]}"#,
    );
    let err = audit_ui_dir(d5.path(), AuditUiOptions::default()).expect_err("empty frames must fail");
    assert_eq!(err.code, "NS-ANTI-GAME");
}

// ================================================================== Test 6
#[test]
fn anti_game_wrong_rgba_byte_size_and_overflow() {
    let (bg_hex, bg, fg) = theme_colors("light");

    // (a) Truncated w*h*4 - 4 bytes
    let d1 = TempDir::new("rgba-trunc");
    write_single_frame_suite(&d1, "light", bg_hex, bg, fg);
    let mut px = make_valid_rgba(128, 64, bg, fg);
    px.truncate(128 * 64 * 4 - 4);
    d1.write("frames/main.rgba", &px);
    let err = audit_ui_dir(d1.path(), AuditUiOptions::default()).expect_err("truncated RGBA must fail");
    assert_eq!(err.code, "NS-ANTI-GAME");

    // (b) Extra trailing bytes w*h*4 + 4
    let d2 = TempDir::new("rgba-extra");
    write_single_frame_suite(&d2, "light", bg_hex, bg, fg);
    let mut px2 = make_valid_rgba(128, 64, bg, fg);
    px2.extend_from_slice(&[1, 2, 3, 4]);
    d2.write("frames/main.rgba", &px2);
    let cli = run_cli(&["audit-ui", d2.path().to_str().unwrap()]);
    assert_eq!(exit_code(&cli), 2);
    assert!(String::from_utf8_lossy(&cli.stderr).contains("NS-ANTI-GAME"));

    // (c) width = 0
    let d3 = TempDir::new("rgba-zero-w");
    write_single_frame_suite(&d3, "light", bg_hex, bg, fg);
    let m3 = fs::read_to_string(d3.path().join("manifest.json")).unwrap().replace("\"width\": 128", "\"width\": 0");
    d3.write("manifest.json", m3.as_bytes());
    let err = audit_ui_dir(d3.path(), AuditUiOptions::default()).expect_err("width=0 must fail");
    assert_eq!(err.code, "NS-ANTI-GAME");

    // (d) 65536 x 65536 (> 64 MiB / overflow)
    let d4 = TempDir::new("rgba-huge");
    write_single_frame_suite(&d4, "light", bg_hex, bg, fg);
    let m4 = fs::read_to_string(d4.path().join("manifest.json"))
        .unwrap()
        .replace("\"width\": 128", "\"width\": 65536")
        .replace("\"height\": 64", "\"height\": 65536");
    d4.write("manifest.json", m4.as_bytes());
    let err = audit_ui_dir(d4.path(), AuditUiOptions::default()).expect_err("oversized dimensions must fail");
    assert_eq!(err.code, "NS-CONFIG");
}

// ================================================================== Test 7
#[test]
fn path_traversal_and_symlink_escape_rejected() {
    let (bg_hex, bg, fg) = theme_colors("light");

    for (label, bad_path) in [
        ("parent-dotdot", "../outside.rgba"),
        ("absolute-unix", "/etc/hosts"),
        ("backslash-trav", r"sub\\..\\..\\escape.json"),
        ("dot-segment", "./frames/main.rgba"),
        ("drive-prefix", "C:frames/main.rgba"),
    ] {
        let dir = TempDir::new(label);
        write_single_frame_suite(&dir, "light", bg_hex, bg, fg);
        let m = fs::read_to_string(dir.path().join("manifest.json")).unwrap().replace("frames/main.rgba", bad_path);
        dir.write("manifest.json", m.as_bytes());
        let cli = run_cli(&["audit-ui", dir.path().to_str().unwrap()]);
        assert_eq!(exit_code(&cli), 2, "case {label} should exit 2");
        assert!(
            String::from_utf8_lossy(&cli.stderr).contains("NS-CONFIG"),
            "case {label} stderr: {}",
            String::from_utf8_lossy(&cli.stderr)
        );
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let outside = TempDir::new("symlink-secret");
        outside.write("secret.rgba", &make_valid_rgba(128, 64, bg, fg));

        let dir = TempDir::new("symlink-escape");
        write_single_frame_suite(&dir, "light", bg_hex, bg, fg);
        fs::remove_file(dir.path().join("frames/main.rgba")).unwrap();
        symlink(outside.path().join("secret.rgba"), dir.path().join("frames/main.rgba")).unwrap();
        let err = audit_ui_dir(dir.path(), AuditUiOptions::default()).expect_err("symlink escape must fail");
        assert_eq!(err.code, "NS-CONFIG");

        // Also reject manifest.json itself being a symlink outside artifact-dir.
        let dir2 = TempDir::new("symlink-manifest");
        write_single_frame_suite(&dir2, "light", bg_hex, bg, fg);
        let manifest_bytes = fs::read(dir2.path().join("manifest.json")).unwrap();
        outside.write("outside-manifest.json", &manifest_bytes);
        fs::remove_file(dir2.path().join("manifest.json")).unwrap();
        symlink(outside.path().join("outside-manifest.json"), dir2.path().join("manifest.json")).unwrap();
        let err2 = audit_ui_dir(dir2.path(), AuditUiOptions::default()).expect_err("manifest symlink escape must fail");
        assert_eq!(err2.code, "NS-CONFIG");
    }
}

// ================================================================== Test 8
#[test]
fn low_contrast_light_and_hc_7_to_1_gate() {
    // (a) Light theme with low contrast (~2.0:1) fails NS-VIS-CONTRAST.
    let d1 = TempDir::new("low-contrast-light");
    write_single_frame_suite(&d1, "light", "#f0f0f0", Rgb8::new(240, 240, 240), Rgb8::new(175, 175, 175));
    let cli1 = run_cli(&["audit-ui", d1.path().to_str().unwrap(), "--json"]);
    assert_eq!(exit_code(&cli1), 1);
    let stdout1 = String::from_utf8_lossy(&cli1.stdout);
    let stderr1 = String::from_utf8_lossy(&cli1.stderr);
    assert!(stdout1.contains("NS-VIS-CONTRAST") && stdout1.contains("frame-light-100:header"));
    assert!(stderr1.contains("NS-AUDIT-FAIL"));

    // (b) Gray #888888 on #000000 has WCAG ~5.9:1 (passes light 4.5:1, fails hc 7.0:1!).
    let d2 = TempDir::new("hc-7-to-1");
    write_single_frame_suite(&d2, "hc", "#000000", Rgb8::new(0, 0, 0), Rgb8::new(136, 136, 136));
    let cli2 = run_cli(&["audit-ui", d2.path().to_str().unwrap(), "--json"]);
    assert_eq!(exit_code(&cli2), 1);
    let stdout2 = String::from_utf8_lossy(&cli2.stdout);
    assert!(stdout2.contains("NS-VIS-CONTRAST") && stdout2.contains("frame-hc-100:header"));
}

// ================================================================== Test 9
#[test]
fn anti_game_rejects_weakened_contrast_thresholds() {
    let cases = [
        ("light", "text", r#""min_wcag": 2.0"#),
        ("hc", "text", r#""min_wcag": 4.5"#),
        ("light", "text", r#""min_apca_lc": 10.0"#),
        ("hc", "text", r#""min_apca_lc": 60.0"#),
        ("hc", "large-text", r#""min_apca_lc": 50.0"#),
        ("light", "non-text", r#""min_wcag": 2.0"#),
    ];
    for (idx, (theme, tag, override_field)) in cases.iter().enumerate() {
        let dir = TempDir::new(&format!("weaken-{idx}"));
        let (bg_hex, bg, fg) = theme_colors(theme);
        write_single_frame_suite(&dir, theme, bg_hex, bg, fg);
        let manifest = format!(
            r#"{{
  "schema": 1, "suite": "weaken", "layout_path": "layout.json", "a11y_path": "a11y.json",
  "frames": [{{
    "id": "f", "theme": "{theme}", "scale": 1.0, "width": 128, "height": 64, "bg_hex": "{bg_hex}", "rgba_path": "frames/main.rgba",
    "regions": [{{"id": "r", "tag": "{tag}", "x": 8, "y": 8, "w": 112, "h": 48, {override_field}}}]
  }}]
}}"#
        );
        dir.write("manifest.json", manifest.as_bytes());
        let err = audit_ui_dir(dir.path(), AuditUiOptions::default())
            .expect_err(&format!("case {idx} ({theme}, {tag}, {override_field}) must reject weakening"));
        assert_eq!(err.code, "NS-ANTI-GAME");
    }

    // Verify non-text with min_wcag=3.0 and min_apca_lc=0.0 is accepted.
    let ok_dir = TempDir::new("nontext-ok");
    let (bg_hex, bg, fg) = theme_colors("light");
    write_single_frame_suite(&ok_dir, "light", bg_hex, bg, fg);
    let ok_manifest = format!(
        r#"{{
  "schema": 1, "suite": "nontext", "layout_path": "layout.json", "a11y_path": "a11y.json",
  "frames": [{{
    "id": "f", "theme": "light", "scale": 1.0, "width": 128, "height": 64, "bg_hex": "{bg_hex}", "rgba_path": "frames/main.rgba",
    "regions": [{{"id": "focus-ring", "tag": "non-text", "x": 8, "y": 8, "w": 112, "h": 48, "min_wcag": 3.0, "min_apca_lc": 0.0}}]
  }}]
}}"#
    );
    ok_dir.write("manifest.json", ok_manifest.as_bytes());
    let rep = audit_ui_dir(ok_dir.path(), AuditUiOptions::default()).unwrap();
    assert!(rep.passed);
}

// ================================================================== Test 10
#[test]
fn empty_glyph_region_zero_area_and_oob_region() {
    let dir = TempDir::new("vis-region-defects");
    let (bg_hex, bg, fg) = theme_colors("light");
    let mut img = RgbaImage::solid(128, 64, bg);
    // Foreground block only in left half so right half has zero glyphs.
    img.fill_rect(Rect2d::new(12.0, 12.0, 40.0, 40.0), fg);
    dir.write("frames/main.rgba", &img.pixels);
    dir.write("layout.json", valid_layout_json(false).as_bytes());
    dir.write("a11y.json", valid_canonical_a11y_json().as_bytes());
    let manifest = format!(
        r#"{{
  "schema": 1, "suite": "region-defects", "layout_path": "layout.json", "a11y_path": "a11y.json",
  "frames": [{{
    "id": "f1", "theme": "light", "scale": 1.0, "width": 128, "height": 64, "bg_hex": "{bg_hex}", "rgba_path": "frames/main.rgba",
    "regions": [
      {{"id": "blank-area", "x": 70, "y": 8, "w": 40, "h": 40}},
      {{"id": "zero-w", "x": 8, "y": 8, "w": 0, "h": 20}},
      {{"id": "oob-right", "x": 100, "y": 8, "w": 50, "h": 20}}
    ]
  }}]
}}"#
    );
    dir.write("manifest.json", manifest.as_bytes());

    let rep = audit_ui_dir(dir.path(), AuditUiOptions::default()).unwrap();
    assert!(!rep.passed);
    assert!(rep.findings.iter().any(|f| f.code == "NS-VIS-NO-GLYPHS" && f.subject == "f1:blank-area"));
    assert!(rep.findings.iter().any(|f| f.code == "NS-VIS-EMPTY-REGION" && f.subject == "f1:zero-w"));
    assert!(rep.findings.iter().any(|f| f.code == "NS-VIS-OOB-REGION" && f.subject == "f1:oob-right"));
    assert_eq!(rep.frames[0].findings_count, 3);
}

// ================================================================== Test 11
#[test]
fn layout_text_clip_overflow_and_sibling_overlap() {
    let dir = TempDir::new("lay-clip-ovf-ovl");
    let (bg_hex, bg, fg) = theme_colors("light");
    write_single_frame_suite(&dir, "light", bg_hex, bg, fg);
    let bad_layout = r#"[
  {"id": "root", "parent_id": null, "rect": {"x": 0, "y": 0, "w": 200, "h": 100}, "interactive": false},
  {"id": "clipped", "parent_id": "root", "rect": {"x": 10, "y": 10, "w": 50, "h": 28}, "text_bounds": {"x": 10, "y": 10, "w": 90, "h": 20}, "interactive": true},
  {"id": "overflow_and_overlap", "parent_id": "root", "rect": {"x": 30, "y": 15, "w": 200, "h": 28}, "interactive": false}
]"#;
    dir.write("layout.json", bad_layout.as_bytes());

    let cli = run_cli(&["audit-ui", dir.path().to_str().unwrap(), "--json"]);
    assert_eq!(exit_code(&cli), 1);
    let s = String::from_utf8_lossy(&cli.stdout);
    assert!(s.contains("NS-LAY-CLIP"));
    assert!(s.contains("NS-LAY-OVERFLOW"));
    assert!(s.contains("NS-LAY-OVERLAP"));
}

// ================================================================== Test 12
#[test]
fn layout_target_size_desktop_24px_and_floor_44px() {
    // (a) Desktop 20x24 fails 24px
    let d1 = TempDir::new("target-desktop");
    let (bg_hex, bg, fg) = theme_colors("light");
    write_single_frame_suite(&d1, "light", bg_hex, bg, fg);
    d1.write(
        "layout.json",
        br#"[{"id":"btn","rect":{"x":0,"y":0,"w":20,"h":24},"interactive":true,"kiosk_mode":false}]"#,
    );
    let cli1 = run_cli(&["audit-ui", d1.path().to_str().unwrap(), "--json"]);
    assert_eq!(exit_code(&cli1), 1);
    assert!(String::from_utf8_lossy(&cli1.stdout).contains("NS-LAY-TARGET"));

    // (b) floor frame with interactive 36x36 and kiosk_mode: false STILL fails 44px auto-enforcement!
    let d2 = TempDir::new("target-floor-frame");
    let (fhex, fbg, ffg) = theme_colors("floor");
    d2.write("frames/main.rgba", &make_valid_rgba(128, 64, fbg, ffg));
    d2.write("a11y.json", valid_canonical_a11y_json().as_bytes());
    d2.write(
        "floor_layout.json",
        br#"[{"id":"btn","rect":{"x":0,"y":0,"w":36,"h":36},"interactive":true,"kiosk_mode":false}]"#,
    );
    let m2 = format!(
        r#"{{"schema":1,"suite":"floor-t","a11y_path":"a11y.json","frames":[{{"id":"fl","theme":"floor","scale":1.0,"width":128,"height":64,"bg_hex":"{fhex}","rgba_path":"frames/main.rgba","layout_path":"floor_layout.json","regions":[{{"id":"r","x":8,"y":8,"w":112,"h":48}}]}}]}}"#
    );
    d2.write("manifest.json", m2.as_bytes());
    let cli2 = run_cli(&["audit-ui", d2.path().to_str().unwrap(), "--json"]);
    assert_eq!(exit_code(&cli2), 1);
    assert!(String::from_utf8_lossy(&cli2.stdout).contains("NS-LAY-TARGET"));

    // (c) Explicit kiosk_mode: true with 40x40 fails 44px even on light theme.
    let d3 = TempDir::new("target-kiosk-flag");
    write_single_frame_suite(&d3, "light", bg_hex, bg, fg);
    d3.write(
        "layout.json",
        br#"[{"id":"btn","rect":{"x":0,"y":0,"w":40,"h":40},"interactive":true,"kiosk_mode":true}]"#,
    );
    let cli3 = run_cli(&["audit-ui", d3.path().to_str().unwrap(), "--json"]);
    assert_eq!(exit_code(&cli3), 1);
    assert!(String::from_utf8_lossy(&cli3.stdout).contains("NS-LAY-TARGET"));

    // (d) Top-level layout_path when ALL frames are floor theme ALSO auto-enforces 44px.
    let d4 = TempDir::new("target-all-floor-top");
    write_single_frame_suite(&d4, "floor", fhex, fbg, ffg);
    d4.write(
        "layout.json",
        br#"[{"id":"btn","rect":{"x":0,"y":0,"w":36,"h":36},"interactive":true,"kiosk_mode":false}]"#,
    );
    let rep4 = audit_ui_dir(d4.path(), AuditUiOptions::default()).unwrap();
    assert!(!rep4.passed);
    assert!(rep4.findings.iter().any(|f| f.code == "NS-LAY-TARGET"));
}

// ================================================================== Test 13
#[test]
fn layout_tabular_decimal_jitter_and_invalid_box() {
    let dir = TempDir::new("lay-tabular-invalid");
    let (bg_hex, bg, fg) = theme_colors("light");
    write_single_frame_suite(&dir, "light", bg_hex, bg, fg);
    let bad = r#"[
  {"id": "r1", "rect": {"x": 0, "y": 0, "w": 120, "h": 28}, "decimal_column": {"column": "deviation_mm", "x": 340.0}},
  {"id": "r2", "rect": {"x": 0, "y": 40, "w": 120, "h": 28}, "decimal_column": ["deviation_mm", 340.25]},
  {"id": "neg", "rect": {"x": 0, "y": 80, "w": -10, "h": 28}}
]"#;
    dir.write("layout.json", bad.as_bytes());
    let cli = run_cli(&["audit-ui", dir.path().to_str().unwrap(), "--json"]);
    assert_eq!(exit_code(&cli), 1);
    let s = String::from_utf8_lossy(&cli.stdout);
    assert!(s.contains("NS-LAY-TABULAR"));
    assert!(s.contains("NS-LAY-INVALID"));
}

// ================================================================== Test 14
#[test]
fn layout_corrupt_empty_dup_id_dangling_parent_and_cycle() {
    let (bg_hex, bg, fg) = theme_colors("light");
    let cases = [
        ("empty", "[]", "NS-ANTI-GAME"),
        (
            "dup-id",
            r#"[{"id":"a","rect":{"x":0,"y":0,"w":10,"h":10}},{"id":"a","rect":{"x":20,"y":0,"w":10,"h":10}}]"#,
            "NS-CONFIG",
        ),
        ("dangling", r#"[{"id":"a","parent_id":"ghost","rect":{"x":0,"y":0,"w":10,"h":10}}]"#, "NS-CONFIG"),
        ("self-parent", r#"[{"id":"a","parent_id":"a","rect":{"x":0,"y":0,"w":10,"h":10}}]"#, "NS-CONFIG"),
        (
            "cycle",
            r#"[{"id":"a","parent_id":"b","rect":{"x":0,"y":0,"w":10,"h":10}},{"id":"b","parent_id":"a","rect":{"x":0,"y":0,"w":10,"h":10}}]"#,
            "NS-CONFIG",
        ),
    ];
    for (name, lay, expected_code) in cases {
        let dir = TempDir::new(&format!("lay-corrupt-{name}"));
        write_single_frame_suite(&dir, "light", bg_hex, bg, fg);
        dir.write("layout.json", lay.as_bytes());
        let err = audit_ui_dir(dir.path(), AuditUiOptions::default())
            .expect_err(&format!("corrupt layout case '{name}' must fail"));
        assert_eq!(err.code, expected_code, "case {name}: {err}");
    }
}

// ================================================================== Test 15
#[test]
fn cvd_delta_e_collapse_threshold_weakening_and_external_file() {
    let (bg_hex, bg, fg) = theme_colors("light");

    // (a) Red #be3228 vs green #3c9b32 collapses under deuteranopia (< 18 dE).
    let d1 = TempDir::new("cvd-collapse");
    write_single_frame_suite(&d1, "light", bg_hex, bg, fg);
    let m1 = format!(
        r##"{{
  "schema": 1, "suite": "cvd-fail", "layout_path": "layout.json", "a11y_path": "a11y.json",
  "status_pairs": [{{
    "id": "bad-rg", "theme": "light",
    "a_label": "ok", "a_hex": "#3c9b32", "a_glyph": "check", "a_text": "OK",
    "b_label": "fail", "b_hex": "#be3228", "b_glyph": "cross", "b_text": "FAIL"
  }}],
  "frames": [{{"id":"f","theme":"light","scale":1.0,"width":128,"height":64,"bg_hex":"{bg_hex}","rgba_path":"frames/main.rgba","regions":[{{"id":"r","x":8,"y":8,"w":112,"h":48}}]}}]
}}"##
    );
    d1.write("manifest.json", m1.as_bytes());
    let cli = run_cli(&["audit-ui", d1.path().to_str().unwrap(), "--json"]);
    assert_eq!(exit_code(&cli), 1);
    let s = String::from_utf8_lossy(&cli.stdout);
    assert!(s.contains("NS-CVD-DELTA-E") && s.contains("deuteranopia"));

    // (b) Weakening min_delta_e < 18.0 fails NS-ANTI-GAME.
    let d2 = TempDir::new("cvd-weaken");
    write_single_frame_suite(&d2, "light", bg_hex, bg, fg);
    let m2 = m1.replace(r#""b_text": "FAIL""#, r#""b_text": "FAIL", "min_delta_e": 5.0"#);
    d2.write("manifest.json", m2.as_bytes());
    let err = audit_ui_dir(d2.path(), AuditUiOptions::default()).expect_err("min_delta_e=5 must fail");
    assert_eq!(err.code, "NS-ANTI-GAME");

    // (c) status_pairs_path external file works, empty fails NS-CONFIG, and both inline+path fails NS-CONFIG.
    let d3 = TempDir::new("cvd-ext-file");
    write_single_frame_suite(&d3, "light", bg_hex, bg, fg);
    d3.write("status_pairs.json", valid_status_pairs_json().as_bytes());
    let m3 = format!(
        r#"{{"schema":1,"suite":"cvd-path","layout_path":"layout.json","a11y_path":"a11y.json","status_pairs_path":"status_pairs.json","frames":[{{"id":"f","theme":"light","scale":1.0,"width":128,"height":64,"bg_hex":"{bg_hex}","rgba_path":"frames/main.rgba","regions":[{{"id":"r","x":8,"y":8,"w":112,"h":48}}]}}]}}"#
    );
    d3.write("manifest.json", m3.as_bytes());
    let rep3 = audit_ui_dir(d3.path(), AuditUiOptions::default()).unwrap();
    assert!(rep3.passed);
    assert_eq!(rep3.cvd_pairs_audited, 2);
    assert!(rep3.cvd_moonshot_35_met);

    // Both status_pairs and status_pairs_path -> NS-CONFIG
    let m_both = m3.replace(
        r#""status_pairs_path":"status_pairs.json""#,
        &format!(r#""status_pairs_path":"status_pairs.json","status_pairs":{}"#, valid_status_pairs_json()),
    );
    d3.write("manifest.json", m_both.as_bytes());
    assert_eq!(audit_ui_dir(d3.path(), AuditUiOptions::default()).unwrap_err().code, "NS-CONFIG");

    // Empty status_pairs: [] -> NS-CONFIG
    let m_empty = m3.replace(r#""status_pairs_path":"status_pairs.json""#, r#""status_pairs":[]"#);
    d3.write("manifest.json", m_empty.as_bytes());
    assert_eq!(audit_ui_dir(d3.path(), AuditUiOptions::default()).unwrap_err().code, "NS-CONFIG");
}

// ================================================================== Test 16
#[test]
fn cvd_missing_or_identical_noncolor_cue_fails() {
    let dir = TempDir::new("cvd-cues");
    let (bg_hex, bg, fg) = theme_colors("light");
    write_single_frame_suite(&dir, "light", bg_hex, bg, fg);
    let manifest = format!(
        r##"{{
  "schema": 1, "suite": "cvd-cues", "layout_path": "layout.json", "a11y_path": "a11y.json",
  "status_pairs": [
    {{
      "id": "clash-glyph", "theme": "light",
      "a_label": "conforms", "a_hex": "#004b61", "a_glyph": "badge", "a_text": "CONFORMS",
      "b_label": "nonconforms", "b_hex": "#a00013", "b_glyph": "badge", "b_text": "NONCONFORMS"
    }},
    {{
      "id": "empty-text", "theme": "light",
      "a_label": "conforms", "a_hex": "#004b61", "a_glyph": "check", "a_text": "CONFORMS",
      "b_label": "nonconforms", "b_hex": "#a00013", "b_glyph": "cross", "b_text": ""
    }},
    {{
      "id": "clash-text-ci", "theme": "light",
      "a_label": "conforms", "a_hex": "#004b61", "a_glyph": "check", "a_text": "Status",
      "b_label": "nonconforms", "b_hex": "#a00013", "b_glyph": "cross", "b_text": "status"
    }}
  ],
  "frames": [{{"id":"f","theme":"light","scale":1.0,"width":128,"height":64,"bg_hex":"{bg_hex}","rgba_path":"frames/main.rgba","regions":[{{"id":"r","x":8,"y":8,"w":112,"h":48}}]}}]
}}"##
    );
    dir.write("manifest.json", manifest.as_bytes());
    let cli = run_cli(&["audit-ui", dir.path().to_str().unwrap(), "--json"]);
    assert_eq!(exit_code(&cli), 1);
    let s = String::from_utf8_lossy(&cli.stdout);
    assert!(s.contains("NS-CVD-CUE-CLASH"));
    assert!(s.contains("NS-CVD-NO-CUE"));
}

// ================================================================== Test 17
#[test]
fn a11y_missing_each_required_container_role() {
    let (bg_hex, bg, fg) = theme_colors("light");
    let all_nodes = [
        (
            "Window",
            r#"{"id":"win","parent_id":null,"role":"Window","name":"App","interactive":false,"keyboard_focusable":false,"state_summary":"active"}"#,
        ),
        (
            "Tree",
            r#"{"id":"tr","parent_id":"win","role":"Tree","name":"Tree","interactive":true,"keyboard_focusable":true,"state_summary":"expanded"}"#,
        ),
        (
            "TreeItem",
            r#"{"id":"ti","parent_id":"tr","role":"TreeItem","name":"Item","interactive":true,"keyboard_focusable":true,"state_summary":"selected"}"#,
        ),
        (
            "Table",
            r#"{"id":"tb","parent_id":"win","role":"Table","name":"Table","interactive":false,"keyboard_focusable":false,"state_summary":"rows=1"}"#,
        ),
        (
            "RowHeader",
            r#"{"id":"rh","parent_id":"tb","role":"RowHeader","name":"Row 1","interactive":false,"keyboard_focusable":false,"state_summary":"row=0"}"#,
        ),
        (
            "ColumnHeader",
            r#"{"id":"ch","parent_id":"tb","role":"ColumnHeader","name":"Col 1","interactive":false,"keyboard_focusable":false,"state_summary":"col=0"}"#,
        ),
        (
            "Cell",
            r#"{"id":"cl","parent_id":"tb","role":"Cell","name":"0.0500","interactive":false,"keyboard_focusable":false,"state_summary":"readonly"}"#,
        ),
    ];

    for omit in ["Tree", "TreeItem", "Table", "RowHeader", "ColumnHeader", "Cell"] {
        let dir = TempDir::new(&format!("a11y-omit-{omit}"));
        write_single_frame_suite(&dir, "light", bg_hex, bg, fg);
        // When omitting Tree or Table, reparent their direct children to win so structural parent_id stays valid.
        let filtered: Vec<String> = all_nodes
            .iter()
            .filter(|(role, _)| *role != omit)
            .map(|(_, json)| {
                let mut s = (*json).to_owned();
                if omit == "Tree" {
                    s = s.replace(r#""parent_id":"tr""#, r#""parent_id":"win""#);
                }
                if omit == "Table" {
                    s = s.replace(r#""parent_id":"tb""#, r#""parent_id":"win""#);
                }
                s
            })
            .collect();
        dir.write("a11y.json", format!(r#"{{"schema":1,"nodes":[{}]}}"#, filtered.join(",")).as_bytes());
        let rep = audit_ui_dir(dir.path(), AuditUiOptions::default()).unwrap();
        assert!(!rep.passed, "omitting {omit} must fail");
        assert!(rep.a11y_completeness_pct < 100.0, "omitting {omit} must lower completeness < 100");
        assert!(
            rep.findings.iter().any(|f| f.code == "NS-A11Y-MISSING-CONTAINER" && f.subject == omit),
            "omitting {omit} must emit NS-A11Y-MISSING-CONTAINER for {omit}, got {:?}",
            rep.findings
        );
    }
}

// ================================================================== Test 18
#[test]
fn a11y_flat_bag_of_roles_fails_hierarchy() {
    let dir = TempDir::new("a11y-flat-bag");
    let (bg_hex, bg, fg) = theme_colors("light");
    write_single_frame_suite(&dir, "light", bg_hex, bg, fg);
    let flat_bag = r#"{
  "schema": 1,
  "nodes": [
    {"id":"win","parent_id":null,"role":"Window","name":"App","interactive":false,"keyboard_focusable":false,"state_summary":"active"},
    {"id":"tr","parent_id":"win","role":"Tree","name":"Tree","interactive":true,"keyboard_focusable":true,"state_summary":"expanded"},
    {"id":"ti","parent_id":"win","role":"TreeItem","name":"Item","interactive":true,"keyboard_focusable":true,"state_summary":"selected"},
    {"id":"tb","parent_id":"win","role":"Table","name":"Table","interactive":false,"keyboard_focusable":false,"state_summary":"rows=1"},
    {"id":"rh","parent_id":"win","role":"RowHeader","name":"Row 1","interactive":false,"keyboard_focusable":false,"state_summary":"row=0"},
    {"id":"ch","parent_id":"win","role":"ColumnHeader","name":"Col 1","interactive":false,"keyboard_focusable":false,"state_summary":"col=0"},
    {"id":"cl","parent_id":"win","role":"Cell","name":"0.0500","interactive":false,"keyboard_focusable":false,"state_summary":"readonly"}
  ]
}"#;
    dir.write("a11y.json", flat_bag.as_bytes());
    let cli = run_cli(&["audit-ui", dir.path().to_str().unwrap(), "--json"]);
    assert_eq!(exit_code(&cli), 1);
    let rep = audit_ui_dir(dir.path(), AuditUiOptions::default()).unwrap();
    assert_eq!(rep.findings.iter().filter(|f| f.code == "NS-A11Y-ORPHAN-TREEITEM").count(), 1);
    assert_eq!(rep.findings.iter().filter(|f| f.code == "NS-A11Y-ORPHAN-TABLECELL").count(), 3);
}

// ================================================================== Test 19
#[test]
fn a11y_empty_name_empty_state_and_pointer_only() {
    let dir = TempDir::new("a11y-name-state-kb");
    let (bg_hex, bg, fg) = theme_colors("light");
    write_single_frame_suite(&dir, "light", bg_hex, bg, fg);
    let bad = r#"{
  "schema": 1,
  "nodes": [
    {"id":"win","parent_id":null,"role":"Window","name":"App","interactive":false,"keyboard_focusable":false,"state_summary":"active"},
    {"id":"tr","parent_id":"win","role":"Tree","name":"","interactive":false,"keyboard_focusable":false,"state_summary":"expanded"},
    {"id":"ti","parent_id":"tr","role":"TreeItem","name":"Item","interactive":false,"keyboard_focusable":false,"state_summary":""},
    {"id":"tb","parent_id":"win","role":"Table","name":"Table","interactive":false,"keyboard_focusable":false,"state_summary":""},
    {"id":"rh","parent_id":"tb","role":"RowHeader","name":"Row 1","interactive":false,"keyboard_focusable":false,"state_summary":"row=0"},
    {"id":"ch","parent_id":"tb","role":"ColumnHeader","name":"Col 1","interactive":false,"keyboard_focusable":false,"state_summary":"col=0"},
    {"id":"cl","parent_id":"tb","role":"Cell","name":"0.0500","interactive":false,"keyboard_focusable":false,"state_summary":"readonly"},
    {"id":"btn","parent_id":"win","role":"Button","name":"","interactive":true,"keyboard_focusable":false,"state_summary":"enabled"}
  ]
}"#;
    dir.write("a11y.json", bad.as_bytes());
    let cli = run_cli(&["audit-ui", dir.path().to_str().unwrap(), "--json"]);
    assert_eq!(exit_code(&cli), 1);
    let rep = audit_ui_dir(dir.path(), AuditUiOptions::default()).unwrap();
    assert!(rep.a11y_completeness_pct < 100.0);
    assert!(rep.findings.iter().any(|f| f.code == "NS-A11Y-NO-NAME" && f.subject == "tr"));
    assert!(rep.findings.iter().any(|f| f.code == "NS-A11Y-NO-NAME" && f.subject == "btn"));
    assert!(rep.findings.iter().any(|f| f.code == "NS-A11Y-NO-STATE" && f.subject == "ti"));
    assert!(rep.findings.iter().any(|f| f.code == "NS-A11Y-NO-STATE" && f.subject == "tb"));
    assert!(rep.findings.iter().any(|f| f.code == "NS-A11Y-NO-KB" && f.subject == "btn"));
}

// ================================================================== Test 20
#[test]
fn a11y_gpui_debug_json_format_passes_and_ignores_timestamp() {
    let d1 = TempDir::new("gpui-a11y-1");
    let d2 = TempDir::new("gpui-a11y-2");
    let (bg_hex, bg, fg) = theme_colors("dark");
    write_single_frame_suite(&d1, "dark", bg_hex, bg, fg);
    write_single_frame_suite(&d2, "dark", bg_hex, bg, fg);
    d1.write("a11y.json", valid_gpui_debug_a11y_json("2026-12-01T10:00:00.000-08:00").as_bytes());
    d2.write("a11y.json", valid_gpui_debug_a11y_json("2026-12-02T23:59:59.999+00:00").as_bytes());

    let r1 = audit_ui_dir(d1.path(), AuditUiOptions::default()).expect("gpui debug a11y must pass");
    let r2 = audit_ui_dir(d2.path(), AuditUiOptions::default()).expect("gpui debug a11y must pass");
    assert!(r1.passed);
    assert_eq!(r1.a11y_format, A11yInputFormat::GpuiDebug);
    assert!((r1.a11y_completeness_pct - 100.0).abs() < 1e-6);

    let j1 = audit_ui_report_to_canonical_json(&r1).unwrap();
    let j2 = audit_ui_report_to_canonical_json(&r2).unwrap();
    assert_eq!(j1, j2, "changing frame.rendered_at must produce byte-identical output");
    assert_eq!(r1.digest, r2.digest);
    assert_eq!(r1.a11y_digest, r2.a11y_digest);
}

// ================================================================== Test 21
#[test]
fn a11y_gpui_debug_json_detects_missing_focus_orphan_and_no_state() {
    let dir = TempDir::new("gpui-a11y-fail");
    let (bg_hex, bg, fg) = theme_colors("light");
    write_single_frame_suite(&dir, "light", bg_hex, bg, fg);
    let bad_gpui = r#"{
  "root": "a",
  "gpui_focus": null,
  "active_descendant_focus": null,
  "nodes": {
    "a": {"accesskit_id": "1", "children": ["b", "c", "d", "i"], "aria": {"role": "Window", "label": "App"}},
    "b": {"accesskit_id": "2", "aria": {"role": "Tree", "label": "Element Tree", "on_action": ["Focus"], "orientation": "Vertical"}},
    "c": {"accesskit_id": "3", "aria": {"role": "TreeItem", "label": "Orphan Item", "on_action": ["Focus"], "selected": false}},
    "d": {"accesskit_id": "4", "children": ["f", "g", "h"], "aria": {"role": "Table", "label": "Results"}},
    "f": {"accesskit_id": "6", "aria": {"role": "ColumnHeader", "label": "Measured", "column_index": 0}},
    "g": {"accesskit_id": "7", "aria": {"role": "RowHeader", "label": "CHAR-1", "row_index": 0}},
    "h": {"accesskit_id": "8", "aria": {"role": "Cell", "label": "0.0500", "value": "0.0500"}},
    "i": {"accesskit_id": "9", "aria": {"role": "Button", "label": "Pointer Only", "on_action": ["Click"]}}
  }
}"#;
    dir.write("a11y.json", bad_gpui.as_bytes());
    let rep = audit_ui_dir(dir.path(), AuditUiOptions::default()).unwrap();
    assert!(!rep.passed);
    assert!(rep.findings.iter().any(|f| f.code == "NS-A11Y-NO-KB" && f.subject == "i"));
    assert!(rep.findings.iter().any(|f| f.code == "NS-A11Y-ORPHAN-TREEITEM" && f.subject == "c"));
    // Table has NO state/count properties -> must fail NS-A11Y-NO-STATE (no synthetic fallback!)
    assert!(rep.findings.iter().any(|f| f.code == "NS-A11Y-NO-STATE" && f.subject == "d"));
}

// ================================================================== Test 22
#[test]
fn a11y_raw_accesskit_025_tree_update_passes() {
    let dir = TempDir::new("accesskit-025-pass");
    let (bg_hex, bg, fg) = theme_colors("light");
    write_single_frame_suite(&dir, "light", bg_hex, bg, fg);
    // Exact accesskit 0.25.2 TreeUpdate wire format: camelCase roles, u32 actions/childActions/flags, properties map.
    // Tree sets childActions = 2 (Action::Focus = 1 << 1), inherited by direct child TreeItem!
    let tree_update = r#"{
  "nodes": [
    [0, {"role": "window", "actions": 0, "childActions": 0, "flags": 0, "properties": {"children": [1, 3], "label": "Metrology Maven"}}],
    [1, {"role": "tree", "actions": 2, "childActions": 2, "flags": 0, "properties": {"children": [2], "label": "Element Tree", "orientation": "vertical"}}],
    [2, {"role": "treeItem", "actions": 1, "childActions": 0, "flags": 0, "properties": {"label": "Datum A", "expanded": true, "level": 1}}],
    [3, {"role": "table", "actions": 2, "childActions": 0, "flags": 0, "properties": {"children": [4], "label": "Characteristics", "rowCount": 1, "columnCount": 2}}],
    [4, {"role": "row", "actions": 0, "childActions": 0, "flags": 0, "properties": {"children": [5, 6, 7], "rowIndex": 0}}],
    [5, {"role": "columnHeader", "actions": 0, "childActions": 0, "flags": 0, "properties": {"label": "Measured", "columnIndex": 1, "sortDirection": "ascending"}}],
    [6, {"role": "rowHeader", "actions": 0, "childActions": 0, "flags": 0, "properties": {"label": "CHAR-001", "rowIndex": 0}}],
    [7, {"role": "cell", "actions": 0, "childActions": 0, "flags": 256, "properties": {"label": "0.0500", "rowIndex": 0, "columnIndex": 1}}]
  ],
  "tree": {"root": 0, "toolkitName": "gpui-pre", "toolkitVersion": "0.3.15"},
  "treeId": "00000000-0000-0000-0000-000000000000",
  "focus": 2
}"#;
    dir.write("a11y.json", tree_update.as_bytes());
    let cli = run_cli(&["audit-ui", dir.path().to_str().unwrap(), "--json"]);
    assert_eq!(exit_code(&cli), 0, "stderr: {}", String::from_utf8_lossy(&cli.stderr));
    let rep = audit_ui_dir(dir.path(), AuditUiOptions::default()).unwrap();
    assert!(rep.passed);
    assert_eq!(rep.a11y_format, A11yInputFormat::AccessKitTreeUpdate);
    assert!((rep.a11y_completeness_pct - 100.0).abs() < 1e-6);
}

// ================================================================== Test 23
#[test]
fn a11y_flat_accesskit_tuple_variant_passes() {
    let dir = TempDir::new("accesskit-flat-tuple");
    let (bg_hex, bg, fg) = theme_colors("dark");
    write_single_frame_suite(&dir, "dark", bg_hex, bg, fg);
    let flat = r#"{
  "nodes": [
    [0, {"role": "Window", "label": "Metrology Maven", "children": [1, 3]}],
    [1, {"role": "Tree", "label": "Element Tree", "actions": ["focus"], "orientation": "vertical", "children": [2]}],
    [2, {"role": "TreeItem", "label": "Datum A", "actions": ["click", "focus"], "expanded": true}],
    [3, {"role": "Table", "label": "Characteristics", "row_count": 1, "children": [4, 5, 6]}],
    [4, {"role": "ColumnHeader", "label": "Measured", "column_index": 0}],
    [5, {"role": "RowHeader", "label": "CHAR-001", "row_index": 0}],
    [6, {"role": "Cell", "label": "0.0500", "readonly": true}]
  ],
  "focus": 2
}"#;
    dir.write("a11y.json", flat.as_bytes());
    let rep = audit_ui_dir(dir.path(), AuditUiOptions::default()).expect("flat accesskit tuple must pass");
    assert!(rep.passed);
    assert_eq!(rep.a11y_format, A11yInputFormat::AccessKitTreeUpdate);
    assert!((rep.a11y_completeness_pct - 100.0).abs() < 1e-6);
}

// ================================================================== Test 24
#[test]
fn a11y_corrupt_json_cycles_unknown_role_and_nodeid_precision() {
    let (bg_hex, bg, fg) = theme_colors("light");
    let cases = [
        (
            "unknown-role",
            r#"{"schema":1,"nodes":[{"id":"a","parent_id":null,"role":"BogusWidget","name":"x","interactive":false,"keyboard_focusable":false,"state_summary":"ok"}]}"#,
            "NS-CONFIG",
        ),
        ("unknown-top-key", r#"{"schema":1,"extra":1,"nodes":[]}"#, "NS-ANTI-GAME"),
        (
            "unknown-top-key-nonempty",
            r#"{"schema":1,"extra":1,"nodes":[{"id":"a","parent_id":null,"role":"Window","name":"x","interactive":false,"keyboard_focusable":false,"state_summary":"ok"}]}"#,
            "NS-CONFIG",
        ),
        (
            "cycle",
            r#"{"schema":1,"nodes":[{"id":"a","parent_id":"b","role":"Window","name":"a","interactive":false,"keyboard_focusable":false,"state_summary":"ok"},{"id":"b","parent_id":"a","role":"Group","name":"b","interactive":false,"keyboard_focusable":false,"state_summary":"ok"}]}"#,
            "NS-CONFIG",
        ),
        (
            "dangling-child-gpui",
            r#"{"root":"a","nodes":{"a":{"children":["missing"],"aria":{"role":"Window","label":"App"}}}}"#,
            "NS-CONFIG",
        ),
        (
            "multiparent-dag-gpui",
            r#"{"root":"a","nodes":{"a":{"children":["b","c"],"aria":{"role":"Window","label":"App"}},"b":{"children":["d"],"aria":{"role":"Group"}},"c":{"children":["d"],"aria":{"role":"Group"}},"d":{"aria":{"role":"Label","label":"Shared"}}}}"#,
            "NS-CONFIG",
        ),
        (
            "dup-id-array",
            r#"{"schema":1,"nodes":[{"id":"a","parent_id":null,"role":"Window","name":"x","interactive":false,"keyboard_focusable":false,"state_summary":"ok"},{"id":"a","parent_id":null,"role":"Group","name":"y","interactive":false,"keyboard_focusable":false,"state_summary":"ok"}]}"#,
            "NS-CONFIG",
        ),
        (
            "nodeid-gt-2pow53",
            r#"{"nodes":[[9007199254740995,{"role":"window","actions":0,"childActions":0,"flags":0,"properties":{"label":"Big"}}]]}"#,
            "NS-CONFIG",
        ),
        ("empty-gpui-obj", r#"{"root":null,"nodes":{}}"#, "NS-ANTI-GAME"),
        ("empty-arr", r#"{"schema":1,"nodes":[]}"#, "NS-ANTI-GAME"),
    ];

    for (name, a11y, expected_code) in cases {
        let dir = TempDir::new(&format!("a11y-corrupt-{name}"));
        write_single_frame_suite(&dir, "light", bg_hex, bg, fg);
        dir.write("a11y.json", a11y.as_bytes());
        let err = audit_ui_dir(dir.path(), AuditUiOptions::default())
            .expect_err(&format!("corrupt a11y case '{name}' must fail closed"));
        assert_eq!(err.code, expected_code, "case {name}: {err}");
    }
}

// ================================================================== Test 25
#[test]
fn d0_determinism_byte_exact_across_repeated_cli_runs() {
    let dir1 = TempDir::new("d0-run-1");
    let out1 = TempDir::new("d0-out-1");
    let out2 = TempDir::new("d0-out-2");
    write_4x4_matrix_suite(&dir1, false, None, Some("2026-12-01T08:00:00.000Z"));

    let c1 = run_cli(&[
        "audit-ui",
        dir1.path().to_str().unwrap(),
        "--require-matrix",
        "--json",
        "--out",
        out1.path().to_str().unwrap(),
    ]);
    let c2 = run_cli(&[
        "audit-ui",
        dir1.path().to_str().unwrap(),
        "--require-matrix",
        "--json",
        "--out",
        out2.path().to_str().unwrap(),
    ]);
    assert_eq!(exit_code(&c1), 0);
    assert_eq!(exit_code(&c2), 0);
    assert_eq!(c1.stdout, c2.stdout);
    assert_eq!(
        fs::read(out1.path().join("audit-ui.json")).unwrap(),
        fs::read(out2.path().join("audit-ui.json")).unwrap()
    );

    // 3rd run in a DIFFERENT directory, with permuted JSON object key order in manifest + shifted GPUI rendered_at!
    let dir3 = TempDir::new("d0-run-3-permuted");
    let out3 = TempDir::new("d0-out-3");
    write_4x4_matrix_suite(&dir3, false, None, Some("2026-12-31T23:59:59.999+05:30"));

    // Rewrite manifest.json with reversed key order at top level.
    let m_orig = fs::read_to_string(dir3.path().join("manifest.json")).unwrap();
    let parsed_m = parse(m_orig.as_bytes()).unwrap();
    let map_m = match parsed_m {
        CValue::Obj(m) => Some(m),
        _ => None,
    }
    .expect("manifest obj");
    let mut rev_entries = Vec::new();
    for (k, v) in map_m.iter().rev() {
        let v_bytes = String::from_utf8(to_canonical_bytes(v).unwrap()).unwrap();
        rev_entries.push(format!("  \"{k}\": {v_bytes}"));
    }
    let m_permuted = format!("{{\n{}\n}}", rev_entries.join(",\n"));
    dir3.write("manifest.json", m_permuted.as_bytes());

    let c3 = run_cli(&[
        "audit-ui",
        dir3.path().to_str().unwrap(),
        "--require-matrix",
        "--json",
        "--out",
        out3.path().to_str().unwrap(),
    ]);
    assert_eq!(exit_code(&c3), 0, "stderr: {}", String::from_utf8_lossy(&c3.stderr));
    assert_eq!(c1.stdout, c3.stdout, "permuted keys + different dir + shifted rendered_at must be byte-identical");
    assert_eq!(
        fs::read(out1.path().join("audit-ui.json")).unwrap(),
        fs::read(out3.path().join("audit-ui.json")).unwrap()
    );
    assert_eq!(fs::read(out1.path().join("AUDIT-UI.md")).unwrap(), fs::read(out3.path().join("AUDIT-UI.md")).unwrap());
}

// ================================================================== Test 26
#[test]
fn cli_usage_bad_flags_and_missing_dir() {
    // Missing <artifact-dir>
    let c1 = run_cli(&["audit-ui"]);
    assert_eq!(exit_code(&c1), 2);
    assert!(String::from_utf8_lossy(&c1.stderr).contains("NS-CONFIG"));

    // Nonexistent directory -> NS-IO
    let missing = std::env::temp_dir().join(format!("fid-ns-definitely-missing-{}", std::process::id()));
    let c2 = run_cli(&["audit-ui", missing.to_str().unwrap()]);
    assert_eq!(exit_code(&c2), 2);
    assert!(String::from_utf8_lossy(&c2.stderr).contains("NS-IO"));

    // Unknown flag -> NS-CONFIG
    let c3 = run_cli(&["audit-ui", "--bogus"]);
    assert_eq!(exit_code(&c3), 2);
    assert!(String::from_utf8_lossy(&c3.stderr).contains("NS-CONFIG"));

    // Missing manifest.json inside existing dir -> NS-IO
    let empty_dir = TempDir::new("no-manifest");
    let c4 = run_cli(&["audit-ui", empty_dir.path().to_str().unwrap()]);
    assert_eq!(exit_code(&c4), 2);
    assert!(String::from_utf8_lossy(&c4.stderr).contains("NS-IO"));

    // Help -> exit 0
    let c5 = run_cli(&["audit-ui", "--help"]);
    assert_eq!(exit_code(&c5), 0);
    assert!(String::from_utf8_lossy(&c5.stdout).contains("audit-ui <artifact-dir>"));

    // Extra positional argument -> NS-CONFIG
    let c6 = run_cli(&["audit-ui", empty_dir.path().to_str().unwrap(), "extra-dir"]);
    assert_eq!(exit_code(&c6), 2);
    assert!(String::from_utf8_lossy(&c6.stderr).contains("NS-CONFIG"));

    // `--` positional separator works cleanly.
    let valid_dir = TempDir::new("dashdash");
    let (bg_hex, bg, fg) = theme_colors("light");
    write_single_frame_suite(&valid_dir, "light", bg_hex, bg, fg);
    let c7 = run_cli(&["audit-ui", "--json", "--", valid_dir.path().to_str().unwrap()]);
    assert_eq!(exit_code(&c7), 0);
}

// ================================================================== Test 27
#[test]
fn callouts_3d_pass_fail_and_anti_game() {
    let (bg_hex, bg, fg) = theme_colors("light");

    // Passing non-overlapping non-crossing callouts
    let d1 = TempDir::new("callouts-pass");
    write_single_frame_suite(&d1, "light", bg_hex, bg, fg);
    d1.write(
        "callouts.json",
        br#"{
  "schema": 1,
  "callouts": [
    {"id": "L1", "box_rect": {"x": 0, "y": 0, "w": 40, "h": 20}, "anchor": [40, 10], "tip": [100, 10]},
    {"id": "L2", "box_rect": {"x": 0, "y": 50, "w": 40, "h": 20}, "anchor": [40, 60], "tip": [100, 60]}
  ]
}"#,
    );
    let m1 = fs::read_to_string(d1.path().join("manifest.json"))
        .unwrap()
        .replace(r#""a11y_path": "a11y.json","#, r#""a11y_path": "a11y.json", "callouts_path": "callouts.json","#);
    d1.write("manifest.json", m1.as_bytes());
    let rep1 = audit_ui_dir(d1.path(), AuditUiOptions::default()).unwrap();
    assert!(rep1.passed);
    assert_eq!(rep1.callouts_audited, 2);
    assert_eq!(rep1.callout_overlaps, 0);

    // Overlapping boxes + crossing leader lines -> exit 1
    d1.write(
        "callouts.json",
        br#"[
  {"id": "L1", "box_rect": {"x": 0, "y": 0, "w": 40, "h": 20}, "anchor": [0, 0], "tip": [100, 100]},
  {"id": "L2", "box_rect": {"x": 20, "y": 5, "w": 40, "h": 20}, "anchor": [0, 100], "tip": [100, 0]}
]"#,
    );
    let cli = run_cli(&["audit-ui", d1.path().to_str().unwrap(), "--json"]);
    assert_eq!(exit_code(&cli), 1);
    let s = String::from_utf8_lossy(&cli.stdout);
    assert!(s.contains("NS-VIS-CALLOUT-OVERLAP"));
    assert!(s.contains("NS-VIS-CALLOUT-CROSSING"));

    // Empty callouts -> NS-ANTI-GAME
    d1.write("callouts.json", b"[]");
    assert_eq!(audit_ui_dir(d1.path(), AuditUiOptions::default()).unwrap_err().code, "NS-ANTI-GAME");

    // max_callout_crossing_pct > 5.0 -> NS-ANTI-GAME
    let m_bad = m1.replace(
        r#""callouts_path": "callouts.json","#,
        r#""callouts_path": "callouts.json", "max_callout_crossing_pct": 6.0,"#,
    );
    d1.write("manifest.json", m_bad.as_bytes());
    assert_eq!(audit_ui_dir(d1.path(), AuditUiOptions::default()).unwrap_err().code, "NS-ANTI-GAME");
}

// ================================================================== Test 28
#[test]
fn oversized_duplicate_key_and_schema_violations_rejected() {
    let (bg_hex, bg, fg) = theme_colors("light");

    // Duplicate JSON key rejected by fid-canon -> NS-CONFIG
    let d1 = TempDir::new("dup-json-key");
    write_single_frame_suite(&d1, "light", bg_hex, bg, fg);
    d1.write("manifest.json", br#"{"schema": 1, "schema": 1}"#);
    assert_eq!(audit_ui_dir(d1.path(), AuditUiOptions::default()).unwrap_err().code, "NS-CONFIG");

    // Oversized JSON (> 4 MiB) -> NS-CONFIG
    let d2 = TempDir::new("oversized-json");
    write_single_frame_suite(&d2, "light", bg_hex, bg, fg);
    let big = vec![b' '; MAX_AUDIT_JSON_BYTES + 16];
    d2.write("manifest.json", &big);
    assert_eq!(audit_ui_dir(d2.path(), AuditUiOptions::default()).unwrap_err().code, "NS-CONFIG");

    // Invalid scale 1.1 / mixing scale + scale_pct / unknown manifest key -> NS-CONFIG
    let d3 = TempDir::new("bad-scale-and-keys");
    write_single_frame_suite(&d3, "light", bg_hex, bg, fg);
    let orig = fs::read_to_string(d3.path().join("manifest.json")).unwrap();
    d3.write("manifest.json", orig.replace("\"scale\": 1.0", "\"scale\": 1.1").as_bytes());
    assert_eq!(audit_ui_dir(d3.path(), AuditUiOptions::default()).unwrap_err().code, "NS-CONFIG");

    d3.write("manifest.json", orig.replace("\"scale\": 1.0", "\"scale\": 1.0, \"scale_pct\": 100").as_bytes());
    assert_eq!(audit_ui_dir(d3.path(), AuditUiOptions::default()).unwrap_err().code, "NS-CONFIG");

    d3.write("manifest.json", orig.replace("\"schema\": 1,", "\"schema\": 1, \"rogue\": true,").as_bytes());
    assert_eq!(audit_ui_dir(d3.path(), AuditUiOptions::default()).unwrap_err().code, "NS-CONFIG");

    // Signed percentage string "+100%" and trailing-slash path rejected with NS-CONFIG
    d3.write("manifest.json", orig.replace("\"scale\": 1.0", "\"scale\": \"+100%\"").as_bytes());
    assert_eq!(audit_ui_dir(d3.path(), AuditUiOptions::default()).unwrap_err().code, "NS-CONFIG");

    d3.write("manifest.json", orig.replace("frames/main.rgba", "frames/main.rgba/").as_bytes());
    assert_eq!(audit_ui_dir(d3.path(), AuditUiOptions::default()).unwrap_err().code, "NS-CONFIG");
}

// ================================================================== Test 29
#[test]
fn direct_p2_visual_audit_status_cvd_unit_contract() {
    assert!((MIN_CVD_DELTA_E_FLOOR - 18.0).abs() < 1e-9);
    assert!((MIN_CVD_DELTA_E_MOONSHOT - 35.0).abs() < 1e-9);

    let (empty_min, empty_f) = audit_status_cvd(&[]);
    assert!(empty_min.is_none());
    assert!(empty_f.is_empty());

    let pairs = vec![
        StatusCvdPair {
            id: "good-unicode".to_owned(),
            theme: "light".to_owned(),
            a_label: "conforms".to_owned(),
            a_color: Rgb8::new(0, 75, 97),
            a_glyph: "✓".to_owned(),
            a_text: "CONFORMS".to_owned(),
            b_label: "nonconforms".to_owned(),
            b_color: Rgb8::new(160, 0, 19),
            b_glyph: "✕".to_owned(),
            b_text: "NONCONFORMS".to_owned(),
            min_delta_e: MIN_CVD_DELTA_E_FLOOR,
        },
        StatusCvdPair {
            id: "ws-cue".to_owned(),
            theme: "light".to_owned(),
            a_label: "conforms".to_owned(),
            a_color: Rgb8::new(0, 75, 97),
            a_glyph: "   ".to_owned(),
            a_text: "CONFORMS".to_owned(),
            b_label: "nonconforms".to_owned(),
            b_color: Rgb8::new(160, 0, 19),
            b_glyph: "✕".to_owned(),
            b_text: "NONCONFORMS".to_owned(),
            min_delta_e: MIN_CVD_DELTA_E_FLOOR,
        },
    ];
    let (min_de, findings) = audit_status_cvd(&pairs);
    assert!(min_de.unwrap() >= MIN_CVD_DELTA_E_MOONSHOT);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].code, "NS-CVD-NO-CUE");
    assert_eq!(findings[0].subject, "ws-cue");
}

// ================================================================== Test 30
#[test]
fn per_frame_a11y_path_and_missing_required_sources() {
    let dir = TempDir::new("per-frame-a11y");
    let (bg_hex, bg, fg) = theme_colors("dark");
    dir.write("frames/main.rgba", &make_valid_rgba(128, 64, bg, fg));
    dir.write("layout.json", valid_layout_json(false).as_bytes());
    dir.write("frame_a11y.json", valid_canonical_a11y_json().as_bytes());

    let manifest = format!(
        r#"{{
  "schema": 1, "suite": "per-frame-a11y", "layout_path": "layout.json",
  "frames": [{{
    "id": "dark-100", "theme": "dark", "scale_pct": 100, "width": 128, "height": 64,
    "bg_hex": "{bg_hex}", "rgba_path": "frames/main.rgba", "a11y_path": "frame_a11y.json",
    "regions": [{{"id": "hdr", "x": 8, "y": 8, "w": 112, "h": 48}}]
  }}]
}}"#
    );
    dir.write("manifest.json", manifest.as_bytes());
    let rep = audit_ui_dir(dir.path(), AuditUiOptions::default()).expect("per-frame a11y_path must pass");
    assert!(rep.passed);
    assert_eq!(rep.a11y_trees_audited, 1);

    // Missing both top-level and frame a11y_path -> NS-CONFIG
    dir.write("manifest.json", manifest.replace(r#", "a11y_path": "frame_a11y.json""#, "").as_bytes());
    assert_eq!(audit_ui_dir(dir.path(), AuditUiOptions::default()).unwrap_err().code, "NS-CONFIG");

    // Missing both top-level and frame layout_path -> NS-CONFIG
    dir.write("manifest.json", manifest.replace(r#""layout_path": "layout.json","#, "").as_bytes());
    assert_eq!(audit_ui_dir(dir.path(), AuditUiOptions::default()).unwrap_err().code, "NS-CONFIG");
}

// ================================================================== Test 31
#[test]
fn negative_zero_nodeid_and_invalid_gpui_metadata_rejected() {
    let (bg_hex, bg, fg) = theme_colors("light");

    // -0 numeric NodeId -> NS-CONFIG
    let d1 = TempDir::new("neg-zero-nodeid");
    write_single_frame_suite(&d1, "light", bg_hex, bg, fg);
    d1.write(
        "a11y.json",
        br#"{"nodes":[[-0,{"role":"window","actions":0,"childActions":0,"flags":0,"properties":{"label":"W"}}]]}"#,
    );
    assert_eq!(audit_ui_dir(d1.path(), AuditUiOptions::default()).unwrap_err().code, "NS-CONFIG");

    // Invalid synthetic type in GPUI debug JSON -> NS-CONFIG
    let d2 = TempDir::new("bad-gpui-meta");
    write_single_frame_suite(&d2, "light", bg_hex, bg, fg);
    d2.write("a11y.json", br#"{"root":"a","nodes":{"a":{"synthetic":"yes","aria":{"role":"Window","label":"App"}}}}"#);
    assert_eq!(audit_ui_dir(d2.path(), AuditUiOptions::default()).unwrap_err().code, "NS-CONFIG");
}
