//! Integration tests for Wave 2 3D Scan & Mesh Workbench ops:
//! - `workbench.mesh_inspect` (STL binary/ASCII + OBJ + `fid-scan-mesh::quality`)
//! - `workbench.scan_compare` with user-supplied ASCII STL CAD mesh
//! - `workbench.section_slice` (Single / Parallel / Radial via `fid-scan-sect` + DXF/CSV)
//! - `workbench.edge_analyze` (`projected_silhouette` vs `tangency_break` D-028)
//! - `workbench.cloud_mesh` (`fid-scan-poly::reconstruct_in_memory` + STL/OBJ)
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

use fid_canon::{parse_with_limits, CValue};
use fid_guide_wasm::workbench::base64_encode;
use fid_guide_wasm::workbench::mesh_io::{build_stepped_housing, to_ascii_stl_mm};
use fid_guide_wasm::{dispatch, EXIT_OK, EXIT_OP_ERROR};

fn run_ok(req: &str) -> (BTreeMap<String, CValue>, String) {
    let (code, bytes) = dispatch(req.as_bytes());
    let text = String::from_utf8(bytes.clone()).expect("utf8");
    assert_eq!(code, EXIT_OK, "expected EXIT_OK, got {code}: {text}");
    let root = parse_with_limits(&bytes, 16 * 1024 * 1024, 32).expect("parse");
    let CValue::Obj(map) = root else { panic!("root not object") };
    let CValue::Str(digest) = map.get("result_digest").expect("digest") else { panic!("digest not str") };
    let CValue::Obj(res) = map.get("result").expect("result") else { panic!("result not obj") };
    (res.clone(), digest.clone())
}

fn get_obj<'a>(m: &'a BTreeMap<String, CValue>, k: &str) -> &'a BTreeMap<String, CValue> {
    match m.get(k) {
        Some(CValue::Obj(o)) => o,
        other => panic!("expected object for `{k}`, got {other:?}"),
    }
}

fn get_str<'a>(m: &'a BTreeMap<String, CValue>, k: &str) -> &'a str {
    match m.get(k) {
        Some(CValue::Str(s)) => s.as_str(),
        other => panic!("expected string for `{k}`, got {other:?}"),
    }
}

fn get_f64(m: &BTreeMap<String, CValue>, k: &str) -> f64 {
    match m.get(k) {
        Some(CValue::Num(x)) => *x,
        other => panic!("expected number for `{k}`, got {other:?}"),
    }
}

fn get_bool(m: &BTreeMap<String, CValue>, k: &str) -> bool {
    match m.get(k) {
        Some(CValue::Bool(b)) => *b,
        other => panic!("expected bool for `{k}`, got {other:?}"),
    }
}

#[test]
fn mesh_inspect_audits_watertight_and_defective_meshes_plus_stl_and_obj_uploads() {
    // 1. Watertight stepped housing: V=12, E=30, F=20, chi=2, 0 boundary, 0 nonmanifold.
    let (wt, d1) =
        run_ok(r#"{"op":"workbench.mesh_inspect","params":{"preset":"stepped_housing","include_stl":true}}"#);
    let (_, d2) = run_ok(r#"{"op":"workbench.mesh_inspect","params":{"preset":"stepped_housing","include_stl":true}}"#);
    assert_eq!(d1, d2, "mesh_inspect must be D0 deterministic");
    let qa = get_obj(&wt, "quality");
    assert!(get_bool(qa, "watertight"));
    assert_eq!(get_f64(qa, "boundary_edges") as u64, 0);
    assert_eq!(get_f64(qa, "nonmanifold_edges") as u64, 0);
    assert_eq!(get_f64(qa, "euler_characteristic") as i64, 2);
    assert!(get_f64(&wt, "signed_volume_mm3") > 30_000.0);

    // 2. Defective bracket: catches open hole + nonmanifold fin + degenerate sliver!
    let (def, _) = run_ok(r#"{"op":"workbench.mesh_inspect","params":{"preset":"defective_bracket"}}"#);
    let dqa = get_obj(&def, "quality");
    assert!(!get_bool(dqa, "watertight"));
    assert!(get_f64(dqa, "boundary_edges") >= 4.0);
    assert!(get_f64(dqa, "nonmanifold_edges") >= 1.0);
    assert!(get_f64(dqa, "degenerate") >= 1.0);

    // 3. Round-trip exported ASCII STL back through base64 upload: vertex welding preserves watertightness!
    let stl = get_str(&wt, "ascii_stl");
    let b64 = base64_encode(stl.as_bytes());
    let req = format!(
        r#"{{"op":"workbench.mesh_inspect","params":{{"mesh_base64":"{b64}","unit":"mm","file_name":"roundtrip.stl"}}}}"#
    );
    let (rt, _) = run_ok(&req);
    assert_eq!(get_str(&rt, "format"), "stl_ascii");
    assert!(get_bool(get_obj(&rt, "quality"), "watertight"));

    // 4. Binary STL upload (watertight tetrahedron).
    let mut bin_stl = vec![0u8; 84 + 4 * 50];
    bin_stl[80..84].copy_from_slice(&4u32.to_le_bytes());
    let tet_v: [[f32; 3]; 4] = [[0.0, 0.0, 0.0], [20.0, 0.0, 0.0], [0.0, 20.0, 0.0], [0.0, 0.0, 20.0]];
    let tet_t: [[usize; 3]; 4] = [[0, 2, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3]];
    for (i, t) in tet_t.iter().enumerate() {
        let base = 84 + i * 50;
        for (k, &vi) in t.iter().enumerate() {
            let off = base + 12 + k * 12;
            bin_stl[off..off + 4].copy_from_slice(&tet_v[vi][0].to_le_bytes());
            bin_stl[off + 4..off + 8].copy_from_slice(&tet_v[vi][1].to_le_bytes());
            bin_stl[off + 8..off + 12].copy_from_slice(&tet_v[vi][2].to_le_bytes());
        }
    }
    let bin_b64 = base64_encode(&bin_stl);
    let bin_req = format!(r#"{{"op":"workbench.mesh_inspect","params":{{"mesh_base64":"{bin_b64}","unit":"mm"}}}}"#);
    let (bin_res, _) = run_ok(&bin_req);
    assert_eq!(get_str(&bin_res, "format"), "stl_binary");
    assert!(get_bool(get_obj(&bin_res, "quality"), "watertight"));
    assert!((get_f64(&bin_res, "signed_volume_mm3") - (8000.0 / 6.0)).abs() < 1.0);

    // 5. Wavefront OBJ upload with quad face triangulation.
    let obj = "v 0 0 0\nv 10 0 0\nv 10 10 0\nv 0 10 0\nv 0 0 10\nv 10 0 10\nv 10 10 10\nv 0 10 10\n\
               f 1 4 3 2\nf 5 6 7 8\nf 1 2 6 5\nf 2 3 7 6\nf 3 4 8 7\nf 4 1 5 8\n";
    let obj_b64 = base64_encode(obj.as_bytes());
    let obj_req = format!(r#"{{"op":"workbench.mesh_inspect","params":{{"mesh_base64":"{obj_b64}","unit":"mm"}}}}"#);
    let (obj_res, _) = run_ok(&obj_req);
    assert_eq!(get_str(&obj_res, "format"), "obj");
    assert!(get_bool(get_obj(&obj_res, "quality"), "watertight"));
    assert!((get_f64(&obj_res, "signed_volume_mm3") - 1000.0).abs() < 0.5);
}

#[test]
fn scan_compare_accepts_user_uploaded_stl_and_converges() {
    let housing = build_stepped_housing();
    let stl = to_ascii_stl_mm("custom_housing", &housing.verts_m, &housing.tris).expect("stl");
    let b64 = base64_encode(stl.as_bytes());
    let req = format!(
        r#"{{"op":"workbench.scan_compare","params":{{"cad_mesh_base64":"{b64}","cad_unit":"mm","cad_file_name":"custom_housing.stl","metric":"point_to_plane"}}}}"#
    );
    let (res, _) = run_ok(&req);
    assert_eq!(get_str(&res, "preset"), "uploaded_cad");
    let before_rms = get_f64(get_obj(&res, "before_stats"), "rms_um");
    let after_rms = get_f64(get_obj(&res, "after_stats"), "rms_um");
    assert!(
        before_rms > 200.0 && after_rms < before_rms / 10.0,
        "ICP did not converge on uploaded STL: {before_rms} -> {after_rms}"
    );
}

#[test]
fn section_slice_supports_single_parallel_radial_and_exports_dxf() {
    for mode in ["single", "parallel", "radial"] {
        let req = format!(
            r#"{{"op":"workbench.section_slice","params":{{"preset":"flange_ring","mode":"{mode}","axis":"z","count":4}}}}"#
        );
        let (res, _) = run_ok(&req);
        assert!(get_f64(&res, "total_segments") >= 24.0, "mode={mode} produced too few segments");
        let dxf = get_str(&res, "dxf_r12");
        assert!(dxf.contains("ENTITIES") && dxf.contains("\nLINE\n") && dxf.ends_with("EOF\n"));
        assert!(get_str(&res, "csv").starts_with("plane_index,seg_index,"));
        if mode == "radial" {
            // Regression for Blocker #1: flange_ring (OD 60, ID 30, H 16 mm) diametral cut is two
            // 15 x 16 mm rectangles => 8 unique segments and exact perimeter 2 * 2 * (15 + 16) = 124.0 mm.
            let CValue::Arr(planes) = res.get("planes").expect("planes") else { panic!("planes") };
            for p in planes {
                let CValue::Obj(po) = p else { panic!("plane obj") };
                assert_eq!(get_f64(po, "segment_count") as u64, 8, "duplicate in-plane edge segments emitted");
                assert!((get_f64(po, "perimeter_mm") - 124.0).abs() < 0.01, "expected 124.0 mm perimeter");
            }
        }
    }
    for axis in ["x", "y"] {
        let req = format!(
            r#"{{"op":"workbench.section_slice","params":{{"preset":"flange_ring","mode":"single","axis":"{axis}"}}}}"#
        );
        let (res, _) = run_ok(&req);
        let CValue::Arr(planes) = res.get("planes").expect("planes") else { panic!("planes") };
        let CValue::Obj(po) = &planes[0] else { panic!("plane 0") };
        assert_eq!(get_f64(po, "segment_count") as u64, 8);
        assert!((get_f64(po, "perimeter_mm") - 124.0).abs() < 0.01);
    }
}

#[test]
fn edge_analyze_distinguishes_silhouette_and_tangency_on_burr_and_fillet() {
    let (burr, _) =
        run_ok(r#"{"op":"workbench.edge_analyze","params":{"profile":"machined_burr","burr_mm":0.22,"theta_deg":30}}"#);
    assert_eq!(get_f64(&burr, "silhouette_valid_count") as u64, 5);
    assert_eq!(get_f64(&burr, "tangency_valid_count") as u64, 5);
    // Projected silhouette includes the protruding +0.22 mm burr, whereas tangency break locates the edge bend earlier.
    assert!(get_f64(&burr, "mean_silhouette_x_mm") > 0.15);
    assert!(get_f64(&burr, "method_gap_mm") > 0.15);

    let (fillet, _) = run_ok(
        r#"{"op":"workbench.edge_analyze","params":{"profile":"rounded_fillet","radius_mm":0.60,"theta_deg":30}}"#,
    );
    assert_eq!(get_f64(&fillet, "silhouette_valid_count") as u64, 5);
    assert_eq!(get_f64(&fillet, "tangency_valid_count") as u64, 5);
    assert!(get_f64(&fillet, "method_gap_mm") > 0.15);
}

#[test]
fn cloud_mesh_polygonizes_point_clouds_and_exports_stl_and_obj() {
    for preset in ["curved_dome", "machined_saddle", "wing_panel"] {
        let req = format!(r#"{{"op":"workbench.cloud_mesh","params":{{"preset":"{preset}","smoothing":true}}}}"#);
        let (res, _) = run_ok(&req);
        let rep = get_obj(&res, "report");
        assert!(get_f64(rep, "output_triangles") >= 50.0, "preset={preset} triangles too low");
        assert_eq!(get_f64(rep, "nonmanifold_edges") as u64, 0);
        assert!(get_str(&res, "ascii_stl").starts_with("solid polygonized_cloud"));
        assert!(get_str(&res, "obj").contains("\nf "));
    }
}

#[test]
fn hostile_mesh_and_scan_inputs_fail_closed_without_panicking() {
    let (c1, _) = dispatch(br#"{"op":"workbench.mesh_inspect","params":{"mesh_text":"not a mesh at all"}}"#);
    assert_eq!(c1, EXIT_OP_ERROR);
    let (c2, _) = dispatch(
        br#"{"op":"workbench.section_slice","params":{"preset":"stepped_housing","mode":"parallel","count":999}}"#,
    );
    assert_eq!(c2, EXIT_OP_ERROR);
    let (c3, _) = dispatch(br#"{"op":"workbench.edge_analyze","params":{"profile":"bad_profile"}}"#);
    assert_eq!(c3, EXIT_OP_ERROR);
    let (c4, _) = dispatch(br#"{"op":"workbench.cloud_mesh","params":{"points":[[0,0,0],[1,0,0]]}}"#);
    assert_eq!(c4, EXIT_OP_ERROR);

    // Regression for Major #2: 0-edge all-degenerate OBJ must NOT be reported watertight.
    let (deg, _) = run_ok(r#"{"op":"workbench.mesh_inspect","params":{"mesh_text":"v 0 0 0\nf 1 1 1\n"}}"#);
    assert!(!get_bool(get_obj(&deg, "quality"), "watertight"));

    // Regression for Major #3: malformed ASCII STL vertex keyword and truncated facet fail closed.
    let bad_kw = "solid x\nfacet normal 0 0 1\nouter loop\nvertex0 0 0\nvertex10 0 0\nvertex0 10 0\nendloop\nendfacet\nendsolid x\n";
    let (c5, _) = dispatch(
        format!(r#"{{"op":"workbench.mesh_inspect","params":{{"mesh_text":"{}"}}}}"#, bad_kw.replace('\n', "\\n"))
            .as_bytes(),
    );
    assert_eq!(c5, EXIT_OP_ERROR);
    let trunc = "solid x\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 10 0 0\nvertex 0 10 0\nendloop\nendfacet\nfacet normal 0 0 1\nouter loop\nvertex 1 1 1\n";
    let (c6, _) = dispatch(
        format!(r#"{{"op":"workbench.mesh_inspect","params":{{"mesh_text":"{}"}}}}"#, trunc.replace('\n', "\\n"))
            .as_bytes(),
    );
    assert_eq!(c6, EXIT_OP_ERROR);
}
