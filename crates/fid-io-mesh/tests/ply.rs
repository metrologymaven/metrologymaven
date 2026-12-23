//! Integration tests for `IO.MESH.PLY` (AC-1 through AC-7 + `fid-io-reg` skeleton, conformance & replay).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{CValue, Digest as CanonDigest};
use fid_geo_frame::LengthUnit;
use fid_geo_types::{FrameRef, Mesh, PointSet};
use fid_io_mesh::attrs::ScalarColumn;
use fid_io_mesh::ply::{
    export_mesh_ply_command, import_mesh_ply_command, ply_command_defs, ply_format_id, read_ply_bytes, register_ply,
    write_ply, PlyExportEncoding, PlyExportOptions, PlyExportPrecision, PlyFormat, PLY_POINT_SET_ELEMENT_TYPE,
};
use fid_io_mesh::stl::STL_ELEMENT_TYPE;
use fid_io_mesh::{BuiltGeometry, MeshBuilder, SourcePrecision};
use fid_io_reg::detect::Registry;
use fid_io_reg::env::export::{
    conformance as export_conformance, ByteSink, ExportEnv, ExportParams, ExportRun, SourceRef,
};
use fid_io_reg::env::import::{
    import_file_id, register_import_events, BlobSink, ImportEnv, ImportError, ImportParams, ImportRun, MemoryBlobs,
};
use fid_io_reg::prov::{PrincipalCommit, PrincipalKind};
use fid_io_reg::report::TypeName;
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

const FIXTURE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/io/mesh/ply/");

fn fixture_bytes(name: &str) -> Vec<u8> {
    fs::read(format!("{FIXTURE_DIR}{name}")).unwrap_or_else(|e| panic!("missing fixture {name}: {e}"))
}

fn frame0() -> FrameRef {
    FrameRef::from_bytes([0u8; 16])
}

fn default_budget() -> Budget {
    Budget::new(Principal::Human, &LimitRequest::default()).unwrap()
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
        let base = std::env::temp_dir().join(format!("fid-io-mesh-ply-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("in")).unwrap();
        fs::create_dir_all(base.join("out")).unwrap();
        for name in [
            "cube_ascii.ply",
            "cube_bin_le.ply",
            "cube_bin_be.ply",
            "points_double_custom.ply",
            "truncated.ply",
            "with_edges.ply",
        ] {
            fs::copy(format!("{FIXTURE_DIR}{name}"), base.join("in").join(name)).unwrap();
        }
        TmpRoots { base }
    }

    fn roots(&self) -> RootSet {
        let mut s = RootSet::new();
        s.insert(RootId::new("in").unwrap(), RootAccess::Import, self.base.join("in"));
        s.insert(RootId::new("out").unwrap(), RootAccess::Export, self.base.join("out"));
        s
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

fn setup_registry() -> Registry {
    let mut reg = Registry::new();
    register_ply(&mut reg).unwrap();
    reg
}

fn setup_project() -> (Tree, Uuid) {
    let ns = Uuid::parse("33333333-4444-5555-8666-777777777777").unwrap();
    let mut reg = ElementTypeRegistry::new();
    let schema = CValue::Obj(BTreeMap::from([("type".to_string(), CValue::Str("object".to_string()))]));
    reg.register(ElementTypeDef::new(STL_ELEMENT_TYPE, schema.clone(), "mesh").unwrap()).unwrap();
    reg.register(ElementTypeDef::new(PLY_POINT_SET_ELEMENT_TYPE, schema, "point_set").unwrap()).unwrap();
    let imp_cmd = import_mesh_ply_command().unwrap();
    let imp_id = imp_cmd.command_id().unwrap();
    register_import_events(&mut reg, &[&import_file_id().unwrap(), &imp_id]).unwrap();
    let mut tree = Tree::new(ns, Arc::new(reg)).unwrap();
    let run = fid_project::uuid_v5(&ns, b"ply-test-run").to_string();
    let s1 = fid_project::uuid_v5(&ns, b"ply-test-s1").to_string();
    let s2 = fid_project::uuid_v5(&ns, b"ply-test-s2").to_string();
    let default_stage = tree.active_stage().to_string();
    let add_s1 = fid_canon::parse(
        format!(
            r#"{{"adopts":"{default_stage}","id":"{s1}","label":"S1","metadata":{{}},"run":"{run}","serial":null}}"#
        )
        .as_bytes(),
    )
    .unwrap();
    let add_s2 = fid_canon::parse(
        format!(r#"{{"adopts":null,"id":"{s2}","label":"S2","metadata":{{}},"run":"{run}","serial":null}}"#).as_bytes(),
    )
    .unwrap();
    tree.apply(STAGE_ADDED, &add_s1).unwrap();
    tree.apply(STAGE_ADDED, &add_s2).unwrap();
    (tree, ns)
}

fn principal_commit() -> PrincipalCommit {
    PrincipalCommit { kind: PrincipalKind::Agent, commit: CanonDigest([0x8b; 32]), on_behalf_of_commit: None }
}

fn mesh_vertices(mesh: &Mesh) -> Vec<[f64; 3]> {
    (0..mesh.vertex_count()).map(|i| mesh.vertex(i).unwrap()).collect()
}

fn mesh_faces(mesh: &Mesh) -> Vec<[u64; 3]> {
    mesh.triangles().collect()
}

fn point_set_coords(ps: &PointSet) -> Vec<[f64; 3]> {
    (0..ps.len()).map(|i| ps.point(i).unwrap()).collect()
}

#[test]
fn ac1_ascii_bin_le_and_bin_be_cubes_match_identically() {
    let cases = [
        ("cube_ascii.ply", PlyFormat::Ascii),
        ("cube_bin_le.ply", PlyFormat::BinaryLittleEndian),
        ("cube_bin_be.ply", PlyFormat::BinaryBigEndian),
    ];

    let mut ref_verts: Option<Vec<[f64; 3]>> = None;
    let mut ref_faces: Option<Vec<[u64; 3]>> = None;

    for (name, expected_fmt) in cases {
        let bytes = fixture_bytes(name);
        let mut b = default_budget();
        let res = read_ply_bytes(&bytes, LengthUnit::Mm, frame0(), &mut b).unwrap();
        assert_eq!(res.header.format, expected_fmt);
        assert_eq!(res.triangulated_faces, 6, "{name}");
        assert!(res.dropped_elements.is_empty(), "{name}");
        let BuiltGeometry::Mesh(bm) = res.geometry else {
            panic!("{name} should produce a Mesh");
        };
        assert_eq!(bm.counts.vertices, 8);
        assert_eq!(bm.counts.faces, 12);
        assert_eq!(bm.source_precision, SourcePrecision::F32);
        let verts = mesh_vertices(&bm.mesh);
        let faces = mesh_faces(&bm.mesh);
        if let Some(rv) = &ref_verts {
            assert_eq!(&verts, rv, "{name} vertices differ");
            assert_eq!(&faces, ref_faces.as_ref().unwrap(), "{name} faces differ");
        } else {
            ref_verts = Some(verts);
            ref_faces = Some(faces);
        }
    }

    // Verify import.mesh_ply@1 enforces unit_required and records triangulated_faces: 6.
    let reg = setup_registry();
    let tmp = TmpRoots::new("ac1");
    let roots = tmp.roots();
    let (mut tree, ns) = setup_project();
    let cmd = import_mesh_ply_command().unwrap();

    {
        let env = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree, ns);
        let err = cmd.prepare(&env, &ImportParams::new("root://in/cube_bin_le.ply"), None).unwrap_err();
        assert_eq!(err.code(), "unit_required");
    }

    let mut blobs = MemoryBlobs::default();
    let env = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree, ns);
    let mut params = ImportParams::new("root://in/cube_bin_le.ply");
    params.unit = Some(LengthUnit::Mm);
    let out = cmd.prepare(&env, &params, Some(&mut blobs as &mut dyn BlobSink)).unwrap().commit(&mut tree).unwrap();
    let counts = out.report.entity_counts();
    assert_eq!(counts.get(&TypeName::new("mesh.vertex").unwrap()).copied(), Some(8));
    assert_eq!(counts.get(&TypeName::new("mesh.face").unwrap()).copied(), Some(12));
    assert_eq!(counts.get(&TypeName::new("mesh.triangulated_face").unwrap()).copied(), Some(6));
}

#[test]
fn ac2_and_ac3_points_double_custom_bit_identical_and_round_trip() {
    let raw = fixture_bytes("points_double_custom.ply");
    let mut b = default_budget();
    let res = read_ply_bytes(&raw, LengthUnit::M, frame0(), &mut b).unwrap();
    assert_eq!(res.header.format, PlyFormat::BinaryLittleEndian);
    assert_eq!(res.triangulated_faces, 0);
    assert!(res.dropped_elements.is_empty());

    let BuiltGeometry::PointSet(ref bp) = res.geometry else {
        panic!("vertex-only PLY must produce a PointSet");
    };
    assert_eq!(bp.counts.vertices, 1_000);
    assert_eq!(bp.counts.faces, 0);
    assert_eq!(bp.source_precision, SourcePrecision::F64);

    // Check quality (f32) and RGB (u8 x 3) attributes and exact bit-level double coordinates
    // against the raw binary body of `points_double_custom.ply`.
    let body = &raw[res.header.body_offset..];
    assert_eq!(body.len(), 1_000 * (24 + 4 + 3));
    let Some(ScalarColumn::F32(ref qual)) = bp.custom_attrs.get("quality") else {
        panic!("missing float quality column");
    };
    assert_eq!(qual.len(), 1_000);
    let colours = bp.points.attributes().colour.as_ref().expect("missing RGB colour column");
    assert_eq!(colours.len(), 1_000);

    for i in 0..1_000usize {
        let rec = &body[i * 31..(i + 1) * 31];
        let ex = f64::from_le_bytes(rec[0..8].try_into().unwrap());
        let ey = f64::from_le_bytes(rec[8..16].try_into().unwrap());
        let ez = f64::from_le_bytes(rec[16..24].try_into().unwrap());
        let eq = f32::from_le_bytes(rec[24..28].try_into().unwrap());
        let ergb = [rec[28], rec[29], rec[30]];

        let got = bp.points.point(i as u64).unwrap();
        assert_eq!(got[0].to_bits(), ex.to_bits(), "x[{i}] bits mismatch");
        assert_eq!(got[1].to_bits(), ey.to_bits(), "y[{i}] bits mismatch");
        assert_eq!(got[2].to_bits(), ez.to_bits(), "z[{i}] bits mismatch");
        assert_eq!(qual[i].to_bits(), eq.to_bits(), "quality[{i}] bits mismatch");
        assert_eq!(colours[i], ergb, "rgb[{i}] mismatch");
    }

    // AC-3: Export with precision=double (binary_le) and re-import -> bit-identical coordinates & attributes.
    let mut sink = VecSink(Vec::new());
    let exp_opts = PlyExportOptions {
        encoding: PlyExportEncoding::BinaryLe,
        precision: PlyExportPrecision::Double,
        unit: LengthUnit::M,
        properties: Vec::new(),
    };
    let summary = write_ply(&res.geometry, &exp_opts, &mut sink).unwrap();
    assert_eq!(summary.vertices, 1_000);
    assert_eq!(summary.triangles, 0);
    assert_eq!(summary.max_abs_rounding_m, 0.0);

    let mut b2 = default_budget();
    let re = read_ply_bytes(&sink.0, LengthUnit::M, frame0(), &mut b2).unwrap();
    let BuiltGeometry::PointSet(ref bp2) = re.geometry else {
        panic!("re-imported point set should still be a PointSet");
    };
    let orig_pts = point_set_coords(&bp.points);
    let back_pts = point_set_coords(&bp2.points);
    assert_eq!(orig_pts.len(), back_pts.len());
    for (i, (a, b_pt)) in orig_pts.iter().zip(back_pts.iter()).enumerate() {
        assert_eq!(a[0].to_bits(), b_pt[0].to_bits(), "round-trip x[{i}]");
        assert_eq!(a[1].to_bits(), b_pt[1].to_bits(), "round-trip y[{i}]");
        assert_eq!(a[2].to_bits(), b_pt[2].to_bits(), "round-trip z[{i}]");
    }
    assert_eq!(bp2.points.attributes().colour, bp.points.attributes().colour);
    let Some(ScalarColumn::F32(ref qual2)) = bp2.custom_attrs.get("quality") else {
        panic!("missing round-trip quality column");
    };
    for (i, (a, b_q)) in qual.iter().zip(qual2.iter()).enumerate() {
        assert_eq!(a.to_bits(), b_q.to_bits(), "round-trip quality[{i}]");
    }

    // Also verify ASCII export round-trip with precision=double stays bit-identical.
    let mut ascii_sink = VecSink(Vec::new());
    let ascii_opts = PlyExportOptions {
        encoding: PlyExportEncoding::Ascii,
        precision: PlyExportPrecision::Double,
        unit: LengthUnit::M,
        properties: Vec::new(),
    };
    write_ply(&res.geometry, &ascii_opts, &mut ascii_sink).unwrap();
    let mut b3 = default_budget();
    let re_ascii = read_ply_bytes(&ascii_sink.0, LengthUnit::M, frame0(), &mut b3).unwrap();
    let BuiltGeometry::PointSet(ref bp3) = re_ascii.geometry else {
        panic!("re-imported ASCII point set should still be a PointSet");
    };
    for i in 0..1_000u64 {
        let a = bp.points.point(i).unwrap();
        let c = bp3.points.point(i).unwrap();
        assert_eq!(a[0].to_bits(), c[0].to_bits(), "ascii round-trip x[{i}]");
        assert_eq!(a[1].to_bits(), c[1].to_bits(), "ascii round-trip y[{i}]");
        assert_eq!(a[2].to_bits(), c[2].to_bits(), "ascii round-trip z[{i}]");
    }
}

#[test]
fn ac4_truncated_body_fails_truncated_file_and_journals_nothing() {
    let raw = fixture_bytes("truncated.ply");
    let mut b = default_budget();
    let err = read_ply_bytes(&raw, LengthUnit::Mm, frame0(), &mut b).unwrap_err();
    assert!(matches!(err, IoError::TruncatedFile { .. }), "expected TruncatedFile, got {err:?}");

    let reg = setup_registry();
    let tmp = TmpRoots::new("ac4");
    let roots = tmp.roots();
    let (tree, ns) = setup_project();
    let before = tree.state_digest().unwrap();
    let cmd = import_mesh_ply_command().unwrap();
    let env = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree, ns);
    let mut params = ImportParams::new("root://in/truncated.ply");
    params.unit = Some(LengthUnit::Mm);
    let err = cmd.prepare(&env, &params, None).unwrap_err();
    assert_eq!(err.code(), "truncated_file");
    assert!(matches!(err, ImportError::Reader(IoError::TruncatedFile { .. })));
    assert_eq!(tree.state_digest().unwrap(), before);
}

#[test]
fn ac5_with_edges_succeeds_and_reports_dropped_edges() {
    let raw = fixture_bytes("with_edges.ply");
    let mut b = default_budget();
    let res = read_ply_bytes(&raw, LengthUnit::Mm, frame0(), &mut b).unwrap();
    assert_eq!(res.dropped_elements.get("edge").copied(), Some(12));
    assert_eq!(res.triangulated_faces, 6);

    let reg = setup_registry();
    let tmp = TmpRoots::new("ac5");
    let roots = tmp.roots();
    let (mut tree, ns) = setup_project();
    let cmd = import_mesh_ply_command().unwrap();
    let mut blobs = MemoryBlobs::default();
    let env = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree, ns);
    let mut params = ImportParams::new("root://in/with_edges.ply");
    params.unit = Some(LengthUnit::Mm);
    let out = cmd.prepare(&env, &params, Some(&mut blobs as &mut dyn BlobSink)).unwrap().commit(&mut tree).unwrap();

    let counts = out.report.entity_counts();
    assert_eq!(counts.get(&TypeName::new("ply.dropped.edge").unwrap()).copied(), Some(12));
    assert_eq!(out.report.dropped_total(), 1);
    assert_eq!(out.report.dropped()[0].detail.char_len(), "edge x 12".len());
}

#[test]
fn ac6_huge_vertex_count_fails_limit_exceeded_before_allocating() {
    let huge = b"ply\nformat binary_little_endian 1.0\nelement vertex 99999999999\nproperty float x\nproperty float y\nproperty float z\nend_header\n";
    let mut b = default_budget();
    let err = read_ply_bytes(huge, LengthUnit::Mm, frame0(), &mut b).unwrap_err();
    match err {
        IoError::LimitExceeded { limit, .. } => {
            assert!(matches!(limit, LimitKind::Elements | LimitKind::Alloc), "unexpected limit kind {limit:?}");
        }
        other => panic!("expected LimitExceeded before allocating, got {other:?}"),
    }
}

#[test]
fn ac7_replay_identical_and_export_conformance_kit() {
    // AC-7: Exact replay of AC-2 (`points_double_custom.ply`) -> IDENTICAL.
    let reg = setup_registry();
    let tmp = TmpRoots::new("ac7");
    let roots = tmp.roots();
    let out_dir = tmp.out_dir();
    let (mut tree, ns) = setup_project();
    let imp_cmd = import_mesh_ply_command().unwrap();
    let mut blobs = MemoryBlobs::default();
    let env = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree, ns);
    let mut params = ImportParams::new("root://in/points_double_custom.ply");
    params.unit = Some(LengthUnit::M);
    let prepared = imp_cmd.prepare(&env, &params, Some(&mut blobs as &mut dyn BlobSink)).unwrap();
    let recorded = prepared.events().to_vec();
    let tree_before = tree.clone();
    let out = prepared.commit(&mut tree).unwrap();
    assert_eq!(out.event.entities.len(), 1);

    // Check staged element type is `geo.point_set`.
    let el = tree.element(&out.event.entities[0]).unwrap();
    assert_eq!(el.type_id(), PLY_POINT_SET_ELEMENT_TYPE);

    let renv = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree_before, ns);
    assert_eq!(imp_cmd.replay(&renv, &out.event, &recorded).unwrap(), ReplayOutcome::Identical);

    // Export conformance kit on `export.mesh_ply@1` using AC-2 point set.
    let mut bm = default_budget();
    let geom =
        read_ply_bytes(&fixture_bytes("points_double_custom.ply"), LengthUnit::M, frame0(), &mut bm).unwrap().geometry;
    let mut expected_sink = VecSink(Vec::new());
    write_ply(&geom, &PlyExportOptions::default(), &mut expected_sink).unwrap();
    let sha = Digest::from_bytes(Sha256::digest(&expected_sink.0).into());

    let fmt = ply_format_id().unwrap();
    let exp_cmd = export_mesh_ply_command().unwrap();
    let defs = ply_command_defs(&reg).unwrap();
    assert_eq!(defs.len(), 2);
    assert_eq!(format!("{}@{}", defs[0].id, defs[0].major), "import.mesh_ply@1");
    assert_eq!(format!("{}@{}", defs[1].id, defs[1].major), "export.mesh_ply@1");

    let source = SourceRef::One("33333333-4444-5555-8666-777777777777".to_string());
    let default_opts = CValue::Obj(BTreeMap::new());
    let variants = vec![
        fid_canon::parse(b"{\"encoding\":\"ascii\",\"precision\":\"double\"}").unwrap(),
        fid_canon::parse(b"{\"encoding\":\"binary_le\",\"precision\":\"float\",\"properties\":[\"quality\"]}").unwrap(),
        fid_canon::parse(b"{\"unit\":\"m\"}").unwrap(),
        fid_canon::parse(b"{\"encoding\":\"binary_be\"}").unwrap(),
        fid_canon::parse(b"{\"precision\":\"half\"}").unwrap(),
        fid_canon::parse(b"{\"unknown\":1}").unwrap(),
    ];
    let fx = export_conformance::Fixture {
        registry: &reg,
        roots: &roots,
        root_id: "out",
        root_dir: &out_dir,
        format: &fmt,
        file_name: "points.ply",
        source: &source,
        options: &default_opts,
        expected_sha256: &sha,
        option_variants: &variants,
        fail_after: 64,
    };
    export_conformance::check(&exp_cmd, &defs[1], &geom, &fx).unwrap();

    // Verify float precision export records f32_rounding lossy warning on double-precision points.
    let exp_env = ExportEnv::new(&reg, &roots, Principal::Agent);
    let mut ep = ExportParams::new(source, None, "root://out/points_f32.ply");
    ep.options =
        fid_canon::parse(b"{\"encoding\":\"binary_le\",\"precision\":\"float\",\"properties\":[\"quality\"]}").unwrap();
    let exp_out = exp_cmd.prepare(&exp_env, &ep, &geom).unwrap().place().unwrap();
    assert!(!exp_out.report.warnings().is_empty(), "expected f32_rounding warning when downcasting double to float");
}

#[test]
fn export_overflow_fails_atomically_without_writing_header() {
    let mut b_huge = MeshBuilder::new(SourcePrecision::F64);
    let mut budget = default_budget();
    let v0 = b_huge.push_vertex([1e305, 0.0, 0.0], &mut budget, Position::byte(0)).unwrap();
    let v1 = b_huge.push_vertex([0.0, 1.0, 0.0], &mut budget, Position::byte(0)).unwrap();
    let v2 = b_huge.push_vertex([0.0, 0.0, 1.0], &mut budget, Position::byte(0)).unwrap();
    b_huge.push_face_u64([v0, v1, v2], &mut budget, Position::byte(0)).unwrap();
    let geom_huge = b_huge.build(frame0(), &mut budget, Position::byte(0)).unwrap();

    let mut sink_um = VecSink(Vec::new());
    let opts_um = PlyExportOptions {
        encoding: PlyExportEncoding::Ascii,
        precision: PlyExportPrecision::Double,
        unit: LengthUnit::Um,
        properties: Vec::new(),
    };
    let err = write_ply(&geom_huge, &opts_um, &mut sink_um).unwrap_err();
    assert!(matches!(err, IoError::Malformed { reason: "non_finite_coordinate", .. }), "unexpected error: {err:?}");
    assert!(sink_um.0.is_empty(), "failed PLY export must write 0 bytes, wrote {}", sink_um.0.len());

    let mut b_f32 = MeshBuilder::new(SourcePrecision::F64);
    let v0 = b_f32.push_vertex([1e39, 0.0, 0.0], &mut budget, Position::byte(0)).unwrap();
    let v1 = b_f32.push_vertex([0.0, 1.0, 0.0], &mut budget, Position::byte(0)).unwrap();
    let v2 = b_f32.push_vertex([0.0, 0.0, 1.0], &mut budget, Position::byte(0)).unwrap();
    b_f32.push_face_u64([v0, v1, v2], &mut budget, Position::byte(0)).unwrap();
    let geom_f32_ovf = b_f32.build(frame0(), &mut budget, Position::byte(0)).unwrap();
    for encoding in [PlyExportEncoding::BinaryLe, PlyExportEncoding::Ascii] {
        let mut sink = VecSink(Vec::new());
        let opts = PlyExportOptions {
            encoding,
            precision: PlyExportPrecision::Float,
            unit: LengthUnit::M,
            properties: Vec::new(),
        };
        let err = write_ply(&geom_f32_ovf, &opts, &mut sink).unwrap_err();
        assert!(matches!(err, IoError::Malformed { reason: "non_finite_coordinate", .. }));
        assert!(sink.0.is_empty(), "failed PLY float export must write 0 bytes");
    }

    let mut b_pts = MeshBuilder::new(SourcePrecision::F64);
    b_pts.push_vertex([1e305, 0.0, 0.0], &mut budget, Position::byte(0)).unwrap();
    let geom_pts = b_pts.build(frame0(), &mut budget, Position::byte(0)).unwrap();
    let mut sink_pts = VecSink(Vec::new());
    let err_pts = write_ply(&geom_pts, &opts_um, &mut sink_pts).unwrap_err();
    assert!(matches!(err_pts, IoError::Malformed { reason: "non_finite_coordinate", .. }));
    assert!(sink_pts.0.is_empty());
}

// ------------------------------------------------------------------ review fixes (PR #768)

fn detail_text(d: &fid_io_reg::report::ReportText) -> String {
    d.text().as_display().to_string()
}

fn malformed_reason(err: &IoError) -> &'static str {
    match err {
        IoError::Malformed { reason, .. } => reason,
        other => panic!("expected Malformed, got {other:?}"),
    }
}

/// Binary little-endian PLY bytes: `header` (without `end_header`) followed by `body`.
fn ply_bytes(header: &str, body: &[u8]) -> Vec<u8> {
    let mut out = format!("ply\n{header}end_header\n").into_bytes();
    out.extend_from_slice(body);
    out
}

#[test]
fn staged_import_reports_every_dropped_vertex_property() {
    let reg = setup_registry();
    let tmp = TmpRoots::new("dropped_props");
    let roots = tmp.roots();
    let (mut tree, ns) = setup_project();
    let cmd = import_mesh_ply_command().unwrap();
    let mut blobs = MemoryBlobs::default();
    let env = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree, ns);
    let mut params = ImportParams::new("root://in/points_double_custom.ply");
    params.unit = Some(LengthUnit::M);
    let out = cmd.prepare(&env, &params, Some(&mut blobs as &mut dyn BlobSink)).unwrap().commit(&mut tree).unwrap();

    let dropped: Vec<(String, String, String)> = out
        .report
        .dropped()
        .iter()
        .filter(|d| d.kind.as_str() == "ply.vertex_property")
        .map(|d| (d.kind.as_str().to_string(), d.reason.as_str().to_string(), detail_text(&d.detail)))
        .collect();
    let details: Vec<&str> = dropped.iter().map(|(_, _, t)| t.as_str()).collect();
    assert_eq!(details, ["quality:float", "red:uchar", "green:uchar", "blue:uchar"]);
    assert!(dropped.iter().all(|(_, reason, _)| reason == "property_not_staged"));
    assert_eq!(out.report.dropped_total(), 4);

    // A face property besides the index list is reported too; x/y/z never are.
    let ascii = b"ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\n\
element face 1\nproperty list uchar int vertex_indices\nproperty uchar material\nend_header\n\
0 0 0\n1 0 0\n0 1 0\n3 0 1 2 7\n";
    fs::write(tmp.base.join("in").join("face_prop.ply"), ascii).unwrap();
    let mut blobs2 = MemoryBlobs::default();
    let env2 = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree, ns);
    let mut params2 = ImportParams::new("root://in/face_prop.ply");
    params2.unit = Some(LengthUnit::M);
    let out2 = cmd.prepare(&env2, &params2, Some(&mut blobs2 as &mut dyn BlobSink)).unwrap().commit(&mut tree).unwrap();
    let face: Vec<String> =
        out2.report.dropped().iter().map(|d| format!("{} {}", d.kind.as_str(), detail_text(&d.detail))).collect();
    assert_eq!(face, ["ply.face_property material:uchar"]);
}

#[test]
fn huge_declared_counts_fail_truncated_before_reserving() {
    // 300M float vertices (3.6 GB at 12 bytes each) declared by a ~120-byte binary file.
    let vertex_hdr = "format binary_little_endian 1.0\nelement vertex 300000000\nproperty float x\nproperty float y\nproperty float z\n";
    // Three real vertices, then 300M faces declared with a 1-byte count field each.
    let face_hdr =
        "format binary_little_endian 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\n\
element face 300000000\nproperty list uchar int vertex_indices\n";
    let ascii_hdr =
        "format ascii 1.0\nelement vertex 300000000\nproperty float x\nproperty float y\nproperty float z\n";
    let cases = [
        ply_bytes(vertex_hdr, &[0u8; 12]),
        ply_bytes(face_hdr, &[0u8; 36]),
        ply_bytes(&vertex_hdr.replace("binary_little_endian", "binary_big_endian"), &[0u8; 12]),
        ply_bytes(ascii_hdr, b"0 0 0\n"),
    ];
    for (i, bytes) in cases.iter().enumerate() {
        let mut b = default_budget();
        let err = read_ply_bytes(bytes, LengthUnit::M, frame0(), &mut b).unwrap_err();
        assert!(matches!(err, IoError::TruncatedFile { .. }), "case {i}: expected TruncatedFile, got {err:?}");
        // Nothing sized by the declared counts was charged (or reserved).
        assert!(b.alloc_used() < 1 << 20, "case {i}: charged {} bytes of allocation", b.alloc_used());
    }

    // The bound is the smallest encoding, so a body that holds exactly the declared records
    // still imports.
    let exact = ply_bytes(
        "format binary_little_endian 1.0\nelement vertex 2\nproperty float x\nproperty float y\nproperty float z\n",
        &[0u8; 24],
    );
    let mut b = default_budget();
    assert!(read_ply_bytes(&exact, LengthUnit::M, frame0(), &mut b).is_ok());
}

#[test]
fn duplicate_property_names_are_refused() {
    let dup_x = b"ply\nformat ascii 1.0\nelement vertex 1\nproperty float x\nproperty float y\nproperty float z\nproperty float x\nend_header\n1 2 3 4\n";
    let dup_red = b"ply\nformat ascii 1.0\nelement vertex 1\nproperty float x\nproperty float y\nproperty float z\n\
property uchar red\nproperty uchar green\nproperty uchar blue\nproperty float red\nend_header\n1 2 3 10 20 30 0.5\n";
    let dup_list = b"ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\n\
element face 1\nproperty list uchar int vertex_indices\nproperty list uchar int vertex_indices\nend_header\n";
    for bytes in [&dup_x[..], &dup_red[..], &dup_list[..]] {
        let mut b = default_budget();
        let err = read_ply_bytes(bytes, LengthUnit::M, frame0(), &mut b).unwrap_err();
        assert_eq!(malformed_reason(&err), "duplicate_property");
    }
    // The same name in two different elements is fine.
    let ok = b"ply\nformat ascii 1.0\nelement vertex 1\nproperty float x\nproperty float y\nproperty float z\n\
element extra 1\nproperty float x\nend_header\n1 2 3\n4\n";
    let mut b = default_budget();
    assert!(read_ply_bytes(ok, LengthUnit::M, frame0(), &mut b).is_ok());
}

#[test]
fn extra_tokens_and_trailing_bytes_are_refused() {
    let hdr_ascii = "ply\nformat ascii 1.0\nelement vertex 1\nproperty float x\nproperty float y\nproperty float z\n\
element face 0\nproperty list uchar int vertex_indices\nelement extra 1\nproperty float w\nend_header\n";
    // Extra token on a vertex line, on an `other` element line, and trailing text.
    for (body, reason) in [
        ("1 2 3 4\n5\n", "ply_extra_tokens"),
        ("1 2 3\n5 6\n", "ply_extra_tokens"),
        ("1 2 3\n5\n9\n", "ply_trailing_bytes"),
    ] {
        let bytes = format!("{hdr_ascii}{body}");
        let mut b = default_budget();
        let err = read_ply_bytes(bytes.as_bytes(), LengthUnit::M, frame0(), &mut b).unwrap_err();
        assert_eq!(malformed_reason(&err), reason, "body {body:?}");
    }
    // Extra token on an ASCII face line.
    let face = b"ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\n\
element face 1\nproperty list uchar int vertex_indices\nend_header\n0 0 0\n1 0 0\n0 1 0\n3 0 1 2 9\n";
    let mut b = default_budget();
    assert_eq!(
        malformed_reason(&read_ply_bytes(face, LengthUnit::M, frame0(), &mut b).unwrap_err()),
        "ply_extra_tokens"
    );

    // Trailing whitespace (blank lines, spaces, CRLF) after an ASCII body stays accepted.
    for tail in ["", "\n", "\n\n   \n", "\r\n\t\r\n"] {
        let bytes = format!("{hdr_ascii}1 2 3\n5{tail}");
        let mut b = default_budget();
        assert!(read_ply_bytes(bytes.as_bytes(), LengthUnit::M, frame0(), &mut b).is_ok(), "tail {tail:?}");
    }

    // Binary: one byte after the last element is refused; an exact body is accepted.
    let hdr_bin =
        "format binary_little_endian 1.0\nelement vertex 1\nproperty float x\nproperty float y\nproperty float z\n";
    let mut body = Vec::new();
    for c in [1.0f32, 2.0, 3.0] {
        body.extend_from_slice(&c.to_le_bytes());
    }
    let mut b = default_budget();
    assert!(read_ply_bytes(&ply_bytes(hdr_bin, &body), LengthUnit::M, frame0(), &mut b).is_ok());
    for tail in [&b"\n"[..], &[0u8][..], &[0u8; 12][..]] {
        let mut with_tail = body.clone();
        with_tail.extend_from_slice(tail);
        let mut b = default_budget();
        let err = read_ply_bytes(&ply_bytes(hdr_bin, &with_tail), LengthUnit::M, frame0(), &mut b).unwrap_err();
        assert_eq!(malformed_reason(&err), "ply_trailing_bytes");
    }
}

#[test]
fn integer_coordinates_are_recorded_as_f64_precision() {
    // 16777217 = 2^24 + 1 is exact in `int` and in f64 but not in f32.
    let int_xyz = b"ply\nformat ascii 1.0\nelement vertex 1\nproperty int x\nproperty int y\nproperty int z\nend_header\n16777217 -3 0\n";
    let mut b = default_budget();
    let res = read_ply_bytes(int_xyz, LengthUnit::M, frame0(), &mut b).unwrap();
    let BuiltGeometry::PointSet(bp) = res.geometry else { panic!("expected point set") };
    assert_eq!(bp.source_precision, SourcePrecision::F64);
    assert_eq!(bp.points.point(0).unwrap(), [16_777_217.0, -3.0, 0.0]);

    // One non-float coordinate is enough for F64; all-float stays F32.
    for (types, want) in [
        (["float", "float", "uchar"], SourcePrecision::F64),
        (["float", "double", "float"], SourcePrecision::F64),
        (["float", "float", "float"], SourcePrecision::F32),
    ] {
        let bytes = format!(
            "ply\nformat ascii 1.0\nelement vertex 1\nproperty {} x\nproperty {} y\nproperty {} z\nend_header\n1 2 3\n",
            types[0], types[1], types[2]
        );
        let mut b = default_budget();
        let BuiltGeometry::PointSet(bp) =
            read_ply_bytes(bytes.as_bytes(), LengthUnit::M, frame0(), &mut b).unwrap().geometry
        else {
            panic!("expected point set")
        };
        assert_eq!(bp.source_precision, want, "{types:?}");
    }
}

#[test]
fn negative_zero_round_trips_bit_identically() {
    let mut builder = MeshBuilder::new(SourcePrecision::F64);
    let mut budget = default_budget();
    let pos = Position::byte(0);
    builder.push_vertex([-0.0, 0.0, -0.0], &mut budget, pos).unwrap();
    builder.push_vertex([1.0, -0.0, 0.0], &mut budget, pos).unwrap();
    builder.push_vertex([0.0, 1.0, -0.0], &mut budget, pos).unwrap();
    builder.push_face_u64([0, 1, 2], &mut budget, pos).unwrap();
    let geom = builder.build(frame0(), &mut budget, pos).unwrap();
    let BuiltGeometry::Mesh(ref bm) = geom else { panic!("expected mesh") };
    for encoding in [PlyExportEncoding::Ascii, PlyExportEncoding::BinaryLe] {
        let mut sink = VecSink(Vec::new());
        let opts = PlyExportOptions { encoding, unit: LengthUnit::M, ..PlyExportOptions::default() };
        write_ply(&geom, &opts, &mut sink).unwrap();
        let mut b = default_budget();
        let BuiltGeometry::Mesh(back) = read_ply_bytes(&sink.0, LengthUnit::M, frame0(), &mut b).unwrap().geometry
        else {
            panic!("expected mesh")
        };
        for i in 0..3 {
            let (a, c) = (bm.mesh.vertex(i).unwrap(), back.mesh.vertex(i).unwrap());
            assert_eq!(a.map(f64::to_bits), c.map(f64::to_bits), "{encoding:?} v[{i}]");
        }
    }
}

#[test]
fn zero_property_elements_are_skipped_without_iterating() {
    // 4e9 records of an element with no properties: within the default element budget,
    // occupying no body bytes. They are skipped, not looped over.
    let mut body = Vec::new();
    for c in [1.0f32, 2.0, 3.0] {
        body.extend_from_slice(&c.to_le_bytes());
    }
    let bin = ply_bytes(
        "format binary_little_endian 1.0\nelement marker 4000000000\nelement vertex 1\nproperty float x\nproperty float y\nproperty float z\n",
        &body,
    );
    let ascii = b"ply\nformat ascii 1.0\nelement marker 4000000000\nelement vertex 1\nproperty float x\nproperty float y\nproperty float z\nend_header\n1 2 3\n";
    for bytes in [&bin[..], &ascii[..]] {
        let start = std::time::Instant::now();
        let mut b = default_budget();
        let res = read_ply_bytes(bytes, LengthUnit::M, frame0(), &mut b).unwrap();
        assert!(start.elapsed() < std::time::Duration::from_secs(5), "zero-property element was iterated");
        assert_eq!(res.dropped_elements.get("marker").copied(), Some(4_000_000_000));
        let BuiltGeometry::PointSet(bp) = res.geometry else { panic!("expected point set") };
        assert_eq!(bp.points.point(0).unwrap(), [1.0, 2.0, 3.0]);
    }
}

fn one_point_geometry() -> BuiltGeometry {
    let mut builder = MeshBuilder::new(SourcePrecision::F64);
    let mut budget = default_budget();
    builder.push_vertex([0.123_456_789_1, -2.5, 7.0], &mut budget, Position::byte(0)).unwrap();
    builder.build(frame0(), &mut budget, Position::byte(0)).unwrap()
}

fn with_custom(mut geom: BuiltGeometry, name: &str, col: ScalarColumn) -> BuiltGeometry {
    match &mut geom {
        BuiltGeometry::Mesh(bm) => bm.custom_attrs.insert(name.to_string(), col),
        BuiltGeometry::PointSet(bp) => bp.custom_attrs.insert(name.to_string(), col),
    };
    geom
}

#[test]
fn writer_refuses_unwritable_custom_column_names() {
    for (name, reason) in [
        ("bad name", "invalid_property_name"),
        ("evil\nproperty", "invalid_property_name"),
        ("", "invalid_property_name"),
        ("q\u{e9}", "invalid_property_name"),
        ("x", "duplicate_property"),
    ] {
        let geom = with_custom(one_point_geometry(), name, ScalarColumn::F32(vec![1.0]));
        for encoding in [PlyExportEncoding::Ascii, PlyExportEncoding::BinaryLe] {
            let mut sink = VecSink(Vec::new());
            let opts = PlyExportOptions { encoding, ..PlyExportOptions::default() };
            let err = write_ply(&geom, &opts, &mut sink).unwrap_err();
            assert_eq!(malformed_reason(&err), reason, "name {name:?}");
            assert!(sink.0.is_empty(), "refused export must write 0 bytes");
        }
    }
    // A punctuated but whitespace-free name is written and read back.
    let geom = with_custom(one_point_geometry(), "scalar-Intensity.v2", ScalarColumn::U16(vec![9]));
    let mut sink = VecSink(Vec::new());
    write_ply(&geom, &PlyExportOptions::default(), &mut sink).unwrap();
    let mut b = default_budget();
    let BuiltGeometry::PointSet(bp) = read_ply_bytes(&sink.0, LengthUnit::M, frame0(), &mut b).unwrap().geometry else {
        panic!("expected point set")
    };
    assert_eq!(bp.custom_attrs.get("scalar-Intensity.v2"), Some(&ScalarColumn::U16(vec![9])));
}

#[test]
fn writer_reports_omitted_64_bit_columns_and_rounding_in_written_unit() {
    let geom = with_custom(
        with_custom(one_point_geometry(), "big", ScalarColumn::I64(vec![5])),
        "ubig",
        ScalarColumn::U64(vec![6]),
    );
    let mut sink = VecSink(Vec::new());
    let summary = write_ply(&geom, &PlyExportOptions::default(), &mut sink).unwrap();
    assert_eq!(
        summary.omitted_columns,
        vec![
            ("big".to_string(), fid_io_mesh::CustomScalarType::I64),
            ("ubig".to_string(), fid_io_mesh::CustomScalarType::U64)
        ]
    );
    // Filtered-out columns are a choice, not a loss.
    let mut sink_f = VecSink(Vec::new());
    let filtered = PlyExportOptions { properties: vec!["x".into()], ..PlyExportOptions::default() };
    assert!(write_ply(&geom, &filtered, &mut sink_f).unwrap().omitted_columns.is_empty());

    // Through export.mesh_ply@1 the omission is a lossy name plus a warning per column.
    let reg = setup_registry();
    let tmp = TmpRoots::new("omitted");
    let roots = tmp.roots();
    let exp_cmd = export_mesh_ply_command().unwrap();
    let exp_env = ExportEnv::new(&reg, &roots, Principal::Agent);
    let source = SourceRef::One("33333333-4444-5555-8666-777777777777".to_string());
    let ep = ExportParams::new(source, None, "root://out/omitted.ply");
    let out = exp_cmd.prepare(&exp_env, &ep, &geom).unwrap().place().unwrap();
    assert!(out.report.lossy().contains(&TypeName::new("ply.custom_column").unwrap()));
    let omitted: Vec<String> = out
        .report
        .warnings()
        .iter()
        .filter(|w| w.code.as_str() == "column_omitted")
        .map(|w| detail_text(&w.detail))
        .collect();
    assert_eq!(omitted, ["big:i64", "ubig:u64"]);

    // max_abs_rounding_m measures the float actually written (here in mm), in metres.
    let geom = one_point_geometry();
    let opts =
        PlyExportOptions { precision: PlyExportPrecision::Float, unit: LengthUnit::Mm, ..PlyExportOptions::default() };
    let mut sink_mm = VecSink(Vec::new());
    let summary = write_ply(&geom, &opts, &mut sink_mm).unwrap();
    let inv = fid_io_reg::prov::to_metres(1.0, LengthUnit::Mm).unwrap();
    let expected = [0.123_456_789_1f64, -2.5, 7.0]
        .iter()
        .map(|&c| {
            let s = c / inv;
            (f64::from(s as f32) - s).abs() * inv
        })
        .fold(0.0f64, f64::max);
    assert!(expected > 0.0);
    assert_eq!(summary.max_abs_rounding_m.to_bits(), expected.to_bits());
}

/// An element without properties takes no room in the file, so its count is not bounded by the size.
#[test]
fn a_count_without_data_does_not_keep_the_reader_busy() {
    for encoding in ["ascii", "binary_little_endian"] {
        let head = format!("ply\nformat {encoding} 1.0\nelement junk 4000000000000\nelement vertex 1\n");
        let mut bytes = (head + "property float x\nproperty float y\nproperty float z\nend_header\n").into_bytes();
        bytes.extend(if encoding == "ascii" { b"1 2 3\n".to_vec() } else { vec![0; 12] });
        let started = std::time::Instant::now();
        let mut budget = Budget::new(Principal::Agent, &Default::default()).unwrap();
        let _ = read_ply_bytes(&bytes, LengthUnit::M, frame0(), &mut budget);
        assert!(started.elapsed().as_secs() < 5, "{encoding}: {:?}", started.elapsed());
    }
}

/// Normals come with six digits, as 32-bit numbers, not of length one, or as zeros for "none".
#[test]
fn normals_are_directions_whatever_their_length() {
    let read = |normal: &str| {
        let n = "property float nx\nproperty float ny\nproperty float nz\n";
        let head = format!("ply\nformat ascii 1.0\nelement vertex 2\nproperty float x\nproperty float y\nproperty float z\n{n}end_header\n");
        let bytes = format!("{head}0 0 0 0 0 1\n1 0 0 {normal}\n").into_bytes();
        let read = read_ply_bytes(&bytes, LengthUnit::M, frame0(), &mut default_budget()).unwrap();
        let BuiltGeometry::PointSet(p) = read.geometry else { panic!() };
        assert_eq!(p.points.point(1), Some([1.0, 0.0, 0.0]));
        p.points.attributes().normal.clone().map(|[x, y, z]| [x[1], y[1], z[1]])
    };
    for (normal, want) in [
        ("0 -1 0", [0.0, -1.0, 0.0]),
        ("-0.408248 -0.408248 -0.816497", [-1.0 / 6f64.sqrt(), -1.0 / 6f64.sqrt(), -2.0 / 6f64.sqrt()]),
        ("3e30 0 4e30", [0.6, 0.0, 0.8]),
    ] {
        let got = read(normal).unwrap();
        assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-6), "{got:?}");
    }
    for none in ["0 0 0", "nan nan nan", "inf 0 0"] {
        assert_eq!(read(none), None, "{none}");
    }
}
