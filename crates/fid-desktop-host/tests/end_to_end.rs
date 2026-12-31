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
use std::sync::{Mutex, MutexGuard};

/// Serializes headless wgpu/WARP tests within one process so Windows `d3d10warp.dll` never hits
/// concurrent COM teardown access violations under default multi-threaded `cargo test`.
fn lock_gpu_test() -> MutexGuard<'static, ()> {
    static GPU_TEST_LOCK: Mutex<()> = Mutex::new(());
    GPU_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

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
    let _gpu = lock_gpu_test();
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
    let _gpu = lock_gpu_test();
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
    assert!(!insp.overall_conforms, "untoleranced unstructured geometry MUST NOT falsely report overall_conforms=true");
    assert_eq!(insp.characteristics.len(), 4);
    assert!(
        insp.characteristics.iter().all(|c| c.outcome == fid_kdec::Outcome::Indeterminate),
        "untoleranced ENV/FIT characteristics must be Indeterminate, got: {:?}",
        insp.characteristics
    );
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
    assert!(info_txt.contains("\"ok\":true"), "info --json must contain ok:true (Bug D1): {info_txt}");
    assert!(info_txt.contains("\"app\":\"fid-desktop\""));
    assert!(info_txt.contains("\"e57\""));
    assert!(info_txt.contains("\"step\""), "info --json must list step: {info_txt}");
    assert!(info_txt.contains("\"gltf\""), "info --json must list gltf: {info_txt}");
    assert!(info_txt.contains("\"off\""), "info --json must list off: {info_txt}");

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

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("crates dir").parent().expect("repo root").to_path_buf()
}

fn count_csv_columns(line: &str) -> usize {
    let mut cols = 1usize;
    let mut in_quotes = false;
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                if in_quotes && i + 1 < bytes.len() && bytes[i + 1] == b'"' {
                    i += 2;
                    continue;
                }
                in_quotes = !in_quotes;
            }
            b',' if !in_quotes => cols += 1,
            _ => {}
        }
        i += 1;
    }
    assert!(!in_quotes, "unbalanced quotes in CSV row: {line}");
    cols
}

#[test]
fn step_ap242_pmi_ingest_d0_exact_decimals_proposed_context_and_5_member_package() {
    let _gpu = lock_gpu_test();
    let root = repo_root();
    let datums_stp = root.join("fixtures/io/cad/pmi/read/datums_dims.stp");
    let dir1 = TempDirGuard::new("step-d0-1");
    let dir2 = TempDirGuard::new("step-d0-2");

    let run = |out_dir: &Path| -> String {
        let args = vec![
            "inspect".to_string(),
            "--input".to_string(),
            datums_stp.display().to_string(),
            "--out".to_string(),
            out_dir.display().to_string(),
            "--size".to_string(),
            "192x144".to_string(),
            "--json".to_string(),
        ];
        let mut buf = Vec::new();
        dispatch_cli(&args, &mut buf).expect("STEP AP242 inspect must succeed");
        String::from_utf8(buf).unwrap()
    };

    let out1 = run(dir1.path());
    let out2 = run(dir2.path());
    assert_eq!(out1, out2, "two STEP AP242 inspect runs must be byte-identical (D0)");
    assert!(out1.contains("\"ok\":true"), "{out1}");
    assert!(out1.contains("\"format\":\"step\""), "{out1}");
    assert!(out1.contains("\"verified_members\":\"5\""), "STEP AP242 package must verify 5 members: {out1}");
    assert!(out1.contains("\"pmi_plan_digest\":\"sha256:"), "{out1}");
    assert!(out1.contains("\"pmi_qif_digest\":\"sha256:"), "{out1}");
    assert!(out1.contains("\"overall_conforms\":false"), "unmeasured CAD nominals must not falsely conform: {out1}");

    for name in ["records.json", "form3.csv", "result-package.zip", "viewport.png", "shell.png", "session.json"] {
        let b1 = fs::read(dir1.path().join(name)).expect("artifact missing in run 1");
        let b2 = fs::read(dir2.path().join(name)).expect("artifact missing in run 2");
        assert!(!b1.is_empty(), "{name} must not be empty");
        assert_eq!(b1, b2, "{name} diverged across consecutive D0 STEP runs");
    }

    let records_txt = fs::read_to_string(dir1.path().join("records.json")).unwrap();
    assert!(records_txt.contains("\"geometry_format\":\"step\""));
    assert!(records_txt.contains("\"pmi\":{"));
    assert!(records_txt.contains("\"qif_xsd_errors\":\"0\""));
    assert!(records_txt.contains("\"datums\":[\"A\"]"), "expected datum A: {records_txt}");
    assert!(records_txt.contains("\"drfs\":[\"A\"]"), "expected DRF A: {records_txt}");
    assert!(records_txt.contains("\"basic_dimension_count\":\"1\""), "{records_txt}");
    assert!(records_txt.contains("\"graphic_only_count\":\"4\""), "{records_txt}");
    assert!(records_txt.contains("\"unsupported_count\":\"7\""), "{records_txt}");
    assert!(records_txt.contains("\"label\":\"position Ø(M) [A]\""), "{records_txt}");
    assert!(records_txt.contains("\"measured_mm\":\"-\""));
    assert!(records_txt.contains("\"outcome\":\"Indeterminate\""));
    assert!(records_txt.contains("\"upper_mm\":\"0.1\""));
    assert!(records_txt.contains("\"nominal_mm\":\"12.5\""));
    assert!(records_txt.contains("\"lower_mm\":\"-0.1\""));
    assert!(records_txt.contains("\"upper_mm\":\"0.15\""));

    // Verify 5-member package via CLI `verify --json` AND inspect all 5 exact ZIP members.
    let pkg_path = dir1.path().join("result-package.zip");
    let mut vbuf = Vec::new();
    dispatch_cli(&["verify".to_string(), pkg_path.display().to_string(), "--json".to_string()], &mut vbuf)
        .expect("5-member STEP package must verify");
    let vtxt = String::from_utf8(vbuf).unwrap();
    assert!(vtxt.contains("\"status\":\"VERIFIED\""), "{vtxt}");
    assert!(vtxt.contains("\"members\":\"5\""), "{vtxt}");
    {
        let pkg_bytes = fs::read(&pkg_path).unwrap();
        let mut reader = fid_pkg::reader::PackageReader::open(Cursor::new(pkg_bytes)).expect("open STEP package");
        reader.verify_all().expect("verify_all STEP package");
        for path in [
            "results/records.json",
            "results/form3.csv",
            "results/pmi/plan.json",
            "results/pmi/plan.qif",
            "results/pmi/program.json",
        ] {
            let member = reader.read_member(path, 1 << 20).expect(path).expect("member must exist");
            assert!(!member.is_empty(), "{path} must not be empty");
            if path == "results/pmi/plan.qif" {
                let qif = String::from_utf8(member).expect("UTF-8 QIF XML");
                assert!(qif.contains("<QIFDocument"), "plan.qif must contain QIFDocument root");
            }
        }
    }

    // Verify shaded STEP viewport coverage >= 15% on datums_dims.stp.
    let mut session = DesktopSession::new().unwrap();
    session.load_file(&datums_stp, LengthUnit::Mm).expect("load datums_dims.stp");
    let vp = session
        .render_3d(ViewportRenderConfig {
            width: 192,
            height: 144,
            preset: ViewPreset::Iso,
            ssao: true,
            force_software: false,
        })
        .expect("render STEP viewport");
    assert!(vp.png_bytes.starts_with(&PNG_SIG));
    assert!(vp.coverage_pct >= 15.0, "expected >= 15% STEP viewport coverage, got {:.2}%", vp.coverage_pct);

    // Also verify flatness_semantic.stp and graphic_only.stp cleanly.
    for rel in ["fixtures/io/cad/pmi/read/flatness_semantic.stp", "fixtures/io/cad/pmi/read/graphic_only.stp"] {
        session.load_file(&root.join(rel), LengthUnit::Mm).expect(rel);
        let insp = session.run_inspection().expect(rel);
        assert_eq!(insp.verified_members, 5, "{rel} should bundle all 5 verified members");
        assert!(insp.pmi_plan_digest.is_some());
        assert!(insp.pmi_qif_digest.is_some());
    }

    // Synthetic AP242 STEP testing exact `"0.0500"` decimal preservation + D-031 `"proposed"` context.
    let synthetic_stp = b"\
ISO-10303-21;
HEADER;
FILE_DESCRIPTION(('synthetic AP242 decimal & D-031 test'),'2;1');
FILE_NAME('bracket_00500.stp','2026-12-28T00:00:00',('Antigravity'),('Metrology Maven'),'test','ASME Y14.5-2018 CAD','');
FILE_SCHEMA(('AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF { 1 0 10303 442 1 1 4 }'));
ENDSEC;
DATA;
#1=CARTESIAN_POINT('origin',(0.,0.,0.));
#2=DIRECTION('z',(0.,0.,1.));
#3=DIRECTION('x',(1.,0.,0.));
#4=AXIS2_PLACEMENT_3D('',#1,#2,#3);
#5=PLANE('top',#4);
#10=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));
#11=(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.));
#12=(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT());
#13=UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-06),#10,'distance_accuracy_value','synthetic');
#14=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#13))GLOBAL_UNIT_ASSIGNED_CONTEXT((#10,#11,#12))REPRESENTATION_CONTEXT('ctx','synthetic'));
#20=ADVANCED_BREP_SHAPE_REPRESENTATION('part',(#4),#14);
#30=ADVANCED_FACE('top',(),#5,.T.);
#40=PRODUCT_DEFINITION_SHAPE('shape','',$);
#50=DOCUMENT('ref','ASME Y14.5-2018',$,$);
#60=SHAPE_ASPECT('top face','',#40,.T.);
#61=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#60,#20,#30);
#62=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.0500),#10);
#63=FLATNESS_TOLERANCE('flatness','',#62,#60);
ENDSEC;
END-ISO-10303-21;
";
    session
        .load_bytes("bracket_00500.stp", Path::new("bracket_00500.stp"), synthetic_stp, LengthUnit::Mm)
        .expect("load synthetic STEP 0.0500");
    let syn_insp = session.run_inspection().expect("inspect synthetic STEP 0.0500");
    assert_eq!(syn_insp.verified_members, 5);
    assert_eq!(syn_insp.pmi_proposed_status.as_deref(), Some("proposed"));
    assert_eq!(syn_insp.characteristics.len(), 1);
    assert_eq!(
        syn_insp.characteristics[0].upper_mm.as_deref(),
        Some("0.0500"),
        "exact 0.0500 lexeme must be preserved"
    );
    assert_eq!(syn_insp.characteristics[0].measured_mm, "-");
    let syn_rec = String::from_utf8(syn_insp.records_json.clone()).unwrap();
    assert!(syn_rec.contains("\"upper_mm\":\"0.0500\""), "{syn_rec}");
    assert!(syn_rec.contains("\"proposed_context\":{"), "{syn_rec}");
    assert!(syn_rec.contains("\"status\":\"proposed\""), "D-031 proposed status required: {syn_rec}");
    assert!(syn_rec.contains("\"dialect\":\"asme_y14_5\""), "{syn_rec}");
    assert!(syn_rec.contains("\"edition\":\"2018\""), "{syn_rec}");

    // Verify `fid-program` in PMI bundle never emits `gdt.set_governing_spec` (D-031).
    let bundle = session.geometry().pmi.as_ref().expect("pmi bundle present");
    let prog_txt = String::from_utf8(bundle.program.canonical_bytes.clone()).unwrap();
    assert!(!prog_txt.contains("gdt.set_governing_spec"), "D-031 forbids adopting governing spec: {prog_txt}");

    // Verify ResultsPanel synced verbatim `"0.0500"` string.
    let res_panel = session.results_panel();
    let guard = res_panel.lock().unwrap();
    let tsv = guard.copy_tsv(false, fid_shell::CatalogUiText::bundled_english_arc().as_ref());
    assert!(tsv.contains("0.0500"), "ResultsPanel TSV must preserve 0.0500 verbatim:\n{tsv}");
}

#[test]
fn hostile_step_ply_obj_e57_and_oversized_inputs_fail_closed_with_zero_partial_files() {
    let root = repo_root();
    let dir = TempDirGuard::new("hostile-inputs");

    let write_and_expect_fail = |name: &str, bytes: &[u8], expected_code: &str| {
        let in_path = dir.path().join(name);
        fs::write(&in_path, bytes).unwrap();
        let out_dir = dir.path().join(format!("out-{name}"));
        let err = dispatch_cli(
            &[
                "inspect".to_string(),
                "--input".to_string(),
                in_path.display().to_string(),
                "--out".to_string(),
                out_dir.display().to_string(),
            ],
            &mut Vec::new(),
        )
        .expect_err(&format!("hostile input '{name}' MUST fail closed"));
        assert_eq!(err.code(), expected_code, "{name}: {err}");
        assert_eq!(err.exit_code(), 2, "{name}: {err}");
        assert!(!out_dir.exists(), "hostile input '{name}' must create 0 partial files");
    };

    // Hostile STEP files: corrupt syntax, empty DATA, evil_schema.stp, no_unit.stp.
    write_and_expect_fail("invalid.stp", b"NOT A VALID STEP FILE\n", "desktop.import");
    write_and_expect_fail(
        "empty_data.stp",
        b"ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION(('empty'),'2;1');\nFILE_NAME('e.stp','2026-01-01T00:00:00',('a'),('o'),'p','s','');\nFILE_SCHEMA(('AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF { 1 0 10303 442 1 1 4 }'));\nENDSEC;\nDATA;\nENDSEC;\nEND-ISO-10303-21;\n",
        "desktop.import",
    );
    for rel in ["fixtures/io/cad/step/hdr/evil_schema.stp", "fixtures/io/cad/step/hdr/no_unit.stp"] {
        let p = root.join(rel);
        let out_dir = dir.path().join(format!("out-{}", p.file_name().unwrap().to_str().unwrap()));
        let err = dispatch_cli(
            &[
                "inspect".to_string(),
                "--input".to_string(),
                p.display().to_string(),
                "--out".to_string(),
                out_dir.display().to_string(),
            ],
            &mut Vec::new(),
        )
        .expect_err(&format!("{rel} MUST fail closed"));
        assert_eq!(err.code(), "desktop.import", "{rel}: {err}");
        assert_eq!(err.exit_code(), 2);
        assert!(!out_dir.exists(), "{rel} must create 0 partial files");
    }

    // Truncated PLY and out-of-bounds OBJ index.
    write_and_expect_fail(
        "truncated.ply",
        b"ply\nformat ascii 1.0\nelement vertex 10\nproperty float x\nproperty float y\nproperty float z\nend_header\n0 0 0\n",
        "desktop.import",
    );
    write_and_expect_fail("bad_index.obj", b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 99\n", "desktop.import");

    // E57 with zero-norm quaternion pose.
    {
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
        ];
        let batch = RecordBatch {
            fields: vec![FieldColumn::F64(vec![1.0]), FieldColumn::F64(vec![2.0]), FieldColumn::F64(vec![3.0])],
        };
        let mut lw = LogicalWriter::new(Cursor::new(Vec::new()), 1024).unwrap();
        let mut cw = CvecWriter::new(&mut lw, &proto, 1).unwrap();
        cw.push(&batch).unwrap();
        let sref = cw.finish().unwrap();
        let xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<e57Root type=\"Structure\" xmlns=\"http://www.astm.org/COMMIT/E57/2010-e57-v1.0\">\n\
  <formatName type=\"String\">ASTM E57 3D Imaging Data File</formatName>\n\
  <guid type=\"String\">{{11111111-2222-3333-4444-555555555555}}</guid>\n\
  <versionMajor type=\"Integer\">1</versionMajor>\n\
  <versionMinor type=\"Integer\">0</versionMinor>\n\
  <data3D type=\"Vector\" allowHeterogeneousChildren=\"1\">\n\
    <vectorChild type=\"Structure\">\n\
      <guid type=\"String\">{{aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee}}</guid>\n\
      <pose type=\"Structure\">\n\
        <rotation type=\"Structure\">\n\
          <w type=\"Float\">0e0</w><x type=\"Float\">0e0</x><y type=\"Float\">0e0</y><z type=\"Float\">0e0</z>\n\
        </rotation>\n\
        <translation type=\"Structure\">\n\
          <x type=\"Float\">0e0</x><y type=\"Float\">0e0</y><z type=\"Float\">0e0</z>\n\
        </translation>\n\
      </pose>\n\
      <points type=\"CompressedVector\" fileOffset=\"{}\" recordCount=\"{}\">\n\
        <prototype type=\"Structure\">\n\
          <cartesianX type=\"Float\"/><cartesianY type=\"Float\"/><cartesianZ type=\"Float\"/>\n\
        </prototype>\n\
        <codecs type=\"Vector\" allowHeterogeneousChildren=\"1\"/>\n\
      </points>\n\
    </vectorChild>\n\
  </data3D>\n\
</e57Root>\n",
            sref.offset, sref.records
        );
        let xml_at = lw.physical_position().unwrap();
        lw.append(xml.as_bytes()).unwrap();
        let (cur, _) = lw.finish(xml_at, xml.len() as u64).unwrap();
        write_and_expect_fail("zero_quat.e57", &cur.into_inner(), "desktop.import");
    }

    // 64 MiB + 1 byte oversized buffer rejected cleanly with desktop.io (exit 2).
    let oversized = vec![b' '; fid_desktop_host::MAX_IMPORT_BYTES + 1];
    let err_big = import_geometry_bytes("huge.stl", Path::new("huge.stl"), &oversized, LengthUnit::Mm)
        .expect_err("64 MiB + 1 byte input MUST fail closed");
    assert_eq!(err_big.code(), "desktop.io");
    assert_eq!(err_big.exit_code(), 2);
}

#[test]
fn desktop_viewport_host_caching_ssao_toggle_and_four_view_parity() {
    let _gpu = lock_gpu_test();
    use fid_shell::ExternalViewportSurface as _;

    let mut session = DesktopSession::new().expect("boot session");
    let _probe = session.viewport_surface().probe_outcome();

    let iso_ssao =
        ViewportRenderConfig { width: 160, height: 120, preset: ViewPreset::Iso, ssao: true, force_software: false };
    let iso_no_ssao = ViewportRenderConfig { ssao: false, ..iso_ssao };

    // First render builds scene once and executes 1 3D pass.
    let out_on = session.render_3d(iso_ssao).expect("render iso ssao=on");
    assert!(out_on.coverage_pct >= 15.0, "expected >= 15% coverage, got {:.2}%", out_on.coverage_pct);
    assert_eq!(session.viewport_surface().scene_builds(), 1);
    assert_eq!(session.viewport_metrics().render_3d_passes, 1);

    // Toggling SSAO off reuses cached (Scene, Digest), producing identical scene_digest & distinct png_digest.
    let out_off = session.render_3d(iso_no_ssao).expect("render iso ssao=off");
    assert!(out_off.coverage_pct >= 15.0, "expected >= 15% coverage, got {:.2}%", out_off.coverage_pct);
    assert_eq!(session.viewport_surface().scene_builds(), 1, "SSAO toggle must reuse cached Scene");
    assert_eq!(out_on.scene_digest, out_off.scene_digest, "SSAO toggle must keep identical scene_digest");
    assert_ne!(out_on.png_digest, out_off.png_digest, "SSAO on vs off must produce distinct png_digest");

    // Re-prime frame cache with iso_ssao and prime ExternalViewportSurface::present once.
    let _ = session.render_3d(iso_ssao).expect("re-prime iso_ssao");
    let palette = session.theme_runtime().viewport_palette().expect("viewport palette");
    {
        let _presented = session.present_viewport(iso_ssao, palette).expect("initial present");
    }
    let metrics_before = session.viewport_metrics();
    assert_eq!(metrics_before.interactive_readbacks, 0, "interactive path must have 0 GPU->CPU readbacks");

    // Perform 100 UI-only mutations (themes, scales, layouts, palette search, tree filter, shell PNG)
    // plus cached render_3d & present_viewport calls -> render_3d_passes delta MUST be 0!
    let themes = [ThemeId::Light, ThemeId::Dark, ThemeId::Hc, ThemeId::Floor];
    let scales = [75u8, 100, 125, 150, 175, 200];
    let layouts = ["inspector", "programmer", "reviewer"];
    for i in 0..100usize {
        session.set_theme(themes[i % themes.len()]);
        session.set_scale_pct(scales[i % scales.len()]).expect("valid scale");
        session.apply_layout(layouts[i % layouts.len()]).expect("valid layout");
        let _ = session.search_palette(if i.is_multiple_of(2) { "inspect" } else { "layout" });
        {
            let tree = session.element_tree();
            let mut guard = tree.lock().unwrap();
            let _ = guard.set_filter(if i.is_multiple_of(3) { "Datum" } else { "" });
        }
        if i.is_multiple_of(25) {
            let _ = session.render_shell_png().expect("render_shell_png during UI mutations");
        }
        let cached = session.render_3d(iso_ssao).expect("cached render_3d");
        assert_eq!(cached.png_digest, out_on.png_digest);
        let _ = session.present_viewport(iso_ssao, palette).expect("cached present_viewport");
    }

    let metrics_after = session.viewport_metrics();
    assert_eq!(
        metrics_after.render_3d_passes, metrics_before.render_3d_passes,
        "100 UI-only mutations must trigger 0 additional 3D render passes"
    );
    assert!(
        metrics_after.ui_only_cache_hits >= metrics_before.ui_only_cache_hits + 200,
        "expected >= 200 cache hits across 100 render_3d + 100 present calls"
    );
    assert_eq!(metrics_after.interactive_readbacks, 0);
    assert_eq!(session.viewport_surface().scene_builds(), 1);

    // 4-view parity: reused session vs brand-new DesktopSession must match bit-for-bit.
    for preset in [ViewPreset::Iso, ViewPreset::Top, ViewPreset::Front, ViewPreset::Side] {
        let cfg = ViewportRenderConfig { width: 160, height: 120, preset, ssao: true, force_software: false };
        let reused = session.render_3d(cfg).expect("reused session render");
        let mut fresh = DesktopSession::new().expect("fresh session");
        let fresh_out = fresh.render_3d(cfg).expect("fresh session render");
        assert_eq!(reused.scene_digest, fresh_out.scene_digest, "view {preset:?} scene_digest mismatch");
        assert_eq!(reused.png_digest, fresh_out.png_digest, "view {preset:?} png_digest mismatch");
        assert_eq!(reused.rgba, fresh_out.rgba, "view {preset:?} RGBA pixels diverged vs fresh session");
    }
    assert_eq!(session.viewport_surface().scene_builds(), 1, "4 view changes must share 1 built Scene");

    // Geometry reload invalidates scene cache and bumps streaming_epoch without re-initializing Renderer.
    let epoch_before = session.viewport_surface().streaming_epoch();
    let inits_before = session.viewport_surface().renderer_inits();
    session.load_demo();
    assert_eq!(session.viewport_surface().streaming_epoch(), epoch_before + 1);
    let _ = session.render_3d(iso_ssao).expect("render after geometry reload");
    assert_eq!(session.viewport_surface().scene_builds(), 2);
    assert_eq!(session.viewport_surface().renderer_inits(), inits_before, "persistent Renderer must be reused");
}

#[test]
fn real_fid_shell_panels_10k_tree_100k_table_palette_and_locked_status_guard() {
    let root = repo_root();
    let mut session = DesktopSession::new().expect("boot session");
    assert_eq!(session.panel_count(), 3, "expected viewport + ElementTreePanel + ResultsPanel");
    assert!(session.palette_index().len() >= 10, "PaletteIndex must carry canonical desktop commands");

    // Load 10,000-item tree fixture directly into live ElementTreePanel.
    let tree_count =
        session.load_tree_tsv_file(&root.join("fixtures/viz/tree-10k/tree.tsv")).expect("load tree-10k fixture");
    assert_eq!(tree_count, 10_000, "expected 10,000 items in tree-10k fixture");

    // Load char-table-100k sample TSV directly into live ResultsPanel & verify verbatim `"0.0500"`.
    let res_count = session
        .load_results_tsv_file(&root.join("fixtures/viz/char-table-100k/sample.tsv"))
        .expect("load char-table-100k sample.tsv");
    assert_eq!(res_count, 200, "expected 200 rows in sample.tsv");
    {
        let panel = session.results_panel();
        let guard = panel.lock().unwrap();
        let row4 = guard.visible_row_at(3).expect("row 4 must exist");
        assert_eq!(row4.nominal().map(|c| c.as_str()), Some("153.1774"));
        assert_eq!(row4.usl().map(|c| c.as_str()), Some("0.0500"), "verbatim 0.0500 upper limit required");
        assert_eq!(row4.lsl().map(|c| c.as_str()), Some("-0.0500"), "verbatim -0.0500 lower limit required");
        assert_eq!(row4.actual().map(|c| c.as_str()), Some("153.1514"));
        let tsv = guard.copy_tsv(false, fid_shell::CatalogUiText::bundled_english_arc().as_ref());
        assert!(tsv.contains("\t0.0500\t") || tsv.contains("0.0500"), "TSV copy must preserve 0.0500");
    }

    // Verify 200% scale headless shell render stays bounded & succeeds even with 10k tree + 200 results loaded!
    session.set_theme(ThemeId::Floor);
    session.set_scale_pct(200).expect("200% scale");
    let frame = session.render_shell_png().expect("render_shell_png at 200% with 10k tree");
    assert!(frame.png_bytes.starts_with(&PNG_SIG));
    assert!(frame.widget_count > 0 && frame.ax_node_count > 0);

    // Also verify JSON results fixture loader (`fixtures/viz/results-500/results-500.json`).
    let json_count = session
        .load_results_fixture_file(&root.join("fixtures/viz/results-500/results-500.json"))
        .expect("load results-500.json");
    assert_eq!(json_count, 500);

    // Real CommandPalette / PaletteIndex deterministic search for both `"inspect"` and `"layout"`.
    let inspect_hits_1 = session.search_palette("inspect");
    let inspect_hits_2 = session.search_palette("inspect");
    assert_eq!(inspect_hits_1, inspect_hits_2, "palette search must be deterministic");
    assert!(!inspect_hits_1.is_empty(), "palette inspect must return ranked hits");
    assert_eq!(inspect_hits_1[0].0, "check.run_inspection@1");

    let layout_hits = session.search_palette("layout");
    assert!(!layout_hits.is_empty(), "palette layout must return ranked hits");
    assert_eq!(layout_hits[0].0, "view.apply_layout@1");

    // All 4 themes x 6 scales update ThemeRuntime in-place and pass PackageLockedStatusGuard.
    for theme in [ThemeId::Light, ThemeId::Dark, ThemeId::Hc, ThemeId::Floor] {
        session.set_theme(theme);
        assert_eq!(session.theme_runtime().active_theme(), theme);
        for pct in [75u8, 100, 125, 150, 175, 200] {
            session.set_scale_pct(pct).expect("valid scale");
            assert_eq!(session.theme_runtime().ui_scale().percent(), pct);
            assert_eq!(session.theme_runtime().active_theme(), theme, "scale change must preserve theme");
            session.verify_locked_status_palette().expect("locked status palette must hold across 4x6 matrix");
        }
    }
}

#[test]
fn cli_bugs_d1_to_d4_repl_recovery_and_gltf_off_roundtrip() {
    let _gpu = lock_gpu_test();
    let dir = TempDirGuard::new("bugs-d1-d4");

    // Bug D2 & D3 (T2-D3B-05): all 9 invalid flag sets -> exit 2, "desktop.usage", 0 files created.
    let unused_out = dir.path().join("must-not-exist");
    let bad_cli_cases: Vec<Vec<String>> = vec![
        vec!["bogus".into()],
        vec!["inspect".into(), "--demo".into()],
        vec![
            "inspect".into(),
            "--demo".into(),
            "--out".into(),
            unused_out.display().to_string(),
            "--scale".into(),
            "99".into(),
        ],
        vec![
            "inspect".into(),
            "--demo".into(),
            "--out".into(),
            unused_out.display().to_string(),
            "--theme".into(),
            "neon".into(),
        ],
        vec![
            "inspect".into(),
            "--demo".into(),
            "--out".into(),
            unused_out.display().to_string(),
            "--view".into(),
            "diagonal".into(),
        ],
        vec![
            "inspect".into(),
            "--demo".into(),
            "--out".into(),
            unused_out.display().to_string(),
            "--unit".into(),
            "furlong".into(),
        ],
        vec![
            "inspect".into(),
            "--demo".into(),
            "--out".into(),
            unused_out.display().to_string(),
            "--ssao".into(),
            "maybe".into(),
        ],
        vec![
            "inspect".into(),
            "--demo".into(),
            "--out".into(),
            unused_out.display().to_string(),
            "--size".into(),
            "0x0".into(),
        ],
        vec![
            "render".into(),
            "--demo".into(),
            "--out".into(),
            unused_out.display().to_string(),
            "--size".into(),
            "99999x99999".into(),
        ],
    ];
    for args in &bad_cli_cases {
        let err = dispatch_cli(args, &mut Vec::new()).expect_err(&format!("args {args:?} MUST fail"));
        assert_eq!(err.code(), "desktop.usage", "args {args:?} returned wrong error code: {err}");
        assert_eq!(err.exit_code(), 2, "args {args:?} returned wrong exit code: {err}");
    }
    assert!(!unused_out.exists(), "invalid CLI flags must never create output files");

    // Bug D4 (T2-D3B-02): all 4 formula prefixes + leading whitespace/control bypasses + exact 8 CSV cols/row.
    let ascii_stl = b"solid t\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 10 0 0\nvertex 0 10 0\nendloop\nendfacet\nendsolid t\n";
    let mut session = DesktopSession::new().unwrap();
    for hostile_label in [
        "=CMD('calc').stl",
        "+1+1,quote\"test.stl",
        "-2+3.stl",
        "@SUM(A1).stl",
        "\t=CMD('tab').stl",
        "\r\n=CMD('crlf').stl",
        "   =CMD('space').stl",
        "\0@SUM(A1).stl",
    ] {
        session.load_bytes(hostile_label, Path::new("hostile.stl"), ascii_stl, LengthUnit::Mm).unwrap();
        let insp = session.run_inspection().unwrap();
        let lines: Vec<&str> = insp.form3_csv.lines().collect();
        assert_eq!(lines.len(), 5, "hostile label {hostile_label:?} forged extra CSV lines:\n{}", insp.form3_csv);
        for (li, line) in lines.iter().enumerate() {
            assert_eq!(count_csv_columns(line), 8, "row {li} for {hostile_label:?} did not have 8 cols: {line}");
            assert!(!line.chars().any(char::is_control), "control char leaked in CSV row: {line:?}");
            if li > 0 {
                // Column 2 (PartLabel) must neutralize formula prefix with leading '\'' (possibly quoted).
                let after_first_comma = line.split_once(',').unwrap().1;
                assert!(
                    after_first_comma.starts_with('\'') || after_first_comma.starts_with("\"'"),
                    "formula prefix bypassed for {hostile_label:?} in row: {line}"
                );
            }
        }
    }

    // T1-D3B-06 (exact 9-command script) + REPL scale 99 (Bug D2) + T2-D3B-01 (oversized + bad UTF-8 + bogus_cmd).
    let script_9 = "\
# T1-D3B-06 canonical script
status
theme dark
scale 150
layout reviewer
palette inspect
demo
inspect
status
quit
";
    let mut out9 = Vec::new();
    run_repl(Cursor::new(script_9.as_bytes()), &mut out9).expect("T1-D3B-06 script");
    let text9 = String::from_utf8(out9).unwrap();
    let lines9: Vec<&str> = text9.lines().collect();
    assert_eq!(lines9.len(), 9, "expected 9 JSON lines:\n{text9}");
    for (i, line) in lines9.iter().enumerate() {
        assert!(line.contains("\"ok\":true"), "line {i} failed: {line}");
    }
    assert!(
        lines9[4].contains("\"check.run_inspection@1\""),
        "palette inspect must match run_inspection: {}",
        lines9[4]
    );
    assert!(lines9[6].contains("\"package_digest\":\"sha256:"), "{}", lines9[6]);
    assert!(lines9[8].contains("\"event\":\"bye\""), "{}", lines9[8]);

    let mut hostile_repl = vec![b'x'; 70_000];
    hostile_repl.extend_from_slice(b"\n");
    hostile_repl.extend_from_slice(&[0xff, 0xfe, 0xfd, b'\n']);
    hostile_repl.extend_from_slice(b"bogus_cmd\nscale 99\nstatus\nquit\n");
    let mut h_out = Vec::new();
    run_repl(Cursor::new(hostile_repl), &mut h_out).expect("hostile REPL must recover");
    let h_txt = String::from_utf8(h_out).unwrap();
    let h_lines: Vec<&str> = h_txt.lines().collect();
    assert_eq!(h_lines.len(), 6, "expected 6 REPL lines:\n{h_txt}");
    for (idx, line) in h_lines.iter().enumerate().take(4) {
        assert!(line.contains("\"code\":\"desktop.usage\"") && line.contains("\"ok\":false"), "{idx}: {line}");
    }
    assert!(h_lines[4].contains("\"ok\":true"), "{}", h_lines[4]);
    assert!(h_lines[5].contains("\"event\":\"bye\""), "{}", h_lines[5]);

    // T4-07: OFF and binary GLB 2.0 + JSON glTF 2.0 roundtrip through import -> inspect -> verify + REPL load.
    let off_bytes = b"OFF\n4 4 0\n0 0 0\n20 0 0\n0 20 0\n0 0 15\n3 0 1 2\n3 0 1 3\n3 1 2 3\n3 2 0 3\n";
    let g_off =
        import_geometry_bytes("tetra.off", Path::new("tetra.off"), off_bytes, LengthUnit::Mm).expect("OFF import");
    assert_eq!(g_off.format, GeometryFormat::Off);
    assert_eq!(g_off.triangles_m.len(), 4);
    assert!((g_off.bbox_max[0] - 0.020).abs() < 1e-12);

    // Build a valid binary GLB 2.0 and JSON glTF 2.0 directly via `fid_io_mesh::gltf`.
    let mut off_budget =
        fid_io_reg::Budget::new(fid_io_reg::Principal::Human, &fid_io_reg::LimitRequest::default()).expect("budget");
    let off_res = fid_io_mesh::off::read_off_bytes(
        off_bytes,
        LengthUnit::Mm,
        fid_geo_types::FrameRef::from_bytes([0u8; 16]),
        &mut off_budget,
    )
    .expect("decode OFF mesh");
    let mesh = &off_res.mesh().expect("OFF must decode to Mesh").mesh;
    let (glb_bytes, _) =
        fid_io_mesh::gltf::write_glb_bytes(mesh, &fid_io_mesh::gltf::GltfExportOptions::default()).expect("write GLB");
    let (gltf_bytes, _) = fid_io_mesh::gltf::write_gltf_bytes(mesh, &fid_io_mesh::gltf::GltfExportOptions::default())
        .expect("write glTF JSON");

    let g_glb =
        import_geometry_bytes("tetra.glb", Path::new("tetra.glb"), &glb_bytes, LengthUnit::M).expect("GLB import");
    assert_eq!(g_glb.format, GeometryFormat::Gltf);
    assert_eq!(g_glb.triangles_m.len(), 4);

    let g_gltf = import_geometry_bytes("tetra.gltf", Path::new("tetra.gltf"), &gltf_bytes, LengthUnit::M)
        .expect("glTF JSON import");
    assert_eq!(g_gltf.format, GeometryFormat::Gltf);
    assert_eq!(g_gltf.triangles_m.len(), 4);

    // CLI inspect + verify on GLB and OFF + REPL `load` on OFF.
    let glb_path = dir.path().join("part.glb");
    let off_path = dir.path().join("part.off");
    fs::write(&glb_path, &glb_bytes).unwrap();
    fs::write(&off_path, off_bytes).unwrap();

    for (tag, path) in [("glb", &glb_path), ("off", &off_path)] {
        let out_dir = dir.path().join(format!("out-{tag}"));
        let mut buf = Vec::new();
        dispatch_cli(
            &[
                "inspect".to_string(),
                "--input".to_string(),
                path.display().to_string(),
                "--out".to_string(),
                out_dir.display().to_string(),
                "--size".to_string(),
                "160x120".to_string(),
                "--json".to_string(),
            ],
            &mut buf,
        )
        .expect(tag);
        let txt = String::from_utf8(buf).unwrap();
        assert!(txt.contains("\"ok\":true"), "{tag}: {txt}");

        let pkg_path = out_dir.join("result-package.zip");
        let mut vbuf = Vec::new();
        dispatch_cli(&["verify".to_string(), pkg_path.display().to_string(), "--json".to_string()], &mut vbuf)
            .expect("verify glb/off package");
        assert!(String::from_utf8(vbuf).unwrap().contains("\"status\":\"VERIFIED\""));

        // T2-D3B-03: CLI `verify` exit 1 ("desktop.package") on 1-bit tampered ZIP.
        let mut tampered = fs::read(&pkg_path).unwrap();
        let mid = tampered.len() / 2;
        tampered[mid] ^= 0x01;
        let bad_pkg = out_dir.join("tampered.zip");
        fs::write(&bad_pkg, &tampered).unwrap();
        let verr =
            dispatch_cli(&["verify".to_string(), bad_pkg.display().to_string(), "--json".to_string()], &mut Vec::new())
                .expect_err("tampered ZIP must fail CLI verify");
        assert_eq!(verr.code(), "desktop.package");
        assert_eq!(verr.exit_code(), 1);
    }

    // REPL `load <path>` command test.
    let load_script = format!("load {} mm\ninspect\nquit\n", off_path.display());
    let mut load_out = Vec::new();
    run_repl(Cursor::new(load_script.as_bytes()), &mut load_out).expect("REPL load");
    let load_txt = String::from_utf8(load_out).unwrap();
    let load_lines: Vec<&str> = load_txt.lines().collect();
    assert_eq!(load_lines.len(), 3, "{load_txt}");
    assert!(load_lines[0].contains("\"ok\":true") && load_lines[0].contains("\"format\":\"off\""));
    assert!(load_lines[1].contains("\"ok\":true") && load_lines[1].contains("\"package_digest\":\"sha256:"));
    assert!(load_lines[2].contains("\"event\":\"bye\""));
}

#[test]
fn f1_csv_neutralizes_c6_invisible_bidi_bom_and_line_separator_formula_bypasses() {
    let ascii_stl = b"solid t\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 10 0 0\nvertex 0 10 0\nendloop\nendfacet\nendsolid t\n";
    let mut session = DesktopSession::new().unwrap();

    // Formula triggers disguised behind BOM, ZWSP, Bidi RLO, and Unicode paragraph separator.
    for hostile_label in [
        "\u{FEFF}=CMD('calc').stl",
        "\u{200B}+1+1",
        "\u{202E}@SUM(A1)",
        "\u{2029}-2+3.stl",
        "\u{FEFF}\u{200B}\u{202E}=HYPERLINK(\"x\").stl",
    ] {
        session.load_bytes(hostile_label, Path::new("hostile.stl"), ascii_stl, LengthUnit::Mm).unwrap();
        let insp = session.run_inspection().unwrap();
        let lines: Vec<&str> = insp.form3_csv.lines().collect();
        assert_eq!(lines.len(), 5, "hostile label {hostile_label:?} forged extra CSV rows:\n{}", insp.form3_csv);
        for (li, line) in lines.iter().enumerate() {
            assert_eq!(count_csv_columns(line), 8, "row {li} for {hostile_label:?} column mismatch: {line}");
            assert!(
                !line.chars().any(|ch| ch.is_control() || fid_types::text::is_forbidden_char(ch)),
                "C6 forbidden/control char leaked in CSV row for {hostile_label:?}: {line:?}"
            );
            if li > 0 {
                let after_first_comma = line.split_once(',').unwrap().1;
                assert!(
                    after_first_comma.starts_with('\'') || after_first_comma.starts_with("\"'"),
                    "formula prefix bypassed for {hostile_label:?} in row: {line}"
                );
            }
        }
    }

    // Unicode line separator U+2028 with embedded comma must not split rows or leak U+2028.
    session.load_bytes("part\u{2028}FAKE,ROW.stl", Path::new("hostile.stl"), ascii_stl, LengthUnit::Mm).unwrap();
    let insp = session.run_inspection().unwrap();
    let lines: Vec<&str> = insp.form3_csv.lines().collect();
    assert_eq!(lines.len(), 5);
    for line in &lines {
        assert_eq!(count_csv_columns(line), 8, "U+2028 label broke CSV column count: {line}");
        assert!(!line.chars().any(|ch| ch.is_control() || fid_types::text::is_forbidden_char(ch)));
    }
}

#[test]
fn f2_viewport_cache_distinguishes_units_subsampled_camera_and_force_software_rebuilds() {
    let _gpu = lock_gpu_test();
    use fid_desktop_host::{build_scene, DesktopViewportHost, ImportedGeometry};
    use fid_shell::ExternalViewportSurface as _;

    // 1-unit tetrahedron: in mm (0.001 m) hits 0.005 m camera floor; in m (1.0 m) fills viewport.
    let small_off = b"OFF\n4 4 0\n0 0 0\n1 0 0\n0 1 0\n0 0 1\n3 0 1 2\n3 0 1 3\n3 1 2 3\n3 2 0 3\n";
    let g_mm = import_geometry_bytes("p.off", Path::new("p.off"), small_off, LengthUnit::Mm).unwrap();
    let g_m = import_geometry_bytes("p.off", Path::new("p.off"), small_off, LengthUnit::M).unwrap();
    assert_eq!(g_mm.input_digest, g_m.input_digest, "raw bytes digest is identical across units");

    let cfg =
        ViewportRenderConfig { width: 96, height: 72, preset: ViewPreset::Iso, ssao: true, force_software: false };
    let mut host = DesktopViewportHost::new(None).unwrap();
    let out_mm = host.render_cached(&g_mm, cfg).unwrap();
    assert_eq!(host.scene_builds(), 1);
    assert_eq!(host.metrics().render_3d_passes, 1);

    // Same DesktopViewportHost, identical input_digest, different LengthUnit -> MUST rebuild!
    let out_m = host.render_cached(&g_m, cfg).unwrap();
    assert_eq!(host.scene_builds(), 2, "different unit with same input_digest must rebuild Scene");
    assert_eq!(host.metrics().render_3d_passes, 2);
    assert_ne!(out_mm.scene_digest, out_m.scene_digest, "mm vs m scenes must have distinct digests");
    assert_ne!(out_mm.png_digest, out_m.png_digest, "mm vs m frames must have distinct digests");

    // Also verify via DesktopSession.
    let mut session = DesktopSession::new().unwrap();
    session.load_bytes("p.off", Path::new("p.off"), small_off, LengthUnit::Mm).unwrap();
    let s_mm = session.render_3d(cfg).unwrap();
    session.load_bytes("p.off", Path::new("p.off"), small_off, LengthUnit::M).unwrap();
    let s_m = session.render_3d(cfg).unwrap();
    assert_ne!(s_mm.scene_digest, s_m.scene_digest);
    assert_ne!(s_mm.png_digest, s_m.png_digest);

    // >50k point cloud subsampling collision test: even indices match (stride = 2 => identical
    // scene_digest), odd index shifts full bbox => distinct camera_hash => MUST NOT serve stale frame.
    let mut pts_a = Vec::with_capacity(100_001);
    for i in 0..100_001usize {
        let t = (i as f64) * 1e-6;
        pts_a.push([t, (i % 17) as f64 * 0.001, (i % 13) as f64 * 0.001]);
    }
    let mut pts_b = pts_a.clone();
    pts_b[1] = [10.0, 10.0, 0.012]; // odd index skipped by stride=2, Z unchanged so sprite colors match!

    let shared_digest = g_mm.input_digest;
    let pc_a = ImportedGeometry {
        label: "cloud_a".to_string(),
        format: GeometryFormat::Ply,
        input_digest: shared_digest,
        points_m: pts_a,
        triangles_m: Vec::new(),
        indexed_mesh: None,
        declared_unit: None,
        applied_unit: LengthUnit::M,
        structured: None,
        pmi: None,
        bbox_min: [0.0, 0.0, 0.0],
        bbox_max: [0.1, 0.016, 0.012],
    };
    let pc_b = ImportedGeometry {
        label: "cloud_b".to_string(),
        format: GeometryFormat::Ply,
        input_digest: shared_digest,
        points_m: pts_b,
        triangles_m: Vec::new(),
        indexed_mesh: None,
        declared_unit: None,
        applied_unit: LengthUnit::M,
        structured: None,
        pmi: None,
        bbox_min: [0.0, 0.0, 0.0],
        bbox_max: [10.0, 10.0, 0.012],
    };
    assert_eq!(build_scene(&pc_a).digest(), build_scene(&pc_b).digest(), "subsampled scenes intentionally collide");
    let mut pc_host = DesktopViewportHost::new(None).unwrap();
    let st_a = pc_host.cache_state_for(&pc_a, cfg);
    let st_b = pc_host.cache_state_for(&pc_b, cfg);
    assert_ne!(st_a.camera_hash, st_b.camera_hash, "bbox shift must change camera_hash");
    let r_a = pc_host.render_cached(&pc_a, cfg).unwrap();
    let r_b = pc_host.render_cached(&pc_b, cfg).unwrap();
    assert_eq!(pc_host.metrics().render_3d_passes, 2, "camera_hash change must bypass cached_frame");
    assert_ne!(r_a.png_digest, r_b.png_digest);

    // Toggling force_software must reset last_render_size and count target_rebuilds accurately.
    let mut sw_host = DesktopViewportHost::new(None).unwrap();
    let cfg_hw =
        ViewportRenderConfig { width: 64, height: 48, preset: ViewPreset::Iso, ssao: false, force_software: false };
    let cfg_sw = ViewportRenderConfig { force_software: true, ..cfg_hw };
    let _ = sw_host.render_cached(&g_m, cfg_hw).unwrap();
    assert_eq!(sw_host.metrics().target_rebuilds, 1);
    let _ = sw_host.render_cached(&g_m, cfg_sw).unwrap();
    assert_eq!(sw_host.metrics().target_rebuilds, 2, "force_software re-init must count target_rebuilds");
    let _ = sw_host.render_cached(&g_m, cfg_sw).unwrap();
    assert_eq!(sw_host.metrics().target_rebuilds, 2, "cached frame hit must not inflate target_rebuilds");
}

#[test]
fn f3_hostile_extreme_finite_coordinates_never_emit_nan_normals_or_infinite_cameras() {
    let _gpu = lock_gpu_test();
    use fid_desktop_host::{build_scene, build_view_state};

    // Repro 1: triangle at 1e200 previously produced normal=[0,0,NaN] and camera=INFINITY.
    let huge_tri_off = b"OFF\n3 1 0\n0 0 0\n1e200 0 0\n0 1e200 0\n3 0 1 2\n";
    let g_1e200 = import_geometry_bytes("huge.off", Path::new("huge.off"), huge_tri_off, LengthUnit::M).unwrap();
    let scene_1e200 = build_scene(&g_1e200);
    assert_eq!(scene_1e200.meshes.len(), 1);
    for v in &scene_1e200.meshes[0].vertices {
        assert!(v.position.iter().all(|c| c.is_finite()), "non-finite vertex position: {:?}", v.position);
        assert!(v.normal.iter().all(|c| c.is_finite()), "NaN/Inf normal emitted: {:?}", v.normal);
        assert_eq!(v.normal, [0.0, 0.0, 1.0]);
    }
    for preset in [ViewPreset::Iso, ViewPreset::Top, ViewPreset::Front, ViewPreset::Side] {
        let cfg = ViewportRenderConfig { width: 64, height: 48, preset, ssao: false, force_software: false };
        let view = build_view_state(&g_1e200, cfg);
        assert!(view.camera.eye_m.iter().all(|c| c.is_finite()), "{preset:?} eye non-finite: {:?}", view.camera.eye_m);
        assert!(
            view.camera.target_m.iter().all(|c| c.is_finite()),
            "{preset:?} target non-finite: {:?}",
            view.camera.target_m
        );
        assert!(view.camera.near_m.is_finite() && view.camera.near_m > 0.0);
        assert!(view.camera.far_m.is_finite() && view.camera.far_m > view.camera.near_m);
        view.validate().expect("ViewState must validate on 1e200 coordinates");
    }
    let rendered_1e200 = render_viewport(
        &g_1e200,
        ViewportRenderConfig { width: 64, height: 48, preset: ViewPreset::Iso, ssao: false, force_software: false },
    )
    .expect("1e200 triangle render must succeed cleanly");
    assert!(rendered_1e200.png_bytes.starts_with(&PNG_SIG));

    // Repro 2: +/-1e307 symmetric AND far-offset coordinates (both vertices and point clouds).
    for (name, off_bytes) in [
        ("sym_1e307.off", b"OFF\n3 1 0\n-1e307 0 -1e307\n1e307 0 1e307\n0 1e307 0\n3 0 1 2\n".as_slice()),
        (
            "offset_1e307.off",
            b"OFF\n3 1 0\n1e307 1e307 1e307\n1e307 1e307 1e307\n1e307 1e307 1e307\n3 0 1 2\n".as_slice(),
        ),
    ] {
        let g = import_geometry_bytes(name, Path::new(name), off_bytes, LengthUnit::M).unwrap();
        let sc = build_scene(&g);
        for m in &sc.meshes {
            for v in &m.vertices {
                assert!(v.normal.iter().all(|c| c.is_finite()), "{name} non-finite normal: {:?}", v.normal);
            }
        }
        for (_, sprites) in &sc.points {
            for sp in sprites {
                assert!(sp.colour.iter().all(|c| c.is_finite()), "{name} non-finite sprite colour: {:?}", sp.colour);
            }
        }
        for preset in [ViewPreset::Iso, ViewPreset::Top, ViewPreset::Front, ViewPreset::Side] {
            let cfg = ViewportRenderConfig { width: 64, height: 48, preset, ssao: false, force_software: false };
            let view = build_view_state(&g, cfg);
            view.validate().expect("ViewState must validate on +/-1e307 coordinates");
        }
        let out = render_viewport(
            &g,
            ViewportRenderConfig { width: 64, height: 48, preset: ViewPreset::Iso, ssao: false, force_software: false },
        )
        .expect("render must succeed on +/-1e307 coordinates");
        assert!(out.png_bytes.starts_with(&PNG_SIG));
    }

    // Repro 3: STEP with +/-1e308 CARTESIAN_POINTs alongside analytic PLANE + LINE must clamp half_m
    // cleanly rather than overflowing to INFINITY and skipping analytic surfaces.
    let extreme_step = b"\
ISO-10303-21;
HEADER;
FILE_DESCRIPTION(('extreme coordinate STEP'),'2;1');
FILE_NAME('extreme.stp','2026-12-28T00:00:00',('Antigravity'),('Metrology Maven'),'test','test','');
FILE_SCHEMA(('AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF { 1 0 10303 442 1 1 4 }'));
ENDSEC;
DATA;
#1=CARTESIAN_POINT('neg',(-1.E308,0.,0.));
#2=CARTESIAN_POINT('pos',(1.E308,0.,0.));
#3=CARTESIAN_POINT('origin',(0.,0.,0.));
#4=DIRECTION('z',(0.,0.,1.));
#5=DIRECTION('x',(1.,0.,0.));
#6=AXIS2_PLACEMENT_3D('',#3,#4,#5);
#7=PLANE('p',#6);
#8=VECTOR('vx',#5,1.);
#9=LINE('l',#3,#8);
#10=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT($,.METRE.));
#11=(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.));
#12=(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT());
#13=UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-06),#10,'distance_accuracy_value','test');
#14=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#13))GLOBAL_UNIT_ASSIGNED_CONTEXT((#10,#11,#12))REPRESENTATION_CONTEXT('ctx','test'));
#20=SHAPE_REPRESENTATION('part',(#1,#2,#6,#7,#9),#14);
ENDSEC;
END-ISO-10303-21;
";
    let g_step = import_geometry_bytes("extreme.stp", Path::new("extreme.stp"), extreme_step, LengthUnit::M).unwrap();
    assert!(
        !g_step.triangles_m.is_empty(),
        "analytic PLANE must still tessellate when CARTESIAN_POINTs sit at +/-1e308"
    );
    let view_step = build_view_state(
        &g_step,
        ViewportRenderConfig { width: 64, height: 48, preset: ViewPreset::Iso, ssao: false, force_software: false },
    );
    view_step.validate().expect("STEP +/-1e308 view state must validate");
}

#[test]
fn f4_and_l1_repl_handles_spaced_and_quoted_load_paths_and_rejects_trailing_garbage() {
    let dir = TempDirGuard::new("repl-spaced-paths");
    let spaced_dir = dir.path().join("folder with spaces");
    fs::create_dir_all(&spaced_dir).unwrap();
    let spaced_off = spaced_dir.join("my bracket part.off");
    let off_bytes = b"OFF\n4 4 0\n0 0 0\n20 0 0\n0 20 0\n0 0 15\n3 0 1 2\n3 0 1 3\n3 1 2 3\n3 2 0 3\n";
    fs::write(&spaced_off, off_bytes).unwrap();
    let p = spaced_off.display();

    let script = format!(
        "\
load \"{p}\"
load \"{p}\" mm
load '{p}' in
load {p}
load {p} mm
load \"{p}\" badunit
load \"{p}\" mm extra
load \"{p}
load {p} furlong
load {p} mm extra
theme dark bogus
scale 150 bogus
layout reviewer bogus
status
quit
"
    );
    let mut out = Vec::new();
    run_repl(Cursor::new(script.as_bytes()), &mut out).expect("REPL spaced path script must succeed");
    let txt = String::from_utf8(out).unwrap();
    let lines: Vec<&str> = txt.lines().collect();
    assert_eq!(lines.len(), 15, "expected 15 REPL responses, got:\n{txt}");

    // Lines 0..5: all 5 valid quoted & unquoted spaced-path loads succeed.
    for (idx, line) in lines.iter().enumerate().take(5) {
        assert!(
            line.contains("\"ok\":true") && line.contains("\"format\":\"off\""),
            "valid spaced load {idx} failed: {line}"
        );
    }
    // Lines 5..13: invalid load args + L1 trailing garbage on theme/scale/layout return desktop.usage.
    for (idx, line) in lines.iter().enumerate().skip(5).take(8) {
        assert!(
            line.contains("\"ok\":false") && line.contains("\"code\":\"desktop.usage\""),
            "invalid command {idx} did not return desktop.usage: {line}"
        );
    }
    // Recovery after all errors: status still reflects default Light/100/inspect.default & clean quit.
    assert!(lines[13].contains("\"ok\":true") && lines[13].contains("\"theme\":\"light\""));
    assert!(lines[14].contains("\"event\":\"bye\""));
}

#[test]
fn m1_results_tsv_fails_fast_at_max_result_rows_and_m2_preserves_non_mm_pmi_units() {
    // M1: TSV with MAX_RESULT_ROWS + 1 rows fails closed cleanly without overwriting existing rows.
    let dir = TempDirGuard::new("m1-tsv-bound");
    let over_tsv = dir.path().join("over_limit.tsv");
    let mut buf = String::with_capacity(6 * 1024 * 1024);
    buf.push_str(
        "id\tballoon\tname\tnominal\tupper\tlower\tactual\tdeviation\tstatus\tuec\tunit\tdrf\tfeature\tnote\n",
    );
    for i in 1..=(fid_shell::MAX_RESULT_ROWS + 1) {
        use std::fmt::Write as _;
        let _ = writeln!(buf, "C{i}\t{i}\tDim {i}\t10.0\t0.1\t-0.1\t10.0\t0.0\tPass\t0\tmm\tA\tF1\t");
    }
    fs::write(&over_tsv, &buf).unwrap();

    let mut session = DesktopSession::new().unwrap();
    let err = session.load_results_tsv_file(&over_tsv).expect_err("100,001-row TSV MUST fail closed");
    assert_eq!(err.code(), "desktop.import");
    assert_eq!(err.exit_code(), 2);
    assert!(err.to_string().contains("100000"), "error should report MAX_RESULT_ROWS bound: {err}");

    // M2: AP242 STEP authored in inches preserves unit "in" in EvaluatedChar, ResultsPanel, records.json, and CSV label.
    let inch_step = b"\
ISO-10303-21;
HEADER;
FILE_DESCRIPTION(('synthetic AP242 inch PMI test'),'2;1');
FILE_NAME('inch_bracket.stp','2026-12-28T00:00:00',('Antigravity'),('Metrology Maven'),'test','ASME Y14.5-2018 CAD','');
FILE_SCHEMA(('AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF { 1 0 10303 442 1 1 4 }'));
ENDSEC;
DATA;
#1=CARTESIAN_POINT('origin',(0.,0.,0.));
#2=DIRECTION('z',(0.,0.,1.));
#3=DIRECTION('x',(1.,0.,0.));
#4=AXIS2_PLACEMENT_3D('',#1,#2,#3);
#5=PLANE('top',#4);
#10=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));
#11=(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.));
#12=(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT());
#21=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(25.4),#10);
#22=DIMENSIONAL_EXPONENTS(1.,0.,0.,0.,0.,0.,0.);
#23=(CONVERSION_BASED_UNIT('INCH',#21)LENGTH_UNIT()NAMED_UNIT(#22));
#13=UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.0001),#23,'distance_accuracy_value','synthetic');
#14=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#13))GLOBAL_UNIT_ASSIGNED_CONTEXT((#23,#11,#12))REPRESENTATION_CONTEXT('ctx','synthetic'));
#20=ADVANCED_BREP_SHAPE_REPRESENTATION('part',(#4),#14);
#30=ADVANCED_FACE('top',(),#5,.T.);
#40=PRODUCT_DEFINITION_SHAPE('shape','',$);
#50=DOCUMENT('ref','ASME Y14.5-2018',$,$);
#60=SHAPE_ASPECT('top face','',#40,.T.);
#61=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#60,#20,#30);
#62=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.0020),#23);
#63=FLATNESS_TOLERANCE('flatness','',#62,#60);
ENDSEC;
END-ISO-10303-21;
";
    session.load_bytes("inch_bracket.stp", Path::new("inch_bracket.stp"), inch_step, LengthUnit::In).unwrap();
    let insp = session.run_inspection().expect("inspect inch AP242 STEP");
    assert_eq!(insp.characteristics.len(), 1);
    assert_eq!(insp.characteristics[0].unit, "in", "AP242 inch unit must be preserved");
    assert_eq!(insp.characteristics[0].upper_mm.as_deref(), Some("0.0020"));
    assert!(
        insp.characteristics[0].label.contains("(in)"),
        "non-mm label must annotate unit: {}",
        insp.characteristics[0].label
    );
    assert!(insp.form3_csv.contains("(in)"), "form3.csv must annotate non-mm unit:\n{}", insp.form3_csv);
    let rec_txt = String::from_utf8(insp.records_json.clone()).unwrap();
    assert!(rec_txt.contains("\"unit\":\"in\""), "records.json must carry unit:\"in\": {rec_txt}");
    let panel = session.results_panel();
    let guard = panel.lock().unwrap();
    let row0 = guard.visible_row_at(0).expect("PMI row must be synced to ResultsPanel");
    assert_eq!(row0.unit(), "in", "ResultsPanel ResultRow::unit must preserve 'in' instead of hardcoding 'mm'");
    assert_eq!(row0.usl().map(|c| c.as_str()), Some("0.0020"));
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Builds a valid uncompressed (method 0 / STORE) ZIP container with accurate CRC-32 so member
/// tamper tests exercise manifest/statement binding rather than tripping ZIP CRC-32 checks.
fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for &(name, data) in entries {
        let name_b = name.as_bytes();
        let name_len = u16::try_from(name_b.len()).unwrap();
        let crc = crc32_ieee(data);
        let size = u32::try_from(data.len()).unwrap();
        let offset = u32::try_from(out.len()).unwrap();

        // Local file header (30 bytes + name + data).
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
        out.extend_from_slice(&0u16.to_le_bytes()); // method: stored
        out.extend_from_slice(&0x0000u16.to_le_bytes()); // DOS time
        out.extend_from_slice(&0x0021u16.to_le_bytes()); // DOS date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_b);
        out.extend_from_slice(data);

        // Central directory header (46 bytes + name).
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&((3u16 << 8) | 45u16).to_le_bytes()); // Unix 4.5
        central.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
        central.extend_from_slice(&0u16.to_le_bytes()); // method: stored
        central.extend_from_slice(&0x0000u16.to_le_bytes()); // DOS time
        central.extend_from_slice(&0x0021u16.to_le_bytes()); // DOS date
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra len
        central.extend_from_slice(&0u16.to_le_bytes()); // comment len
        central.extend_from_slice(&0u16.to_le_bytes()); // disk start
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&(0o100_644u32 << 16).to_le_bytes()); // external attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_b);
    }

    let cd_offset = u32::try_from(out.len()).unwrap();
    let cd_size = u32::try_from(central.len()).unwrap();
    let count = u16::try_from(entries.len()).unwrap();
    out.extend_from_slice(&central);

    // End of central directory record (22 bytes).
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[test]
fn w3_f1_verify_rejects_member_level_tampers_and_forged_or_corrupt_statement() {
    use fid_pkg::reader::PackageReader;

    let mut session = DesktopSession::new().unwrap();
    let insp = session.run_inspection().expect("demo inspection must succeed");

    // Extract every member from the genuine Result Package via PackageReader.
    let mut reader = PackageReader::open(Cursor::new(insp.package_bytes.as_slice())).unwrap();
    let entry_names: Vec<String> = reader.entry_names().into_iter().map(str::to_string).collect();
    let mut base_entries: Vec<(String, Vec<u8>)> = Vec::with_capacity(entry_names.len());
    for name in &entry_names {
        let bytes = reader.read_member(name, 16 * 1024 * 1024).unwrap().unwrap();
        base_entries.push((name.clone(), bytes));
    }

    let repack = |entries: &[(String, Vec<u8>)]| -> Vec<u8> {
        let refs: Vec<(&str, &[u8])> = entries.iter().map(|(k, v)| (k.as_str(), v.as_slice())).collect();
        build_stored_zip(&refs)
    };

    // Baseline sanity check: untampered repacked ZIP verifies cleanly via API and CLI.
    let dir = TempDirGuard::new("w3-f1-tamper");
    let valid_zip = repack(&base_entries);
    let (members, _) = verify_package_bytes(&valid_zip).expect("untampered repacked ZIP must verify");
    assert_eq!(members, 2);
    let valid_path = dir.path().join("valid_repacked.zip");
    fs::write(&valid_path, &valid_zip).unwrap();
    let mut vbuf = Vec::new();
    dispatch_cli(&["verify".to_string(), valid_path.display().to_string(), "--json".to_string()], &mut vbuf)
        .expect("CLI verify on untampered repacked ZIP must succeed");
    assert!(String::from_utf8(vbuf).unwrap().contains("\"status\":\"VERIFIED\""));

    let assert_rejected = |case: &str, bad_zip: Vec<u8>| {
        let api_err = match verify_package_bytes(&bad_zip) {
            Ok(v) => panic!("verify_package_bytes MUST reject tampered case {case}, got Ok({v:?})"),
            Err(e) => e,
        };
        assert_eq!(api_err.code(), "desktop.package", "{case}: {api_err}");
        assert_eq!(api_err.exit_code(), 1, "{case}: {api_err}");

        let bad_path = dir.path().join(format!("{case}.zip"));
        fs::write(&bad_path, &bad_zip).unwrap();
        let cli_err = match dispatch_cli(
            &["verify".to_string(), bad_path.display().to_string(), "--json".to_string()],
            &mut Vec::new(),
        ) {
            Ok(()) => panic!("CLI verify MUST reject tampered case {case}"),
            Err(e) => e,
        };
        assert_eq!(cli_err.code(), "desktop.package", "{case}: {cli_err}");
        assert_eq!(cli_err.exit_code(), 1, "{case}: {cli_err}");
    };

    // 1. Member-level 1-bit flip in `results/form3.csv` (valid ZIP CRC-32).
    {
        let mut entries = base_entries.clone();
        let (_, body) = entries.iter_mut().find(|(n, _)| n == "results/form3.csv").unwrap();
        let idx = body.len() / 2;
        body[idx] ^= 0x01;
        assert_rejected("flip_form3_csv", repack(&entries));
    }

    // 2. Member-level 1-bit flip in `manifest.json` (valid ZIP CRC-32).
    {
        let mut entries = base_entries.clone();
        let (_, body) = entries.iter_mut().find(|(n, _)| n == "manifest.json").unwrap();
        let key = b"\"sha256\":\"";
        let pos = body.windows(key.len()).position(|w| w == key).unwrap() + key.len();
        body[pos] = if body[pos] == b'0' { b'1' } else { b'0' };
        assert_rejected("flip_manifest_json", repack(&entries));
    }

    // 3. Member-level 1-bit flip in `statement.json` `subject[0].digest.sha256` (valid ZIP CRC-32).
    {
        let mut entries = base_entries.clone();
        let (_, body) = entries.iter_mut().find(|(n, _)| n == "statement.json").unwrap();
        let key = b"\"subject\":[";
        let subj_start = body.windows(key.len()).position(|w| w == key).unwrap();
        let sha_key = b"\"sha256\":\"";
        let rel = body[subj_start..].windows(sha_key.len()).position(|w| w == sha_key).unwrap();
        let pos = subj_start + rel + sha_key.len();
        body[pos] ^= 0x01;
        assert_rejected("flip_statement_subject_digest", repack(&entries));
    }

    // 4. Member-level 1-bit flip in `statement.json` `predicate.manifest_sha256` (valid ZIP CRC-32).
    {
        let mut entries = base_entries.clone();
        let (_, body) = entries.iter_mut().find(|(n, _)| n == "statement.json").unwrap();
        let key = b"\"manifest_sha256\":\"";
        let pos = body.windows(key.len()).position(|w| w == key).unwrap() + key.len();
        body[pos] ^= 0x01;
        assert_rejected("flip_statement_manifest_digest", repack(&entries));
    }

    // 5. Corrupt non-JSON payload in `statement.json` (valid ZIP CRC-32).
    {
        let mut entries = base_entries.clone();
        let (_, body) = entries.iter_mut().find(|(n, _)| n == "statement.json").unwrap();
        *body = b"COMPLETELY BOGUS NOT JSON AT ALL".to_vec();
        assert_rejected("corrupt_non_json_statement", repack(&entries));
    }

    // 6. Stripped `statement.json` on a signed package (signature entry present, statement absent).
    {
        let mut entries: Vec<(String, Vec<u8>)> =
            base_entries.iter().filter(|(n, _)| n != "statement.json").cloned().collect();
        entries.push(("signatures/0.dsse.json".to_string(), b"{}".to_vec()));
        assert_rejected("signed_missing_statement", repack(&entries));
    }
}

#[test]
fn w3_f2_extreme_finite_coordinates_kernel_format_without_inf_or_nan() {
    let cases = [
        ("sym_1e307.off", b"OFF\n3 1 0\n-1e307 0 -1e307\n1e307 0 1e307\n0 1e307 0\n3 0 1 2\n".as_slice()),
        ("tri_1e306.off", b"OFF\n3 1 0\n0 0 0\n1e306 0 0\n0 1e306 0\n3 0 1 2\n".as_slice()),
        ("asym_1e307.off", b"OFF\n3 1 0\n0 0 0\n1e307 0 0\n0 1e307 1e307\n3 0 1 2\n".as_slice()),
    ];

    let dir = TempDirGuard::new("w3-f2-extreme");
    for (name, off_bytes) in cases {
        let mut session = DesktopSession::new().unwrap();
        session.load_bytes(name, Path::new(name), off_bytes, LengthUnit::M).unwrap();
        let insp = session.run_inspection().unwrap_or_else(|e| panic!("run_inspection must succeed on {name}: {e}"));

        let rec_txt = String::from_utf8(insp.records_json.clone()).unwrap();
        let rec_lower = rec_txt.to_ascii_lowercase();
        let csv_lower = insp.form3_csv.to_ascii_lowercase();
        assert!(!rec_lower.contains("inf") && !rec_lower.contains("nan"), "{name} leaked inf/nan in records.json");
        assert!(!csv_lower.contains("inf") && !csv_lower.contains("nan"), "{name} leaked inf/nan in form3.csv");
        for c in &insp.characteristics {
            assert!(
                !c.nominal_mm.to_ascii_lowercase().contains("inf")
                    && !c.nominal_mm.to_ascii_lowercase().contains("nan"),
                "{name} {} nominal_mm non-finite: {}",
                c.id,
                c.nominal_mm
            );
            assert!(
                !c.measured_mm.to_ascii_lowercase().contains("inf")
                    && !c.measured_mm.to_ascii_lowercase().contains("nan"),
                "{name} {} measured_mm non-finite: {}",
                c.id,
                c.measured_mm
            );
            if c.id.starts_with("ENV-") {
                assert_eq!(c.nominal_mm, c.measured_mm, "{name} {} nominal_mm must match measured_mm", c.id);
            }
        }
        // Emitted Result Package must pass strict verify_package_bytes (including statement binding).
        let (verified_members, _) =
            verify_package_bytes(&insp.package_bytes).unwrap_or_else(|e| panic!("{name} package must verify: {e}"));
        assert_eq!(verified_members, 2);

        // ResultsPanel sync & TSV copy must never panic or leak inf/nan on extreme decimal strings.
        let panel = session.results_panel();
        let guard = panel.lock().unwrap();
        assert_eq!(guard.visible_rows().count(), insp.characteristics.len());
        let panel_tsv =
            guard.copy_tsv(false, fid_shell::CatalogUiText::bundled_english_arc().as_ref()).to_ascii_lowercase();
        assert!(!panel_tsv.contains("inf") && !panel_tsv.contains("nan"), "{name} panel TSV leaked inf/nan");
        drop(guard);

        // Exercise full CLI `inspect` + `verify` end-to-end on disk as well.
        let in_path = dir.path().join(name);
        let out_dir = dir.path().join(format!("out-{name}"));
        fs::write(&in_path, off_bytes).unwrap();
        let mut ibuf = Vec::new();
        dispatch_cli(
            &[
                "inspect".to_string(),
                "--input".to_string(),
                in_path.display().to_string(),
                "--unit".to_string(),
                "m".to_string(),
                "--out".to_string(),
                out_dir.display().to_string(),
                "--size".to_string(),
                "64x48".to_string(),
                "--json".to_string(),
            ],
            &mut ibuf,
        )
        .unwrap_or_else(|e| panic!("CLI inspect must succeed on {name}: {e}"));
        let disk_rec = fs::read_to_string(out_dir.join("records.json")).unwrap().to_ascii_lowercase();
        let disk_csv = fs::read_to_string(out_dir.join("form3.csv")).unwrap().to_ascii_lowercase();
        assert!(!disk_rec.contains("inf") && !disk_rec.contains("nan"));
        assert!(!disk_csv.contains("inf") && !disk_csv.contains("nan"));

        let mut vbuf = Vec::new();
        dispatch_cli(
            &["verify".to_string(), out_dir.join("result-package.zip").display().to_string(), "--json".to_string()],
            &mut vbuf,
        )
        .unwrap_or_else(|e| panic!("CLI verify must succeed on {name}: {e}"));
        assert!(String::from_utf8(vbuf).unwrap().contains("\"status\":\"VERIFIED\""));
    }

    // Overflowing span (`1e308 - (-1e308) = +inf`) must fail closed with DesktopError::Metrology
    // (exit 2) and write zero partial output files.
    let overflow_off = dir.path().join("sym_1e308.off");
    let overflow_out = dir.path().join("out-overflow");
    fs::write(&overflow_off, b"OFF\n3 1 0\n-1e308 0 -1e308\n1e308 0 1e308\n0 1e308 0\n3 0 1 2\n").unwrap();
    let err = dispatch_cli(
        &[
            "inspect".to_string(),
            "--input".to_string(),
            overflow_off.display().to_string(),
            "--unit".to_string(),
            "m".to_string(),
            "--out".to_string(),
            overflow_out.display().to_string(),
            "--size".to_string(),
            "64x48".to_string(),
            "--json".to_string(),
        ],
        &mut Vec::new(),
    )
    .expect_err("non-finite span must fail closed");
    assert_eq!(err.code(), "desktop.metrology");
    assert_eq!(err.exit_code(), 2);
    assert!(!overflow_out.exists(), "failed inspection must leave zero partial output files");
}

#[test]
fn w3_l2_repl_zero_arg_commands_reject_trailing_tokens() {
    let script = "\
status extra
demo extra
inspect extra
quit extra
exit extra
status
quit
";
    let mut out = Vec::new();
    run_repl(Cursor::new(script.as_bytes()), &mut out).expect("REPL script must succeed");
    let txt = String::from_utf8(out).unwrap();
    let lines: Vec<&str> = txt.lines().collect();
    assert_eq!(lines.len(), 7, "expected 7 REPL responses (quit/exit extra must not exit), got:\n{txt}");

    for (idx, cmd) in ["status extra", "demo extra", "inspect extra", "quit extra", "exit extra"].iter().enumerate() {
        assert!(
            lines[idx].contains("\"ok\":false") && lines[idx].contains("\"code\":\"desktop.usage\""),
            "REPL `{cmd}` must return ok:false desktop.usage, got: {}",
            lines[idx]
        );
    }
    assert!(lines[5].contains("\"ok\":true") && lines[5].contains("\"has_inspection\":false"), "{}", lines[5]);
    assert!(lines[6].contains("\"ok\":true") && lines[6].contains("\"event\":\"bye\""), "{}", lines[6]);
}
