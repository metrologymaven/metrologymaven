//! End-to-end integration tests for `fid-desktop-host` (`D-070`):
//! - Full demo inspection -> D0 bit-exact replay -> Result Package verify + 1-byte tamper refusal
//! - Multi-format STL / OBJ / PLY ingest -> metrology fit -> 3D Studio GGX + OKLab SSAO PNG
//! - Interactive JSON REPL state transitions (theme, scale, layout, palette, inspect)
//! - All 4 WCAG/APCA themes headless `fid-shell` UI panel PNG export + 4x4 `audit-ui` matrix

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_desktop_host::{
    dispatch_cli, import_geometry_bytes, render_viewport, run_repl, verify_package_bytes, DesktopSession,
    GeometryFormat, ViewPreset, ViewportRenderConfig,
};
use fid_geo_frame::LengthUnit;
use fid_shell::ThemeId;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let id = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("fid-desktop-e2e-{tag}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const PNG_SIG: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

#[test]
fn demo_inspection_is_d0_bit_exact_verifiable_and_catches_1_byte_tamper() {
    let dir1 = TempDirGuard::new("d0-run1");
    let dir2 = TempDirGuard::new("d0-run2");

    let run = |out_dir: &Path| -> String {
        let args = vec![
            "inspect".to_string(),
            "--demo".to_string(),
            "--out".to_string(),
            out_dir.display().to_string(),
            "--theme".to_string(),
            "dark".to_string(),
            "--scale".to_string(),
            "100".to_string(),
            "--view".to_string(),
            "iso".to_string(),
            "--size".to_string(),
            "256x192".to_string(),
            "--json".to_string(),
        ];
        let mut buf = Vec::new();
        dispatch_cli(&args, &mut buf).expect("inspect --demo must succeed");
        String::from_utf8(buf).expect("valid utf8 JSON output")
    };

    let out1 = run(dir1.path());
    let out2 = run(dir2.path());
    assert!(out1.contains("\"overall_conforms\":true"), "demo bracket must conform: {out1}");
    assert_eq!(out1, out2, "two consecutive desktop runs must emit byte-identical canonical JSON (D0)");

    for name in ["records.json", "form3.csv", "result-package.zip", "viewport.png", "shell.png", "session.json"] {
        let b1 = fs::read(dir1.path().join(name)).expect("artifact missing in run 1");
        let b2 = fs::read(dir2.path().join(name)).expect("artifact missing in run 2");
        assert!(!b1.is_empty(), "{name} must not be empty");
        assert_eq!(b1, b2, "{name} diverged across consecutive D0 runs");
    }

    assert!(fs::read(dir1.path().join("viewport.png")).unwrap().starts_with(&PNG_SIG));
    assert!(fs::read(dir1.path().join("shell.png")).unwrap().starts_with(&PNG_SIG));

    let records_txt = fs::read_to_string(dir1.path().join("records.json")).expect("read records.json");
    assert!(records_txt.contains("\"id\":\"CHAR-01\"") && records_txt.contains("\"measured_mm\":\"0.0036\""));
    assert!(records_txt.contains("\"id\":\"CHAR-02\"") && records_txt.contains("\"measured_mm\":\"24.0040\""));
    assert!(records_txt.contains("\"id\":\"CHAR-03\"") && records_txt.contains("\"measured_mm\":\"0.0139\""));
    assert!(records_txt.contains("\"id\":\"CHAR-04\"") && records_txt.contains("\"measured_mm\":\"0.0000\""));

    let pkg_path = dir1.path().join("result-package.zip");
    let mut vbuf = Vec::new();
    dispatch_cli(&["verify".to_string(), pkg_path.display().to_string(), "--json".to_string()], &mut vbuf)
        .expect("intact package must verify");
    let vtxt = String::from_utf8(vbuf).unwrap();
    assert!(vtxt.contains("\"status\":\"VERIFIED\""), "unexpected verify output: {vtxt}");

    let mut tampered = fs::read(&pkg_path).unwrap();
    let mid = tampered.len() / 2;
    tampered[mid] ^= 0x01;
    let err = verify_package_bytes(&tampered).expect_err("1-byte tampered ZIP MUST fail closed");
    assert_eq!(err.exit_code(), 1);
}

#[test]
fn multi_format_stl_obj_ply_ingest_inspect_and_render_3d_png() {
    let ascii_stl = b"\
solid unit_tetra
  facet normal 0 0 -1
    outer loop
      vertex 0 0 0
      vertex 20 0 0
      vertex 0 20 0
    endloop
  endfacet
  facet normal 0 -1 0
    outer loop
      vertex 0 0 0
      vertex 20 0 0
      vertex 0 0 15
    endloop
  endfacet
  facet normal -1 0 0
    outer loop
      vertex 0 0 0
      vertex 0 20 0
      vertex 0 0 15
    endloop
  endfacet
  facet normal 0.577 0.577 0.577
    outer loop
      vertex 20 0 0
      vertex 0 20 0
      vertex 0 0 15
    endloop
  endfacet
endsolid unit_tetra
";
    let g_stl = import_geometry_bytes("tetra.stl", Path::new("tetra.stl"), ascii_stl, LengthUnit::Mm)
        .expect("ASCII STL import");
    assert_eq!(g_stl.format, GeometryFormat::Stl);
    assert_eq!(g_stl.triangles_m.len(), 4);
    assert!((g_stl.bbox_max[0] - 0.020).abs() < 1e-12, "20 mm must scale to 0.020 m");
    assert!((g_stl.bbox_max[1] - 0.020).abs() < 1e-12);
    assert!((g_stl.bbox_max[2] - 0.015).abs() < 1e-12);

    let obj = b"\
v 0 0 0
v 30 0 0
v 30 20 0
v 0 20 0
v 15 10 12
f 1 2 3 4
f 1 2 5
f 2 3 5
f 3 4 5
f 4 1 5
";
    let g_obj =
        import_geometry_bytes("pyramid.obj", Path::new("pyramid.obj"), obj, LengthUnit::Mm).expect("OBJ import");
    assert_eq!(g_obj.format, GeometryFormat::Obj);
    assert_eq!(g_obj.triangles_m.len(), 6);
    assert!((g_obj.bbox_max[0] - 0.030).abs() < 1e-12);
    assert!((g_obj.bbox_max[2] - 0.012).abs() < 1e-12);

    let ply = b"\
ply
format ascii 1.0
element vertex 4
property float x
property float y
property float z
element face 1
property list uchar int vertex_indices
end_header
0 0 0
25 0 0
25 25 0
0 25 0
4 0 1 2 3
";
    let g_ply = import_geometry_bytes("plate.ply", Path::new("plate.ply"), ply, LengthUnit::Mm).expect("PLY import");
    assert_eq!(g_ply.format, GeometryFormat::Ply);
    assert_eq!(g_ply.triangles_m.len(), 2);
    assert!((g_ply.bbox_max[0] - 0.025).abs() < 1e-12);

    let cfg =
        ViewportRenderConfig { width: 192, height: 144, preset: ViewPreset::Iso, ssao: true, force_software: false };
    let rendered = render_viewport(&g_obj, cfg).expect("3D render of OBJ pyramid");
    assert!(rendered.png_bytes.starts_with(&PNG_SIG));
    assert!(rendered.non_bg_pixels > 200, "rendered OBJ must cover viewport pixels, got {}", rendered.non_bg_pixels);

    // Unstructured geometry inspection path (`ENV-X/Y/Z` + `FIT-RMS`) & hostile CSV filename sanitization.
    let mut session = DesktopSession::new().expect("boot session");
    session
        .load_bytes("=CMD()\nFAKE,ROW,\"quoted\".ply", Path::new("plate.ply"), ply, LengthUnit::Mm)
        .expect("load unstructured PLY with hostile label");
    let insp = session.run_inspection().expect("unstructured inspection must succeed");
    assert_eq!(insp.characteristics.len(), 4);
    assert_eq!(insp.characteristics[0].id, "ENV-X");
    assert_eq!(insp.characteristics[0].measured_mm, "25.0000");
    assert_eq!(insp.characteristics[3].id, "FIT-RMS");
    assert_eq!(insp.characteristics[3].measured_mm, "0.0000");
    assert_eq!(insp.form3_csv.lines().count(), 5, "newline in filename must not forge extra CSV rows");
    assert!(!insp.form3_csv.contains(",=CMD()"), "formula prefix must be neutralized: {}", insp.form3_csv);
    let (members, _) = verify_package_bytes(&insp.package_bytes).expect("unstructured package must verify");
    assert_eq!(members, 2);
}

fn build_synthetic_las(scale: [f64; 3], offset: [f64; 3], coords: &[[i32; 3]]) -> Vec<u8> {
    let mut hdr = vec![0u8; 227];
    hdr[0..4].copy_from_slice(b"LASF");
    hdr[24] = 1; // version_major
    hdr[25] = 2; // version_minor
    hdr[94..96].copy_from_slice(&227u16.to_le_bytes()); // header_size
    hdr[96..100].copy_from_slice(&227u32.to_le_bytes()); // offset_to_point_data
    hdr[104] = 0; // format 0 (20 bytes/record)
    hdr[105..107].copy_from_slice(&20u16.to_le_bytes());
    hdr[107..111].copy_from_slice(&(coords.len() as u32).to_le_bytes());
    hdr[131..139].copy_from_slice(&scale[0].to_le_bytes());
    hdr[139..147].copy_from_slice(&scale[1].to_le_bytes());
    hdr[147..155].copy_from_slice(&scale[2].to_le_bytes());
    hdr[155..163].copy_from_slice(&offset[0].to_le_bytes());
    hdr[163..171].copy_from_slice(&offset[1].to_le_bytes());
    hdr[171..179].copy_from_slice(&offset[2].to_le_bytes());
    for c in coords {
        let mut rec = [0u8; 20];
        rec[0..4].copy_from_slice(&c[0].to_le_bytes());
        rec[4..8].copy_from_slice(&c[1].to_le_bytes());
        rec[8..12].copy_from_slice(&c[2].to_le_bytes());
        hdr.extend_from_slice(&rec);
    }
    hdr
}

#[test]
fn las_quant_plan_round_trip_and_hostile_non_finite_header_refusal() {
    let las_ok = build_synthetic_las([0.001, 0.001, 0.001], [1.0, 2.0, 3.0], &[[100, 200, 300], [400, 500, 600]]);
    let g_m = import_geometry_bytes("cloud.las", Path::new("cloud.las"), &las_ok, LengthUnit::M)
        .expect("valid LAS in metres must import");
    assert_eq!(g_m.format, GeometryFormat::Las);
    assert_eq!(g_m.points_m.len(), 2);
    assert!((g_m.points_m[0][0] - 1.1).abs() < 1e-12);
    assert!((g_m.points_m[1][2] - 3.6).abs() < 1e-12);

    let g_mm = import_geometry_bytes("cloud.las", Path::new("cloud.las"), &las_ok, LengthUnit::Mm)
        .expect("valid LAS with explicit LengthUnit::Mm must scale");
    assert!((g_mm.points_m[0][0] - 0.0011).abs() < 1e-12);

    let las_nan = build_synthetic_las([f64::NAN, 0.001, 0.001], [0.0, 0.0, 0.0], &[[1, 2, 3]]);
    let err_nan = import_geometry_bytes("evil.las", Path::new("evil.las"), &las_nan, LengthUnit::M)
        .expect_err("NaN LAS scale MUST fail closed");
    assert_eq!(err_nan.code(), "desktop.import");
    assert_eq!(err_nan.exit_code(), 2);

    let las_inf = build_synthetic_las([0.001, 0.001, 0.001], [0.0, f64::INFINITY, 0.0], &[[1, 2, 3]]);
    let err_inf = import_geometry_bytes("evil_inf.las", Path::new("evil_inf.las"), &las_inf, LengthUnit::M)
        .expect_err("Infinite LAS offset MUST fail closed");
    assert_eq!(err_inf.code(), "desktop.import");
    assert_eq!(err_inf.exit_code(), 2);
}

#[test]
fn e57_round_trip_applies_pose_skips_invalid_state_and_ignores_ext_namespace() {
    use fid_io_e57::cvec::{CvecWriter, FieldColumn, RecordBatch};
    use fid_io_e57::xml::{FieldDesc, FieldKind, Key, Precision};
    use fid_io_e57::LogicalWriter;

    let proto = vec![
        FieldDesc {
            name: Key::new("cartesianX"),
            kind: FieldKind::Float { precision: Some(Precision::Double), minimum: None, maximum: None },
        },
        FieldDesc {
            name: Key::new("cartesianY"),
            kind: FieldKind::Float { precision: Some(Precision::Double), minimum: None, maximum: None },
        },
        FieldDesc {
            name: Key::new("cartesianZ"),
            kind: FieldKind::Float { precision: Some(Precision::Double), minimum: None, maximum: None },
        },
        FieldDesc {
            name: Key::new("cartesianInvalidState"),
            kind: FieldKind::Integer { minimum: Some(0), maximum: Some(1) },
        },
        FieldDesc {
            name: Key::prefixed("ext", "cartesianX"),
            kind: FieldKind::Float { precision: Some(Precision::Double), minimum: None, maximum: None },
        },
    ];
    // Point 0: valid (1, 0, 0) -> under +90 deg Z rotation + translation (10, 20, 30) becomes (10, 21, 30)
    // Point 1: invalid (cartesianInvalidState = 1) with dummy (0, 0, 0) -> MUST be skipped
    // ext:cartesianX has garbage 999.0 -> MUST NOT overwrite default-namespace cartesianX
    let batch = RecordBatch {
        fields: vec![
            FieldColumn::F64(vec![1.0, 0.0]),
            FieldColumn::F64(vec![0.0, 0.0]),
            FieldColumn::F64(vec![0.0, 0.0]),
            FieldColumn::I64(vec![0, 1]),
            FieldColumn::F64(vec![999.0, 999.0]),
        ],
    };

    let mut lw = LogicalWriter::new(Cursor::new(Vec::new()), 1024).expect("LogicalWriter");
    let mut cw = CvecWriter::new(&mut lw, &proto, 2).expect("CvecWriter");
    cw.push(&batch).expect("write E57 batch");
    let sref = cw.finish().expect("finish CvecWriter");

    let half_sqrt2 = std::f64::consts::FRAC_1_SQRT_2;
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<e57Root type=\"Structure\" xmlns=\"http://www.astm.org/COMMIT/E57/2010-e57-v1.0\" xmlns:ext=\"urn:mm:test\">\n\
  <formatName type=\"String\">ASTM E57 3D Imaging Data File</formatName>\n\
  <guid type=\"String\">{{11111111-2222-3333-4444-555555555555}}</guid>\n\
  <versionMajor type=\"Integer\">1</versionMajor>\n\
  <versionMinor type=\"Integer\">0</versionMinor>\n\
  <data3D type=\"Vector\" allowHeterogeneousChildren=\"1\">\n\
    <vectorChild type=\"Structure\">\n\
      <guid type=\"String\">{{aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee}}</guid>\n\
      <pose type=\"Structure\">\n\
        <rotation type=\"Structure\">\n\
          <w type=\"Float\">{half_sqrt2:.17e}</w>\n\
          <x type=\"Float\">0e0</x>\n\
          <y type=\"Float\">0e0</y>\n\
          <z type=\"Float\">{half_sqrt2:.17e}</z>\n\
        </rotation>\n\
        <translation type=\"Structure\">\n\
          <x type=\"Float\">1e1</x>\n\
          <y type=\"Float\">2e1</y>\n\
          <z type=\"Float\">3e1</z>\n\
        </translation>\n\
      </pose>\n\
      <points type=\"CompressedVector\" fileOffset=\"{}\" recordCount=\"{}\">\n\
        <prototype type=\"Structure\">\n\
          <cartesianX type=\"Float\"/>\n\
          <cartesianY type=\"Float\"/>\n\
          <cartesianZ type=\"Float\"/>\n\
          <cartesianInvalidState type=\"Integer\" minimum=\"0\" maximum=\"1\"/>\n\
          <ext:cartesianX type=\"Float\"/>\n\
        </prototype>\n\
        <codecs type=\"Vector\" allowHeterogeneousChildren=\"1\"/>\n\
      </points>\n\
    </vectorChild>\n\
  </data3D>\n\
</e57Root>\n",
        sref.offset, sref.records
    );
    let xml_at = lw.physical_position().expect("xml pos");
    lw.append(xml.as_bytes()).expect("append XML");
    let (cur, _) = lw.finish(xml_at, xml.len() as u64).expect("finish E57");
    let e57_bytes = cur.into_inner();

    let g = import_geometry_bytes("scan.e57", Path::new("scan.e57"), &e57_bytes, LengthUnit::M)
        .expect("E57 import with pose + invalid state + ext namespace");
    assert_eq!(g.format, GeometryFormat::E57);
    assert_eq!(g.points_m.len(), 1, "cartesianInvalidState==1 point must be skipped");
    assert!((g.points_m[0][0] - 10.0).abs() < 1e-12, "pose rotated X expected 10.0, got {}", g.points_m[0][0]);
    assert!((g.points_m[0][1] - 21.0).abs() < 1e-12, "pose rotated Y expected 21.0, got {}", g.points_m[0][1]);
    assert!((g.points_m[0][2] - 30.0).abs() < 1e-12, "pose rotated Z expected 30.0, got {}", g.points_m[0][2]);
}

#[test]
fn interactive_repl_and_all_four_wcag_themes_render_cleanly() {
    let script = "\
# scripted desktop session
status
theme dark
scale 150
layout programmer
palette layout
inspect
status
quit
";
    let mut out = Vec::new();
    run_repl(Cursor::new(script.as_bytes()), &mut out).expect("REPL session must succeed");
    let text = String::from_utf8(out).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 8, "expected 8 JSON responses, got:\n{text}");
    assert!(lines[1].contains("\"theme\":\"dark\""));
    assert!(lines[2].contains("\"scale_pct\":\"150\""));
    assert!(lines[3].contains("\"layout\":\"probe.default\""));
    assert!(lines[4].contains("\"ok\":true"));
    assert!(lines[5].contains("\"overall_conforms\":true"));
    assert!(lines[6].contains("\"has_inspection\":true"));
    assert!(lines[7].contains("\"event\":\"bye\""));

    // Oversized REPL line (> 64 KiB) returns structured error without OOM and recovers on next line,
    // including the exact 65_536-byte + '\n' boundary where '\n' is already consumed.
    for payload_len in [fid_desktop_host::cli::MAX_REPL_LINE_BYTES, 70_000] {
        let mut big_script = vec![b'a'; payload_len];
        big_script.extend_from_slice(b"\nquit\n");
        let mut big_out = Vec::new();
        run_repl(Cursor::new(big_script), &mut big_out).expect("REPL must handle oversized line cleanly");
        let big_txt = String::from_utf8(big_out).unwrap();
        let big_lines: Vec<&str> = big_txt.lines().collect();
        assert_eq!(big_lines.len(), 2, "payload_len={payload_len} dropped next command: {big_txt}");
        assert!(big_lines[0].contains("\"code\":\"desktop.usage\""));
        assert!(big_lines[1].contains("\"event\":\"bye\""));
    }

    let mut session = DesktopSession::new().expect("boot DesktopSession");
    for theme in [ThemeId::Light, ThemeId::Dark, ThemeId::Hc, ThemeId::Floor] {
        session.set_theme(theme);
        assert_eq!(session.active_theme(), theme);
        let frame = session.render_shell_png().expect("render_shell_png");
        assert!(frame.png_bytes.starts_with(&PNG_SIG));
        assert!(frame.widget_count > 0);
        assert!(frame.ax_node_count > 0);
    }
}

#[test]
fn cli_render_usage_errors_and_symlink_refusal() {
    let dir = TempDirGuard::new("cli-sec");
    let out_png = dir.path().join("demo.png");
    let mut buf = Vec::new();
    dispatch_cli(
        &[
            "render".to_string(),
            "--demo".to_string(),
            "--out".to_string(),
            out_png.display().to_string(),
            "--size".to_string(),
            "160x120".to_string(),
            "--json".to_string(),
        ],
        &mut buf,
    )
    .expect("render --demo must succeed");
    assert!(fs::read(&out_png).unwrap().starts_with(&PNG_SIG));
    let rtxt = String::from_utf8(buf).unwrap();
    assert!(rtxt.contains("\"ok\":true"));

    // Usage exit code 2 checks: unknown verify flag and out-of-bounds viewport size < 16.
    let err_flag = dispatch_cli(&["verify".to_string(), "--bad".to_string()], &mut Vec::new())
        .expect_err("unknown verify flag must fail with usage error");
    assert_eq!(err_flag.exit_code(), 2);

    let err_small = dispatch_cli(
        &[
            "render".to_string(),
            "--demo".to_string(),
            "--out".to_string(),
            dir.path().join("tiny.png").display().to_string(),
            "--size".to_string(),
            "8x8".to_string(),
        ],
        &mut Vec::new(),
    )
    .expect_err("size 8x8 must fail with usage error");
    assert_eq!(err_small.exit_code(), 2);

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let real_file = dir.path().join("real.stl");
        fs::write(&real_file, b"solid x\nendsolid x\n").unwrap();
        let sym_in = dir.path().join("link.stl");
        symlink(&real_file, &sym_in).unwrap();
        let err_in =
            fid_desktop_host::ingest::read_regular_bounded(&sym_in, 1024).expect_err("symlink input must be refused");
        assert_eq!(err_in.code(), "desktop.io");
        assert_eq!(err_in.exit_code(), 2);

        let sym_out = dir.path().join("out_link.png");
        symlink(&out_png, &sym_out).unwrap();
        let err_out = fid_desktop_host::viewport::write_regular_file(&sym_out, b"data")
            .expect_err("symlink output must be refused");
        assert_eq!(err_out.code(), "desktop.io");
        assert_eq!(err_out.exit_code(), 2);

        let real_sub = dir.path().join("real_sub");
        fs::create_dir(&real_sub).unwrap();
        let sym_parent = dir.path().join("sym_sub");
        symlink(&real_sub, &sym_parent).unwrap();
        let err_parent = fid_desktop_host::viewport::write_regular_file(&sym_parent.join("file.png"), b"data")
            .expect_err("symlink parent dir must be refused");
        assert_eq!(err_parent.code(), "desktop.io");
        assert_eq!(err_parent.exit_code(), 2);
    }
}

#[test]
fn cli_info_and_audit_ui_export_16_frame_matrix() {
    let mut info_buf = Vec::new();
    dispatch_cli(&["info".to_string(), "--json".to_string()], &mut info_buf).expect("info --json");
    let info_txt = String::from_utf8(info_buf).unwrap();
    assert!(info_txt.contains("\"app\":\"fid-desktop\""));
    assert!(info_txt.contains("\"e57\""));

    let out_dir = TempDirGuard::new("audit-ui");
    let mut audit_buf = Vec::new();
    dispatch_cli(
        &["audit-ui".to_string(), "--out".to_string(), out_dir.path().display().to_string(), "--json".to_string()],
        &mut audit_buf,
    )
    .expect("audit-ui export");
    let audit_txt = String::from_utf8(audit_buf).unwrap();
    assert!(audit_txt.contains("\"frames_exported\":\"16\""), "expected 16 matrix frames: {audit_txt}");
}
