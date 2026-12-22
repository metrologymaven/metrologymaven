//! `IO.CAD.STEP.CMD`: AC-1, AC-2 (the IDs inside a body), AC-3, AC-5 and AC-8 on the command itself,
//! and the place of a body in its assembly. The composed bus is in `fid-compose`,
//! `tests/import_geometry.rs`. AC-4 needs the isolated worker and AC-7 the file `corpus/step.toml`;
//! neither is in the repository.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use fid_canon::{CValue, Digest as CanonDigest};
use fid_geo_cad::{Body, TopologyId};
use fid_geo_frame::Rigid;
use fid_io_cad::doc::{self, CadDoc};
use fid_io_cad::step::import_command;
use fid_io_reg::env::import::{
    register_import_events, BlobSink, ImportEnv, ImportError, ImportParams, ImportRun, MemoryBlobs, PreparedImport,
};
use fid_io_reg::prov::{PrincipalCommit, PrincipalKind};
use fid_io_reg::roots::{RootAccess, RootId, RootSet};
use fid_io_reg::{Principal, Registry};
use fid_io_step::brep::{build_brep, number, BrepOptions};
use fid_project::{ElementTypeDef, ElementTypeRegistry, Tree, Uuid};
use fid_types::Digest;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/cad/step")
}

struct Bench {
    reg: Registry,
    roots: RootSet,
    tree: Tree,
    ns: Uuid,
    blobs: MemoryBlobs,
}
impl Bench {
    fn new(ns: &str) -> Bench {
        let mut roots = RootSet::new();
        for part in ["brep", "asm", "hdr", "cmd"] {
            roots.insert(RootId::new(part).unwrap(), RootAccess::Import, fixtures().join(part));
        }
        let mut reg = Registry::new();
        fid_io_cad::register(&mut reg).unwrap();
        let mut types = ElementTypeRegistry::new();
        let schema = CValue::Obj([("type".to_string(), CValue::Str("object".into()))].into());
        types.register(ElementTypeDef::new(doc::ELEMENT_TYPE, schema, "cad").unwrap()).unwrap();
        register_import_events(&mut types, &[&import_command().unwrap().command_id().unwrap()]).unwrap();
        let ns = Uuid::parse(ns).unwrap();
        Bench { reg, roots, tree: Tree::new(ns, Arc::new(types)).unwrap(), ns, blobs: MemoryBlobs::default() }
    }
    fn env<'a>(&'a self, tree: &'a Tree) -> ImportEnv<'a> {
        let who =
            PrincipalCommit { kind: PrincipalKind::Agent, commit: CanonDigest([0x3c; 32]), on_behalf_of_commit: None };
        ImportEnv::new(&self.reg, &self.roots, Principal::Agent, who, tree, self.ns)
    }
    fn prepare(&mut self, source: &str) -> Result<PreparedImport, ImportError> {
        let mut blobs = std::mem::take(&mut self.blobs);
        let params = ImportParams::new(source);
        let made =
            import_command().unwrap().prepare(&self.env(&self.tree), &params, Some(&mut blobs as &mut dyn BlobSink));
        self.blobs = blobs;
        made
    }
    fn payloads(&self, plan: &PreparedImport) -> Vec<(CadDoc, Body)> {
        let CValue::Arr(list) = fid_canon::parse(plan.manifest()).unwrap() else { panic!("manifest") };
        let blob = |d: &Digest| self.blobs.blobs[d].clone();
        let body = |v: &CValue| {
            let CValue::Str(s) = v else { panic!("{v:?}") };
            let payload = blob(&Digest::parse(s).unwrap());
            doc::read(&payload, |b| Ok(blob(&b.address))).unwrap()
        };
        list.iter().map(body).collect()
    }
}
const ONE: &str = "11111111-2222-5333-8444-555555555555";
const OTHER: &str = "99999999-2222-5333-8444-555555555555";

#[test]
fn ac1_ac2_ac8_a_cube_keeps_its_file_its_numbers_and_its_ids() {
    let source = "root://brep/cube_ap242.stp";
    let mut bench = Bench::new(ONE);
    let plan = bench.prepare(source).unwrap();
    let made = bench.payloads(&plan);
    let [(cube, body)] = made.as_slice() else { panic!("{} bodies", made.len()) };
    assert_eq!(body.faces().len(), 6);
    assert!(cube.placement.is_none() && cube.missing_faces == 0 && cube.path.is_empty());
    let file = std::fs::read(fixtures().join("brep/cube_ap242.stp")).unwrap();
    assert_eq!(bench.blobs.blobs[&cube.source.address], file);
    assert!(plan.parts().contains(&cube.source.address) && plan.parts().contains(&cube.body.address));
    // Every face, edge and vertex has a number of the file, and the map of the import has them all.
    let ids = body.ids().keys().filter(|id| matches!(id, TopologyId::Imported(_)));
    assert!(ids.clone().count() >= 6 + 12 + 8 && ids.clone().all(|id| number(id).is_some()));
    let map = plan.parts().iter().map(|d| &bench.blobs.blobs[d]);
    let map = map.filter_map(|b| std::str::from_utf8(b).ok()).find(|t| t.contains("fid-step-entities@1")).unwrap();
    for f in body.faces() {
        assert!(map.contains(&format!("\"{}\"", number(f.id()).unwrap())), "{map}");
    }

    let before = bench.tree.clone();
    let recorded = plan.events().to_vec();
    let out = plan.commit(&mut bench.tree).unwrap();
    let again = import_command().unwrap().replay(&bench.env(&before), &out.event, &recorded).unwrap();
    assert_eq!(again.to_string(), "IDENTICAL");

    // Another project: the same bodies with the same IDs. The element has an ID of its project.
    let mut other = Bench::new(OTHER);
    let plan = other.prepare(source).unwrap();
    assert_eq!(other.payloads(&plan), made);
    assert_ne!(plan.event().entities, out.event.entities);
}

#[test]
fn ac3_every_instance_has_its_place_and_shares_the_body_of_its_part() {
    let mut bench = Bench::new(ONE);
    let plan = bench.prepare("root://asm/two_bolts.stp").unwrap();
    let made = bench.payloads(&plan);
    assert_eq!(made.len(), 3);
    let bolts: Vec<_> = made.iter().filter(|(d, _)| d.path.len() == 1).collect();
    let [(a, at_a), (b, at_b)] = bolts.as_slice() else { panic!("{} bolts", bolts.len()) };
    assert_eq!((a.body, a.part), (b.body, b.part));
    assert_eq!([a, b].map(|d| d.placement.unwrap().t()), [[0.01, 0.0, 0.0], [0.03, 0.0, 0.0]]);
    let low = |body: &Body| body.vertices().iter().map(|v| v.point()[0]).fold(f64::INFINITY, f64::min);
    assert!((low(at_a) - 0.008).abs() < 1e-15 && (low(at_b) - 0.028).abs() < 1e-15);
}

#[test]
fn ac5_a_schema_that_is_not_read_is_refused() {
    let mut bench = Bench::new(ONE);
    for (source, code) in [
        ("root://hdr/ap209.stp", "step_schema_unsupported"),
        ("root://hdr/no_unit.stp", "unit_required"),
        ("root://asm/cycle.stp", "step_no_body"),
    ] {
        assert_eq!(bench.prepare(source).unwrap_err().code(), code, "{source}");
    }
}

/// Every kind of curve and surface of the fixtures: a moved body has the same topology and IDs, its
/// points are where the motion puts them, and moving it back gives the body.
#[test]
fn a_placed_body_is_the_body_somewhere_else() {
    // A rotation with rational entries.
    let r = [[2.0, -1.0, 2.0], [2.0, 2.0, -1.0], [-1.0, 2.0, 2.0]].map(|row| row.map(|x| x / 3.0));
    let t = [0.5, -0.25, 0.125];
    let there = Rigid::new(r, t).unwrap();
    let turned = |m: [[f64; 3]; 3], v: [f64; 3]| m.map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2]);
    let inverse: [[f64; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|j| r[j][i]));
    let back = Rigid::new(inverse, turned(inverse, t).map(|x| -x)).unwrap();
    let mut kinds = BTreeSet::new();
    for name in ["cube_ap242", "block_with_hole", "variants"] {
        let file = fid_io_step::parse(&std::fs::read(fixtures().join(format!("brep/{name}.stp"))).unwrap()).unwrap();
        let header = fid_io_step::resolve_header(&file, &Default::default()).unwrap();
        for made in build_brep(&file, &header, &BrepOptions::new([7; 32])).unwrap().bodies {
            let body = made.body;
            let moved = doc::placed(&body, &there).unwrap();
            assert_eq!(moved.ids(), body.ids(), "{name}");
            for (a, b) in body.vertices().iter().zip(moved.vertices()) {
                let want = turned(r, a.point());
                (0..3).for_each(|k| assert!((want[k] + t[k] - b.point()[k]).abs() < 1e-15));
            }
            let home = doc::placed(&moved, &back).unwrap();
            for (a, b) in body.faces().iter().zip(home.faces()) {
                kinds.insert(a.surface().as_analytic().map_or("nurbs", |s| s.kind()));
                let (a, b) = (format!("{:?}", a.surface()), format!("{:?}", b.surface()));
                let numbers = |s: &str| -> Vec<f64> {
                    s.split(|c: char| !(c.is_ascii_digit() || "+-.e".contains(c)))
                        .filter_map(|x| x.parse().ok())
                        .collect()
                };
                let (a, b) = (numbers(&a), numbers(&b));
                assert!(a.len() == b.len() && a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-14), "{a:?}\n{b:?}");
            }
        }
    }
    assert!(kinds.len() >= 3 && kinds.contains("nurbs"), "{kinds:?}");
}
