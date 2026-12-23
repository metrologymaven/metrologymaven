//! Integration tests for `IO.MESH.OBJ` (AC-1 through AC-5 + `fid-io-reg` skeleton, conformance & replay).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{CValue, Digest as CanonDigest};
use fid_geo_frame::LengthUnit;
use fid_geo_types::{FrameRef, Mesh};
use fid_io_mesh::obj::{
    export_mesh_obj_command, import_mesh_obj_command, obj_command_defs, obj_format_id, read_obj_bytes, register_obj,
    write_obj, ObjExportOptions,
};
use fid_io_mesh::stl::{decode_staged_mesh_payload, STL_ELEMENT_TYPE};
use fid_io_mesh::SourcePrecision;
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
use fid_io_reg::{Budget, IoError, LimitRequest, Principal};
use fid_project::{ElementTypeDef, ElementTypeRegistry, Tree, Uuid, STAGE_ADDED};
use fid_replay::ReplayOutcome;
use fid_types::Digest;
use sha2::{Digest as _, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

const FIXTURE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/io/mesh/obj/");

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
        let base = std::env::temp_dir().join(format!("fid-io-mesh-obj-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("in")).unwrap();
        fs::create_dir_all(base.join("out")).unwrap();
        for name in ["cube_quads.obj", "negative_idx.obj", "with_mtl.obj", "bad_index.obj"] {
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
    register_obj(&mut reg).unwrap();
    reg
}

fn setup_project() -> (Tree, Uuid) {
    let ns = Uuid::parse("22222222-3333-5444-8555-666666666666").unwrap();
    let mut reg = ElementTypeRegistry::new();
    let schema = CValue::Obj(BTreeMap::from([("type".to_string(), CValue::Str("object".to_string()))]));
    reg.register(ElementTypeDef::new(STL_ELEMENT_TYPE, schema, "mesh").unwrap()).unwrap();
    let imp_cmd = import_mesh_obj_command().unwrap();
    let imp_id = imp_cmd.command_id().unwrap();
    register_import_events(&mut reg, &[&import_file_id().unwrap(), &imp_id]).unwrap();
    let mut tree = Tree::new(ns, Arc::new(reg)).unwrap();
    let run = fid_project::uuid_v5(&ns, b"obj-test-run").to_string();
    let s1 = fid_project::uuid_v5(&ns, b"obj-test-s1").to_string();
    let s2 = fid_project::uuid_v5(&ns, b"obj-test-s2").to_string();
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
    PrincipalCommit { kind: PrincipalKind::Agent, commit: CanonDigest([0x7a; 32]), on_behalf_of_commit: None }
}

fn mesh_vertices(mesh: &Mesh) -> Vec<[f64; 3]> {
    (0..mesh.vertex_count()).map(|i| mesh.vertex(i).unwrap()).collect()
}

fn mesh_faces(mesh: &Mesh) -> Vec<[u64; 3]> {
    mesh.triangles().collect()
}

#[test]
fn ac1_and_ac2_quad_triangulation_and_negative_indices_match() {
    let quad_bytes = fixture_bytes("cube_quads.obj");
    let neg_bytes = fixture_bytes("negative_idx.obj");

    let mut b1 = default_budget();
    let r1 = read_obj_bytes(&quad_bytes, LengthUnit::Mm, frame0(), &mut b1).unwrap();
    assert_eq!(r1.built.counts.vertices, 8);
    assert_eq!(r1.built.counts.faces, 12);
    assert_eq!(r1.triangulated_faces, 6);
    assert_eq!(r1.built.source_precision, SourcePrecision::F64);
    assert!(r1.ignored_statements.is_empty());

    // AC-2: negative relative indices yield identical vertices and triangles.
    let mut b2 = default_budget();
    let r2 = read_obj_bytes(&neg_bytes, LengthUnit::Mm, frame0(), &mut b2).unwrap();
    assert_eq!(r2.built.counts, r1.built.counts);
    assert_eq!(r2.triangulated_faces, 6);
    assert_eq!(mesh_vertices(&r2.built.mesh), mesh_vertices(&r1.built.mesh));
    assert_eq!(mesh_faces(&r2.built.mesh), mesh_faces(&r1.built.mesh));

    // Also verify import.mesh_obj@1 reports triangulated_faces = 6 and requires unit.
    let reg = setup_registry();
    let tmp = TmpRoots::new("ac12");
    let roots = tmp.roots();
    let (mut tree, ns) = setup_project();
    let cmd = import_mesh_obj_command().unwrap();

    // Missing unit fails unit_required.
    {
        let env = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree, ns);
        let err = cmd.prepare(&env, &ImportParams::new("root://in/cube_quads.obj"), None).unwrap_err();
        assert_eq!(err.code(), "unit_required");
    }

    let mut blobs = MemoryBlobs::default();
    let env = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree, ns);
    let mut params = ImportParams::new("root://in/cube_quads.obj");
    params.unit = Some(LengthUnit::Mm);
    let prepared = cmd.prepare(&env, &params, Some(&mut blobs as &mut dyn BlobSink)).unwrap();
    let recorded = prepared.events().to_vec();
    let tree_before = tree.clone();
    let out = prepared.commit(&mut tree).unwrap();

    let counts = out.report.entity_counts();
    assert_eq!(counts.get(&TypeName::new("mesh.face").unwrap()).copied(), Some(12));
    assert_eq!(counts.get(&TypeName::new("mesh.vertex").unwrap()).copied(), Some(8));
    assert_eq!(counts.get(&TypeName::new("mesh.triangulated_face").unwrap()).copied(), Some(6));

    // Verify exact replay is IDENTICAL.
    let renv = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree_before, ns);
    assert_eq!(cmd.replay(&renv, &out.event, &recorded).unwrap(), ReplayOutcome::Identical);

    // Staged blob decodes to identical vertices in metres.
    let el = tree.element(&out.event.entities[0]).unwrap();
    let digest = el.slots().get(&tree.active_stage()).unwrap().digest.unwrap();
    let payload = blobs.blobs.get(&digest).unwrap();
    let mut bm = default_budget();
    let mat = decode_staged_mesh_payload(payload, LengthUnit::Mm, frame0(), &mut bm).unwrap();
    assert_eq!(mesh_vertices(&mat), mesh_vertices(&r1.built.mesh));
    assert_eq!(mesh_faces(&mat), mesh_faces(&r1.built.mesh));
}

#[test]
fn ac3_with_mtl_counts_ignored_keywords_and_never_opens_mtl() {
    let bytes = fixture_bytes("with_mtl.obj");
    let mut b = default_budget();
    // Pure in-memory decode cannot open any file; `missing.mtl` does not exist anywhere.
    let r = read_obj_bytes(&bytes, LengthUnit::Mm, frame0(), &mut b).unwrap();
    assert_eq!(r.built.counts.faces, 12);
    assert_eq!(r.triangulated_faces, 6);
    assert_eq!(r.ignored_statements.get("mtllib").copied(), Some(1));
    assert_eq!(r.ignored_statements.get("usemtl").copied(), Some(2));
    assert_eq!(r.ignored_statements.get("vt").copied(), Some(24));

    // Also run through import.mesh_obj@1 in a temp root that does NOT contain missing.mtl.
    let reg = setup_registry();
    let tmp = TmpRoots::new("ac3");
    assert!(!tmp.base.join("in/missing.mtl").exists());
    let roots = tmp.roots();
    let (mut tree, ns) = setup_project();
    let cmd = import_mesh_obj_command().unwrap();
    let mut blobs = MemoryBlobs::default();
    let env = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree, ns);
    let mut params = ImportParams::new("root://in/with_mtl.obj");
    params.unit = Some(LengthUnit::Mm);
    let out = cmd.prepare(&env, &params, Some(&mut blobs as &mut dyn BlobSink)).unwrap().commit(&mut tree).unwrap();

    let counts = out.report.entity_counts();
    assert_eq!(counts.get(&TypeName::new("obj.ignored.mtllib").unwrap()).copied(), Some(1));
    assert_eq!(counts.get(&TypeName::new("obj.ignored.usemtl").unwrap()).copied(), Some(2));
    assert_eq!(counts.get(&TypeName::new("obj.ignored.vt").unwrap()).copied(), Some(24));
    assert_eq!(out.report.dropped_total(), 3);
}

#[test]
fn ac4_bad_index_fails_malformed_line_10_and_journals_nothing() {
    let bytes = fixture_bytes("bad_index.obj");
    let mut b = default_budget();
    let err = read_obj_bytes(&bytes, LengthUnit::Mm, frame0(), &mut b).unwrap_err();
    match err {
        IoError::Malformed { at, .. } => assert_eq!(at.line, Some(10), "expected line 10, got {at:?}"),
        other => panic!("expected Malformed line 10, got {other:?}"),
    }

    let reg = setup_registry();
    let tmp = TmpRoots::new("ac4");
    let roots = tmp.roots();
    let (tree, ns) = setup_project();
    let before = tree.state_digest().unwrap();
    let cmd = import_mesh_obj_command().unwrap();
    let env = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree, ns);
    let mut params = ImportParams::new("root://in/bad_index.obj");
    params.unit = Some(LengthUnit::Mm);
    let err = cmd.prepare(&env, &params, None).unwrap_err();
    assert_eq!(err.code(), "malformed");
    match err {
        ImportError::Reader(IoError::Malformed { at, .. }) => assert_eq!(at.line, Some(10)),
        other => panic!("expected Reader(Malformed line 10), got {other:?}"),
    }
    assert_eq!(tree.state_digest().unwrap(), before);
}

#[test]
fn ac5_export_round_trip_bit_identical_and_conformance_kit() {
    // Include high-precision f64 coordinates that would lose bits in f32, verifying bit-identical
    // shortest round-trip decimal formatting (REQ-004, AC-5).
    let mut builder = fid_io_mesh::MeshBuilder::new(SourcePrecision::F64);
    let mut b0 = default_budget();
    let pos = fid_io_reg::Position::byte(0);
    let pts = [
        [0.123_456_789_012_345_68, -0.000_000_123_456_789, 1.0 / 3.0],
        [10.987_654_321_098_765, 2.5, -7.125],
        [0.0, 1.0, 0.0],
    ];
    for p in pts {
        builder.push_vertex(p, &mut b0, pos).unwrap();
    }
    builder.push_face_u64([0, 1, 2], &mut b0, pos).unwrap();
    let precise_mesh = builder.build_mesh(frame0(), &mut b0, pos).unwrap().mesh;

    // Export in metres without normals and with normals; re-import is bit-identical.
    for with_normals in [false, true] {
        let mut sink = VecSink(Vec::new());
        let opts = ObjExportOptions { unit: LengthUnit::M, normals: with_normals, object_name: "precise".into() };
        let summary = write_obj(&precise_mesh, &opts, &mut sink).unwrap();
        assert_eq!(summary.vertices, 3);
        assert_eq!(summary.triangles, 1);
        assert_eq!(summary.normals_written, with_normals);

        let mut br = default_budget();
        let back = read_obj_bytes(&sink.0, LengthUnit::M, frame0(), &mut br).unwrap();
        assert_eq!(back.built.mesh.vertex_count(), precise_mesh.vertex_count());
        assert_eq!(mesh_faces(&back.built.mesh), mesh_faces(&precise_mesh));
        if with_normals {
            assert_eq!(back.normals.len(), 1);
        }
        for i in 0..precise_mesh.vertex_count() {
            let orig = precise_mesh.vertex(i).unwrap();
            let got = back.built.mesh.vertex(i).unwrap();
            assert_eq!(orig[0].to_bits(), got[0].to_bits(), "v[{i}].x bits differ (normals={with_normals})");
            assert_eq!(orig[1].to_bits(), got[1].to_bits(), "v[{i}].y bits differ (normals={with_normals})");
            assert_eq!(orig[2].to_bits(), got[2].to_bits(), "v[{i}].z bits differ (normals={with_normals})");
        }
    }

    // AC-1 cube exported and re-imported in mm -> bit-identical.
    let mut bc = default_budget();
    let cube_mesh =
        read_obj_bytes(&fixture_bytes("cube_quads.obj"), LengthUnit::Mm, frame0(), &mut bc).unwrap().built.mesh;
    let mut cube_sink = VecSink(Vec::new());
    write_obj(&cube_mesh, &ObjExportOptions::default(), &mut cube_sink).unwrap();
    let sha = Digest::from_bytes(Sha256::digest(&cube_sink.0).into());

    // Pass the shared fid-io-reg export conformance kit!
    let reg = setup_registry();
    let tmp = TmpRoots::new("exp_kit");
    let roots = tmp.roots();
    let out_dir = tmp.out_dir();
    let fmt = obj_format_id().unwrap();
    let cmd = export_mesh_obj_command().unwrap();
    let defs = obj_command_defs(&reg).unwrap();
    assert_eq!(defs.len(), 2);
    assert_eq!(format!("{}@{}", defs[0].id, defs[0].major), "import.mesh_obj@1");
    assert_eq!(format!("{}@{}", defs[1].id, defs[1].major), "export.mesh_obj@1");

    let source = SourceRef::One("22222222-3333-5444-8555-666666666666".to_string());
    let default_opts = CValue::Obj(BTreeMap::new());
    let variants = vec![
        fid_canon::parse(b"{\"normals\":true}").unwrap(),
        fid_canon::parse(b"{\"unit\":\"m\"}").unwrap(),
        fid_canon::parse(b"{\"normals\":\"yes\"}").unwrap(),
        fid_canon::parse(b"{\"unknown\":1}").unwrap(),
    ];
    let fx = export_conformance::Fixture {
        registry: &reg,
        roots: &roots,
        root_id: "out",
        root_dir: &out_dir,
        format: &fmt,
        file_name: "cube.obj",
        source: &source,
        options: &default_opts,
        expected_sha256: &sha,
        option_variants: &variants,
        fail_after: 64,
    };
    export_conformance::check(&cmd, &defs[1], &cube_mesh, &fx).unwrap();

    // Verify ExportEnv with normals=true emits vn and f i//n lines.
    let exp_env = ExportEnv::new(&reg, &roots, Principal::Agent);
    let mut ep = ExportParams::new(source, None, "root://out/cube_normals.obj");
    ep.options = fid_canon::parse(b"{\"normals\":true,\"unit\":\"mm\"}").unwrap();
    let _ = cmd.prepare(&exp_env, &ep, &cube_mesh).unwrap().place().unwrap();
    let written = fs::read_to_string(out_dir.join("cube_normals.obj")).unwrap();
    assert!(written.contains("vn "));
    assert!(written.contains("//1"));
}

#[test]
fn export_overflow_in_um_fails_atomically_and_m_succeeds() {
    let mesh =
        Mesh::from_points(frame0(), &[[1e305, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], &[[0, 1, 2]]).unwrap();
    let mut um_sink = VecSink(Vec::new());
    let um_opts = ObjExportOptions { unit: LengthUnit::Um, ..ObjExportOptions::default() };
    let err = write_obj(&mesh, &um_opts, &mut um_sink).unwrap_err();
    assert!(matches!(err, IoError::Malformed { reason: "non_finite_coordinate", .. }), "unexpected error: {err:?}");
    assert!(um_sink.0.is_empty(), "failed OBJ export must write 0 bytes, wrote {}", um_sink.0.len());

    let mut m_sink = VecSink(Vec::new());
    let m_opts = ObjExportOptions { unit: LengthUnit::M, ..ObjExportOptions::default() };
    write_obj(&mesh, &m_opts, &mut m_sink).unwrap();
    let mut bc = default_budget();
    let rt = read_obj_bytes(&m_sink.0, LengthUnit::M, frame0(), &mut bc).unwrap();
    assert_eq!(rt.built.mesh.vertex(0), Some([1e305, 0.0, 0.0]));
}

// ------------------------------------------------------------------ review fixes (PR #768)

#[test]
fn staged_import_reports_dropped_vn_normals() {
    let reg = setup_registry();
    let tmp = TmpRoots::new("vn_dropped");
    let roots = tmp.roots();
    let obj = b"v 0 0 0\nv 1 0 0\nv 0 1 0\nvn 0 0 1\nvn 0 0 1\nf 1//1 2//2 3//1\n";
    fs::write(tmp.base.join("in").join("normals.obj"), obj).unwrap();
    let (mut tree, ns) = setup_project();
    let cmd = import_mesh_obj_command().unwrap();
    let mut blobs = MemoryBlobs::default();
    let env = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree, ns);
    let mut params = ImportParams::new("root://in/normals.obj");
    params.unit = Some(LengthUnit::M);
    let out = cmd.prepare(&env, &params, Some(&mut blobs as &mut dyn BlobSink)).unwrap().commit(&mut tree).unwrap();
    let dropped: Vec<String> = out
        .report
        .dropped()
        .iter()
        .map(|d| format!("{} {} {}", d.kind.as_str(), d.reason.as_str(), d.detail.text().as_display()))
        .collect();
    assert_eq!(dropped, ["obj.vn property_not_staged vn:2"]);

    // Without `vn` nothing is reported as dropped.
    let mut blobs2 = MemoryBlobs::default();
    let env2 = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree, ns);
    let mut params2 = ImportParams::new("root://in/cube_quads.obj");
    params2.unit = Some(LengthUnit::Mm);
    let out2 = cmd.prepare(&env2, &params2, Some(&mut blobs2 as &mut dyn BlobSink)).unwrap().commit(&mut tree).unwrap();
    assert_eq!(out2.report.dropped_total(), 0);
}

#[test]
fn distinct_ignored_keywords_are_capped() {
    use fid_io_mesh::obj::MAX_IGNORED_KEYWORDS;
    let mut text = String::from("v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n");
    // 10,000 distinct unknown keywords, each used twice, plus `vt` first so it is listed.
    text.push_str("vt 0 0\n");
    for i in 0..10_000 {
        text.push_str(&format!("kw{i:05} a\nkw{i:05} b\n"));
    }
    let mut b = default_budget();
    let r = read_obj_bytes(text.as_bytes(), LengthUnit::M, frame0(), &mut b).unwrap();
    assert_eq!(r.ignored_statements.len(), MAX_IGNORED_KEYWORDS);
    assert_eq!(r.ignored_statements.get("vt").copied(), Some(1));
    // First-seen keywords are kept with exact counts; the rest share one counter.
    assert_eq!(r.ignored_statements.get("kw00000").copied(), Some(2));
    let listed: u64 = r.ignored_statements.values().sum();
    assert_eq!(listed + r.ignored_statements_other, 1 + 20_000);
    assert_eq!(r.ignored_statements_other, 2 * (10_000 - (MAX_IGNORED_KEYWORDS as u64 - 1)));
    // Each listed keyword is charged to the allocation budget (its length plus 64 bytes);
    // the unlisted ones cost nothing.
    let mut b_base = default_budget();
    read_obj_bytes(
        b"v 0 0 0
v 1 0 0
v 0 1 0
f 1 2 3
",
        LengthUnit::M,
        frame0(),
        &mut b_base,
    )
    .unwrap();
    let keyword_bytes: u64 = r.ignored_statements.keys().map(|k| k.len() as u64 + 64).sum();
    assert_eq!(b.alloc_used() - b_base.alloc_used(), keyword_bytes);

    // Through import.mesh_obj@1 the overflow is one count and one dropped item.
    let reg = setup_registry();
    let tmp = TmpRoots::new("kw_cap");
    let roots = tmp.roots();
    fs::write(tmp.base.join("in").join("many_kw.obj"), text.as_bytes()).unwrap();
    let (mut tree, ns) = setup_project();
    let cmd = import_mesh_obj_command().unwrap();
    let mut blobs = MemoryBlobs::default();
    let env = ImportEnv::new(&reg, &roots, Principal::Agent, principal_commit(), &tree, ns);
    let mut params = ImportParams::new("root://in/many_kw.obj");
    params.unit = Some(LengthUnit::M);
    let out = cmd.prepare(&env, &params, Some(&mut blobs as &mut dyn BlobSink)).unwrap().commit(&mut tree).unwrap();
    let counts = out.report.entity_counts();
    assert_eq!(counts.get(&TypeName::new("obj.ignored_overflow").unwrap()).copied(), Some(r.ignored_statements_other));
    assert_eq!(out.report.dropped_total(), MAX_IGNORED_KEYWORDS as u64 + 1);
}

#[test]
fn negative_zero_round_trips_bit_identically() {
    let mesh =
        Mesh::from_points(frame0(), &[[-0.0, 0.0, -0.0], [1.0, -0.0, 0.0], [0.0, 1.0, -0.0]], &[[0, 1, 2]]).unwrap();
    let mut sink = VecSink(Vec::new());
    write_obj(&mesh, &ObjExportOptions { unit: LengthUnit::M, ..ObjExportOptions::default() }, &mut sink).unwrap();
    assert!(String::from_utf8_lossy(&sink.0).contains("v -0 0 -0\n"));
    let mut b = default_budget();
    let back = read_obj_bytes(&sink.0, LengthUnit::M, frame0(), &mut b).unwrap();
    for i in 0..3 {
        let (a, c) = (mesh.vertex(i).unwrap(), back.built.mesh.vertex(i).unwrap());
        assert_eq!(a.map(f64::to_bits), c.map(f64::to_bits), "v[{i}]");
    }
}

/// MeshLab and Open3D write the colour of a vertex behind its coordinates.
#[test]
fn a_vertex_may_have_a_weight_or_a_colour() {
    let read = |more: &str| {
        let text = format!("v 0 0 0{more}\nv 1 0 0{more}\nv 0 1 0{more}\nf 1 2 3\n");
        read_obj_bytes(text.as_bytes(), LengthUnit::M, frame0(), &mut default_budget())
    };
    let plain = read("").unwrap();
    for (more, coloured) in [(" 1.0", 0), (" 1 0.5 0", 3), (" 1 0.5 0 1", 3)] {
        let with = read(more).unwrap();
        assert_eq!(with.built.mesh, plain.built.mesh);
        assert_eq!(with.coloured_vertices, coloured);
    }
    for more in [" 1 0.5", " 1 1 1 1 1", " 1 0.5 red"] {
        assert!(read(more).is_err(), "{more}");
    }
}

/// Long faces are written over several lines, and names in the alphabet of the writer's system.
#[test]
fn a_statement_goes_on_after_a_backslash_and_a_name_may_be_latin_1() {
    let mut file =
        b"# Teil C:\\\no Geh\xe4use\nv 0 0 0\nv 1 0 0\nv 1 \\\r\n 1 0\nv 0 1 0\nf 1 2 \\\n3 \\\n4\n".to_vec();
    let read = |file: &[u8]| read_obj_bytes(file, LengthUnit::M, frame0(), &mut default_budget());
    let r = read(&file).unwrap();
    assert_eq!((r.built.counts.vertices, r.built.counts.faces), (4, 2));
    assert_eq!(r.built.mesh.vertex(2), Some([1., 1., 0.]));
    assert_eq!(r.object_names[0].as_display().to_string(), "Geh\u{e4}use");
    // The place of a fault is the line of the file, also after such a statement.
    file.extend(b"f 1 2 9\n");
    let e = read(&file).unwrap_err();
    assert!(e.to_string().contains("line 11"), "{e}");
    // One that never ends is not followed without a bound.
    let endless = b"f \\\n".iter().copied().chain(b"1 \\\n".repeat(40_000)).collect::<Vec<_>>();
    assert!(matches!(read(&endless), Err(IoError::Malformed { reason: "line_too_long", .. })));
}
