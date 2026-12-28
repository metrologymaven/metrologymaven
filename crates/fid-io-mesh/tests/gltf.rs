//! Integration tests for `fid_io_mesh::gltf` (glTF 2.0 JSON `.gltf` & Binary `.glb`).
//!
//! Covers E2E contracts `T1-D5B-04`, `T2-D5B-04`, `D-068` Rules 2-5, `D-071`,
//! round-trip writers, `fid-io-reg` import/replay + export conformance, and the full
//! hostile/adversarial threat matrix.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{CValue, Digest as CanonDigest};
use fid_geo_frame::LengthUnit;
use fid_geo_types::{AttributeSet, FrameRef, Mesh, PointBuffer};
use fid_io_mesh::gltf::{
    export_mesh_glb_command, export_mesh_gltf_command, glb_command_defs, glb_format_id, gltf_command_defs,
    gltf_format_id, import_mesh_glb_command, import_mesh_gltf_command, read_glb_bytes, read_gltf_bytes,
    read_gltf_json_bytes, register_gltf_and_glb, write_glb, write_glb_bytes, write_gltf, write_gltf_bytes,
    GltfExportOptions, GltfReadOptions,
};
use fid_io_mesh::ply::PLY_POINT_SET_ELEMENT_TYPE;
use fid_io_mesh::stl::{decode_staged_mesh_payload, STL_ELEMENT_TYPE};
use fid_io_mesh::{f32_rounding_report, BuiltGeometry, MeshBuildError, MeshBuilder, ScalarColumn, SourcePrecision};
use fid_io_reg::detect::Registry;
use fid_io_reg::env::export::{
    conformance as export_conformance, ByteSink, ExportEnv, ExportParams, ExportRun, SourceRef,
};
use fid_io_reg::env::import::{
    import_file_id, register_import_events, BlobSink, ImportEnv, ImportError, ImportParams, ImportRun, MemoryBlobs,
};
use fid_io_reg::prov::{to_metres, PrincipalCommit, PrincipalKind, UnitSource};
use fid_io_reg::report::{Code, TypeName};
use fid_io_reg::roots::{RootAccess, RootId, RootSet};
use fid_io_reg::{Budget, IoError, LimitKind, LimitRequest, Principal};
use fid_project::{ElementTypeDef, ElementTypeRegistry, Tree, Uuid, STAGE_ADDED};
use fid_replay::ReplayOutcome;
use fid_types::Digest;
use sha2::{Digest as _, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

fn frame0() -> FrameRef {
    FrameRef::from_bytes([0u8; 16])
}

fn default_budget() -> Budget {
    Budget::new(Principal::Human, &LimitRequest::default()).unwrap()
}

fn tight_budget(bytes: Option<u64>, elements: Option<u64>, depth: Option<u32>, alloc: Option<u64>) -> Budget {
    let req = LimitRequest { bytes, elements, depth, alloc, wall_ms: None };
    Budget::new(Principal::Agent, &req).unwrap()
}

fn encode_b64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 { u32::from(chunk[1]) } else { 0 };
        let b2 = if chunk.len() > 2 { u32::from(chunk[2]) } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 63) as usize] as char } else { '=' });
    }
    out
}

fn build_glb(json: &[u8], bin: Option<&[u8]>) -> Vec<u8> {
    let mut j = json.to_vec();
    while !j.len().is_multiple_of(4) {
        j.push(b' ');
    }
    let b_opt = bin.map(|b| {
        let mut v = b.to_vec();
        while v.len() % 4 != 0 {
            v.push(0u8);
        }
        v
    });
    let total = 12 + 8 + j.len() + b_opt.as_ref().map_or(0, |b| 8 + b.len());
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(j.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
    out.extend_from_slice(&j);
    if let Some(b) = b_opt {
        out.extend_from_slice(&(b.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x004E_4942u32.to_le_bytes());
        out.extend_from_slice(&b);
    }
    out
}

/// Builds a watertight 100 mm cube (8 vertices, 12 triangles) with outward diagonal
/// vertex normals, rigid node transform (90 deg Z rotation + translation), and chosen
/// index width (`u16` or `u32`). Returns `(gltf_json_bytes, glb_bytes)`.
fn make_t1_d5b_04_cube_pair(use_u32_indices: bool, use_matrix: bool) -> (Vec<u8>, Vec<u8>) {
    let s = 0.1f32; // 100 mm in SI metres
    let positions: [[f32; 3]; 8] = [
        [0.0, 0.0, 0.0],
        [s, 0.0, 0.0],
        [s, s, 0.0],
        [0.0, s, 0.0],
        [0.0, 0.0, s],
        [s, 0.0, s],
        [s, s, s],
        [0.0, s, s],
    ];
    // Non-axis-aligned unit normals (1/sqrt(3) in f32 -> exercises f64 renormalization vs 1e-9!).
    let inv_s3 = (1.0f64 / 3.0f64.sqrt()) as f32;
    let normals: [[f32; 3]; 8] = [
        [-inv_s3, -inv_s3, -inv_s3],
        [inv_s3, -inv_s3, -inv_s3],
        [inv_s3, inv_s3, -inv_s3],
        [-inv_s3, inv_s3, -inv_s3],
        [-inv_s3, -inv_s3, inv_s3],
        [inv_s3, -inv_s3, inv_s3],
        [inv_s3, inv_s3, inv_s3],
        [-inv_s3, inv_s3, inv_s3],
    ];
    let tris: [[u16; 3]; 12] = [
        [0, 2, 1],
        [0, 3, 2],
        [4, 5, 6],
        [4, 6, 7],
        [0, 1, 5],
        [0, 5, 4],
        [2, 3, 7],
        [2, 7, 6],
        [1, 2, 6],
        [1, 6, 5],
        [3, 0, 4],
        [3, 4, 7],
    ];

    let mut bin = Vec::new();
    let pos_off = bin.len();
    for p in positions {
        for c in p {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    let pos_len = bin.len() - pos_off;

    let norm_off = bin.len();
    for n in normals {
        for c in n {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    let norm_len = bin.len() - norm_off;

    let idx_off = bin.len();
    if use_u32_indices {
        for t in tris {
            for v in t {
                bin.extend_from_slice(&u32::from(v).to_le_bytes());
            }
        }
    } else {
        for t in tris {
            for v in t {
                bin.extend_from_slice(&v.to_le_bytes());
            }
        }
    }
    let idx_len = bin.len() - idx_off;
    let idx_comp = if use_u32_indices { 5125 } else { 5123 };

    // Rigid transform: +90 deg around Z (`q = [0, 0, sqrt(0.5), sqrt(0.5)]`) + translation `[0.25, -0.5, 1.0]`.
    let node_xform = if use_matrix {
        r#""matrix":[0,1,0,0,-1,0,0,0,0,0,1,0,0.25,-0.5,1,1]"#.to_string()
    } else {
        let half_s2 = std::f64::consts::FRAC_1_SQRT_2;
        format!(r#""rotation":[0,0,{half_s2},{half_s2}],"translation":[0.25,-0.5,1.0]"#)
    };

    let make_json = |uri_field: &str| {
        format!(
            r#"{{
              "asset": {{"version":"2.0","generator":"t1-d5b-04-synth","copyright":"clean-room"}},
              "scene": 0,
              "scenes": [{{"nodes":[0]}}],
              "nodes": [{{{node_xform},"mesh":0}}],
              "meshes": [{{"primitives":[{{"attributes":{{"POSITION":0,"NORMAL":1}},"indices":2,"mode":4}}]}}],
              "accessors": [
                {{"bufferView":0,"componentType":5126,"count":8,"type":"VEC3","min":[0,0,0],"max":[0.1,0.1,0.1]}},
                {{"bufferView":1,"componentType":5126,"count":8,"type":"VEC3"}},
                {{"bufferView":2,"componentType":{idx_comp},"count":36,"type":"SCALAR"}}
              ],
              "bufferViews": [
                {{"buffer":0,"byteOffset":{pos_off},"byteLength":{pos_len},"target":34962}},
                {{"buffer":0,"byteOffset":{norm_off},"byteLength":{norm_len},"target":34962}},
                {{"buffer":0,"byteOffset":{idx_off},"byteLength":{idx_len},"target":34963}}
              ],
              "buffers": [{{"byteLength":{}{uri_field}}}]
            }}"#,
            bin.len()
        )
    };

    let uri = format!(r#","uri":"data:application/octet-stream;base64,{}""#, encode_b64(&bin));
    let gltf_json = make_json(&uri).into_bytes();
    let glb_json = make_json("").into_bytes();
    let glb = build_glb(&glb_json, Some(&bin));
    (gltf_json, glb)
}

fn minimal_cube_bin() -> Vec<u8> {
    let mut bin = Vec::new();
    let pts: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    for p in pts {
        for c in p {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    for i in [0u16, 1, 2] {
        bin.extend_from_slice(&i.to_le_bytes());
    }
    bin
}

struct VecSink(Vec<u8>);

impl ByteSink for VecSink {
    fn write_bytes(&mut self, buf: &[u8]) -> Result<(), IoError> {
        self.0.extend_from_slice(buf);
        Ok(())
    }

    fn bytes_written(&self) -> u64 {
        u64::try_from(self.0.len()).unwrap_or(u64::MAX)
    }
}

struct TmpRoots {
    base: PathBuf,
}

impl TmpRoots {
    fn new(tag: &str) -> Self {
        let base = std::env::temp_dir().join(format!("fid-io-mesh-gltf-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("in")).unwrap();
        fs::create_dir_all(base.join("out")).unwrap();
        Self { base }
    }

    fn roots(&self) -> RootSet {
        let mut s = RootSet::new();
        s.insert(RootId::new("in").unwrap(), RootAccess::Import, self.base.join("in"));
        s.insert(RootId::new("out").unwrap(), RootAccess::Export, self.base.join("out"));
        s
    }

    fn in_dir(&self) -> PathBuf {
        self.base.join("in")
    }

    fn out_dir(&self) -> PathBuf {
        self.base.join("out")
    }
}

impl Drop for TmpRoots {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn setup_project() -> (Tree, Uuid) {
    let ns = Uuid::parse("44444444-3333-5444-8555-666666666666").unwrap();
    let mut reg = ElementTypeRegistry::new();
    let schema = CValue::Obj(BTreeMap::from([("type".to_string(), CValue::Str("object".to_string()))]));
    reg.register(ElementTypeDef::new(STL_ELEMENT_TYPE, schema.clone(), "mesh").unwrap()).unwrap();
    reg.register(ElementTypeDef::new(PLY_POINT_SET_ELEMENT_TYPE, schema, "point_set").unwrap()).unwrap();
    let glb_cmd = import_mesh_glb_command().unwrap();
    let gltf_cmd = import_mesh_gltf_command().unwrap();
    let glb_id = glb_cmd.command_id().unwrap();
    let gltf_id = gltf_cmd.command_id().unwrap();
    register_import_events(&mut reg, &[&import_file_id().unwrap(), &glb_id, &gltf_id]).unwrap();
    let mut tree = Tree::new(ns, Arc::new(reg)).unwrap();
    let run = fid_project::uuid_v5(&ns, b"gltf-test-run").to_string();
    let s1 = fid_project::uuid_v5(&ns, b"gltf-test-s1").to_string();
    let default_stage = tree.active_stage().to_string();
    let add_s1 = fid_canon::parse(
        format!(
            r#"{{"adopts":"{default_stage}","id":"{s1}","label":"S1","metadata":{{}},"run":"{run}","serial":null}}"#
        )
        .as_bytes(),
    )
    .unwrap();
    tree.apply(STAGE_ADDED, &add_s1).unwrap();
    (tree, ns)
}

fn principal_commit() -> PrincipalCommit {
    PrincipalCommit { kind: PrincipalKind::Agent, commit: CanonDigest([0x5c; 32]), on_behalf_of_commit: None }
}

// ------------------------------------------------------------------ T1-D5B-04 parity & golden digest

#[test]
fn t1_d5b_04_cube_gltf_and_glb_bit_identical_d0_digest_and_transforms() {
    let (gltf_u16, glb_u16) = make_t1_d5b_04_cube_pair(false, false);
    let (gltf_u32, glb_u32) = make_t1_d5b_04_cube_pair(true, false);
    let (gltf_mat, glb_mat) = make_t1_d5b_04_cube_pair(false, true);

    let mut b1 = default_budget();
    let r_gltf = read_gltf_json_bytes(&gltf_u16, &GltfReadOptions::default(), frame0(), &mut b1).unwrap();
    let mut b2 = default_budget();
    let r_glb = read_glb_bytes(&glb_u16, &GltfReadOptions::default(), frame0(), &mut b2).unwrap();
    let mut b3 = default_budget();
    let r_auto_glb = read_gltf_bytes(&glb_u16, &GltfReadOptions::default(), frame0(), &mut b3).unwrap();
    let mut b4 = default_budget();
    let r_u32_gltf = read_gltf_bytes(&gltf_u32, &GltfReadOptions::default(), frame0(), &mut b4).unwrap();
    let mut b5 = default_budget();
    let r_u32_glb = read_glb_bytes(&glb_u32, &GltfReadOptions::default(), frame0(), &mut b5).unwrap();
    let mut b6 = default_budget();
    let r_mat_gltf = read_gltf_json_bytes(&gltf_mat, &GltfReadOptions::default(), frame0(), &mut b6).unwrap();
    let mut b7 = default_budget();
    let r_mat_glb = read_glb_bytes(&glb_mat, &GltfReadOptions::default(), frame0(), &mut b7).unwrap();

    // Bit-identical D0 canonical digest across .gltf & .glb AND u16 & u32 indices!
    let d_gltf = r_gltf.canonical_digest();
    assert_eq!(d_gltf, r_glb.canonical_digest());
    assert_eq!(d_gltf, r_auto_glb.canonical_digest());
    assert_eq!(d_gltf, r_u32_gltf.canonical_digest());
    assert_eq!(d_gltf, r_u32_glb.canonical_digest());
    assert_eq!(r_mat_gltf.canonical_digest(), r_mat_glb.canonical_digest());
    // Pin deterministic D0 digest against silent drift.
    let mut b_rep = default_budget();
    let r_rep = read_glb_bytes(&glb_u16, &GltfReadOptions::default(), frame0(), &mut b_rep).unwrap();
    const GOLDEN_T1_D5B_04: &str = "sha256:99ab29e9ecd3eb6850552e9082d99361bb7551465dc6ba398f0bf3972d40f971";
    assert_eq!(d_gltf, r_rep.canonical_digest());
    assert_eq!(d_gltf.to_string(), GOLDEN_T1_D5B_04);

    let built = r_glb.mesh().unwrap();
    assert_eq!(built.source_precision, SourcePrecision::F32);
    assert_eq!(built.counts.vertices, 8);
    assert_eq!(built.counts.faces, 12);
    assert_eq!(built.counts.degenerate_faces, 0);
    assert_eq!(built.counts.non_manifold_edges, 0);
    assert_eq!(built.counts.unreferenced_vertices, 0);
    assert!(built.mesh.facts().closed);
    assert!(built.mesh.facts().oriented);
    assert_eq!(r_glb.unit.unit(), LengthUnit::M);
    assert_eq!(r_glb.unit.source(), UnitSource::Declared);
    assert_eq!(r_glb.generator.as_ref().unwrap().as_display().to_string(), "t1-d5b-04-synth");
    assert_eq!(r_glb.copyright.as_ref().unwrap().as_display().to_string(), "clean-room");

    // Verify exact rigid transform (+90 deg Z: (x, y, z) -> (-y + 0.25, x - 0.5, z + 1.0)) within f32 report.
    let prec = f32_rounding_report(&built.mesh);
    let expected: [[f64; 3]; 8] = [
        [0.25, -0.5, 1.0],
        [0.25, -0.4, 1.0],
        [0.15, -0.4, 1.0],
        [0.15, -0.5, 1.0],
        [0.25, -0.5, 1.1],
        [0.25, -0.4, 1.1],
        [0.15, -0.4, 1.1],
        [0.15, -0.5, 1.1],
    ];
    for (i, exp) in expected.iter().enumerate() {
        let got = built.mesh.vertex(i as u64).unwrap();
        let got_mat = r_mat_glb.mesh().unwrap().mesh.vertex(i as u64).unwrap();
        for axis in 0..3 {
            let err = (got[axis] - exp[axis]).abs();
            assert!(
                err <= 1e-6 && err <= prec.max_abs_m.max(1e-7),
                "v[{i}][{axis}]: got={} exp={}",
                got[axis],
                exp[axis]
            );
            assert!((got[axis] - got_mat[axis]).abs() < 1e-12, "TRS vs matrix mismatch");
        }
    }

    // Verify normals populated and unit-length within 1e-12 (<< fid-geo-types 1e-9).
    let [nx, ny, nz] = built.mesh.vertex_attrs().normal.as_ref().unwrap();
    assert_eq!(nx.len(), 8);
    for i in 0..8 {
        let norm = (nx[i] * nx[i] + ny[i] * ny[i] + nz[i] * nz[i]).sqrt();
        assert!((norm - 1.0).abs() < 1e-12);
    }

    // Exact triangle order preserved.
    assert_eq!(built.mesh.triangle(0), Some([0, 2, 1]));
    assert_eq!(built.mesh.triangle(11), Some([3, 4, 7]));
}

#[test]
fn writers_round_trip_glb_and_gltf_and_empty_mesh_and_atomic_failure() {
    // Build a mesh with normals, colours, and -0.0 coordinate.
    let mut b0 = default_budget();
    let pos = fid_io_reg::Position::byte(0);
    let mut mb = MeshBuilder::new(SourcePrecision::F64);
    let verts = [[-0.0, 0.0, 0.0], [0.123_456_789, 0.0, 0.0], [0.0, 0.25, 0.0]];
    let colours = [[255u8, 0, 128], [0, 200, 50], [10, 20, 240]];
    for (p, c) in verts.iter().zip(colours) {
        mb.push_vertex(*p, &mut b0, pos).unwrap();
        mb.attrs_mut().push_normal([0.0, 0.0, 1.0], &mut b0, pos).unwrap();
        mb.attrs_mut().push_colour(c, &mut b0, pos).unwrap();
    }
    mb.push_face_u64([0, 1, 2], &mut b0, pos).unwrap();
    let mesh = mb.build_mesh(frame0(), &mut b0, pos).unwrap().mesh;

    let (glb_bytes, glb_sum) = write_glb_bytes(&mesh, &GltfExportOptions::default()).unwrap();
    let (gltf_bytes, gltf_sum) = write_gltf_bytes(&mesh, &GltfExportOptions::default()).unwrap();
    assert_eq!(glb_sum.vertices, 3);
    assert_eq!(glb_sum.faces, 1);
    assert_eq!(glb_sum.precision, f32_rounding_report(&mesh));
    assert_eq!(gltf_sum.precision, glb_sum.precision);
    assert!(glb_sum.precision.max_abs_m > 0.0 && glb_sum.precision.max_abs_m < 1e-7);

    // Deterministic output across repeated writes.
    assert_eq!(write_glb_bytes(&mesh, &GltfExportOptions::default()).unwrap().0, glb_bytes);
    assert_eq!(write_gltf_bytes(&mesh, &GltfExportOptions::default()).unwrap().0, gltf_bytes);

    // FIX-3: Verify COLOR_0 bufferView obeys Khronos glTF 2.0 §3.6.2.4 4-byte element alignment
    // (`byteStride == 4`, `byteOffset % 4 == 0`, `byteLength == v_count * 4`, no spurious alpha).
    for json_slice in [gltf_bytes.as_slice(), {
        let jlen = u32::from_le_bytes(glb_bytes[12..16].try_into().unwrap()) as usize;
        &glb_bytes[20..20 + jlen]
    }] {
        let CValue::Obj(doc) = fid_canon::parse(json_slice).unwrap() else {
            panic!("expected root JSON object");
        };
        let CValue::Arr(meshes) = doc.get("meshes").unwrap() else { panic!() };
        let CValue::Obj(mesh0) = &meshes[0] else { panic!() };
        let CValue::Arr(prims) = mesh0.get("primitives").unwrap() else { panic!() };
        let CValue::Obj(prim0) = &prims[0] else { panic!() };
        let CValue::Obj(attrs) = prim0.get("attributes").unwrap() else { panic!() };
        let CValue::Num(col_acc_idx) = attrs.get("COLOR_0").unwrap() else { panic!() };
        let CValue::Arr(accessors) = doc.get("accessors").unwrap() else { panic!() };
        let CValue::Obj(col_acc) = &accessors[*col_acc_idx as usize] else { panic!() };
        assert_eq!(col_acc.get("componentType"), Some(&CValue::Num(5121.0)));
        assert_eq!(col_acc.get("type"), Some(&CValue::Str("VEC3".to_string())));
        assert_eq!(col_acc.get("normalized"), Some(&CValue::Bool(true)));
        let CValue::Num(col_bv_idx) = col_acc.get("bufferView").unwrap() else { panic!() };
        let CValue::Arr(bvs) = doc.get("bufferViews").unwrap() else { panic!() };
        let CValue::Obj(col_bv) = &bvs[*col_bv_idx as usize] else { panic!() };
        assert_eq!(col_bv.get("byteStride"), Some(&CValue::Num(4.0)));
        assert_eq!(col_bv.get("byteLength"), Some(&CValue::Num(12.0))); // 3 verts * 4 bytes
        let CValue::Num(col_off) = col_bv.get("byteOffset").unwrap() else { panic!() };
        assert_eq!((*col_off as u64) % 4, 0);
        assert_eq!(col_bv.get("target"), Some(&CValue::Num(34_962.0)));
    }

    // Read both back -> bit-identical decoded mesh & canonical digest!
    let mut b1 = default_budget();
    let r_glb = read_glb_bytes(&glb_bytes, &GltfReadOptions::default(), frame0(), &mut b1).unwrap();
    let mut b2 = default_budget();
    let r_gltf = read_gltf_json_bytes(&gltf_bytes, &GltfReadOptions::default(), frame0(), &mut b2).unwrap();
    assert_eq!(r_glb.canonical_digest(), r_gltf.canonical_digest());
    let bm = r_glb.mesh().unwrap();
    assert_eq!(bm.mesh.vertex_attrs().colour.as_ref().unwrap().as_slice(), &colours);
    assert!(!bm.custom_attrs.contains_key("alpha"), "VEC3 COLOR_0 must not invent alpha");
    // -0.0 normalized to +0.0 on written POSITION.
    assert_eq!(bm.mesh.vertex(0).unwrap()[0].to_bits(), 0.0f64.to_bits());
    // Rounding error bounded by PrecisionReport.
    for i in 0..3 {
        let a = mesh.vertex(i).unwrap();
        let b = bm.mesh.vertex(i).unwrap();
        for axis in 0..3 {
            assert!((a[axis] - b[axis]).abs() <= glb_sum.precision.max_abs_m + 1e-18);
        }
    }

    // Empty mesh produces valid empty glTF 2.0 / GLB scene (0 buffers/accessors).
    let empty_mesh = Mesh::new(frame0(), PointBuffer::default(), AttributeSet::default(), Vec::new()).unwrap();
    let (empty_glb, es_glb) = write_glb_bytes(&empty_mesh, &GltfExportOptions::default()).unwrap();
    let (empty_gltf, es_gltf) = write_gltf_bytes(&empty_mesh, &GltfExportOptions::default()).unwrap();
    assert_eq!((es_glb.vertices, es_glb.faces), (0, 0));
    assert_eq!((es_gltf.vertices, es_gltf.faces), (0, 0));
    assert!(!String::from_utf8_lossy(&empty_gltf).contains("\"buffers\""));
    let mut be1 = default_budget();
    let re1 = read_glb_bytes(&empty_glb, &GltfReadOptions::default(), frame0(), &mut be1).unwrap();
    let mut be2 = default_budget();
    let re2 = read_gltf_json_bytes(&empty_gltf, &GltfReadOptions::default(), frame0(), &mut be2).unwrap();
    assert_eq!(re1.canonical_digest(), re2.canonical_digest());
    assert_eq!(re1.built.counts().vertices, 0);

    // Atomic failure when f64 overflows f32 (1e305 -> Inf): 0 bytes written to sink!
    let huge =
        Mesh::from_points(frame0(), &[[1e305, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], &[[0, 1, 2]]).unwrap();
    let mut sink_glb = VecSink(Vec::new());
    let err1 = write_glb(&huge, &GltfExportOptions::default(), &mut sink_glb).unwrap_err();
    assert!(matches!(err1, IoError::Malformed { reason: "non_finite_coordinate", .. }));
    assert!(sink_glb.0.is_empty());
    let mut sink_gltf = VecSink(Vec::new());
    let err2 = write_gltf(&huge, &GltfExportOptions::default(), &mut sink_gltf).unwrap_err();
    assert!(matches!(err2, IoError::Malformed { reason: "non_finite_coordinate", .. }));
    assert!(sink_gltf.0.is_empty());
}

#[test]
fn modes_strip_fan_points_colors_negative_det_and_unit_resolution() {
    // 4 vertices forming a unit square: test TRIANGLE_STRIP (mode 5), TRIANGLE_FAN (mode 6), POINTS (mode 0),
    // RGBA COLOR_0 (u8 normalized), negative determinant winding flip, and data:application/gltf-buffer media type!
    let mut bin = Vec::new();
    let pts: [[f32; 3]; 4] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 1.0, 0.0]];
    for p in pts {
        for c in p {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    let norm_off = bin.len();
    for _ in 0..4 {
        for c in [0.0f32, 0.0, 1.0] {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    let col_off = bin.len();
    let rgba: [[u8; 4]; 4] = [[255, 0, 0, 200], [0, 255, 0, 210], [0, 0, 255, 220], [255, 255, 0, 230]];
    for c in rgba {
        bin.extend_from_slice(&c);
    }
    let idx_off = bin.len();
    for i in [0u8, 1, 2, 3] {
        bin.push(i);
    }
    let b64 = encode_b64(&bin);

    let make_doc = |mode: u32, scale: &str| {
        format!(
            r#"{{
              "asset":{{"version":"2.0"}},
              "extensionsUsed":["VENDOR_optional_ext"],
              "images":[{{"uri":"ignored_never_opened.png"}}],
              "scene":0,"scenes":[{{"nodes":[0]}}],
              "nodes":[{{"mesh":0,"scale":{scale}}}],
              "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"NORMAL":1,"COLOR_0":2,"TEXCOORD_0":0}},"indices":3,"mode":{mode}}}]}}],
              "accessors":[
                {{"bufferView":0,"componentType":5126,"count":4,"type":"VEC3"}},
                {{"bufferView":1,"componentType":5126,"count":4,"type":"VEC3"}},
                {{"bufferView":2,"componentType":5121,"count":4,"type":"VEC4","normalized":true}},
                {{"bufferView":3,"componentType":5121,"count":4,"type":"SCALAR"}}
              ],
              "bufferViews":[
                {{"buffer":0,"byteOffset":0,"byteLength":48}},
                {{"buffer":0,"byteOffset":{norm_off},"byteLength":48}},
                {{"buffer":0,"byteOffset":{col_off},"byteLength":16}},
                {{"buffer":0,"byteOffset":{idx_off},"byteLength":4}}
              ],
              "buffers":[{{"byteLength":{},"uri":"DATA:APPLICATION/GLTF-BUFFER;BASE64,{b64}"}}]
            }}"#,
            bin.len()
        )
    };

    // TRIANGLE_STRIP (mode 5) with alternating winding: [0,1,2], [1,3,2].
    let strip = make_doc(5, "[1,1,1]");
    let mut b = default_budget();
    let rs = read_gltf_json_bytes(strip.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b).unwrap();
    let sm = rs.mesh().unwrap();
    assert_eq!(sm.mesh.triangles().collect::<Vec<_>>(), vec![[0, 1, 2], [1, 3, 2]]);
    assert_eq!(sm.custom_attrs.get("alpha"), Some(&ScalarColumn::U8(vec![200, 210, 220, 230])));
    assert_eq!(rs.dropped_items.get("images").copied(), Some(1));
    assert_eq!(rs.dropped_items.get("texcoord").copied(), Some(1));
    assert_eq!(rs.extensions_used.len(), 1);

    // TRIANGLE_FAN (mode 6) with negative determinant scale [-1, 1, 1]: flips winding!
    let fan_neg = make_doc(6, "[-1,1,1]");
    let mut b2 = default_budget();
    let rf = read_gltf_json_bytes(fan_neg.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b2).unwrap();
    assert_eq!(rf.negative_determinant_transforms, 1);
    let fm = rf.mesh().unwrap();
    assert_eq!(fm.mesh.triangles().collect::<Vec<_>>(), vec![[0, 2, 1], [0, 3, 2]]);
    // Normal for scale [-1, 1, 1] on (0,0,1) stays +Z (0,0,1) matching the flipped winding.
    let [nx, ny, nz] = fm.mesh.vertex_attrs().normal.as_ref().unwrap();
    assert!((nx[0]).abs() < 1e-12 && (ny[0]).abs() < 1e-12 && (nz[0] - 1.0).abs() < 1e-12);

    // POINTS (mode 0) -> BuiltGeometry::PointSet.
    let pts_doc = make_doc(0, "[1,1,1]");
    let mut b3 = default_budget();
    let rp = read_gltf_json_bytes(pts_doc.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b3).unwrap();
    assert!(matches!(rp.built, BuiltGeometry::PointSet(_)));
    assert_eq!(rp.built.counts().vertices, 4);
    assert_eq!(rp.built.counts().faces, 0);

    // Unit resolution: conflict, override required, override Mm (single rounding).
    let mut bc = default_budget();
    let conflict = read_gltf_json_bytes(
        strip.as_bytes(),
        &GltfReadOptions { unit: Some(LengthUnit::Mm), override_unit: false },
        frame0(),
        &mut bc,
    )
    .unwrap_err();
    assert!(matches!(conflict, MeshBuildError::Io(IoError::UnitConflict)));

    let mut br = default_budget();
    let req =
        read_gltf_json_bytes(strip.as_bytes(), &GltfReadOptions { unit: None, override_unit: true }, frame0(), &mut br)
            .unwrap_err();
    assert!(matches!(req, MeshBuildError::Io(IoError::UnitRequired)));

    let mut bo = default_budget();
    let ov = read_gltf_json_bytes(
        strip.as_bytes(),
        &GltfReadOptions { unit: Some(LengthUnit::Mm), override_unit: true },
        frame0(),
        &mut bo,
    )
    .unwrap();
    assert_eq!(ov.unit.unit(), LengthUnit::Mm);
    assert_eq!(ov.unit.source(), UnitSource::Override);
    assert_eq!(ov.mesh().unwrap().mesh.vertex(1).unwrap()[0], to_metres(1.0, LengthUnit::Mm).unwrap());
}

#[test]
fn fid_io_reg_import_replay_and_export_conformance_glb_and_gltf() {
    let (gltf_bytes, glb_bytes) = make_t1_d5b_04_cube_pair(false, false);
    let mut reg = Registry::new();
    register_gltf_and_glb(&mut reg).unwrap();
    let tmp = TmpRoots::new("env_kit");
    fs::write(tmp.in_dir().join("cube.glb"), &glb_bytes).unwrap();
    fs::write(tmp.in_dir().join("cube.gltf"), &gltf_bytes).unwrap();
    let roots = tmp.roots();

    // Import & replay BOTH .glb and .gltf with NO --unit (Declared SI metres!).
    for (file, is_glb) in [("root://in/cube.glb", true), ("root://in/cube.gltf", false)] {
        let (mut tree, ns) = setup_project();
        let mut blobs = MemoryBlobs::default();
        let tree_before = tree.clone();

        if is_glb {
            let cmd = import_mesh_glb_command().unwrap();
            let env = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree, ns);
            let prepared = cmd.prepare(&env, &ImportParams::new(file), Some(&mut blobs as &mut dyn BlobSink)).unwrap();
            let recorded = prepared.events().to_vec();
            let out = prepared.commit(&mut tree).unwrap();
            assert_eq!(out.report.entity_counts().get(&TypeName::new("mesh.face").unwrap()).copied(), Some(12));
            assert_eq!(out.report.entity_counts().get(&TypeName::new("mesh.vertex").unwrap()).copied(), Some(8));
            let renv = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree_before, ns);
            assert_eq!(cmd.replay(&renv, &out.event, &recorded).unwrap(), ReplayOutcome::Identical);

            // UnitConflict when caller passes Mm without override_unit.
            let mut bad_p = ImportParams::new(file);
            bad_p.unit = Some(LengthUnit::Mm);
            let env2 = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree_before, ns);
            let err = cmd.prepare(&env2, &bad_p, None).unwrap_err();
            assert!(matches!(err, ImportError::Io(IoError::UnitConflict)), "got {err:?}");

            // Override succeeds with override_unit=true.
            let mut ov_p = ImportParams::new(file);
            ov_p.unit = Some(LengthUnit::Mm);
            ov_p.options = fid_canon::parse(b"{\"override_unit\":true}").unwrap();
            let env3 = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree_before, ns);
            let mut blobs3 = MemoryBlobs::default();
            let ov_out = cmd
                .prepare(&env3, &ov_p, Some(&mut blobs3 as &mut dyn BlobSink))
                .unwrap()
                .commit(&mut tree_before.clone())
                .unwrap();
            assert_eq!(ov_out.event.unit, Some(LengthUnit::Mm));
        } else {
            let cmd = import_mesh_gltf_command().unwrap();
            let env = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree, ns);
            let prepared = cmd.prepare(&env, &ImportParams::new(file), Some(&mut blobs as &mut dyn BlobSink)).unwrap();
            let recorded = prepared.events().to_vec();
            let out = prepared.commit(&mut tree).unwrap();
            assert_eq!(out.report.entity_counts().get(&TypeName::new("mesh.face").unwrap()).copied(), Some(12));
            let renv = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree_before, ns);
            assert_eq!(cmd.replay(&renv, &out.event, &recorded).unwrap(), ReplayOutcome::Identical);
            let el = tree.element(&out.event.entities[0]).unwrap();
            let digest = el.slots().get(&tree.active_stage()).unwrap().digest.unwrap();
            let mut bm = default_budget();
            let staged =
                decode_staged_mesh_payload(blobs.blobs.get(&digest).unwrap(), LengthUnit::M, frame0(), &mut bm)
                    .unwrap();
            assert_eq!(staged.triangle_count(), 12);
        }
    }

    // Exact byte-limit check: proves GlbReader and GltfReader NEVER double-charge input bytes!
    {
        let (tree_b, ns_b) = setup_project();
        let mut env_b = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree_b, ns_b);
        env_b.limits.bytes = Some(glb_bytes.len() as u64);
        import_mesh_glb_command().unwrap().prepare(&env_b, &ImportParams::new("root://in/cube.glb"), None).unwrap();

        let mut env_g = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree_b, ns_b);
        env_g.limits.bytes = Some(gltf_bytes.len() as u64);
        import_mesh_gltf_command().unwrap().prepare(&env_g, &ImportParams::new("root://in/cube.gltf"), None).unwrap();

        // Misnamed GLB in `.gltf` fails with FormatMismatch through import.mesh_gltf@1!
        fs::write(tmp.in_dir().join("misnamed.gltf"), &glb_bytes).unwrap();
        let env_m = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree_b, ns_b);
        let err_m = import_mesh_gltf_command()
            .unwrap()
            .prepare(&env_m, &ImportParams::new("root://in/misnamed.gltf"), None)
            .unwrap_err();
        assert!(matches!(err_m, ImportError::Io(IoError::FormatMismatch)), "got {err_m:?}");
    }

    // Export conformance kit for BOTH export.mesh_glb@1 and export.mesh_gltf@1 using a mesh
    // carrying both normals and vertex colours so every valid option variant alters output!
    let mut b_conf = default_budget();
    let pos0 = fid_io_reg::Position::byte(0);
    let mut mb_conf = MeshBuilder::new(SourcePrecision::F64);
    for (p, c) in [
        ([0.0, 0.0, 0.0], [255u8, 0, 0]),
        ([0.1, 0.0, 0.0], [0, 255, 0]),
        ([0.0, 0.1, 0.0], [0, 0, 255]),
        ([0.0, 0.0, 0.1], [255, 255, 0]),
    ] {
        mb_conf.push_vertex(p, &mut b_conf, pos0).unwrap();
        mb_conf.attrs_mut().push_normal([0.0, 0.0, 1.0], &mut b_conf, pos0).unwrap();
        mb_conf.attrs_mut().push_colour(c, &mut b_conf, pos0).unwrap();
    }
    for tri in [[0, 2, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3]] {
        mb_conf.push_face_u64(tri, &mut b_conf, pos0).unwrap();
    }
    let cube_mesh = mb_conf.build_mesh(frame0(), &mut b_conf, pos0).unwrap().mesh;

    let source = SourceRef::One("44444444-3333-5444-8555-666666666666".to_string());
    let default_opts = CValue::Obj(BTreeMap::new());
    let variants = vec![
        fid_canon::parse(b"{\"normals\":false}").unwrap(),
        fid_canon::parse(b"{\"colours\":false}").unwrap(),
        fid_canon::parse(b"{\"normals\":\"yes\"}").unwrap(),
        fid_canon::parse(b"{\"unknown\":1}").unwrap(),
    ];

    let glb_defs = glb_command_defs(&reg).unwrap();
    assert_eq!(format!("{}@{}", glb_defs[0].id, glb_defs[0].major), "import.mesh_glb@1");
    assert_eq!(format!("{}@{}", glb_defs[1].id, glb_defs[1].major), "export.mesh_glb@1");
    let (exp_glb, _) = write_glb_bytes(&cube_mesh, &GltfExportOptions::default()).unwrap();
    let sha_glb = Digest::from_bytes(Sha256::digest(&exp_glb).into());
    let fx_glb = export_conformance::Fixture {
        registry: &reg,
        roots: &roots,
        root_id: "out",
        root_dir: &tmp.out_dir(),
        format: &glb_format_id().unwrap(),
        file_name: "cube.glb",
        source: &source,
        options: &default_opts,
        expected_sha256: &sha_glb,
        option_variants: &variants,
        fail_after: 64,
    };
    export_conformance::check(&export_mesh_glb_command().unwrap(), &glb_defs[1], &cube_mesh, &fx_glb).unwrap();

    let gltf_defs = gltf_command_defs(&reg).unwrap();
    assert_eq!(format!("{}@{}", gltf_defs[0].id, gltf_defs[0].major), "import.mesh_gltf@1");
    assert_eq!(format!("{}@{}", gltf_defs[1].id, gltf_defs[1].major), "export.mesh_gltf@1");
    let (exp_gltf, _) = write_gltf_bytes(&cube_mesh, &GltfExportOptions::default()).unwrap();
    let sha_gltf = Digest::from_bytes(Sha256::digest(&exp_gltf).into());
    let fx_gltf = export_conformance::Fixture {
        registry: &reg,
        roots: &roots,
        root_id: "out",
        root_dir: &tmp.out_dir(),
        format: &gltf_format_id().unwrap(),
        file_name: "cube.gltf",
        source: &source,
        options: &default_opts,
        expected_sha256: &sha_gltf,
        option_variants: &variants,
        fail_after: 64,
    };
    export_conformance::check(&export_mesh_gltf_command().unwrap(), &gltf_defs[1], &cube_mesh, &fx_gltf).unwrap();

    // Export via ExportEnv and verify written file round-trips cleanly AND reports
    // single-precision f32 coordinate rounding loss (`REQ-IO.MESH-009`, FIX-6a).
    let exp_env = ExportEnv::new(&reg, &roots, Principal::Agent);
    let ep_glb = ExportParams::new(source.clone(), None, "root://out/placed.glb");
    let glb_out = export_mesh_glb_command().unwrap().prepare(&exp_env, &ep_glb, &cube_mesh).unwrap().place().unwrap();
    let placed = fs::read(tmp.out_dir().join("placed.glb")).unwrap();
    assert_eq!(placed, exp_glb);
    assert!(glb_out.report.lossy().contains(&TypeName::new("f64_precision").unwrap()));
    assert!(
        glb_out.report.warnings().iter().any(|w| {
            w.code == Code::new("f32_rounding").unwrap()
                && w.detail.text().as_display().to_string().starts_with("max_abs_m=")
        }),
        "expected f32_rounding warning on GLB export, got {:?}",
        glb_out.report.warnings()
    );

    let ep_gltf = ExportParams::new(source, None, "root://out/placed.gltf");
    let gltf_out =
        export_mesh_gltf_command().unwrap().prepare(&exp_env, &ep_gltf, &cube_mesh).unwrap().place().unwrap();
    let placed_gltf = fs::read(tmp.out_dir().join("placed.gltf")).unwrap();
    assert_eq!(placed_gltf, exp_gltf);
    assert!(gltf_out.report.lossy().contains(&TypeName::new("f64_precision").unwrap()));
    assert!(
        gltf_out.report.warnings().iter().any(|w| {
            w.code == Code::new("f32_rounding").unwrap()
                && w.detail.text().as_display().to_string().starts_with("max_abs_m=")
        }),
        "expected f32_rounding warning on glTF export, got {:?}",
        gltf_out.report.warnings()
    );
}

// ------------------------------------------------------------------ Hostile Matrix (T2-D5B-04 + Explorer 3 §5)

#[test]
fn t2_d5b_04_hostile_glb_container_matrix() {
    let valid_json = br#"{"asset":{"version":"2.0"}}"#;

    // 1. < 12 bytes -> TruncatedFile.
    let mut b = default_budget();
    assert!(matches!(
        read_glb_bytes(b"glTF\x02\x00", &GltfReadOptions::default(), frame0(), &mut b),
        Err(MeshBuildError::Io(IoError::TruncatedFile { .. }))
    ));

    // 2. Bad magic.
    let mut b = default_budget();
    assert!(matches!(
        read_glb_bytes(
            b"NOPE\x02\x00\x00\x00\x14\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00",
            &GltfReadOptions::default(),
            frame0(),
            &mut b
        ),
        Err(MeshBuildError::Io(IoError::Malformed { reason: "invalid_glb_magic", .. }))
    ));

    // 3. Unsupported versions 1 and 3.
    for ver in [1u32, 3u32] {
        let mut glb = build_glb(valid_json, None);
        glb[4..8].copy_from_slice(&ver.to_le_bytes());
        let mut b = default_budget();
        assert!(matches!(
            read_glb_bytes(&glb, &GltfReadOptions::default(), frame0(), &mut b),
            Err(MeshBuildError::Io(IoError::Malformed { reason: "unsupported_glb_version", .. }))
        ));
    }

    // 4. Unaligned total_length & total_length < 20.
    for bad_len in [16u32, 22u32] {
        let mut glb = vec![0u8; 24];
        glb[0..4].copy_from_slice(b"glTF");
        glb[4..8].copy_from_slice(&2u32.to_le_bytes());
        glb[8..12].copy_from_slice(&bad_len.to_le_bytes());
        let mut b = default_budget();
        assert!(matches!(
            read_glb_bytes(&glb, &GltfReadOptions::default(), frame0(), &mut b),
            Err(MeshBuildError::Io(IoError::Malformed { reason: "invalid_glb_length", .. }))
        ));
    }

    // 5. Truncated chunk / total_length > len -> TruncatedFile.
    let mut trunc = build_glb(valid_json, None);
    trunc.truncate(trunc.len() - 4);
    let mut b = default_budget();
    assert!(matches!(
        read_glb_bytes(&trunc, &GltfReadOptions::default(), frame0(), &mut b),
        Err(MeshBuildError::Io(IoError::TruncatedFile { .. }))
    ));

    // 6. Trailing smuggled bytes -> glb_trailing_bytes.
    let mut trailing = build_glb(valid_json, None);
    trailing.extend_from_slice(b"JUNK");
    let mut b = default_budget();
    assert!(matches!(
        read_glb_bytes(&trailing, &GltfReadOptions::default(), frame0(), &mut b),
        Err(MeshBuildError::Io(IoError::Malformed { reason: "glb_trailing_bytes", .. }))
    ));

    // 7. Chunk length overflow 0xFFFF_FFFC -> exact glb_chunk_overflow across 32/64-bit targets (FIX-8).
    let mut ovf = build_glb(valid_json, None);
    ovf[12..16].copy_from_slice(&0xFFFF_FFFCu32.to_le_bytes());
    let mut b = default_budget();
    assert!(matches!(
        read_glb_bytes(&ovf, &GltfReadOptions::default(), frame0(), &mut b),
        Err(MeshBuildError::Io(IoError::Malformed { reason: "glb_chunk_overflow", .. }))
    ));

    // 8. Chunk 0 is BIN instead of JSON -> glb_first_chunk_not_json.
    let mut first_bin = build_glb(valid_json, None);
    first_bin[16..20].copy_from_slice(&0x004E_4942u32.to_le_bytes());
    let mut b = default_budget();
    assert!(matches!(
        read_glb_bytes(&first_bin, &GltfReadOptions::default(), frame0(), &mut b),
        Err(MeshBuildError::Io(IoError::Malformed { reason: "glb_first_chunk_not_json", .. }))
    ));

    // 9. Duplicate JSON chunk & duplicate BIN chunk.
    let mut dup_json = build_glb(valid_json, None);
    dup_json.extend_from_slice(&4u32.to_le_bytes());
    dup_json.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
    dup_json.extend_from_slice(b"{}  ");
    let l = dup_json.len() as u32;
    dup_json[8..12].copy_from_slice(&l.to_le_bytes());
    let mut b = default_budget();
    assert!(matches!(
        read_glb_bytes(&dup_json, &GltfReadOptions::default(), frame0(), &mut b),
        Err(MeshBuildError::Io(IoError::Malformed { reason: "glb_duplicate_json_chunk", .. }))
    ));

    let mut dup_bin = build_glb(valid_json, Some(b"1234"));
    dup_bin.extend_from_slice(&4u32.to_le_bytes());
    dup_bin.extend_from_slice(&0x004E_4942u32.to_le_bytes());
    dup_bin.extend_from_slice(b"5678");
    let l2 = dup_bin.len() as u32;
    dup_bin[8..12].copy_from_slice(&l2.to_le_bytes());
    let mut b = default_budget();
    assert!(matches!(
        read_glb_bytes(&dup_bin, &GltfReadOptions::default(), frame0(), &mut b),
        Err(MeshBuildError::Io(IoError::Malformed { reason: "glb_duplicate_bin_chunk", .. }))
    ));

    // 10. Valid unknown chunk skipped + unknown chunk flood blocked (> 64 chunks).
    let mut with_unk = build_glb(valid_json, None);
    with_unk.extend_from_slice(&4u32.to_le_bytes());
    with_unk.extend_from_slice(&0x5858_5858u32.to_le_bytes());
    with_unk.extend_from_slice(b"TEST");
    let lu = with_unk.len() as u32;
    with_unk[8..12].copy_from_slice(&lu.to_le_bytes());
    let mut b = default_budget();
    let res = read_glb_bytes(&with_unk, &GltfReadOptions::default(), frame0(), &mut b).unwrap();
    assert_eq!(res.unknown_glb_chunks, 1);

    let mut flood = build_glb(valid_json, None);
    for _ in 0..70 {
        flood.extend_from_slice(&0u32.to_le_bytes());
        flood.extend_from_slice(&0x5858_5858u32.to_le_bytes());
    }
    let lf = flood.len() as u32;
    flood[8..12].copy_from_slice(&lf.to_le_bytes());
    let mut b = default_budget();
    assert!(matches!(
        read_glb_bytes(&flood, &GltfReadOptions::default(), frame0(), &mut b),
        Err(MeshBuildError::Io(IoError::Malformed { reason: "glb_too_many_chunks", .. }))
    ));

    // 11. NUL-padded JSON chunk rejected.
    let mut nul_json = build_glb(br#"{"asset":{"version":"2.0"}}"#, None);
    *nul_json.last_mut().unwrap() = 0u8;
    let mut b = default_budget();
    assert!(matches!(
        read_glb_bytes(&nul_json, &GltfReadOptions::default(), frame0(), &mut b),
        Err(MeshBuildError::Io(IoError::Malformed { reason: "invalid_gltf_json", .. }))
    ));

    // 12. Short BIN & dirty (non-zero) BIN padding & missing BIN chunk.
    let buf_json = br#"{"asset":{"version":"2.0"},"buffers":[{"byteLength":5}]}"#;
    let short_bin = build_glb(buf_json, Some(b"1234"));
    let mut b = default_budget();
    assert!(matches!(
        read_glb_bytes(&short_bin, &GltfReadOptions::default(), frame0(), &mut b),
        Err(MeshBuildError::Io(IoError::TruncatedFile { .. }))
    ));

    let mut dirty_bin = build_glb(buf_json, Some(b"12345"));
    *dirty_bin.last_mut().unwrap() = 0xAA;
    let mut b = default_budget();
    assert!(matches!(
        read_glb_bytes(&dirty_bin, &GltfReadOptions::default(), frame0(), &mut b),
        Err(MeshBuildError::Io(IoError::Malformed { reason: "glb_invalid_bin_padding", .. }))
    ));

    let no_bin = build_glb(buf_json, None);
    let mut b = default_budget();
    assert!(matches!(
        read_glb_bytes(&no_bin, &GltfReadOptions::default(), frame0(), &mut b),
        Err(MeshBuildError::Io(IoError::Malformed { reason: "glb_missing_bin_chunk", .. }))
    ));
}

#[test]
fn t2_d5b_04_hostile_json_uris_base64_and_schema_matrix() {
    // 1. 200-deep JSON nesting bomb -> exact LimitKind::Depth before fid_canon allocates!
    let mut deep = String::new();
    for _ in 0..200 {
        deep.push('[');
    }
    for _ in 0..200 {
        deep.push(']');
    }
    let mut b = default_budget();
    assert!(matches!(
        read_gltf_json_bytes(deep.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b),
        Err(MeshBuildError::Io(IoError::LimitExceeded { limit: LimitKind::Depth, .. }))
    ));

    // 2. [0,0,...] alloc/elements bomb under tight budget.
    let mut arr = String::from("[0");
    for _ in 0..5_000 {
        arr.push_str(",0");
    }
    arr.push(']');
    let mut b = tight_budget(None, Some(500), None, None);
    assert!(matches!(
        read_gltf_json_bytes(arr.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b),
        Err(MeshBuildError::Io(IoError::LimitExceeded { limit: LimitKind::Elements, .. }))
    ));

    // 3. Duplicate JSON key: fails closed AND NEVER echoes secret key text (C6)!
    let dup = br#"{"asset":{"version":"2.0"},"SECRET_CANARY_KEY_99":1,"SECRET_CANARY_KEY_99":2}"#;
    let mut b = default_budget();
    let err = read_gltf_json_bytes(dup, &GltfReadOptions::default(), frame0(), &mut b).unwrap_err();
    assert!(matches!(err, MeshBuildError::Io(IoError::Malformed { reason: "duplicate_json_key", .. })));
    assert!(!err.to_string().contains("SECRET_CANARY_KEY_99"));

    // 4. NaN / 1e309 / UTF-8 BOM.
    for bad in [
        br#"{"asset":{"version":"2.0"},"x":1e309}"#.as_slice(),
        br#"{"asset":{"version":"2.0"},"x":NaN}"#.as_slice(),
        b"\xEF\xBB\xBF{\"asset\":{\"version\":\"2.0\"}}".as_slice(),
    ] {
        let mut b = default_budget();
        assert!(matches!(
            read_gltf_json_bytes(bad, &GltfReadOptions::default(), frame0(), &mut b),
            Err(MeshBuildError::Io(IoError::Malformed { .. }))
        ));
    }

    // 5. External URIs strictly forbidden (0 FS/network access!).
    for uri in [
        "http://example.com/a.bin",
        "https://example.com/a.bin",
        "file:///etc/passwd",
        "foo.bin",
        "../etc/passwd",
        "/etc/passwd",
        "",
    ] {
        let doc = format!(r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":4,"uri":"{uri}"}}]}}"#);
        let mut b = default_budget();
        let err = read_gltf_json_bytes(doc.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b).unwrap_err();
        assert!(
            matches!(err, MeshBuildError::Io(IoError::Malformed { reason: "external_uri_forbidden", .. })),
            "uri={uri:?} got {err:?}"
        );
    }

    // 6. Bad data: URIs, huge byteLength lie (0 OOM!), non-canonical base64 pad bits.
    for bad_uri in ["data:text/plain;base64,AAAA", "data:;base64,AAAA", "data:application/octet-stream,raw"] {
        let doc = format!(r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":3,"uri":"{bad_uri}"}}]}}"#);
        let mut b = default_budget();
        assert!(matches!(
            read_gltf_json_bytes(doc.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b),
            Err(MeshBuildError::Io(IoError::Malformed { reason: "invalid_data_uri", .. }))
        ));
    }
    // Huge byteLength (4 GiB) with 4-byte base64 payload -> immediate reject with tiny alloc!
    let huge_lie = br#"{"asset":{"version":"2.0"},"buffers":[{"byteLength":4000000000,"uri":"data:application/octet-stream;base64,AAAA"}]}"#;
    let mut b = tight_budget(None, None, None, Some(64 * 1024));
    assert!(matches!(
        read_gltf_json_bytes(huge_lie, &GltfReadOptions::default(), frame0(), &mut b),
        Err(MeshBuildError::Io(IoError::Malformed { reason: "buffer_length_mismatch", .. }))
    ));
    // Non-canonical trailing pad bits (RFC 4648 §3.5: "AB==" has low 4 bits of 'B'=1 non-zero; "AAB=" has low 2 bits of 'B'=1 non-zero).
    for (blen, b64) in [(1, "AB=="), (2, "AAB=")] {
        let doc = format!(
            r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":{blen},"uri":"data:application/octet-stream;base64,{b64}"}}]}}"#
        );
        let mut b = default_budget();
        assert!(matches!(
            read_gltf_json_bytes(doc.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b),
            Err(MeshBuildError::Io(IoError::Malformed { reason: "invalid_base64", .. }))
        ));
    }

    // 7. extensionsRequired, sparse accessor, normalized POSITION, non-triangle mode LINES, version 1.0.
    let bin = minimal_cube_bin();
    let b64 = encode_b64(&bin);
    let schema_cases: [(&str, &str); 6] = [
        (r#"{"asset":{"version":"1.0"}}"#, "unsupported_gltf_version"),
        (r#"{"asset":{"version":"2.0","minVersion":"2.1"}}"#, "unsupported_gltf_version"),
        (
            r#"{"asset":{"version":"2.0"},"extensionsRequired":["KHR_draco_mesh_compression"]}"#,
            "unsupported_required_extension",
        ),
        (
            &format!(
                r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":{},"uri":"data:application/octet-stream;base64,{b64}"}}],"bufferViews":[{{"buffer":0,"byteLength":36}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","sparse":{{"count":1}}}}]}}"#,
                bin.len()
            ),
            "unsupported_sparse_accessor",
        ),
        (
            &format!(
                r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":{},"uri":"data:application/octet-stream;base64,{b64}"}}],"bufferViews":[{{"buffer":0,"byteLength":36}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","normalized":true}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}]}}"#,
                bin.len()
            ),
            "invalid_position_accessor",
        ),
        (
            &format!(
                r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":{},"uri":"data:application/octet-stream;base64,{b64}"}}],"bufferViews":[{{"buffer":0,"byteLength":36}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"mode":1}}]}}]}}"#,
                bin.len()
            ),
            "unsupported_primitive_mode",
        ),
    ];
    for (doc, expected_reason) in schema_cases {
        let mut b = default_budget();
        let err = read_gltf_json_bytes(doc.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b).unwrap_err();
        assert!(
            matches!(err, MeshBuildError::Io(IoError::Malformed { reason, .. }) if reason == expected_reason),
            "expected {expected_reason}, got {err:?}"
        );
    }
}

#[test]
fn t2_d5b_04_hostile_geometry_accessors_dag_bomb_cycles_and_bad_indices() {
    let bin = minimal_cube_bin();

    // 1. Accessor overrun & byteStride < 12.
    let overrun = format!(
        r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":{}}}],"bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":36}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":4,"type":"VEC3"}}]}}"#,
        bin.len()
    );
    let mut b = default_budget();
    assert!(matches!(
        read_glb_bytes(&build_glb(overrun.as_bytes(), Some(&bin)), &GltfReadOptions::default(), frame0(), &mut b),
        Err(MeshBuildError::Io(IoError::Malformed { reason: "accessor_out_of_bounds", .. }))
    ));

    let bad_stride = format!(
        r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":{}}}],"bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":36,"byteStride":8}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}}]}}"#,
        bin.len()
    );
    let mut b = default_budget();
    assert!(matches!(
        read_glb_bytes(&build_glb(bad_stride.as_bytes(), Some(&bin)), &GltfReadOptions::default(), frame0(), &mut b),
        Err(MeshBuildError::Io(IoError::Malformed { reason: "invalid_byte_stride", .. }))
    ));

    // 2. Primitive restart sentinel 0xFFFF -> primitive_restart_index.
    let mut restart_bin = bin.clone();
    restart_bin[36..38].copy_from_slice(&u16::MAX.to_le_bytes());
    let tri_json = format!(
        r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":{}}}],"bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":36}},{{"buffer":0,"byteOffset":36,"byteLength":6}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}},{{"bufferView":1,"componentType":5123,"count":3,"type":"SCALAR"}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"indices":1}}]}}]}}"#,
        restart_bin.len()
    );
    let mut b = default_budget();
    assert!(matches!(
        read_glb_bytes(
            &build_glb(tri_json.as_bytes(), Some(&restart_bin)),
            &GltfReadOptions::default(),
            frame0(),
            &mut b
        ),
        Err(MeshBuildError::Io(IoError::Malformed { reason: "primitive_restart_index", .. }))
    ));

    // 3. Out-of-range face index 999 -> exact MeshBuildError::MalformedFace { face: 0, vertex_index: 999, vertex_count: 3 }!
    let mut oob_bin = bin.clone();
    oob_bin[40..42].copy_from_slice(&999u16.to_le_bytes());
    let mut b = default_budget();
    assert_eq!(
        read_glb_bytes(&build_glb(tri_json.as_bytes(), Some(&oob_bin)), &GltfReadOptions::default(), frame0(), &mut b),
        Err(MeshBuildError::MalformedFace { face: 0, vertex_index: 999, vertex_count: 3 })
    );

    // 4. NaN vertex -> exact MeshBuildError::NonFiniteVertex { vertex: 1 }!
    let mut nan_bin = bin.clone();
    nan_bin[12..16].copy_from_slice(&f32::NAN.to_le_bytes());
    let mut b = default_budget();
    assert_eq!(
        read_glb_bytes(&build_glb(tri_json.as_bytes(), Some(&nan_bin)), &GltfReadOptions::default(), frame0(), &mut b),
        Err(MeshBuildError::NonFiniteVertex { vertex: 1 })
    );

    // 5. Node cycle (0 -> 1 -> 0) -> node_graph_cycle.
    let cycle = r#"{"asset":{"version":"2.0"},"nodes":[{"children":[1]},{"children":[0]}]}"#;
    let mut b = default_budget();
    assert!(matches!(
        read_gltf_json_bytes(cycle.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b),
        Err(MeshBuildError::Io(IoError::Malformed { reason: "node_graph_cycle", .. }))
    ));

    // 6. 30-level DAG exponential bomb (0->[1,1], 1->[2,2], ..., 29->[30,30] = 2^30 instances!) -> instant O(V+E) rejection!
    let mut dag_nodes = Vec::new();
    for i in 0..30 {
        dag_nodes.push(format!(r#"{{"children":[{},{}]}}"#, i + 1, i + 1));
    }
    dag_nodes.push("{}".to_string());
    let dag = format!(
        r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],"nodes":[{}]}}"#,
        dag_nodes.join(",")
    );
    let mut b = default_budget();
    assert!(matches!(
        read_gltf_json_bytes(dag.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b),
        Err(MeshBuildError::Io(IoError::Malformed { reason: "node_graph_cycle", .. }))
    ));

    // 7. Deep linear node chain (70 nodes > default depth 64) -> LimitExceeded(Depth) without stack overflow!
    let mut chain_nodes = Vec::new();
    for i in 0..69 {
        chain_nodes.push(format!(r#"{{"children":[{}]}}"#, i + 1));
    }
    chain_nodes.push("{}".to_string());
    let chain = format!(
        r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],"nodes":[{}]}}"#,
        chain_nodes.join(",")
    );
    let mut b = default_budget();
    assert!(matches!(
        read_gltf_json_bytes(chain.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b),
        Err(MeshBuildError::Io(IoError::LimitExceeded { limit: LimitKind::Depth, .. }))
    ));

    // 8. Morph targets, node skin, simultaneous matrix+TRS, non-affine matrix, zero-norm quat, mixed modes, 0xFF & 0xFFFF_FFFF restart.
    let bin_u32 = {
        let mut v = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for c in p {
                v.extend_from_slice(&c.to_le_bytes());
            }
        }
        v.extend_from_slice(&0u32.to_le_bytes());
        v.extend_from_slice(&1u32.to_le_bytes());
        v.extend_from_slice(&u32::MAX.to_le_bytes());
        v
    };
    let u32_restart_json = format!(
        r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":{}}}],"bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":36}},{{"buffer":0,"byteOffset":36,"byteLength":12}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}},{{"bufferView":1,"componentType":5125,"count":3,"type":"SCALAR"}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"indices":1}}]}}]}}"#,
        bin_u32.len()
    );
    let mut b = default_budget();
    assert!(matches!(
        read_glb_bytes(
            &build_glb(u32_restart_json.as_bytes(), Some(&bin_u32)),
            &GltfReadOptions::default(),
            frame0(),
            &mut b
        ),
        Err(MeshBuildError::Io(IoError::Malformed { reason: "primitive_restart_index", .. }))
    ));

    let extra_cases: [(&str, &str); 6] = [
        (r#"{"asset":{"version":"2.0"},"nodes":[{"skin":0}]}"#, "unsupported_skin"),
        (
            r#"{"asset":{"version":"2.0"},"nodes":[{"matrix":[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1],"translation":[1,0,0]}]}"#,
            "node_matrix_and_trs",
        ),
        (
            r#"{"asset":{"version":"2.0"},"nodes":[{"matrix":[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,2]}]}"#,
            "non_affine_node_matrix",
        ),
        (r#"{"asset":{"version":"2.0"},"nodes":[{"rotation":[0,0,0,0]}]}"#, "invalid_node_rotation"),
        (
            &format!(
                r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":{},"uri":"data:application/octet-stream;base64,{}"}}],"bufferViews":[{{"buffer":0,"byteLength":36}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"targets":[{{"POSITION":0}}]}}]}}]}}"#,
                bin.len(),
                encode_b64(&bin)
            ),
            "unsupported_morph_targets",
        ),
        (
            &format!(
                r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":{},"uri":"data:application/octet-stream;base64,{}"}}],"bufferViews":[{{"buffer":0,"byteLength":36}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"mode":0}},{{"attributes":{{"POSITION":0}},"mode":4}}]}}]}}"#,
                bin.len(),
                encode_b64(&bin)
            ),
            "mixed_primitive_modes",
        ),
    ];
    for (doc, expected) in extra_cases {
        let mut b = default_budget();
        let err = read_gltf_json_bytes(doc.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b).unwrap_err();
        assert!(
            matches!(err, MeshBuildError::Io(IoError::Malformed { reason, .. }) if reason == expected),
            "expected {expected}, got {err:?}"
        );
    }
}

#[test]
fn interleaved_stride_u16_color_parent_child_hierarchy_and_u32_writer_threshold() {
    // Interleaved POSITION (off 0) + NORMAL (off 12) + COLOR_0 u16 VEC3 (off 24, stride 32)
    // with parent translation [1, 0, 0] -> child translation [0, 2, 0] => world [1, 2, 0].
    let mut bin = Vec::new();
    let verts: [([f32; 3], [f32; 3], [u16; 3]); 3] = [
        ([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [65535, 0, 32768]),
        ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0, 65535, 0]),
        ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0, 0, 65535]),
    ];
    for (p, n, c) in verts {
        for v in p {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        for v in n {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        for v in c {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        bin.extend_from_slice(&[0u8; 2]); // pad to stride 32
    }
    let doc = format!(
        r#"{{
          "asset":{{"version":"2.0"}},
          "scene":0,"scenes":[{{"nodes":[0]}}],
          "nodes":[{{"translation":[1,0,0],"children":[1]}},{{"translation":[0,2,0],"mesh":0}}],
          "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"NORMAL":1,"COLOR_0":2}}}}]}}],
          "accessors":[
            {{"bufferView":0,"byteOffset":0,"componentType":5126,"count":3,"type":"VEC3"}},
            {{"bufferView":0,"byteOffset":12,"componentType":5126,"count":3,"type":"VEC3"}},
            {{"bufferView":0,"byteOffset":24,"componentType":5123,"count":3,"type":"VEC3","normalized":true}}
          ],
          "bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":{},"byteStride":32}}],
          "buffers":[{{"byteLength":{}}}]
        }}"#,
        bin.len(),
        bin.len()
    );
    let glb = build_glb(doc.as_bytes(), Some(&bin));
    let mut b = default_budget();
    let res = read_glb_bytes(&glb, &GltfReadOptions::default(), frame0(), &mut b).unwrap();
    let bm = res.mesh().unwrap();
    assert_eq!(bm.mesh.vertex(0), Some([1.0, 2.0, 0.0]));
    assert_eq!(bm.mesh.vertex(1), Some([2.0, 2.0, 0.0]));
    assert_eq!(bm.mesh.vertex(2), Some([1.0, 3.0, 0.0]));
    assert_eq!(bm.mesh.vertex_attrs().colour.as_ref().unwrap().as_slice(), &[[255, 0, 128], [0, 255, 0], [0, 0, 255]]);

    // Writer selects u32 indices (componentType 5125) when vertex_count > 65_535 (65_536 verts).
    let mut x = Vec::with_capacity(65_536);
    let mut y = Vec::with_capacity(65_536);
    let mut z = Vec::with_capacity(65_536);
    for i in 0..65_536u32 {
        x.push(f64::from(i) * 1e-4);
        y.push(if i % 2 == 0 { 0.0 } else { 1.0 });
        z.push(0.0);
    }
    let big_mesh =
        Mesh::new(frame0(), PointBuffer::new(x, y, z), AttributeSet::default(), vec![[0, 1, 65_535]]).unwrap();
    let (big_gltf, sum) = write_gltf_bytes(&big_mesh, &GltfExportOptions::default()).unwrap();
    assert_eq!((sum.vertices, sum.faces), (65_536, 1));
    assert!(std::str::from_utf8(&big_gltf).unwrap().contains("\"componentType\":5125"));
    let mut br = default_budget();
    let back = read_gltf_json_bytes(&big_gltf, &GltfReadOptions::default(), frame0(), &mut br).unwrap();
    assert_eq!(back.mesh().unwrap().mesh.triangle(0), Some([0, 1, 65_535]));
}

// ------------------------------------------------------------------ Wave 2 Regression Tests (FIX-1, 2, 4, 5, 6, 8)

#[test]
fn fix1_unclosed_json_string_and_unbalanced_braces_blocked_in_prescan() {
    // (a) 1 MiB unclosed string in .gltf AND .glb under 4,096 B alloc budget -> LimitExceeded(Alloc)
    // before fid_canon is ever invoked!
    let mut bomb = br#"{"a":""#.to_vec();
    bomb.resize(1024 * 1024 + 6, b'A');

    let mut b_gltf = tight_budget(Some(4 * 1024 * 1024), None, None, Some(4096));
    let err_gltf = read_gltf_json_bytes(&bomb, &GltfReadOptions::default(), frame0(), &mut b_gltf).unwrap_err();
    assert!(
        matches!(err_gltf, MeshBuildError::Io(IoError::LimitExceeded { limit: LimitKind::Alloc, .. })),
        "expected LimitExceeded(Alloc) on unclosed .gltf string, got {err_gltf:?}"
    );
    assert!(b_gltf.alloc_used() <= 4096);

    let glb_bomb = build_glb(&bomb, None);
    let mut b_glb = tight_budget(Some(4 * 1024 * 1024), None, None, Some(4096));
    let err_glb = read_glb_bytes(&glb_bomb, &GltfReadOptions::default(), frame0(), &mut b_glb).unwrap_err();
    assert!(
        matches!(err_glb, MeshBuildError::Io(IoError::LimitExceeded { limit: LimitKind::Alloc, .. })),
        "expected LimitExceeded(Alloc) on unclosed .glb string, got {err_glb:?}"
    );
    assert!(b_glb.alloc_used() <= 4096);

    // Under generous budget, unclosed string fails closed in prescan at EOF with invalid_gltf_json.
    let mut b_gen = default_budget();
    let err_gen = read_gltf_json_bytes(&bomb, &GltfReadOptions::default(), frame0(), &mut b_gen).unwrap_err();
    assert!(
        matches!(err_gen, MeshBuildError::Io(IoError::Malformed { reason: "invalid_gltf_json", .. })),
        "expected invalid_gltf_json on unclosed string under generous budget, got {err_gen:?}"
    );

    // (b) Unbalanced `{` under generous budget -> Malformed { reason: "invalid_gltf_json" }.
    let mut b_unbal = default_budget();
    let err_unbal =
        read_gltf_json_bytes(br#"{"asset":{"version":"2.0"}"#, &GltfReadOptions::default(), frame0(), &mut b_unbal)
            .unwrap_err();
    assert!(
        matches!(err_unbal, MeshBuildError::Io(IoError::Malformed { reason: "invalid_gltf_json", .. })),
        "expected invalid_gltf_json on unbalanced brace, got {err_unbal:?}"
    );
}

#[test]
fn fix2_scene_amplification_is_linear_and_dfs_stack_is_depth_bounded() {
    // 20,000 empty nodes x 10,000 empty scenes: strictly O(V + S), linear alloc (< 20 MiB vs 209 MiB!).
    let mut doc = String::with_capacity(220_000);
    doc.push_str(r#"{"asset":{"version":"2.0"},"nodes":["#);
    for i in 0..20_000 {
        if i > 0 {
            doc.push(',');
        }
        doc.push_str("{}");
    }
    doc.push_str(r#"],"scenes":["#);
    for i in 0..10_000 {
        if i > 0 {
            doc.push(',');
        }
        doc.push_str(r#"{"nodes":[]}"#);
    }
    doc.push_str("]}");

    let mut b = default_budget();
    let res = read_gltf_json_bytes(doc.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b).unwrap();
    assert_eq!(res.built.counts().vertices, 0);
    assert!(
        b.alloc_used() < 20 * 1024 * 1024,
        "expected linear alloc < 20 MiB for 20k nodes x 10k scenes, got {} bytes",
        b.alloc_used()
    );

    // Generation-stamped seen_scene reuse across multiple non-empty scenes:
    // valid across scenes, duplicate root in a later scene still caught as node_graph_cycle!
    let multi_ok = r#"{"asset":{"version":"2.0"},"scene":1,"nodes":[{},{}],"scenes":[{"nodes":[0]},{"nodes":[0,1]}]}"#;
    let mut b_ok = default_budget();
    read_gltf_json_bytes(multi_ok.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b_ok).unwrap();

    let multi_dup = r#"{"asset":{"version":"2.0"},"scene":0,"nodes":[{},{}],"scenes":[{"nodes":[0]},{"nodes":[1,1]}]}"#;
    let mut b_dup = default_budget();
    let err_dup =
        read_gltf_json_bytes(multi_dup.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b_dup).unwrap_err();
    assert!(matches!(err_dup, MeshBuildError::Io(IoError::Malformed { reason: "node_graph_cycle", .. })));

    // Wide star tree (1 root -> 2,000 leaf children): exercises budgeted O(depth) DFS stack.
    let mut star =
        String::from(r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"children":["#);
    for i in 1..=2_000 {
        if i > 1 {
            star.push(',');
        }
        star.push_str(&i.to_string());
    }
    star.push_str("]}");
    for _ in 1..=2_000 {
        star.push_str(",{}");
    }
    star.push_str("]}");
    let mut b_star = default_budget();
    let r_star = read_gltf_json_bytes(star.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b_star).unwrap();
    assert_eq!(r_star.built.counts().vertices, 0);
}

#[test]
fn fix4_micrometre_nanometre_and_reflected_normal_transforms() {
    let make_nodes_doc = |nodes_json: &str, normal: Option<[f32; 3]>| {
        let mut bin = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for c in p {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        if let Some(n) = normal {
            for _ in 0..3 {
                for c in n {
                    bin.extend_from_slice(&c.to_le_bytes());
                }
            }
            let b64 = encode_b64(&bin);
            format!(
                r#"{{
                  "asset":{{"version":"2.0"}},
                  "scene":0,"scenes":[{{"nodes":[0]}}],
                  "nodes":[{nodes_json}],
                  "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"NORMAL":1}}}}]}}],
                  "accessors":[
                    {{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}},
                    {{"bufferView":1,"componentType":5126,"count":3,"type":"VEC3"}}
                  ],
                  "bufferViews":[
                    {{"buffer":0,"byteOffset":0,"byteLength":36}},
                    {{"buffer":0,"byteOffset":36,"byteLength":36}}
                  ],
                  "buffers":[{{"byteLength":72,"uri":"data:application/octet-stream;base64,{b64}"}}]
                }}"#
            )
        } else {
            let b64 = encode_b64(&bin);
            format!(
                r#"{{
                  "asset":{{"version":"2.0"}},
                  "scene":0,"scenes":[{{"nodes":[0]}}],
                  "nodes":[{nodes_json}],
                  "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}],
                  "accessors":[
                    {{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}}
                  ],
                  "bufferViews":[
                    {{"buffer":0,"byteOffset":0,"byteLength":36}}
                  ],
                  "buffers":[{{"byteLength":36,"uri":"data:application/octet-stream;base64,{b64}"}}]
                }}"#
            )
        }
    };

    struct NormalCase {
        nodes: &'static str,
        in_normal: [f32; 3],
        exp_normal: [f64; 3],
        exp_neg: u64,
        exp_tri: [u64; 3],
    }

    // Valid uniform micrometre (1e-6), nested mm*mm (1e-3 * 1e-3), nanometre (1e-9), negative
    // reflection (-1e-6, -1e-120), AND high-aspect-ratio anisotropic / reflected anisotropic
    // scales with NORMAL!
    let cases = [
        NormalCase {
            nodes: r#"{"mesh":0,"scale":[1e-6,1e-6,1e-6]}"#,
            in_normal: [0.0, 0.0, 1.0],
            exp_normal: [0.0, 0.0, 1.0],
            exp_neg: 0,
            exp_tri: [0, 1, 2],
        },
        NormalCase {
            nodes: r#"{"scale":[0.001,0.001,0.001],"children":[1]},{"mesh":0,"scale":[0.001,0.001,0.001]}"#,
            in_normal: [0.0, 0.0, 1.0],
            exp_normal: [0.0, 0.0, 1.0],
            exp_neg: 0,
            exp_tri: [0, 1, 2],
        },
        NormalCase {
            nodes: r#"{"mesh":0,"scale":[1e-9,1e-9,1e-9]}"#,
            in_normal: [0.0, 0.0, 1.0],
            exp_normal: [0.0, 0.0, 1.0],
            exp_neg: 0,
            exp_tri: [0, 1, 2],
        },
        NormalCase {
            nodes: r#"{"mesh":0,"scale":[-1e-6,1e-6,1e-6]}"#,
            in_normal: [0.0, 0.0, 1.0],
            exp_normal: [0.0, 0.0, 1.0],
            exp_neg: 1,
            exp_tri: [0, 2, 1],
        },
        NormalCase {
            nodes: r#"{"mesh":0,"scale":[-1e-120,1e-120,1e-120]}"#,
            in_normal: [0.0, 0.0, 1.0],
            exp_normal: [0.0, 0.0, 1.0],
            exp_neg: 1,
            exp_tri: [0, 2, 1],
        },
        NormalCase {
            nodes: r#"{"mesh":0,"scale":[1e-6,1e-6,1.0]}"#,
            in_normal: [0.0, 0.0, 1.0],
            exp_normal: [0.0, 0.0, 1.0],
            exp_neg: 0,
            exp_tri: [0, 1, 2],
        },
        NormalCase {
            nodes: r#"{"mesh":0,"scale":[1e-6,1e-6,1.0]}"#,
            in_normal: [1.0, 0.0, 0.0],
            exp_normal: [1.0, 0.0, 0.0],
            exp_neg: 0,
            exp_tri: [0, 1, 2],
        },
        NormalCase {
            nodes: r#"{"mesh":0,"scale":[1e-6,1.0,1e-6]}"#,
            in_normal: [0.0, 1.0, 0.0],
            exp_normal: [0.0, 1.0, 0.0],
            exp_neg: 0,
            exp_tri: [0, 1, 2],
        },
        NormalCase {
            nodes: r#"{"mesh":0,"scale":[1.0,1e-6,1e-6]}"#,
            in_normal: [1.0, 0.0, 0.0],
            exp_normal: [1.0, 0.0, 0.0],
            exp_neg: 0,
            exp_tri: [0, 1, 2],
        },
        NormalCase {
            nodes: r#"{"mesh":0,"scale":[1e-9,1e-9,1.0]}"#,
            in_normal: [0.0, 0.0, 1.0],
            exp_normal: [0.0, 0.0, 1.0],
            exp_neg: 0,
            exp_tri: [0, 1, 2],
        },
        NormalCase {
            nodes: r#"{"mesh":0,"scale":[1e-13,1.0,1.0]}"#,
            in_normal: [0.0, 1.0, 0.0],
            exp_normal: [0.0, 1.0, 0.0],
            exp_neg: 0,
            exp_tri: [0, 1, 2],
        },
        NormalCase {
            nodes: r#"{"mesh":0,"scale":[1e-13,1.0,1.0]}"#,
            in_normal: [0.0, 0.0, 1.0],
            exp_normal: [0.0, 0.0, 1.0],
            exp_neg: 0,
            exp_tri: [0, 1, 2],
        },
        NormalCase {
            nodes: r#"{"mesh":0,"scale":[-1e-6,1e-6,1.0]}"#,
            in_normal: [0.0, 0.0, 1.0],
            exp_normal: [0.0, 0.0, 1.0],
            exp_neg: 1,
            exp_tri: [0, 2, 1],
        },
        NormalCase {
            nodes: r#"{"mesh":0,"scale":[-1e-200,1e-200,1.0]}"#,
            in_normal: [0.0, 0.0, 1.0],
            exp_normal: [0.0, 0.0, 1.0],
            exp_neg: 1,
            exp_tri: [0, 2, 1],
        },
    ];
    for case in cases {
        let doc = make_nodes_doc(case.nodes, Some(case.in_normal));
        let mut b = default_budget();
        let res = read_gltf_json_bytes(doc.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b).unwrap();
        assert_eq!(res.negative_determinant_transforms, case.exp_neg, "nodes={}", case.nodes);
        let bm = res.mesh().unwrap();
        assert_eq!(bm.mesh.triangle(0), Some(case.exp_tri), "nodes={}", case.nodes);
        let [nx, ny, nz] = bm.mesh.vertex_attrs().normal.as_ref().unwrap();
        for i in 0..3 {
            let len = (nx[i] * nx[i] + ny[i] * ny[i] + nz[i] * nz[i]).sqrt();
            assert!((len - 1.0).abs() < 1e-12, "non-unit normal for nodes={}", case.nodes);
            assert!(
                (nx[i] - case.exp_normal[0]).abs() < 1e-12
                    && (ny[i] - case.exp_normal[1]).abs() < 1e-12
                    && (nz[i] - case.exp_normal[2]).abs() < 1e-12,
                "normal mismatch for nodes={} in={:?}: got=[{}, {}, {}] exp={:?}",
                case.nodes,
                case.in_normal,
                nx[i],
                ny[i],
                nz[i],
                case.exp_normal
            );
        }
    }

    // Rotated anisotropic chain: R1 * diag(1e-6, 1e-6, 1.0) * R2 with NORMAL = [0, 0, 1].
    let q1_w = 0.5_f64.sqrt();
    let q2_w = 0.7_f64.sqrt();
    let rot_aniso_nodes = format!(
        r#"{{"rotation":[0.3,0.4,0.5,{q1_w}],"children":[1]}},{{"scale":[1e-6,1e-6,1.0],"children":[2]}},{{"rotation":[0.2,-0.5,0.1,{q2_w}],"mesh":0}}"#
    );
    let rot_aniso_doc = make_nodes_doc(&rot_aniso_nodes, Some([0.0, 0.0, 1.0]));
    let mut b_ra = default_budget();
    let res_ra =
        read_gltf_json_bytes(rot_aniso_doc.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b_ra).unwrap();
    assert_eq!(res_ra.negative_determinant_transforms, 0);
    let bm_ra = res_ra.mesh().unwrap();
    assert_eq!(bm_ra.mesh.triangle(0), Some([0, 1, 2]));
    let v0 = bm_ra.mesh.vertex(0).unwrap();
    let v1 = bm_ra.mesh.vertex(1).unwrap();
    let v2 = bm_ra.mesh.vertex(2).unwrap();
    let e01 = [v1[0] - v0[0], v1[1] - v0[1], v1[2] - v0[2]];
    let e02 = [v2[0] - v0[0], v2[1] - v0[1], v2[2] - v0[2]];
    let e01_len = (e01[0] * e01[0] + e01[1] * e01[1] + e01[2] * e01[2]).sqrt();
    let e02_len = (e02[0] * e02[0] + e02[1] * e02[1] + e02[2] * e02[2]).sqrt();
    // Analytical (R1 * diag(1e6, 1e6, 1.0) * R2) * [0, 0, 1] normalized:
    let exp_ra = [0.065_712_927_535_914_84_f64, -0.984_673_137_299_219_6, -0.161_556_874_926_360_87];
    let [nx, ny, nz] = bm_ra.mesh.vertex_attrs().normal.as_ref().unwrap();
    for i in 0..3 {
        let len = (nx[i] * nx[i] + ny[i] * ny[i] + nz[i] * nz[i]).sqrt();
        assert!((len - 1.0).abs() < 1e-12);
        let err = (nx[i] - exp_ra[0]).abs().max((ny[i] - exp_ra[1]).abs()).max((nz[i] - exp_ra[2]).abs());
        assert!(err < 1e-9, "rotated anisotropic normal err={err:e}: got=[{}, {}, {}]", nx[i], ny[i], nz[i]);
        let dot01 = (nx[i] * e01[0] + ny[i] * e01[1] + nz[i] * e01[2]).abs() / e01_len;
        let dot02 = (nx[i] * e02[0] + ny[i] * e02[1] + nz[i] * e02[2]).abs() / e02_len;
        assert!(dot01 < 1e-9 && dot02 < 1e-9, "normal not orthogonal to transformed edges: {dot01:e}, {dot02:e}");
    }

    // Singular transform [0, 1, 1] with NORMAL remains rejected cleanly.
    let singular = make_nodes_doc(r#"{"mesh":0,"scale":[0,1,1]}"#, Some([0.0, 0.0, 1.0]));
    let mut bs = default_budget();
    let err = read_gltf_json_bytes(singular.as_bytes(), &GltfReadOptions::default(), frame0(), &mut bs).unwrap_err();
    assert!(matches!(err, MeshBuildError::Io(IoError::Malformed { reason: "degenerate_normal_transform", .. })));

    // Rotated singular rank-2 chain R1 * diag(0, 1, 1) * R2:
    // - WITH NORMAL: MUST fail with degenerate_normal_transform (never accept FP rounding noise!).
    // - WITHOUT NORMAL: MUST succeed with negative_determinant_transforms == 0 and unflipped [0, 1, 2]!
    let rot_sing_nodes = format!(
        r#"{{"rotation":[0.3,0.4,0.5,{q1_w}],"children":[1]}},{{"scale":[0,1,1],"children":[2]}},{{"rotation":[0.2,-0.5,0.1,{q2_w}],"mesh":0}}"#
    );
    let rot_sing_with_n = make_nodes_doc(&rot_sing_nodes, Some([0.0, 0.0, 1.0]));
    let mut b_rsn = default_budget();
    let err_rsn = read_gltf_json_bytes(rot_sing_with_n.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b_rsn)
        .unwrap_err();
    assert!(
        matches!(err_rsn, MeshBuildError::Io(IoError::Malformed { reason: "degenerate_normal_transform", .. })),
        "expected degenerate_normal_transform on rotated rank-2 singular chain, got {err_rsn:?}"
    );

    let rot_sing_no_n = make_nodes_doc(&rot_sing_nodes, None);
    let mut b_rs = default_budget();
    let res_rs =
        read_gltf_json_bytes(rot_sing_no_n.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b_rs).unwrap();
    assert_eq!(res_rs.negative_determinant_transforms, 0);
    assert_eq!(res_rs.mesh().unwrap().mesh.triangle(0), Some([0, 1, 2]));

    // Rank-2 non-zero-column matrix [c0, c1, c0 + c1] with NORMAL -> degenerate_normal_transform;
    // without NORMAL -> negative_determinant_transforms == 0 & unflipped [0, 1, 2].
    let rank2_node = r#"{"mesh":0,"matrix":[1,2,3,0,4,5,6,0,5,7,9,0,0,0,0,1]}"#;
    let rank2_with_n = make_nodes_doc(rank2_node, Some([0.0, 0.0, 1.0]));
    let mut b_r2n = default_budget();
    let err_r2n =
        read_gltf_json_bytes(rank2_with_n.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b_r2n).unwrap_err();
    assert!(
        matches!(err_r2n, MeshBuildError::Io(IoError::Malformed { reason: "degenerate_normal_transform", .. })),
        "expected degenerate_normal_transform on rank-2 non-zero-column matrix, got {err_r2n:?}"
    );

    let rank2_no_n = make_nodes_doc(rank2_node, None);
    let mut b_r2 = default_budget();
    let res_r2 = read_gltf_json_bytes(rank2_no_n.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b_r2).unwrap();
    assert_eq!(res_r2.negative_determinant_transforms, 0);
    assert_eq!(res_r2.mesh().unwrap().mesh.triangle(0), Some([0, 1, 2]));
}

#[test]
fn fix5_multi_primitive_oob_index_reports_consistent_local_vertex_count() {
    // Primitive 0: 3 verts, valid indices [0, 1, 2] -> global face 0.
    // Primitive 1: 3 verts, OOB indices [0, 1, 5] -> global face 1, local 5 >= pos_count 3!
    let mut bin = Vec::new();
    for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
        for c in p {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    let idx0_off = bin.len(); // 36
    for i in [0u16, 1, 2] {
        bin.extend_from_slice(&i.to_le_bytes());
    }
    let idx1_off = bin.len(); // 42
    for i in [0u16, 1, 5] {
        bin.extend_from_slice(&i.to_le_bytes());
    }
    let doc = format!(
        r#"{{
          "asset":{{"version":"2.0"}},
          "buffers":[{{"byteLength":{}}}],
          "bufferViews":[
            {{"buffer":0,"byteOffset":0,"byteLength":36}},
            {{"buffer":0,"byteOffset":{idx0_off},"byteLength":6}},
            {{"buffer":0,"byteOffset":{idx1_off},"byteLength":6}}
          ],
          "accessors":[
            {{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}},
            {{"bufferView":1,"componentType":5123,"count":3,"type":"SCALAR"}},
            {{"bufferView":2,"componentType":5123,"count":3,"type":"SCALAR"}}
          ],
          "meshes":[{{"primitives":[
            {{"attributes":{{"POSITION":0}},"indices":1}},
            {{"attributes":{{"POSITION":0}},"indices":2}}
          ]}}]
        }}"#,
        bin.len()
    );
    let glb = build_glb(doc.as_bytes(), Some(&bin));
    let mut b = default_budget();
    assert_eq!(
        read_glb_bytes(&glb, &GltfReadOptions::default(), frame0(), &mut b),
        Err(MeshBuildError::MalformedFace { face: 1, vertex_index: 5, vertex_count: 3 })
    );
}

#[test]
fn fix6_staged_import_reports_dropped_vertex_normals_colours_and_alpha() {
    let mut bin = Vec::new();
    for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
        for c in p {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    let norm_off = bin.len();
    for _ in 0..3 {
        for c in [0.0f32, 0.0, 1.0] {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    let col_off = bin.len();
    for c in [[255u8, 0, 0, 128], [0, 255, 0, 200], [0, 0, 255, 255]] {
        bin.extend_from_slice(&c);
    }
    let b64 = encode_b64(&bin);
    let make_doc = |mode: u32, uri_field: &str| {
        format!(
            r#"{{
              "asset":{{"version":"2.0"}},
              "scene":0,"scenes":[{{"nodes":[0]}}],
              "nodes":[{{"mesh":0}}],
              "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"NORMAL":1,"COLOR_0":2}},"mode":{mode}}}]}}],
              "accessors":[
                {{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}},
                {{"bufferView":1,"componentType":5126,"count":3,"type":"VEC3"}},
                {{"bufferView":2,"componentType":5121,"count":3,"type":"VEC4","normalized":true}}
              ],
              "bufferViews":[
                {{"buffer":0,"byteOffset":0,"byteLength":36}},
                {{"buffer":0,"byteOffset":{norm_off},"byteLength":36}},
                {{"buffer":0,"byteOffset":{col_off},"byteLength":12}}
              ],
              "buffers":[{{"byteLength":{}{uri_field}}}]
            }}"#,
            bin.len()
        )
    };
    let uri = format!(r#","uri":"data:application/octet-stream;base64,{b64}""#);
    let mesh_gltf = make_doc(4, &uri).into_bytes();
    let mesh_glb = build_glb(make_doc(4, "").as_bytes(), Some(&bin));
    let pts_gltf = make_doc(0, &uri).into_bytes();
    let pts_glb = build_glb(make_doc(0, "").as_bytes(), Some(&bin));

    let mut reg = Registry::new();
    register_gltf_and_glb(&mut reg).unwrap();
    let tmp = TmpRoots::new("fix6_drops");
    fs::write(tmp.in_dir().join("attrs_mesh.gltf"), &mesh_gltf).unwrap();
    fs::write(tmp.in_dir().join("attrs_mesh.glb"), &mesh_glb).unwrap();
    fs::write(tmp.in_dir().join("attrs_pts.gltf"), &pts_gltf).unwrap();
    fs::write(tmp.in_dir().join("attrs_pts.glb"), &pts_glb).unwrap();
    let roots = tmp.roots();

    let reason = Code::new("property_not_staged").unwrap();
    for (file, is_glb, expected_type) in [
        ("root://in/attrs_mesh.glb", true, STL_ELEMENT_TYPE),
        ("root://in/attrs_mesh.gltf", false, STL_ELEMENT_TYPE),
        ("root://in/attrs_pts.glb", true, PLY_POINT_SET_ELEMENT_TYPE),
        ("root://in/attrs_pts.gltf", false, PLY_POINT_SET_ELEMENT_TYPE),
    ] {
        let (mut tree, ns) = setup_project();
        let mut blobs = MemoryBlobs::default();
        let env = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree, ns);
        let out = if is_glb {
            let cmd = import_mesh_glb_command().unwrap();
            cmd.prepare(&env, &ImportParams::new(file), Some(&mut blobs as &mut dyn BlobSink))
                .unwrap()
                .commit(&mut tree)
                .unwrap()
        } else {
            let cmd = import_mesh_gltf_command().unwrap();
            cmd.prepare(&env, &ImportParams::new(file), Some(&mut blobs as &mut dyn BlobSink))
                .unwrap()
                .commit(&mut tree)
                .unwrap()
        };
        let el = tree.element(&out.event.entities[0]).unwrap();
        assert_eq!(el.type_id(), expected_type, "unexpected staged element type for {file}");
        let dropped = out.report.dropped();
        let has_drop = |kind: &str, detail: &str| {
            dropped.iter().any(|d| {
                d.kind == TypeName::new(kind).unwrap()
                    && d.reason == reason
                    && d.detail.text().as_display().to_string() == detail
            })
        };
        assert!(has_drop("gltf.vertex_normal", "normal:3"), "missing vertex_normal drop for {file}: {dropped:?}");
        assert!(has_drop("gltf.vertex_colour", "colour:3"), "missing vertex_colour drop for {file}: {dropped:?}");
        assert!(has_drop("gltf.vertex_property", "alpha:u8"), "missing alpha drop for {file}: {dropped:?}");
    }
}

#[test]
fn fix8_mat2_mat3_packed_stride_and_explicit_json_null_rejected() {
    // 1. glTF 2.0 §3.6.2.4 tightly-packed stride for MAT2/MAT3 BYTE/SHORT:
    //    - MAT2 UNSIGNED_BYTE (count 2): packed_stride=8, elem_bytes=6 -> span = 8 + 6 = 14 (13 fails!)
    //    - MAT3 UNSIGNED_BYTE (count 2): packed_stride=12, elem_bytes=11 -> span = 12 + 11 = 23 (22 fails!)
    //    - MAT3 SHORT (count 2): packed_stride=24, elem_bytes=22 -> span = 24 + 22 = 46 (45 fails!)
    for (acc_type, comp_code, exact_span) in [("MAT2", 5121, 14usize), ("MAT3", 5121, 23usize), ("MAT3", 5122, 46usize)]
    {
        let short_bin = vec![0u8; exact_span - 1];
        let short_doc = format!(
            r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":{},"uri":"data:application/octet-stream;base64,{}"}}],"bufferViews":[{{"buffer":0,"byteLength":{}}}],"accessors":[{{"bufferView":0,"componentType":{comp_code},"count":2,"type":"{acc_type}"}}]}}"#,
            short_bin.len(),
            encode_b64(&short_bin),
            short_bin.len()
        );
        let mut bs = default_budget();
        let err =
            read_gltf_json_bytes(short_doc.as_bytes(), &GltfReadOptions::default(), frame0(), &mut bs).unwrap_err();
        assert!(
            matches!(err, MeshBuildError::Io(IoError::Malformed { reason: "accessor_out_of_bounds", .. })),
            "{acc_type}/{comp_code} short len {}: got {err:?}",
            short_bin.len()
        );

        let ok_bin = vec![0u8; exact_span];
        let ok_doc = format!(
            r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":{},"uri":"data:application/octet-stream;base64,{}"}}],"bufferViews":[{{"buffer":0,"byteLength":{}}}],"accessors":[{{"bufferView":0,"componentType":{comp_code},"count":2,"type":"{acc_type}"}}]}}"#,
            ok_bin.len(),
            encode_b64(&ok_bin),
            ok_bin.len()
        );
        let mut bo = default_budget();
        read_gltf_json_bytes(ok_doc.as_bytes(), &GltfReadOptions::default(), frame0(), &mut bo).unwrap();
    }

    // 2. Explicit JSON `null` for `sparse`, `targets`, and `skin` must fail closed as Malformed.
    let bin = minimal_cube_bin();
    let b64 = encode_b64(&bin);
    let null_cases: [(&str, &str); 3] = [
        (
            &format!(
                r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":{},"uri":"data:application/octet-stream;base64,{b64}"}}],"bufferViews":[{{"buffer":0,"byteLength":36}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","sparse":null}}]}}"#,
                bin.len()
            ),
            "invalid_accessor",
        ),
        (
            &format!(
                r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":{},"uri":"data:application/octet-stream;base64,{b64}"}}],"bufferViews":[{{"buffer":0,"byteLength":36}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"targets":null}}]}}]}}"#,
                bin.len()
            ),
            "invalid_primitive",
        ),
        (r#"{"asset":{"version":"2.0"},"nodes":[{"skin":null}]}"#, "invalid_nodes"),
    ];
    for (doc, expected) in null_cases {
        let mut b = default_budget();
        let err = read_gltf_json_bytes(doc.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b).unwrap_err();
        assert!(
            matches!(err, MeshBuildError::Io(IoError::Malformed { reason, .. }) if reason == expected),
            "expected {expected}, got {err:?}"
        );
    }
}

#[test]
fn wave3_dekker_dd_rotated_anisotropic_normals_and_winding() {
    let make_nodes_doc = |nodes_json: &str, normal: Option<[f32; 3]>| {
        let mut bin = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for c in p {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        if let Some(n) = normal {
            for _ in 0..3 {
                for c in n {
                    bin.extend_from_slice(&c.to_le_bytes());
                }
            }
            let b64 = encode_b64(&bin);
            format!(
                r#"{{
                  "asset":{{"version":"2.0"}},
                  "scene":0,"scenes":[{{"nodes":[0]}}],
                  "nodes":[{nodes_json}],
                  "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"NORMAL":1}}}}]}}],
                  "accessors":[
                    {{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}},
                    {{"bufferView":1,"componentType":5126,"count":3,"type":"VEC3"}}
                  ],
                  "bufferViews":[
                    {{"buffer":0,"byteOffset":0,"byteLength":36}},
                    {{"buffer":0,"byteOffset":36,"byteLength":36}}
                  ],
                  "buffers":[{{"byteLength":72,"uri":"data:application/octet-stream;base64,{b64}"}}]
                }}"#
            )
        } else {
            let b64 = encode_b64(&bin);
            format!(
                r#"{{
                  "asset":{{"version":"2.0"}},
                  "scene":0,"scenes":[{{"nodes":[0]}}],
                  "nodes":[{nodes_json}],
                  "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}],
                  "accessors":[
                    {{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}}
                  ],
                  "bufferViews":[
                    {{"buffer":0,"byteOffset":0,"byteLength":36}}
                  ],
                  "buffers":[{{"byteLength":36,"uri":"data:application/octet-stream;base64,{b64}"}}]
                }}"#
            )
        }
    };

    let q1_w = 0.5_f64.sqrt();
    let q2_w = 0.7_f64.sqrt();
    let rot_chain = |scale_json: &str| {
        format!(
            r#"{{"rotation":[0.3,0.4,0.5,{q1_w}],"children":[1]}},{{"scale":{scale_json},"children":[2]}},{{"rotation":[0.2,-0.5,0.1,{q2_w}],"mesh":0}}"#
        )
    };
    // f32(R2^T * e2): end-cap normal aligned with the unscaled rod axis (worst-case
    // cancellation vector for naive adj(B)^T cofactor transforms).
    // Exact shortest f32 representation of R2^T * e2 (bit-identical to [0.876660049, 0.234664008, 0.419999987]):
    let n_rod = [0.876_660_05_f32, 0.234_664_01_f32, 0.42_f32];

    struct ExactNormalCase {
        label: &'static str,
        scale_json: &'static str,
        in_normal: [f32; 3],
        exp_normal: [f64; 3],
        exp_neg: u64,
        exp_tri: [u64; 3],
    }

    // All expected vectors are independently computed via Python exact-rational
    // `fractions.Fraction` Gauss-Jordan + 100-digit `Decimal` normalization of `(A^-1)^T * n`.
    let rotated_cases = [
        ExactNormalCase {
            label: "1e-6_z",
            scale_json: "[1e-6,1e-6,1.0]",
            in_normal: [0.0, 0.0, 1.0],
            exp_normal: [0.065_712_927_536_458_58, -0.984_673_137_299_030_4, -0.161_556_874_927_293_3],
            exp_neg: 0,
            exp_tri: [0, 1, 2],
        },
        ExactNormalCase {
            label: "1e-6_y",
            scale_json: "[1e-6,1e-6,1.0]",
            in_normal: [0.0, 1.0, 0.0],
            exp_normal: [-0.500_491_103_543_445_5, -0.061_623_376_669_971_794, 0.863_545_722_426_817_9],
            exp_neg: 0,
            exp_tri: [0, 1, 2],
        },
        ExactNormalCase {
            label: "1e-6_rod",
            scale_json: "[1e-6,1e-6,1.0]",
            in_normal: n_rod,
            exp_normal: [0.868_228_335_468_424_5, -0.002_428_821_700_331_175_3, 0.496_158_904_298_690_3],
            exp_neg: 0,
            exp_tri: [0, 1, 2],
        },
        ExactNormalCase {
            label: "-1e-6_z",
            scale_json: "[-1e-6,1e-6,1.0]",
            in_normal: [0.0, 0.0, 1.0],
            exp_normal: [0.381_734_957_335_590_65, 0.678_141_348_403_792_5, -0.628_014_915_374_691_5],
            exp_neg: 1,
            exp_tri: [0, 2, 1],
        },
        ExactNormalCase {
            label: "-1e-6_rod",
            scale_json: "[-1e-6,1e-6,1.0]",
            in_normal: n_rod,
            exp_normal: [0.860_251_254_743_253_5, -0.044_401_861_911_338_42, 0.507_933_315_870_759_3],
            exp_neg: 1,
            exp_tri: [0, 2, 1],
        },
        ExactNormalCase {
            label: "1e-7_rod",
            scale_json: "[1e-7,1e-7,1.0]",
            in_normal: n_rod,
            exp_normal: [0.871_824_416_063_465_5, 0.189_421_358_324_364_4, 0.451_709_792_417_820_2],
            exp_neg: 0,
            exp_tri: [0, 1, 2],
        },
        ExactNormalCase {
            label: "-1e-8_z",
            scale_json: "[-1e-8,1e-8,1.0]",
            in_normal: [0.0, 0.0, 1.0],
            exp_normal: [0.381_734_561_035_256_8, 0.678_141_358_771_469_5, -0.628_015_145_068_018_8],
            exp_neg: 1,
            exp_tri: [0, 2, 1],
        },
        ExactNormalCase {
            label: "-1e-8_rod",
            scale_json: "[-1e-8,1e-8,1.0]",
            in_normal: n_rod,
            exp_normal: [0.140_525_224_034_931_95, -0.833_741_549_989_598_6, 0.533_973_491_131_23],
            exp_neg: 1,
            exp_tri: [0, 2, 1],
        },
        ExactNormalCase {
            label: "1e-9_z",
            scale_json: "[1e-9,1e-9,1.0]",
            in_normal: [0.0, 0.0, 1.0],
            exp_normal: [0.065_712_527_607_263_82, -0.984_673_125_974_054_3, -0.161_557_106_621_617_9],
            exp_neg: 0,
            exp_tri: [0, 1, 2],
        },
        ExactNormalCase {
            label: "1e-9_rod",
            scale_json: "[1e-9,1e-9,1.0]",
            in_normal: n_rod,
            exp_normal: [0.162_240_046_729_174_75, 0.976_186_175_044_772_5, -0.144_009_440_276_574_06],
            exp_neg: 0,
            exp_tri: [0, 1, 2],
        },
        ExactNormalCase {
            label: "1e-13_rod",
            scale_json: "[1e-13,1e-13,1.0]",
            in_normal: n_rod,
            exp_normal: [0.123_637_018_173_088_23, 0.978_245_854_421_526_2, -0.166_580_118_994_931_66],
            exp_neg: 0,
            exp_tri: [0, 1, 2],
        },
    ];

    for case in rotated_cases {
        let nodes = rot_chain(case.scale_json);
        let doc = make_nodes_doc(&nodes, Some(case.in_normal));
        let mut b = default_budget();
        let res = read_gltf_json_bytes(doc.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b).unwrap();
        assert_eq!(res.negative_determinant_transforms, case.exp_neg, "neg_det mismatch for {}", case.label);
        let bm = res.mesh().unwrap();
        assert_eq!(bm.mesh.triangle(0), Some(case.exp_tri), "winding mismatch for {}", case.label);
        let [nx, ny, nz] = bm.mesh.vertex_attrs().normal.as_ref().unwrap();
        for i in 0..3 {
            let len = (nx[i] * nx[i] + ny[i] * ny[i] + nz[i] * nz[i]).sqrt();
            assert!((len - 1.0).abs() <= 1e-14, "non-unit normal for {}: len={len}", case.label);
            let max_abs_err = (nx[i] - case.exp_normal[0])
                .abs()
                .max((ny[i] - case.exp_normal[1]).abs())
                .max((nz[i] - case.exp_normal[2]).abs());
            assert!(
                max_abs_err <= 1e-14,
                "{}: max_abs_err={max_abs_err:e} > 1e-14 (got=[{}, {}, {}], exp={:?})",
                case.label,
                nx[i],
                ny[i],
                nz[i],
                case.exp_normal
            );
        }
    }

    // R1 * diag(-1e-8, 1e-8, 1.0) * R2 WITHOUT NORMAL: MUST still flip winding (no silent inside-out mesh!).
    let neg_1e8_no_n = make_nodes_doc(&rot_chain("[-1e-8,1e-8,1.0]"), None);
    let mut b_no_n = default_budget();
    let res_no_n =
        read_gltf_json_bytes(neg_1e8_no_n.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b_no_n).unwrap();
    assert_eq!(res_no_n.negative_determinant_transforms, 1);
    assert_eq!(res_no_n.mesh().unwrap().mesh.triangle(0), Some([0, 2, 1]));

    // Extreme power-of-2 equilibration: subnormals, 1e-300, 1e300, and 400-decade [1e-200, 1e200, 1.0].
    struct ExtremeCase {
        nodes: &'static str,
        in_n: [f32; 3],
        exp_n: [f64; 3],
        exp_neg: u64,
        exp_tri: [u64; 3],
    }
    let extreme_cases = [
        ExtremeCase {
            nodes: r#"{"mesh":0,"scale":[-1e-318,1e-318,1e-318]}"#,
            in_n: [0.0, 0.0, 1.0],
            exp_n: [0.0, 0.0, 1.0],
            exp_neg: 1,
            exp_tri: [0, 2, 1],
        },
        ExtremeCase {
            nodes: r#"{"mesh":0,"scale":[-1e-300,1e-300,1e-300]}"#,
            in_n: [0.0, 0.0, 1.0],
            exp_n: [0.0, 0.0, 1.0],
            exp_neg: 1,
            exp_tri: [0, 2, 1],
        },
        ExtremeCase {
            nodes: r#"{"mesh":0,"scale":[1e300,1e300,1e300]}"#,
            in_n: [0.0, 1.0, 0.0],
            exp_n: [0.0, 1.0, 0.0],
            exp_neg: 0,
            exp_tri: [0, 1, 2],
        },
        ExtremeCase {
            nodes: r#"{"mesh":0,"scale":[1e-200,1e200,1.0]}"#,
            in_n: [1.0, 0.0, 0.0],
            exp_n: [1.0, 0.0, 0.0],
            exp_neg: 0,
            exp_tri: [0, 1, 2],
        },
        ExtremeCase {
            nodes: r#"{"mesh":0,"scale":[1e-200,1e200,1.0]}"#,
            in_n: [0.0, 1.0, 0.0],
            exp_n: [0.0, 1.0, 0.0],
            exp_neg: 0,
            exp_tri: [0, 1, 2],
        },
        ExtremeCase {
            nodes: r#"{"mesh":0,"scale":[1e-200,1e200,1.0]}"#,
            in_n: [0.0, 0.0, 1.0],
            exp_n: [0.0, 0.0, 1.0],
            exp_neg: 0,
            exp_tri: [0, 1, 2],
        },
    ];
    for case in extreme_cases {
        let doc = make_nodes_doc(case.nodes, Some(case.in_n));
        let mut b = default_budget();
        let res = read_gltf_json_bytes(doc.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b).unwrap();
        assert_eq!(res.negative_determinant_transforms, case.exp_neg, "extreme nodes={}", case.nodes);
        let bm = res.mesh().unwrap();
        assert_eq!(bm.mesh.triangle(0), Some(case.exp_tri), "extreme nodes={}", case.nodes);
        let [nx, ny, nz] = bm.mesh.vertex_attrs().normal.as_ref().unwrap();
        let err = (nx[0] - case.exp_n[0]).abs().max((ny[0] - case.exp_n[1]).abs()).max((nz[0] - case.exp_n[2]).abs());
        assert!(err <= 1e-14, "extreme nodes={} in={:?}: err={err:e}", case.nodes, case.in_n);
    }

    // Rank-1 and 1e-16 perturbed rotated singular chains: MUST reject WITH NORMAL and NEVER flip WITHOUT NORMAL.
    for sing_scale in ["[0,0,1]", "[1e-16,1.0,1.0]", "[-1e-16,1.0,1.0]"] {
        let nodes = rot_chain(sing_scale);
        let doc_with_n = make_nodes_doc(&nodes, Some([0.0, 0.0, 1.0]));
        let mut bn = default_budget();
        let err =
            read_gltf_json_bytes(doc_with_n.as_bytes(), &GltfReadOptions::default(), frame0(), &mut bn).unwrap_err();
        assert!(
            matches!(err, MeshBuildError::Io(IoError::Malformed { reason: "degenerate_normal_transform", .. })),
            "expected degenerate_normal_transform on singular scale {sing_scale}, got {err:?}"
        );

        let doc_no_n = make_nodes_doc(&nodes, None);
        let mut b0 = default_budget();
        let res = read_gltf_json_bytes(doc_no_n.as_bytes(), &GltfReadOptions::default(), frame0(), &mut b0).unwrap();
        assert_eq!(res.negative_determinant_transforms, 0, "singular scale {sing_scale} flipped winding!");
        assert_eq!(res.mesh().unwrap().mesh.triangle(0), Some([0, 1, 2]));
    }
}

#[test]
fn wave4_multinode_singular_chain_and_det_sign_propagation() {
    let make_pair = |nodes_json: &str, normal: Option<[f32; 3]>| -> (Vec<u8>, Vec<u8>) {
        let mut bin = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for c in p {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        let make_json = |uri_field: &str, bin_len: usize, has_norm: bool| {
            if has_norm {
                format!(
                    r#"{{
                      "asset":{{"version":"2.0"}},
                      "scene":0,"scenes":[{{"nodes":[0]}}],
                      "nodes":[{nodes_json}],
                      "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"NORMAL":1}}}}]}}],
                      "accessors":[
                        {{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}},
                        {{"bufferView":1,"componentType":5126,"count":3,"type":"VEC3"}}
                      ],
                      "bufferViews":[
                        {{"buffer":0,"byteOffset":0,"byteLength":36}},
                        {{"buffer":0,"byteOffset":36,"byteLength":36}}
                      ],
                      "buffers":[{{"byteLength":{bin_len}{uri_field}}}]
                    }}"#
                )
            } else {
                format!(
                    r#"{{
                      "asset":{{"version":"2.0"}},
                      "scene":0,"scenes":[{{"nodes":[0]}}],
                      "nodes":[{nodes_json}],
                      "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}],
                      "accessors":[
                        {{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}}
                      ],
                      "bufferViews":[
                        {{"buffer":0,"byteOffset":0,"byteLength":36}}
                      ],
                      "buffers":[{{"byteLength":{bin_len}{uri_field}}}]
                    }}"#
                )
            }
        };
        if let Some(n) = normal {
            for _ in 0..3 {
                for c in n {
                    bin.extend_from_slice(&c.to_le_bytes());
                }
            }
        }
        let uri = format!(r#","uri":"data:application/octet-stream;base64,{}""#, encode_b64(&bin));
        let gltf = make_json(&uri, bin.len(), normal.is_some()).into_bytes();
        let glb = build_glb(make_json("", bin.len(), normal.is_some()).as_bytes(), Some(&bin));
        (gltf, glb)
    };

    let q1_w = 0.5_f64.sqrt();
    let q2_w = 0.7_f64.sqrt();

    let assert_singular_pair = |label: &str, nodes_json: &str| {
        let (gltf_n, glb_n) = make_pair(nodes_json, Some([0.0, 0.0, 1.0]));
        for (fmt, bytes) in [("gltf", gltf_n.as_slice()), ("glb", glb_n.as_slice())] {
            let mut b = default_budget();
            let err = read_gltf_bytes(bytes, &GltfReadOptions::default(), frame0(), &mut b).unwrap_err();
            assert!(
                matches!(err, MeshBuildError::Io(IoError::Malformed { reason: "degenerate_normal_transform", .. })),
                "{label} ({fmt}, WITH NORMAL): expected degenerate_normal_transform, got {err:?}"
            );
        }

        let (gltf_0, glb_0) = make_pair(nodes_json, None);
        let mut b_g = default_budget();
        let res_g = read_gltf_bytes(&gltf_0, &GltfReadOptions::default(), frame0(), &mut b_g).unwrap();
        let mut b_b = default_budget();
        let res_b = read_gltf_bytes(&glb_0, &GltfReadOptions::default(), frame0(), &mut b_b).unwrap();
        assert_eq!(res_g.canonical_digest(), res_b.canonical_digest(), "{label}: .gltf/.glb digest mismatch");
        for (fmt, res) in [("gltf", &res_g), ("glb", &res_b)] {
            assert_eq!(
                res.negative_determinant_transforms, 0,
                "{label} ({fmt}, WITHOUT NORMAL): singular chain flipped winding!"
            );
            assert_eq!(res.mesh().unwrap().mesh.triangle(0), Some([0, 1, 2]), "{label} ({fmt}): winding mismatch");
        }
    };

    // 1. Reproducer A: 4-node pure-TRS rank-2 chain R(q1) -> scale [0, 1, 1] -> R(q2) -> R(conj(q2)).
    let repro_a = format!(
        r#"{{"rotation":[0.3,0.4,0.5,{q1_w}],"children":[1]}},{{"scale":[0.0,1.0,1.0],"children":[2]}},{{"rotation":[0.2,-0.5,0.1,{q2_w}],"children":[3]}},{{"rotation":[-0.2,0.5,-0.1,{q2_w}],"mesh":0}}"#
    );
    assert_singular_pair("repro_a_rank2_4node", &repro_a);

    // 2. 4-node pure-TRS rank-1 chain R(q1) -> scale [0, 0, 1] -> R(q2) -> R(conj(q2)).
    let rank1_4node = format!(
        r#"{{"rotation":[0.3,0.4,0.5,{q1_w}],"children":[1]}},{{"scale":[0.0,0.0,1.0],"children":[2]}},{{"rotation":[0.2,-0.5,0.1,{q2_w}],"children":[3]}},{{"rotation":[-0.2,0.5,-0.1,{q2_w}],"mesh":0}}"#
    );
    assert_singular_pair("rank1_4node", &rank1_4node);

    // 3. Reproducer B: 2-node orthogonal projection P * R(q1) where P = I - u u^T, u = R(q1)[:, 0].
    let (x, y, z, w) = (0.3_f64, 0.4_f64, 0.5_f64, q1_w);
    let u = [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y + w * z), 2.0 * (x * z - w * y)];
    let p_col0 = [1.0 - u[0] * u[0], -u[1] * u[0], -u[2] * u[0], 0.0];
    let p_col1 = [-u[0] * u[1], 1.0 - u[1] * u[1], -u[2] * u[1], 0.0];
    let p_col2 = [-u[0] * u[2], -u[1] * u[2], 1.0 - u[2] * u[2], 0.0];
    let repro_b = format!(
        r#"{{"matrix":[{},{},{},{},{},{},{},{},{},{},{},{},0,0,0,1],"children":[1]}},{{"rotation":[0.3,0.4,0.5,{q1_w}],"mesh":0}}"#,
        p_col0[0],
        p_col0[1],
        p_col0[2],
        p_col0[3],
        p_col1[0],
        p_col1[1],
        p_col1[2],
        p_col1[3],
        p_col2[0],
        p_col2[1],
        p_col2[2],
        p_col2[3],
    );
    assert_singular_pair("repro_b_proj_rot", &repro_b);

    // 4. Error priority: invalid normals ([0,0,0], NaN, Inf) on singular 4-node ancestor chain
    // MUST still report `invalid_normal`, never masked by `degenerate_normal_transform`.
    for bad_normal in [[0.0f32, 0.0, 0.0], [f32::NAN, 0.0, 1.0], [f32::INFINITY, 0.0, 0.0]] {
        let (gltf_bad, glb_bad) = make_pair(&repro_a, Some(bad_normal));
        for (fmt, bytes) in [("gltf", gltf_bad.as_slice()), ("glb", glb_bad.as_slice())] {
            let mut b = default_budget();
            let err = read_gltf_bytes(bytes, &GltfReadOptions::default(), frame0(), &mut b).unwrap_err();
            assert!(
                matches!(err, MeshBuildError::Io(IoError::Malformed { reason: "invalid_normal", .. })),
                "invalid normal {bad_normal:?} ({fmt}): expected invalid_normal, got {err:?}"
            );
        }
    }

    // 5. Non-singular 4-node reflected anisotropic chain:
    // R(q1) -> scale [-1e-8, 1e-8, 1.0] -> R(q2) -> R(conj(q2)).
    let valid_4node = format!(
        r#"{{"rotation":[0.3,0.4,0.5,{q1_w}],"children":[1]}},{{"scale":[-1e-8,1e-8,1.0],"children":[2]}},{{"rotation":[0.2,-0.5,0.1,{q2_w}],"children":[3]}},{{"rotation":[-0.2,0.5,-0.1,{q2_w}],"mesh":0}}"#
    );
    // Exact rational `(W_f64^-1)^T * [0, 0, 1]` normalized (Python fractions.Fraction + 100-digit Decimal oracle):
    let exp_n = [0.865_685_430_450_074_6_f64, -0.024_264_073_715_747_51, 0.499_999_990_233_185_75];
    let (gltf_v, glb_v) = make_pair(&valid_4node, Some([0.0, 0.0, 1.0]));
    let mut b_vg = default_budget();
    let res_vg = read_gltf_bytes(&gltf_v, &GltfReadOptions::default(), frame0(), &mut b_vg).unwrap();
    let mut b_vb = default_budget();
    let res_vb = read_gltf_bytes(&glb_v, &GltfReadOptions::default(), frame0(), &mut b_vb).unwrap();
    assert_eq!(res_vg.canonical_digest(), res_vb.canonical_digest());
    for (fmt, res) in [("gltf", &res_vg), ("glb", &res_vb)] {
        assert_eq!(res.negative_determinant_transforms, 1, "valid_4node ({fmt}): expected neg_det == 1");
        let bm = res.mesh().unwrap();
        assert_eq!(bm.mesh.triangle(0), Some([0, 2, 1]), "valid_4node ({fmt}): expected flipped winding");
        let v0 = bm.mesh.vertex(0).unwrap();
        let v1 = bm.mesh.vertex(1).unwrap();
        let v2 = bm.mesh.vertex(2).unwrap();
        let e01 = [v1[0] - v0[0], v1[1] - v0[1], v1[2] - v0[2]];
        let e02 = [v2[0] - v0[0], v2[1] - v0[1], v2[2] - v0[2]];
        let e01_len = (e01[0] * e01[0] + e01[1] * e01[1] + e01[2] * e01[2]).sqrt();
        let e02_len = (e02[0] * e02[0] + e02[1] * e02[1] + e02[2] * e02[2]).sqrt();
        let [nx, ny, nz] = bm.mesh.vertex_attrs().normal.as_ref().unwrap();
        for i in 0..3 {
            let len = (nx[i] * nx[i] + ny[i] * ny[i] + nz[i] * nz[i]).sqrt();
            assert!((len - 1.0).abs() <= 1e-14, "valid_4node ({fmt}): non-unit normal len={len}");
            let err = (nx[i] - exp_n[0]).abs().max((ny[i] - exp_n[1]).abs()).max((nz[i] - exp_n[2]).abs());
            assert!(
                err <= 1e-14,
                "valid_4node ({fmt}): normal err={err:e} > 1e-14 (got=[{}, {}, {}], exp={exp_n:?})",
                nx[i],
                ny[i],
                nz[i]
            );
            let dot01 = (nx[i] * e01[0] + ny[i] * e01[1] + nz[i] * e01[2]).abs() / e01_len;
            let dot02 = (nx[i] * e02[0] + ny[i] * e02[1] + nz[i] * e02[2]).abs() / e02_len;
            assert!(dot01 <= 1e-14 && dot02 <= 1e-14, "valid_4node ({fmt}): non-orthogonal {dot01:e}, {dot02:e}");
        }
    }
    let (gltf_v0, glb_v0) = make_pair(&valid_4node, None);
    for (fmt, bytes) in [("gltf", gltf_v0.as_slice()), ("glb", glb_v0.as_slice())] {
        let mut b = default_budget();
        let res = read_gltf_bytes(bytes, &GltfReadOptions::default(), frame0(), &mut b).unwrap();
        assert_eq!(res.negative_determinant_transforms, 1, "valid_4node_no_n ({fmt})");
        assert_eq!(res.mesh().unwrap().mesh.triangle(0), Some([0, 2, 1]), "valid_4node_no_n ({fmt})");
    }

    // 6. Composed underflow chains (2-node direct underflow AND 5-node underflow + rotate + unrotate).
    let underflow_2node = r#"{"scale":[-1e-200,1.0,1.0],"children":[1]},{"scale":[1e-200,1.0,1.0],"mesh":0}"#;
    assert_singular_pair("composed_underflow_2node", underflow_2node);

    let underflow_5node = format!(
        r#"{{"rotation":[0.3,0.4,0.5,{q1_w}],"children":[1]}},{{"scale":[-1e-200,1.0,1.0],"children":[2]}},{{"scale":[1e-200,1.0,1.0],"children":[3]}},{{"rotation":[0.2,-0.5,0.1,{q2_w}],"children":[4]}},{{"rotation":[-0.2,0.5,-0.1,{q2_w}],"mesh":0}}"#
    );
    assert_singular_pair("composed_underflow_5node", &underflow_5node);
}

#[test]
fn wave5_twosided_equilibration_and_affine_row3_canonicalization() {
    let make_pair = |nodes_json: &str, normal: Option<[f32; 3]>| -> (Vec<u8>, Vec<u8>) {
        let mut bin = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for c in p {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        if let Some(n) = normal {
            for _ in 0..3 {
                for c in n {
                    bin.extend_from_slice(&c.to_le_bytes());
                }
            }
        }
        let make_json = |uri_field: &str, bin_len: usize, has_norm: bool| {
            if has_norm {
                format!(
                    r#"{{
                      "asset":{{"version":"2.0"}},
                      "scene":0,"scenes":[{{"nodes":[0]}}],
                      "nodes":[{nodes_json}],
                      "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"NORMAL":1}}}}]}}],
                      "accessors":[
                        {{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}},
                        {{"bufferView":1,"componentType":5126,"count":3,"type":"VEC3"}}
                      ],
                      "bufferViews":[
                        {{"buffer":0,"byteOffset":0,"byteLength":36}},
                        {{"buffer":0,"byteOffset":36,"byteLength":36}}
                      ],
                      "buffers":[{{"byteLength":{bin_len}{uri_field}}}]
                    }}"#
                )
            } else {
                format!(
                    r#"{{
                      "asset":{{"version":"2.0"}},
                      "scene":0,"scenes":[{{"nodes":[0]}}],
                      "nodes":[{nodes_json}],
                      "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}],
                      "accessors":[
                        {{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}}
                      ],
                      "bufferViews":[
                        {{"buffer":0,"byteOffset":0,"byteLength":36}}
                      ],
                      "buffers":[{{"byteLength":{bin_len}{uri_field}}}]
                    }}"#
                )
            }
        };
        let uri = format!(r#","uri":"data:application/octet-stream;base64,{}""#, encode_b64(&bin));
        let gltf = make_json(&uri, bin.len(), normal.is_some()).into_bytes();
        let glb = build_glb(make_json("", bin.len(), normal.is_some()).as_bytes(), Some(&bin));
        (gltf, glb)
    };

    let assert_ok_pair = |label: &str,
                          nodes_json: &str,
                          normal: Option<[f32; 3]>,
                          exp_neg: u64,
                          exp_tri: [u64; 3],
                          exp_n: Option<[f64; 3]>| {
        let (gltf, glb) = make_pair(nodes_json, normal);
        let mut b_g = default_budget();
        let res_g = read_gltf_bytes(&gltf, &GltfReadOptions::default(), frame0(), &mut b_g).unwrap();
        let mut b_b = default_budget();
        let res_b = read_gltf_bytes(&glb, &GltfReadOptions::default(), frame0(), &mut b_b).unwrap();
        assert_eq!(res_g.canonical_digest(), res_b.canonical_digest(), "{label}: .gltf/.glb digest mismatch");
        for (fmt, res) in [("gltf", &res_g), ("glb", &res_b)] {
            assert_eq!(res.negative_determinant_transforms, exp_neg, "{label} ({fmt}): neg_det mismatch");
            let bm = res.mesh().unwrap();
            assert_eq!(bm.mesh.triangle(0), Some(exp_tri), "{label} ({fmt}): winding mismatch");
            if let Some(en) = exp_n {
                let [nx, ny, nz] = bm.mesh.vertex_attrs().normal.as_ref().unwrap();
                for i in 0..3 {
                    let len = (nx[i] * nx[i] + ny[i] * ny[i] + nz[i] * nz[i]).sqrt();
                    assert!((len - 1.0).abs() <= 1e-14, "{label} ({fmt}): non-unit normal len={len}");
                    let err = (nx[i] - en[0]).abs().max((ny[i] - en[1]).abs()).max((nz[i] - en[2]).abs());
                    assert!(
                        err <= 1e-14,
                        "{label} ({fmt}): normal err={err:e} > 1e-14 (got=[{}, {}, {}], exp={en:?})",
                        nx[i],
                        ny[i],
                        nz[i]
                    );
                }
            }
        }
        res_g
    };

    // 1. Reproducer 1A: 4-node exact unit reflection diag(-1, 1, 1), exact identity I,
    //    and modest-scale 6-node chain (max scale 1e8), both WITH and WITHOUT NORMAL, .gltf & .glb.
    let repro_1a_refl = r#"{"scale":[-1e-15,1.0,1.0],"children":[1]},{"rotation":[0,0,0.3826834323650898,0.9238795325112867],"children":[2]},{"rotation":[0,0,-0.3826834323650898,0.9238795325112867],"children":[3]},{"scale":[1e15,1.0,1.0],"mesh":0}"#;
    assert_ok_pair("repro_1a_refl_with_n", repro_1a_refl, Some([0.0, 0.0, 1.0]), 1, [0, 2, 1], Some([0.0, 0.0, 1.0]));
    assert_ok_pair("repro_1a_refl_no_n", repro_1a_refl, None, 1, [0, 2, 1], None);

    let repro_1a_id = r#"{"scale":[1e-15,1.0,1.0],"children":[1]},{"rotation":[0,0,0.3826834323650898,0.9238795325112867],"children":[2]},{"rotation":[0,0,-0.3826834323650898,0.9238795325112867],"children":[3]},{"scale":[1e15,1.0,1.0],"mesh":0}"#;
    assert_ok_pair("repro_1a_identity_with_n", repro_1a_id, Some([0.0, 0.0, 1.0]), 0, [0, 1, 2], Some([0.0, 0.0, 1.0]));

    let repro_1a_6node = r#"{"scale":[-1e-8,1.0,1.0],"children":[1]},{"scale":[1e-8,1.0,1.0],"children":[2]},{"rotation":[0,0,0.3826834323650898,0.9238795325112867],"children":[3]},{"rotation":[0,0,-0.3826834323650898,0.9238795325112867],"children":[4]},{"scale":[1e8,1.0,1.0],"children":[5]},{"scale":[1e8,1.0,1.0],"mesh":0}"#;
    assert_ok_pair("repro_1a_6node_with_n", repro_1a_6node, Some([0.0, 0.0, 1.0]), 1, [0, 2, 1], Some([0.0, 0.0, 1.0]));
    assert_ok_pair("repro_1a_6node_no_n", repro_1a_6node, None, 1, [0, 2, 1], None);

    // 2. Reproducer 1B: 2-node S * R(q) transpose symmetry across -1e-15, -1e-20, -1e-200,
    //    and -5e-324 subnormal, plus non-axis equal-pair row scaling, extreme upper/lower
    //    triangular matrices, and S1 * R * S2 vs Python exact-rational (A^-1)^T oracle.
    let q1_w = 0.5_f64.sqrt();
    let sr_cases: [(&str, &str, [f32; 3], [f64; 3]); 5] = [
        (
            "sr_neg_1e-15",
            "[-1e-15,1.0,1.0]",
            [0.0, 0.0, 1.0],
            [-1.0, -2.802_873_655_098_35e-17, 5.775_770_107_592_131e-16],
        ),
        (
            "sr_neg_1e-20",
            "[-1e-20,1.0,1.0]",
            [0.0, 0.0, 1.0],
            [-1.0, -2.802_873_655_098_347_6e-22, 5.775_770_107_592_131_6e-21],
        ),
        (
            "sr_neg_1e-200",
            "[-1e-200,1.0,1.0]",
            [0.0, 0.0, 1.0],
            [-1.0, -2.802_873_655_098_349_4e-202, 5.775_770_107_592_131e-201],
        ),
        ("sr_neg_5e-324_subnormal", "[-5e-324,1.0,1.0]", [0.0, 0.0, 1.0], [-1.0, 0.0, 0.0]),
        (
            "sr_pair_neg_1e-200",
            "[-1e-200,1e-200,1.0]",
            [0.0, 0.0, 1.0],
            [-0.999_607_426_255_956_3, -0.028_017_733_204_934_86, 5.773_502_691_896_258e-201],
        ),
    ];
    for (label, scale_json, in_n, exp_n) in sr_cases {
        let sr_nodes =
            format!(r#"{{"scale":{scale_json},"children":[1]}},{{"rotation":[0.3,0.4,0.5,{q1_w}],"mesh":0}}"#);
        assert_ok_pair(label, &sr_nodes, Some(in_n), 1, [0, 2, 1], Some(exp_n));
        assert_ok_pair(&format!("{label}_no_n"), &sr_nodes, None, 1, [0, 2, 1], None);

        // Verify transpose symmetry against R(q) * S.
        let rs_nodes =
            format!(r#"{{"rotation":[0.3,0.4,0.5,{q1_w}],"children":[1]}},{{"scale":{scale_json},"mesh":0}}"#);
        assert_ok_pair(&format!("{label}_transpose_rs"), &rs_nodes, None, 1, [0, 2, 1], None);
    }

    // Extreme upper & lower triangular matrices: zero intermediate FP underflow in exact i32 exponent space.
    // Column-major U = [[1e-300, 1e300, 0], [0, 1e300, 0], [0, 0, 1]].
    let upper_tri = r#"{"matrix":[1e-300,0,0,0, 1e300,1e300,0,0, 0,0,1,0, 0,0,0,1],"mesh":0}"#;
    let inv_sqrt2 = std::f64::consts::FRAC_1_SQRT_2;
    assert_ok_pair("upper_tri_nx", upper_tri, Some([1.0, 0.0, 0.0]), 0, [0, 1, 2], Some([inv_sqrt2, -inv_sqrt2, 0.0]));
    assert_ok_pair("upper_tri_ny", upper_tri, Some([0.0, 1.0, 0.0]), 0, [0, 1, 2], Some([0.0, 1.0, 0.0]));
    assert_ok_pair("upper_tri_nz", upper_tri, Some([0.0, 0.0, 1.0]), 0, [0, 1, 2], Some([0.0, 0.0, 1.0]));

    // Column-major L = U^T = [[1e-300, 0, 0], [1e300, 1e300, 0], [0, 0, 1]].
    let lower_tri = r#"{"matrix":[1e-300,1e300,0,0, 0,1e300,0,0, 0,0,1,0, 0,0,0,1],"mesh":0}"#;
    assert_ok_pair("lower_tri_nx", lower_tri, Some([1.0, 0.0, 0.0]), 0, [0, 1, 2], Some([1.0, 0.0, 0.0]));
    assert_ok_pair("lower_tri_ny", lower_tri, Some([0.0, 1.0, 0.0]), 0, [0, 1, 2], Some([-1.0, 0.0, 0.0]));
    assert_ok_pair("lower_tri_nz", lower_tri, Some([0.0, 0.0, 1.0]), 0, [0, 1, 2], Some([0.0, 0.0, 1.0]));

    // 3-scale triangular staircase U3 = [[1e-300, 1, 0], [0, 1, 1e300], [0, 0, 1e300]] and L3 = U3^T,
    // plus sparse-zero 3-node chain Rx(45)*Rz(45)*diag(-1e-200,1,1e200) and its exact transpose.
    let inv_sqrt3 = 1.0_f64 / 3.0_f64.sqrt();
    let u3_tri = r#"{"matrix":[1e-300,0,0,0, 1,1,0,0, 0,1e300,1e300,0, 0,0,0,1],"mesh":0}"#;
    assert_ok_pair("u3_tri_nx", u3_tri, Some([1.0, 0.0, 0.0]), 0, [0, 1, 2], Some([inv_sqrt3, -inv_sqrt3, inv_sqrt3]));
    assert_ok_pair("u3_tri_ny", u3_tri, Some([0.0, 1.0, 0.0]), 0, [0, 1, 2], Some([0.0, inv_sqrt2, -inv_sqrt2]));
    let l3_tri = r#"{"matrix":[1e-300,1,0,0, 0,1,1e300,0, 0,0,1e300,0, 0,0,0,1],"mesh":0}"#;
    assert_ok_pair("l3_tri_nx", l3_tri, Some([1.0, 0.0, 0.0]), 0, [0, 1, 2], Some([1.0, 0.0, 0.0]));
    assert_ok_pair("l3_tri_ny", l3_tri, Some([0.0, 1.0, 0.0]), 0, [0, 1, 2], Some([-1.0, 1e-300, 0.0]));

    let rx_rz_s = r#"{"rotation":[0.3826834323650898,0,0,0.9238795325112867],"children":[1]},{"rotation":[0,0,0.3826834323650898,0.9238795325112867],"children":[2]},{"scale":[-1e-200,1.0,1e200],"mesh":0}"#;
    assert_ok_pair("rx_rz_s_nx", rx_rz_s, Some([1.0, 0.0, 0.0]), 1, [0, 2, 1], Some([-inv_sqrt2, -0.5, -0.5]));
    assert_ok_pair("rx_rz_s_nz", rx_rz_s, Some([0.0, 0.0, 1.0]), 1, [0, 2, 1], Some([0.0, -inv_sqrt2, inv_sqrt2]));
    let s_rzm_rxm = r#"{"scale":[-1e-200,1.0,1e200],"children":[1]},{"rotation":[0,0,-0.3826834323650898,0.9238795325112867],"children":[2]},{"rotation":[-0.3826834323650898,0,0,0.9238795325112867],"mesh":0}"#;
    assert_ok_pair("s_rzm_rxm_nx", s_rzm_rxm, Some([1.0, 0.0, 0.0]), 1, [0, 2, 1], Some([-1.0, -1e-200, 0.0]));
    assert_ok_pair("s_rzm_rxm_nz", s_rzm_rxm, Some([0.0, 0.0, 1.0]), 1, [0, 2, 1], Some([-1.0, 1e-200, 0.0]));

    // Two-sided S1 * R * S2: diag(1e-200, 1, 1) * R * diag(1e200, 1, 1) and reflected pair variant.
    let s1_r_s2_pos = format!(
        r#"{{"scale":[1e-200,1.0,1.0],"children":[1]}},{{"rotation":[0.3,0.4,0.5,{q1_w}],"children":[2]}},{{"scale":[1e200,1.0,1.0],"mesh":0}}"#
    );
    assert_ok_pair(
        "s1_r_s2_pos_nz",
        &s1_r_s2_pos,
        Some([0.0, 0.0, 1.0]),
        0,
        [0, 1, 2],
        Some([1.0, -2.802_873_655_098_349e-202, 5.775_770_107_592_131e-201]),
    );
    assert_ok_pair(
        "s1_r_s2_pos_nx",
        &s1_r_s2_pos,
        Some([1.0, 0.0, 0.0]),
        0,
        [0, 1, 2],
        Some([1.0, 5.261_704_339_925_264e-200, -1.476_030_138_606_878_2e-200]),
    );

    let s1_r_s2_refl = format!(
        r#"{{"scale":[-1e-200,1e-200,1.0],"children":[1]}},{{"rotation":[0.3,0.4,0.5,{q1_w}],"children":[2]}},{{"scale":[1e200,1.0,1.0],"mesh":0}}"#
    );
    assert_ok_pair(
        "s1_r_s2_refl_nx",
        &s1_r_s2_refl,
        Some([1.0, 0.0, 0.0]),
        1,
        [0, 2, 1],
        Some([-0.186_710_413_777_812_78, 0.982_414_994_483_959_4, -2.755_901_979_278_126e-201]),
    );
    assert_ok_pair(
        "s1_r_s2_refl_nz",
        &s1_r_s2_refl,
        Some([0.0, 0.0, 1.0]),
        1,
        [0, 2, 1],
        Some([-0.999_607_426_255_956_3, -0.028_017_733_204_934_857, 5.773_502_691_896_258e-201]),
    );

    // 3. Reproducers 2A & 2B: validate_affine_matrix row-3 canonicalization to exact [0, 0, 0, 1].
    let repro_2a =
        r#"{"translation":[-2e6,0.0,0.0],"children":[1]},{"matrix":[1,0,0,1e-6, 0,1,0,0, 0,0,1,0, 0,0,0,1],"mesh":0}"#;
    let res_2a =
        assert_ok_pair("repro_2a_with_n", repro_2a, Some([0.0, 0.0, 1.0]), 0, [0, 1, 2], Some([0.0, 0.0, 1.0]));
    let bm_2a = res_2a.mesh().unwrap();
    assert_eq!(bm_2a.mesh.vertex(0), Some([-2_000_000.0, 0.0, 0.0]));
    assert_eq!(bm_2a.mesh.vertex(1), Some([-1_999_999.0, 0.0, 0.0]));
    assert_eq!(bm_2a.mesh.vertex(2), Some([-2_000_000.0, 1.0, 0.0]));
    let res_2a_no_n = assert_ok_pair("repro_2a_no_n", repro_2a, None, 0, [0, 1, 2], None);
    assert_eq!(res_2a_no_n.mesh().unwrap().mesh.vertex(1), Some([-1_999_999.0, 0.0, 0.0]));

    let repro_2b_scale = r#"{"translation":[1000.0,0.0,0.0],"children":[1]},{"matrix":[1,0,0,1e-6, 0,1,0,0, 0,0,1,0, 0,0,0,1],"mesh":0}"#;
    let res_2b_scale = assert_ok_pair("repro_2b_1km_r30", repro_2b_scale, None, 0, [0, 1, 2], None);
    assert_eq!(res_2b_scale.mesh().unwrap().mesh.vertex(0), Some([1000.0, 0.0, 0.0]));
    assert_eq!(res_2b_scale.mesh().unwrap().mesh.vertex(1), Some([1001.0, 0.0, 0.0]));

    let repro_2b_r33 = r#"{"translation":[100.0,0.0,0.0],"children":[1]},{"matrix":[1,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,0,1.000001],"mesh":0}"#;
    let res_2b_r33 = assert_ok_pair("repro_2b_r33", repro_2b_r33, None, 0, [0, 1, 2], None);
    assert_eq!(res_2b_r33.mesh().unwrap().mesh.vertex(0), Some([100.0, 0.0, 0.0]));
    assert_eq!(res_2b_r33.mesh().unwrap().mesh.vertex(1), Some([101.0, 0.0, 0.0]));

    // Matrices exceeding the 1e-6 row-3 tolerance must still fail closed with non_affine_node_matrix.
    let non_affine_cases = [
        ("r30_2e-6", r#"{"matrix":[1,0,0,2e-6, 0,1,0,0, 0,0,1,0, 0,0,0,1],"mesh":0}"#),
        ("r31_neg_2e-6", r#"{"matrix":[1,0,0,0, 0,1,0,-2e-6, 0,0,1,0, 0,0,0,1],"mesh":0}"#),
        ("r32_2e-6", r#"{"matrix":[1,0,0,0, 0,1,0,0, 0,0,1,2e-6, 0,0,0,1],"mesh":0}"#),
        ("r33_1_plus_2e-6", r#"{"matrix":[1,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,0,1.000002],"mesh":0}"#),
    ];
    for (label, nodes_json) in non_affine_cases {
        let (gltf, glb) = make_pair(nodes_json, None);
        for (fmt, bytes) in [("gltf", gltf.as_slice()), ("glb", glb.as_slice())] {
            let mut b = default_budget();
            let err = read_gltf_bytes(bytes, &GltfReadOptions::default(), frame0(), &mut b).unwrap_err();
            assert!(
                matches!(err, MeshBuildError::Io(IoError::Malformed { reason: "non_affine_node_matrix", .. })),
                "{label} ({fmt}): expected non_affine_node_matrix, got {err:?}"
            );
        }
    }
}

#[test]
fn wave6_exact_shewchuk_cofactor_normals() {
    let make_pair = |nodes_json: &str, normal: [f32; 3]| -> (Vec<u8>, Vec<u8>) {
        let mut bin = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for c in p {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        for _ in 0..3 {
            for c in normal {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        let make_json = |uri_field: &str, bin_len: usize| {
            format!(
                r#"{{
                  "asset":{{"version":"2.0"}},
                  "scene":0,"scenes":[{{"nodes":[0]}}],
                  "nodes":[{nodes_json}],
                  "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"NORMAL":1}}}}]}}],
                  "accessors":[
                    {{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}},
                    {{"bufferView":1,"componentType":5126,"count":3,"type":"VEC3"}}
                  ],
                  "bufferViews":[
                    {{"buffer":0,"byteOffset":0,"byteLength":36}},
                    {{"buffer":0,"byteOffset":36,"byteLength":36}}
                  ],
                  "buffers":[{{"byteLength":{bin_len}{uri_field}}}]
                }}"#
            )
        };
        let uri = format!(r#","uri":"data:application/octet-stream;base64,{}""#, encode_b64(&bin));
        let gltf = make_json(&uri, bin.len()).into_bytes();
        let glb = build_glb(make_json("", bin.len()).as_bytes(), Some(&bin));
        (gltf, glb)
    };

    let assert_exact_pair = |label: &str,
                             nodes_json: &str,
                             normal: [f32; 3],
                             exp_neg: u64,
                             exp_tri: [u64; 3],
                             exp_n: [f64; 3],
                             exact_zero_x: bool| {
        let (gltf, glb) = make_pair(nodes_json, normal);
        let mut b_g = default_budget();
        let res_g = read_gltf_bytes(&gltf, &GltfReadOptions::default(), frame0(), &mut b_g).unwrap();
        let mut b_b = default_budget();
        let res_b = read_gltf_bytes(&glb, &GltfReadOptions::default(), frame0(), &mut b_b).unwrap();
        assert_eq!(res_g.canonical_digest(), res_b.canonical_digest(), "{label}: .gltf/.glb digest mismatch");
        for (fmt, res) in [("gltf", &res_g), ("glb", &res_b)] {
            assert_eq!(res.negative_determinant_transforms, exp_neg, "{label} ({fmt}): neg_det mismatch");
            let bm = res.mesh().unwrap();
            assert_eq!(bm.mesh.triangle(0), Some(exp_tri), "{label} ({fmt}): winding mismatch");
            let [nx, ny, nz] = bm.mesh.vertex_attrs().normal.as_ref().unwrap();
            for i in 0..3 {
                let len = (nx[i] * nx[i] + ny[i] * ny[i] + nz[i] * nz[i]).sqrt();
                assert!((len - 1.0).abs() <= 1e-14, "{label} ({fmt}): non-unit normal len={len}");
                if exact_zero_x {
                    assert_eq!(nx[i], 0.0, "{label} ({fmt}): expected exact 0.0 x-component, got {}", nx[i]);
                }
                let err = (nx[i] - exp_n[0]).abs().max((ny[i] - exp_n[1]).abs()).max((nz[i] - exp_n[2]).abs());
                assert!(
                    err <= 1e-14,
                    "{label} ({fmt}): normal err={err:e} > 1e-14 (got=[{}, {}, {}], exp={exp_n:?})",
                    nx[i],
                    ny[i],
                    nz[i]
                );
            }
        }
    };

    // 1. zero_cancel_1e170 (reviewer W6 reproducer 1): non-axis normal [0.6, 0.8, 0.0] on 1e±170 upper triangular.
    assert_exact_pair(
        "zero_cancel_1e170",
        r#"{"matrix":[1e-170,0,0,0, 1e170,1e170,0,0, 1e170,1e170,1e-170,0, 0,0,0,1],"mesh":0}"#,
        [0.6, 0.8, 0.0],
        0,
        [0, 1, 2],
        [0.514_495_761_440_533_5, -0.514_495_761_440_533_5, -0.685_994_331_550_524_7],
        false,
    );

    // 2. zero_cancel_1e160_subnormal (reviewer W6 reproducer 2): same structure at 1e±160.
    assert_exact_pair(
        "zero_cancel_1e160_subnormal",
        r#"{"matrix":[1e-160,0,0,0, 1e160,1e160,0,0, 1e160,1e160,1e-160,0, 0,0,0,1],"mesh":0}"#,
        [0.6, 0.8, 0.0],
        0,
        [0, 1, 2],
        [0.514_495_761_440_533_5, -0.514_495_761_440_533_5, -0.685_994_331_550_524_7],
        false,
    );

    // 3. pure_trs_rz45_1e200 (reviewer W6 reproducer 3): 2-node pure-TRS scale -> rot_z(45 deg).
    assert_exact_pair(
        "pure_trs_rz45_1e200",
        r#"{"scale":[1e200,1e-200,1e150],"children":[1]},{"rotation":[0,0,0.38268343236508995,0.9238795325112871],"mesh":0}"#,
        [0.5, -0.5, 0.707_106_77],
        0,
        [0, 1, 2],
        [1.000_000_017_114_271_5e-50, 0.0, 1.0],
        false,
    );

    // 4. upper_block_1e170 (reviewer W6 reproducer 4): 2x2 + 1x1 upper triangular block at 1e±170.
    assert_exact_pair(
        "upper_block_1e170",
        r#"{"matrix":[1e170,0,0,0, 1e170,1e-170,0,0, 0,0,1e170,0, 0,0,0,1],"mesh":0}"#,
        [0.5, 0.5, 0.707_106_77],
        0,
        [0, 1, 2],
        [0.577_350_275_776_911_8, 0.0, 0.816_496_576_269_811_3],
        false,
    );

    // 5. Mode A (challenger W6-1A): 2-node pure-TRS det=-1.0, 1-node exact det=-1.0 matrix,
    //    and subnormal degradation sweep p = 535, 540, 550 with diagonal normal [0.57735026; 3].
    let n_diag = [0.577_350_26_f32; 3];
    let s_neg900 = 2.0_f64.powi(-900);
    let s_pos500 = 2.0_f64.powi(500);
    let s_neg_pos400 = -2.0_f64.powi(400);
    let w6_1a_trs = format!(
        r#"{{"scale":[{s_neg900:.17e},{s_pos500:.17e},{s_neg_pos400:.17e}],"children":[1]}},{{"rotation":[0,0,0.38268343236508995,0.9238795325112871],"mesh":0}}"#
    );
    assert_exact_pair(
        "w6_1a_trs_det_neg1",
        &w6_1a_trs,
        n_diag,
        1,
        [0, 2, 1],
        [0.0, 1.115_617_790_989_471_7e-30, -1.0],
        false,
    );
    let w6_1a_mat = format!(
        r#"{{"matrix":[{s_neg900:.17e},{s_pos500:.17e},0,0, 0,{s_pos500:.17e},0,0, 0,0,{s_neg_pos400:.17e},0, 0,0,0,1],"mesh":0}}"#
    );
    assert_exact_pair(
        "w6_1a_mat_det_neg1",
        &w6_1a_mat,
        n_diag,
        1,
        [0, 2, 1],
        [0.0, 7.888_609_052_210_118e-31, -1.0],
        true,
    );
    for p in [535_i32, 540, 550] {
        let a = 2.0_f64.powi(-p);
        let b = 2.0_f64.powi(p);
        let c = 2.0_f64.powi(p - 10);
        let nodes =
            format!(r#"{{"matrix":[{a:.17e},{b:.17e},0,0, 0,{b:.17e},0,0, 0,0,{c:.17e},0, 0,0,0,1],"mesh":0}}"#);
        assert_exact_pair(
            &format!("w6_1a_subnorm_p{p}"),
            &nodes,
            n_diag,
            0,
            [0, 1, 2],
            [0.0, 0.000_976_562_034_339_045_8, 0.999_999_523_163_182_9],
            true,
        );
    }

    // 6. Mode B (challenger W6-1B): mild-scale coupled Dd absorption k = 43, 50, 55, 60.
    for k in [43_i32, 50, 55, 60] {
        let a = 1.5 * 2.0_f64.powi(-k);
        let b = 1.5 * 2.0_f64.powi(k);
        let c = 2.0_f64.powi(k);
        let nodes =
            format!(r#"{{"matrix":[{a:.17e},{b:.17e},0,0, 0,{b:.17e},0,0, {c:.17e},0,{c:.17e},0, 0,0,0,1],"mesh":0}}"#);
        assert_exact_pair(
            &format!("w6_1b_absorb_k{k}"),
            &nodes,
            n_diag,
            0,
            [0, 1, 2],
            [0.0, 0.554_700_196_225_229_1, 0.832_050_294_337_843_7],
            true,
        );
    }

    // 7. Mode C (challenger W6-1C): 2^-R amplification of 106-bit division residual across
    //    s = 2^-64, -2^-64, 2^-110, 2^-120, -2^-120, 2^-664 (exact zero x-component!).
    let exp_w6_1c = [0.0, 0.447_213_595_499_957_9, 0.894_427_190_999_915_9];
    for (label, s, exp_neg, exp_tri) in [
        ("w6_1c_pos_2m64", 2.0_f64.powi(-64), 0_u64, [0_u64, 1, 2]),
        ("w6_1c_neg_2m64", -2.0_f64.powi(-64), 1, [0, 2, 1]),
        ("w6_1c_pos_2m110", 2.0_f64.powi(-110), 0, [0, 1, 2]),
        ("w6_1c_pos_2m120", 2.0_f64.powi(-120), 0, [0, 1, 2]),
        ("w6_1c_neg_2m120", -2.0_f64.powi(-120), 1, [0, 2, 1]),
        ("w6_1c_pos_2m664", 2.0_f64.powi(-664), 0, [0, 1, 2]),
    ] {
        let nodes = format!(
            r#"{{"scale":[{s:.17e},1.0,1.0],"children":[1]}},{{"matrix":[1,2,-1,0, 2,5,1,0, 3,4,-2,0, 0,0,0,1],"mesh":0}}"#
        );
        assert_exact_pair(label, &nodes, [0.0, 1.0, 0.0], exp_neg, exp_tri, exp_w6_1c, true);
    }
}
