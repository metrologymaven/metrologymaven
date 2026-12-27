//! Integration tests for `fid_io_mesh::off` (Princeton / Geomview ASCII OFF).
//!
//! Covers E2E contracts `T1-D5B-05`, `T2-D5B-05`, `D-068` Rules 2-5, `D-071`,
//! exact single-rounding SI conversion (`<= 0.01 pm`), all 8 OFF variants, bit-identical
//! round-trip writer, `fid-io-reg` import/replay + export conformance, and the full
//! hostile/adversarial threat matrix.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{CValue, Digest as CanonDigest};
use fid_geo_frame::LengthUnit;
use fid_geo_types::{FrameRef, Mesh};
use fid_io_mesh::off::{
    export_mesh_off_command, import_mesh_off_command, off_command_defs, off_format_id, read_off_bytes,
    read_off_bytes_with_options, register_off, write_off, write_off_bytes, OffExportOptions, OffReadOptions,
    OffVariant, MAX_OFF_LINE_BYTES,
};
use fid_io_mesh::ply::PLY_POINT_SET_ELEMENT_TYPE;
use fid_io_mesh::stl::{decode_staged_mesh_payload, STL_ELEMENT_TYPE};
use fid_io_mesh::{BuiltGeometry, MeshBuildError, MeshBuilder, ScalarColumn, SourcePrecision};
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
use fid_io_reg::{Budget, IoError, LimitKind, LimitRequest, Position, Principal};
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

fn tight_budget(bytes: Option<u64>, elements: Option<u64>, alloc: Option<u64>) -> Budget {
    let req = LimitRequest { bytes, elements, depth: None, alloc, wall_ms: None };
    Budget::new(Principal::Agent, &req).unwrap()
}

/// Synthetic 6-quad 100 mm cube in ASCII OFF (`T1-D5B-05`).
const CUBE_6_QUADS_MM: &str = "\
OFF
# Synthetic 100 mm cube with 6 quad faces
8 6 12
0 0 0
100 0 0
100 100 0
0 100 0
0 0 100
100 0 100
100 100 100
0 100 100
4 0 3 2 1
4 4 5 6 7
4 0 1 5 4
4 2 3 7 6
4 1 2 6 5
4 3 0 4 7
";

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
        let base = std::env::temp_dir().join(format!("fid-io-mesh-off-{}-{tag}", std::process::id()));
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
    let ns = Uuid::parse("55555555-3333-5444-8555-666666666666").unwrap();
    let mut reg = ElementTypeRegistry::new();
    let schema = CValue::Obj(BTreeMap::from([("type".to_string(), CValue::Str("object".to_string()))]));
    reg.register(ElementTypeDef::new(STL_ELEMENT_TYPE, schema.clone(), "mesh").unwrap()).unwrap();
    reg.register(ElementTypeDef::new(PLY_POINT_SET_ELEMENT_TYPE, schema, "point_set").unwrap()).unwrap();
    let imp_cmd = import_mesh_off_command().unwrap();
    let imp_id = imp_cmd.command_id().unwrap();
    register_import_events(&mut reg, &[&import_file_id().unwrap(), &imp_id]).unwrap();
    let mut tree = Tree::new(ns, Arc::new(reg)).unwrap();
    let run = fid_project::uuid_v5(&ns, b"off-test-run").to_string();
    let s1 = fid_project::uuid_v5(&ns, b"off-test-s1").to_string();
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
    PrincipalCommit { kind: PrincipalKind::Agent, commit: CanonDigest([0x91; 32]), on_behalf_of_commit: None }
}

// ------------------------------------------------------------------ T1-D5B-05 parity, variants & round-trip

#[test]
fn t1_d5b_05_six_quad_cube_single_rounding_si_and_golden_digest() {
    let mut b1 = default_budget();
    let res = read_off_bytes(CUBE_6_QUADS_MM.as_bytes(), LengthUnit::Mm, frame0(), &mut b1).unwrap();
    assert_eq!(res.variant, OffVariant::Off);
    assert_eq!(res.unit.unit(), LengthUnit::Mm);
    assert_eq!(res.unit.source(), UnitSource::Caller);
    assert_eq!(res.triangulated_faces, 6);
    assert_eq!(res.dropped_face_colours, 0);
    assert_eq!(res.comments.len(), 1);
    assert_eq!(res.comments[0].as_display().to_string(), "Synthetic 100 mm cube with 6 quad faces");

    let bm = res.mesh().unwrap();
    assert_eq!(bm.source_precision, SourcePrecision::F64);
    assert_eq!(bm.counts.vertices, 8);
    assert_eq!(bm.counts.faces, 12);
    assert_eq!(bm.counts.degenerate_faces, 0);
    assert_eq!(bm.counts.non_manifold_edges, 0);
    assert_eq!(bm.counts.unreferenced_vertices, 0);
    assert!(bm.mesh.facts().closed);
    assert!(bm.mesh.facts().oriented);

    // Exact single-rounding SI check (<= 0.01 pm = 1e-14 m; actually exact to 0 ULP via to_metres).
    assert_eq!(bm.mesh.vertex(1).unwrap()[0], to_metres(100.0, LengthUnit::Mm).unwrap());
    assert!((bm.mesh.vertex(6).unwrap()[2] - 0.1).abs() <= 1e-14);

    // Verify single-rounding vs double-rounding on tricky decimal values (e.g. 0.3 mm, 7.1 in).
    let tricky = "OFF\n3 1 0\n0.3 7.1 19.7\n1 0 0\n0 1 0\n3 0 1 2\n";
    let mut bt_mm = default_budget();
    let rm = read_off_bytes(tricky.as_bytes(), LengthUnit::Mm, frame0(), &mut bt_mm).unwrap();
    let p_mm = rm.mesh().unwrap().mesh.vertex(0).unwrap();
    assert_eq!(p_mm[0].to_bits(), to_metres(0.3, LengthUnit::Mm).unwrap().to_bits());
    assert_eq!(p_mm[1].to_bits(), to_metres(7.1, LengthUnit::Mm).unwrap().to_bits());
    assert_eq!(p_mm[2].to_bits(), to_metres(19.7, LengthUnit::Mm).unwrap().to_bits());

    let mut bt_in = default_budget();
    let ri = read_off_bytes(tricky.as_bytes(), LengthUnit::In, frame0(), &mut bt_in).unwrap();
    let p_in = ri.mesh().unwrap().mesh.vertex(0).unwrap();
    assert_eq!(p_in[0].to_bits(), to_metres(0.3, LengthUnit::In).unwrap().to_bits());
    assert_eq!(p_in[1].to_bits(), to_metres(7.1, LengthUnit::In).unwrap().to_bits());

    // Deterministic D0 digest pinned across repeated reads & CRLF / single-line equivalents.
    let d1 = res.canonical_digest();
    let crlf = CUBE_6_QUADS_MM.replace('\n', "\r\n");
    let mut b2 = default_budget();
    let r2 = read_off_bytes(crlf.as_bytes(), LengthUnit::Mm, frame0(), &mut b2).unwrap();
    const GOLDEN_T1_D5B_05: &str = "sha256:ab97a30f1fb0aea7a9377bea1c51c3f73ef2450b65372e58ab9937dd1db3513d";
    assert_eq!(d1, r2.canonical_digest());
    assert_eq!(d1.to_string(), GOLDEN_T1_D5B_05);
}

#[test]
fn off_all_variants_noff_coff_cnoff_stoff_single_line_and_point_set() {
    // NOFF with non-unit normals (5-digit rounded 0.57735 -> renormalized to f64 unit within 1e-12!).
    let noff = "NOFF\n3 1 0\n0 0 0 0.57735 0.57735 0.57735\n1 0 0 0 0 2\n0 1 0 0 3 0\n3 0 1 2 0.2 0.4 0.6\n";
    let mut b = default_budget();
    let rn = read_off_bytes(noff.as_bytes(), LengthUnit::M, frame0(), &mut b).unwrap();
    assert_eq!(rn.variant, OffVariant::Noff);
    assert_eq!(rn.dropped_face_colours, 1);
    let [nx, ny, nz] = rn.mesh().unwrap().mesh.vertex_attrs().normal.as_ref().unwrap();
    for i in 0..3 {
        let len = (nx[i] * nx[i] + ny[i] * ny[i] + nz[i] * nz[i]).sqrt();
        assert!((len - 1.0).abs() < 1e-12);
    }

    // COFF with float RGBA colours.
    let coff_f = "COFF\n3 1 0\n0 0 0 1.0 0.5 0.0 0.5\n1 0 0 0.0 1.0 0.0 1.0\n0 1 0 0.0 0.0 1.0 0.0\n3 0 1 2 7\n";
    let mut b = default_budget();
    let rc = read_off_bytes(coff_f.as_bytes(), LengthUnit::M, frame0(), &mut b).unwrap();
    assert_eq!(rc.variant, OffVariant::Coff);
    assert_eq!(rc.dropped_face_colours, 1);
    assert_eq!(
        rc.mesh().unwrap().mesh.vertex_attrs().colour.as_ref().unwrap().as_slice(),
        &[[255, 128, 0], [0, 255, 0], [0, 0, 255]]
    );
    assert_eq!(rc.mesh().unwrap().custom_attrs.get("alpha"), Some(&ScalarColumn::U8(vec![128, 255, 0])));

    // CNOFF (row order per off.5: x y z nx ny nz r g b) + STCNOFF (+ u v).
    let stcnoff = "STCNOFF\n3 1 0\n0 0 0 0 0 1 255 0 0 0.0 0.0\n1 0 0 0 0 1 0 255 0 1.0 0.0\n0 1 0 0 0 1 0 0 255 0.0 1.0\n3 0 1 2\n";
    let mut b = default_budget();
    let rs = read_off_bytes(stcnoff.as_bytes(), LengthUnit::M, frame0(), &mut b).unwrap();
    assert_eq!(rs.variant, OffVariant::Stcnoff);
    let sm = rs.mesh().unwrap();
    assert!(sm.mesh.vertex_attrs().normal.is_some());
    assert_eq!(sm.mesh.vertex_attrs().colour.as_ref().unwrap().as_slice(), &[[255, 0, 0], [0, 255, 0], [0, 0, 255]]);
    assert_eq!(sm.custom_attrs.get("u"), Some(&ScalarColumn::F64(vec![0.0, 1.0, 0.0])));
    assert_eq!(sm.custom_attrs.get("v"), Some(&ScalarColumn::F64(vec![0.0, 0.0, 1.0])));

    // STOFF changes canonical digest when u/v changes.
    let stoff1 = "STOFF\n3 1 0\n0 0 0 0.1 0.2\n1 0 0 0.3 0.4\n0 1 0 0.5 0.6\n3 0 1 2\n";
    let stoff2 = "STOFF\n3 1 0\n0 0 0 0.1 0.2\n1 0 0 0.3 0.4\n0 1 0 0.5 0.7\n3 0 1 2\n";
    let mut b1 = default_budget();
    let mut b2 = default_budget();
    let d1 = read_off_bytes(stoff1.as_bytes(), LengthUnit::M, frame0(), &mut b1).unwrap().canonical_digest();
    let d2 = read_off_bytes(stoff2.as_bytes(), LengthUnit::M, frame0(), &mut b2).unwrap().canonical_digest();
    assert_ne!(d1, d2);

    // Single-line header `OFF 3 1 0\n`.
    let single = "OFF 3 1 0\n0 0 0\n1 0 0\n0 1 0\n3 0 1 2\n";
    let mut b = default_budget();
    let r1 = read_off_bytes(single.as_bytes(), LengthUnit::M, frame0(), &mut b).unwrap();
    assert_eq!(r1.mesh().unwrap().counts.faces, 1);

    // Vertex-only OFF (n_faces == 0) -> BuiltGeometry::PointSet.
    let pts_only = "OFF\n2 0 0\n0.5 1.5 2.5\n-1.0 0.0 3.0\n";
    let mut b = default_budget();
    let rp = read_off_bytes(pts_only.as_bytes(), LengthUnit::M, frame0(), &mut b).unwrap();
    assert!(matches!(rp.built, BuiltGeometry::PointSet(_)));
    assert_eq!(rp.built.counts().vertices, 2);
    assert_eq!(rp.built.counts().faces, 0);
}

#[test]
fn off_writer_bit_identical_round_trip_negative_zero_and_atomic_failure() {
    let mut b0 = default_budget();
    let pos = fid_io_reg::Position::byte(0);
    let mut mb = MeshBuilder::new(SourcePrecision::F64);
    let pts = [
        [-0.0, 0.123_456_789_012_345_68, 1.0 / 3.0],
        [10.987_654_321_098_765, -0.0, -7.125],
        [0.0, 1.0, -0.000_000_123_456_789],
    ];
    let colours = [[255, 10, 20], [30, 200, 40], [50, 60, 240]];
    for (p, c) in pts.iter().zip(colours) {
        mb.push_vertex(*p, &mut b0, pos).unwrap();
        mb.attrs_mut().push_normal([0.0, 0.0, 1.0], &mut b0, pos).unwrap();
        mb.attrs_mut().push_colour(c, &mut b0, pos).unwrap();
    }
    mb.push_face_u64([0, 1, 2], &mut b0, pos).unwrap();
    let mesh = mb.build_mesh(frame0(), &mut b0, pos).unwrap().mesh;

    let (bytes, sum) = write_off_bytes(&mesh, &OffExportOptions::default()).unwrap();
    assert_eq!(sum.variant, OffVariant::Cnoff);
    assert_eq!(sum.vertices, 3);
    assert_eq!(sum.faces, 1);
    let text = std::str::from_utf8(&bytes).unwrap();
    assert!(text.starts_with("CNOFF\n3 1 0\n"));
    assert!(text.contains("-0 "), "-0.0 must be preserved in text: {text}");

    // Bit-identical f64 round-trip in metres (including -0.0 sign bit!).
    let mut b1 = default_budget();
    let rt = read_off_bytes(&bytes, LengthUnit::M, frame0(), &mut b1).unwrap();
    let rm = rt.mesh().unwrap();
    for i in 0..3 {
        let a = mesh.vertex(i).unwrap();
        let c = rm.mesh.vertex(i).unwrap();
        assert_eq!(a.map(f64::to_bits), c.map(f64::to_bits), "v[{i}]");
    }
    assert_eq!(rm.mesh.vertex_attrs().colour.as_ref().unwrap().as_slice(), &colours);

    // Digest normalizes -0.0 == +0.0!
    let pos_text = text.replace("-0 ", "0 ");
    let mut b2 = default_budget();
    let rt_pos = read_off_bytes(pos_text.as_bytes(), LengthUnit::M, frame0(), &mut b2).unwrap();
    assert_eq!(rt.canonical_digest(), rt_pos.canonical_digest());

    // Atomic writer failure on overflow in Um: 0 bytes written!
    let huge =
        Mesh::from_points(frame0(), &[[1e305, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], &[[0, 1, 2]]).unwrap();
    let mut sink = VecSink(Vec::new());
    let err = write_off(&huge, &OffExportOptions { unit: LengthUnit::Um, ..OffExportOptions::default() }, &mut sink)
        .unwrap_err();
    assert!(matches!(err, IoError::Malformed { reason: "non_finite_coordinate", .. }));
    assert!(sink.0.is_empty());
}

#[test]
fn fid_io_reg_off_unit_required_replay_and_export_conformance() {
    let mut reg = Registry::new();
    register_off(&mut reg).unwrap();
    let tmp = TmpRoots::new("env_kit");
    fs::write(tmp.in_dir().join("cube.off"), CUBE_6_QUADS_MM.as_bytes()).unwrap();
    let roots = tmp.roots();
    let (mut tree, ns) = setup_project();
    let cmd = import_mesh_off_command().unwrap();

    // Missing unit MUST fail closed with UnitRequired!
    {
        let env = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree, ns);
        let err = cmd.prepare(&env, &ImportParams::new("root://in/cube.off"), None).unwrap_err();
        assert!(matches!(err, ImportError::Io(IoError::UnitRequired)), "got {err:?}");
    }

    // With explicit unit = Mm: commit, report counts, staged mesh, exact ReplayOutcome::Identical!
    let mut blobs = MemoryBlobs::default();
    let tree_before = tree.clone();
    let env = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree, ns);
    let mut params = ImportParams::new("root://in/cube.off");
    params.unit = Some(LengthUnit::Mm);
    let prepared = cmd.prepare(&env, &params, Some(&mut blobs as &mut dyn BlobSink)).unwrap();
    let recorded = prepared.events().to_vec();
    let out = prepared.commit(&mut tree).unwrap();
    let counts = out.report.entity_counts();
    assert_eq!(counts.get(&TypeName::new("mesh.vertex").unwrap()).copied(), Some(8));
    assert_eq!(counts.get(&TypeName::new("mesh.face").unwrap()).copied(), Some(12));
    assert_eq!(counts.get(&TypeName::new("mesh.triangulated_face").unwrap()).copied(), Some(6));

    let renv = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree_before, ns);
    assert_eq!(cmd.replay(&renv, &out.event, &recorded).unwrap(), ReplayOutcome::Identical);

    let el = tree.element(&out.event.entities[0]).unwrap();
    let digest = el.slots().get(&tree.active_stage()).unwrap().digest.unwrap();
    let mut bm = default_budget();
    let mat = decode_staged_mesh_payload(blobs.blobs.get(&digest).unwrap(), LengthUnit::Mm, frame0(), &mut bm).unwrap();
    assert_eq!(mat.triangle_count(), 12);

    // Exact byte-limit check: proves OffReader NEVER double-charges input bytes!
    {
        let mut p_lim = ImportParams::new("root://in/cube.off");
        p_lim.unit = Some(LengthUnit::Mm);
        let mut env_b = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree_before, ns);
        env_b.limits.bytes = Some(CUBE_6_QUADS_MM.len() as u64);
        cmd.prepare(&env_b, &p_lim, None).unwrap();

        // Single-line `OFF 3 1 0\n` imports cleanly via named import.mesh_off@1!
        fs::write(tmp.in_dir().join("single.off"), b"OFF 3 1 0\n0 0 0\n1 0 0\n0 1 0\n3 0 1 2\n").unwrap();
        let mut p_single = ImportParams::new("root://in/single.off");
        p_single.unit = Some(LengthUnit::M);
        let env_s = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree_before, ns);
        cmd.prepare(&env_s, &p_single, None).unwrap();
    }

    // Export conformance kit for export.mesh_off@1 using a mesh with normals + colours so
    // unit, normals, and colours options all change the exported output!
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
    let conf_mesh = mb_conf.build_mesh(frame0(), &mut b_conf, pos0).unwrap().mesh;

    let defs = off_command_defs(&reg).unwrap();
    assert_eq!(format!("{}@{}", defs[0].id, defs[0].major), "import.mesh_off@1");
    assert_eq!(format!("{}@{}", defs[1].id, defs[1].major), "export.mesh_off@1");
    let (exp_off, _) = write_off_bytes(&conf_mesh, &OffExportOptions::default()).unwrap();
    let sha = Digest::from_bytes(Sha256::digest(&exp_off).into());
    let source = SourceRef::One("55555555-3333-5444-8555-666666666666".to_string());
    let default_opts = CValue::Obj(BTreeMap::new());
    let variants = vec![
        fid_canon::parse(b"{\"unit\":\"mm\"}").unwrap(),
        fid_canon::parse(b"{\"normals\":false}").unwrap(),
        fid_canon::parse(b"{\"colours\":false}").unwrap(),
        fid_canon::parse(b"{\"normals\":\"yes\"}").unwrap(),
        fid_canon::parse(b"{\"unknown\":1}").unwrap(),
    ];
    let fx = export_conformance::Fixture {
        registry: &reg,
        roots: &roots,
        root_id: "out",
        root_dir: &tmp.out_dir(),
        format: &off_format_id().unwrap(),
        file_name: "cube.off",
        source: &source,
        options: &default_opts,
        expected_sha256: &sha,
        option_variants: &variants,
        fail_after: 64,
    };
    export_conformance::check(&export_mesh_off_command().unwrap(), &defs[1], &conf_mesh, &fx).unwrap();

    // Place plain cube via ExportEnv and verify auto-detectable two-line header.
    let exp_env = ExportEnv::new(&reg, &roots, Principal::Agent);
    let ep = ExportParams::new(source, None, "root://out/placed.off");
    export_mesh_off_command().unwrap().prepare(&exp_env, &ep, &mat).unwrap().place().unwrap();
    let placed = fs::read_to_string(tmp.out_dir().join("placed.off")).unwrap();
    assert!(placed.starts_with("OFF\n8 12 0\n"));
}

// ------------------------------------------------------------------ Hostile Matrix (T2-D5B-05 + Explorer 3 §5)

#[test]
fn t2_d5b_05_hostile_off_matrix() {
    // 1. 10_000_000 verts under tight budget -> exact LimitExceeded with 0 alloc!
    let huge_decl = b"OFF\n10000000 0 0\n";
    let mut b = tight_budget(None, Some(1_000), Some(1_000_000));
    let err = read_off_bytes(huge_decl, LengthUnit::M, frame0(), &mut b).unwrap_err();
    assert!(
        matches!(err, MeshBuildError::Io(IoError::LimitExceeded { limit: LimitKind::Elements, .. })),
        "got {err:?}"
    );
    assert_eq!(b.alloc_used(), 0);

    // 2. 1_000_000_000 verts in 25 bytes under DEFAULT budget -> LimitExceeded(Alloc) with 0 alloc!
    let billion = b"OFF\n1000000000 1000000000 0\n";
    let mut b = default_budget();
    let err = read_off_bytes(billion, LengthUnit::M, frame0(), &mut b).unwrap_err();
    assert!(matches!(err, MeshBuildError::Io(IoError::LimitExceeded { limit: LimitKind::Alloc, .. })), "got {err:?}");
    assert_eq!(b.alloc_used(), 0);

    // 3. 1_000_000 verts in 22 bytes under DEFAULT budget -> instant TruncatedFile with 0 alloc (Stage 2)!
    let million_trunc = b"OFF\n1000000 1000000 0\n";
    let mut b = default_budget();
    let err = read_off_bytes(million_trunc, LengthUnit::M, frame0(), &mut b).unwrap_err();
    assert!(matches!(err, MeshBuildError::Io(IoError::TruncatedFile { .. })), "got {err:?}");
    assert_eq!(b.alloc_used(), 0);

    // 4. 2-vertex face (`2 0 1`) -> Malformed(face_too_few_vertices).
    let two_vert = b"OFF\n3 1 0\n0 0 0\n1 0 0\n0 1 0\n2 0 1\n";
    let mut b = default_budget();
    assert!(matches!(
        read_off_bytes(two_vert, LengthUnit::M, frame0(), &mut b),
        Err(MeshBuildError::Io(IoError::Malformed { reason: "face_too_few_vertices", .. }))
    ));

    // 5. Out-of-range face index -> exact MeshBuildError::MalformedFace!
    let oob_face = b"OFF\n3 1 0\n0 0 0\n1 0 0\n0 1 0\n3 0 1 99\n";
    let mut b = default_budget();
    assert_eq!(
        read_off_bytes(oob_face, LengthUnit::M, frame0(), &mut b),
        Err(MeshBuildError::MalformedFace { face: 0, vertex_index: 99, vertex_count: 3 })
    );

    // 6. Truncated stream (missing vertices / missing faces / empty).
    for trunc in [
        b"".as_slice(),
        b"OFF\n".as_slice(),
        b"OFF\n3 1 0\n0 0 0\n1 0 0\n".as_slice(),
        b"OFF\n3 2 0\n0 0 0\n1 0 0\n0 1 0\n3 0 1 2\n".as_slice(),
    ] {
        let mut b = default_budget();
        assert!(matches!(
            read_off_bytes(trunc, LengthUnit::M, frame0(), &mut b),
            Err(MeshBuildError::Io(IoError::TruncatedFile { .. }))
        ));
    }

    // 7. Inf, -Inf, NaN vertex coords -> exact MeshBuildError::NonFiniteVertex!
    for bad in ["inf", "-inf", "NaN"] {
        let doc = format!("OFF\n3 1 0\n0 0 0\n{bad} 0 0\n0 1 0\n3 0 1 2\n");
        let mut b = default_budget();
        assert_eq!(
            read_off_bytes(doc.as_bytes(), LengthUnit::M, frame0(), &mut b),
            Err(MeshBuildError::NonFiniteVertex { vertex: 1 })
        );
    }

    // 8. Missing unit in options API -> UnitRequired!
    let mut b = default_budget();
    assert!(matches!(
        read_off_bytes_with_options(CUBE_6_QUADS_MM.as_bytes(), &OffReadOptions::default(), frame0(), &mut b),
        Err(MeshBuildError::Io(IoError::UnitRequired))
    ));

    // 9. Unsupported variants: 4OFF, nOFF, OFF BINARY, lowercase, headerless, BOM, invalid UTF-8.
    let bad_headers: [(&[u8], &str); 9] = [
        (b"4OFF\n0 0 0\n", "unsupported_off_dimension"),
        (b"C4OFF\n0 0 0\n", "unsupported_off_dimension"),
        (b"nOFF\n0 0 0\n", "unsupported_off_dimension"),
        (b"STnOFF\n0 0 0\n", "unsupported_off_dimension"),
        (b"OFF BINARY\n", "unsupported_off_binary"),
        (b"COFF BINARY\n", "unsupported_off_binary"),
        (b"off\n0 0 0\n", "invalid_off_header"),
        (b"8 6 0\n", "invalid_off_header"),
        (b"\xEF\xBB\xBFOFF\n0 0 0\n", "invalid_off_header"),
    ];
    for (data, expected) in bad_headers {
        let mut b = default_budget();
        let err = read_off_bytes(data, LengthUnit::M, frame0(), &mut b).unwrap_err();
        assert!(
            matches!(err, MeshBuildError::Io(IoError::Malformed { reason, .. }) if reason == expected),
            "expected {expected}, got {err:?}"
        );
    }

    // 10. 100k blank & `#` comment line flood -> hits LimitKind::Elements immediately!
    let mut flood = String::from("OFF\n");
    for _ in 0..100_000 {
        flood.push_str("# comment\n\n");
    }
    let mut b = tight_budget(None, Some(5_000), None);
    assert!(matches!(
        read_off_bytes(flood.as_bytes(), LengthUnit::M, frame0(), &mut b),
        Err(MeshBuildError::Io(IoError::LimitExceeded { limit: LimitKind::Elements, .. }))
    ));

    // 11. Line > MAX_OFF_LINE_BYTES -> line_too_long.
    let mut long_line = String::from("OFF\n# ");
    long_line.push_str(&"a".repeat(MAX_OFF_LINE_BYTES + 16));
    long_line.push('\n');
    let mut b = default_budget();
    assert!(matches!(
        read_off_bytes(long_line.as_bytes(), LengthUnit::M, frame0(), &mut b),
        Err(MeshBuildError::Io(IoError::Malformed { reason: "line_too_long", .. }))
    ));

    // 12. 100k-vertex N-gon -> face_too_many_vertices (checked BEFORE collecting indices!).
    let ngon = b"OFF\n3 1 0\n0 0 0\n1 0 0\n0 1 0\n100000 0 1 2\n";
    let mut b = default_budget();
    assert!(matches!(
        read_off_bytes(ngon, LengthUnit::M, frame0(), &mut b),
        Err(MeshBuildError::Io(IoError::Malformed { reason: "face_too_many_vertices", .. }))
    ));

    // 13. Negative index, decimal comma `1,5`, trailing garbage, invalid face colour count (2),
    //     inconsistent COFF RGB vs RGBA rows, and invalid UTF-8.
    let misc: [(&[u8], &str); 6] = [
        (b"OFF\n3 1 0\n0 0 0\n1 0 0\n0 1 0\n3 0 1 -1\n", "invalid_index"),
        (b"OFF\n3 1 0\n1,5 0 0\n1 0 0\n0 1 0\n3 0 1 2\n", "invalid_float"),
        (b"OFF\n3 1 0\n0 0 0\n1 0 0\n0 1 0\n3 0 1 2\ngarbage\n", "trailing_data"),
        (b"OFF\n3 1 0\n0 0 0\n1 0 0\n0 1 0\n3 0 1 2 1 2\n", "invalid_face_colour"),
        (b"COFF\n2 0 0\n0 0 0 255 0 0\n1 0 0 0 255 0 255\n", "inconsistent_vertex_colour_channels"),
        (b"OFF\n\xFF\xFE\n", "invalid_utf8"),
    ];
    for (data, expected) in misc {
        let mut b = default_budget();
        let err = read_off_bytes(data, LengthUnit::M, frame0(), &mut b).unwrap_err();
        assert!(
            matches!(err, MeshBuildError::Io(IoError::Malformed { reason, .. }) if reason == expected),
            "expected {expected}, got {err:?}"
        );
    }
}

// ------------------------------------------------------------------ Wave 2 Regression Tests (FIX-6b, FIX-7)

#[test]
fn fix6b_off_staged_import_reports_all_unstaged_vertex_attributes() {
    let mut reg = Registry::new();
    register_off(&mut reg).unwrap();
    let tmp = TmpRoots::new("fix6b_off_drops");
    let stcnoff_rgba = "\
STCNOFF
3 1 0
0 0 0 0 0 1 255 0 0 128 0.0 0.0
1 0 0 0 0 1 0 255 0 255 1.0 0.0
0 1 0 0 0 1 0 0 255 0 0.0 1.0
3 0 1 2
";
    let coff_pts_rgba = "\
COFF
2 0 0
0 0 0 255 0 0 64
1 0 0 0 255 0 192
";
    fs::write(tmp.in_dir().join("full.off"), stcnoff_rgba.as_bytes()).unwrap();
    fs::write(tmp.in_dir().join("pts.off"), coff_pts_rgba.as_bytes()).unwrap();
    let roots = tmp.roots();
    let reason = Code::new("property_not_staged").unwrap();

    // 1. STCNOFF with RGBA -> reports normal, colour, alpha, u, v!
    let (mut tree, ns) = setup_project();
    let mut blobs = MemoryBlobs::default();
    let cmd = import_mesh_off_command().unwrap();
    let env = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree, ns);
    let mut params = ImportParams::new("root://in/full.off");
    params.unit = Some(LengthUnit::M);
    let out = cmd.prepare(&env, &params, Some(&mut blobs as &mut dyn BlobSink)).unwrap().commit(&mut tree).unwrap();
    let dropped = out.report.dropped();
    let has_drop = |kind: &str, detail: &str| {
        dropped.iter().any(|d| {
            d.kind == TypeName::new(kind).unwrap()
                && d.reason == reason
                && d.detail.text().as_display().to_string() == detail
        })
    };
    assert!(has_drop("off.vertex_normal", "normal:3"), "missing normal drop in {dropped:?}");
    assert!(has_drop("off.vertex_colour", "colour:3"), "missing colour drop in {dropped:?}");
    assert!(has_drop("off.vertex_property", "alpha:u8"), "missing alpha drop in {dropped:?}");
    assert!(has_drop("off.vertex_property", "u:f64"), "missing u drop in {dropped:?}");
    assert!(has_drop("off.vertex_property", "v:f64"), "missing v drop in {dropped:?}");

    // 2. COFF PointSet (n_faces == 0) with RGBA -> reports colour and alpha!
    let (mut tree2, ns2) = setup_project();
    let mut blobs2 = MemoryBlobs::default();
    let env2 = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree2, ns2);
    let mut params2 = ImportParams::new("root://in/pts.off");
    params2.unit = Some(LengthUnit::M);
    let out2 =
        cmd.prepare(&env2, &params2, Some(&mut blobs2 as &mut dyn BlobSink)).unwrap().commit(&mut tree2).unwrap();
    let dropped2 = out2.report.dropped();
    assert!(dropped2.iter().any(|d| {
        d.kind == TypeName::new("off.vertex_colour").unwrap()
            && d.reason == reason
            && d.detail.text().as_display().to_string() == "colour:2"
    }));
    assert!(dropped2.iter().any(|d| {
        d.kind == TypeName::new("off.vertex_property").unwrap()
            && d.reason == reason
            && d.detail.text().as_display().to_string() == "alpha:u8"
    }));
}

#[test]
fn fix7_off_short_malformed_lines_4noff_bounded_scan_and_zero_alloc_100m() {
    // 1. Complete short malformed OFF files MUST report exact Malformed with line/col (never TruncatedFile!).
    let short_malformed: [(&[u8], u32, &str); 8] = [
        (b"OFF\n3 1 0\n0 0 0\n1 0 0\n0 1 0\n0\n", 6, "face_too_few_vertices"),
        (b"OFF\n1 1 0\n0 0 0\n1 0\n", 4, "face_too_few_vertices"),
        (b"OFF\n3 1 0\n0 0 0\n1 0 0\n0 1 0\n1 0", 6, "face_too_few_vertices"),
        (b"OFF\n1 1 0\n0 0 0\n2 0 0", 4, "face_too_few_vertices"),
        (b"OFF\n1 1 0\n0 0 0\n3 0 0", 4, "face_missing_indices"),
        (b"OFF\n1 0 0\n0 0\n", 3, "invalid_vertex_columns"),
        (b"OFF\n1 0 0\n\xFF\xFE\n", 3, "invalid_utf8"),
        (b"OFF\n1 0 0\nNaN\n", 3, "invalid_vertex_columns"),
    ];
    for (input, exp_line, exp_reason) in short_malformed {
        let mut b = default_budget();
        let err = read_off_bytes(input, LengthUnit::M, frame0(), &mut b).unwrap_err();
        match err {
            MeshBuildError::Io(IoError::Malformed { at: Position { line, col, .. }, reason }) => {
                assert_eq!(reason, exp_reason, "input={input:?}");
                assert_eq!(line, Some(exp_line), "input={input:?}");
                assert_eq!(col, Some(1), "input={input:?}");
            }
            other => panic!("expected Malformed({exp_reason}, line {exp_line}) for {input:?}, got {other:?}"),
        }
    }

    // 2. 100_000_000 verts in 18 bytes under default budget -> TruncatedFile with alloc_used() == 0!
    let hundred_m = b"OFF\n100000000 0 0\n";
    let mut b_100m = default_budget();
    let err_100m = read_off_bytes(hundred_m, LengthUnit::M, frame0(), &mut b_100m).unwrap_err();
    assert!(matches!(err_100m, MeshBuildError::Io(IoError::TruncatedFile { .. })), "got {err_100m:?}");
    assert_eq!(b_100m.alloc_used(), 0);

    // 3. 4nOFF variants -> unsupported_off_dimension.
    for hdr in [
        b"4nOFF\n0 0 0\n".as_slice(),
        b"C4nOFF\n0 0 0\n",
        b"N4nOFF\n0 0 0\n",
        b"ST4nOFF\n0 0 0\n",
        b"STCN4nOFF\n0 0 0\n",
    ] {
        let mut b = default_budget();
        let err = read_off_bytes(hdr, LengthUnit::M, frame0(), &mut b).unwrap_err();
        assert!(
            matches!(err, MeshBuildError::Io(IoError::Malformed { reason: "unsupported_off_dimension", .. })),
            "hdr={hdr:?} got {err:?}"
        );
    }

    // 4. Bounded `\n` scan: 2 MiB newline-free payload fails immediately with line_too_long,
    //    while an exact MAX_OFF_LINE_BYTES CRLF comment line is still accepted.
    let mut huge_line = b"OFF\n".to_vec();
    huge_line.resize(2 * 1024 * 1024, b'a');
    let mut b_huge = default_budget();
    let err_huge = read_off_bytes(&huge_line, LengthUnit::M, frame0(), &mut b_huge).unwrap_err();
    assert!(matches!(err_huge, MeshBuildError::Io(IoError::Malformed { reason: "line_too_long", .. })));

    let mut exact_crlf = Vec::new();
    exact_crlf.extend_from_slice(b"OFF\r\n# ");
    exact_crlf.resize(exact_crlf.len() + MAX_OFF_LINE_BYTES - 2, b'x');
    exact_crlf.extend_from_slice(b"\r\n0 0 0\r\n");
    let mut b_exact = default_budget();
    let r_exact = read_off_bytes(&exact_crlf, LengthUnit::M, frame0(), &mut b_exact).unwrap();
    assert_eq!(r_exact.built.counts().vertices, 0);
}
