//! `IO.CAD.STEP.CMD`: AC-1, AC-2 (the IDs inside a body), AC-3, AC-5 and AC-8 on the command itself,
//! and the place of a body in its assembly. The composed bus is in `fid-compose`,
//! `tests/import_geometry.rs`. AC-4 needs the isolated worker and AC-7 the file `corpus/step.toml`;
//! neither is in the repository.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use fid_canon::{CValue, Digest as CanonDigest};
use fid_geo_cad::{Body, TopologyId};
use fid_geo_frame::Rigid;
use fid_io_cad::doc::{self, CadDoc};
use fid_io_cad::step::{import_command, number};
use fid_io_reg::env::import::{
    register_import_events, BlobSink, ImportEnv, ImportError, ImportParams, ImportRun, MemoryBlobs, PreparedImport,
};
use fid_io_reg::prov::{PrincipalCommit, PrincipalKind};
use fid_io_reg::roots::{RootAccess, RootId, RootSet};
use fid_io_reg::{Budget, LimitRequest, Principal, Registry};
use fid_io_step::{build_bodies, BrepOptions};
use fid_project::{ElementTypeDef, ElementTypeRegistry, Tree, Uuid};
use fid_types::Digest;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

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
        for part in ["occt", "hand"] {
            roots.insert(RootId::new(part).unwrap(), RootAccess::Import, fixtures().join("brep").join(part));
        }
        roots.insert(RootId::new("pmi").unwrap(), RootAccess::Import, fixtures().join("../pmi/occt"));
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
        let mut budget = Budget::new(Principal::Script, &LimitRequest::default()).unwrap();
        let built = build_bodies(&file, &header, &BrepOptions::default(), &|_| [7; 16], &mut budget, &|| false);
        for made in built.unwrap().bodies {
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

/// The number `key` of the part `name` in the reference that the program that wrote the parts gave.
fn reference(of: &CValue, name: &str, key: &str) -> Vec<f64> {
    let CValue::Obj(parts) = of else { panic!("reference") };
    let CValue::Obj(part) = &parts[name] else { panic!("{name}") };
    match &part[key] {
        CValue::Num(n) => vec![*n],
        CValue::Arr(a) => a.iter().map(|v| if let CValue::Num(n) = v { *n } else { panic!("{key}") }).collect(),
        other => panic!("{other:?}"),
    }
}

/// The whole command over parts of an independent CAD kernel (`brep/occt/README.md`): every solid is an
/// element, with the faces and the size that kernel gives, and nothing is left out.
#[test]
fn parts_of_another_cad_kernel_are_imported_whole() {
    let text = std::fs::read(fixtures().join("brep/occt/reference.json")).unwrap();
    let all = fid_canon::parse(&text).unwrap();
    let CValue::Obj(parts) = &all else { panic!("reference") };
    let names: Vec<&String> = parts.keys().collect();
    assert_eq!(names.len(), 60);
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                while let Some(name) = names.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let mut bench = Bench::new(ONE);
                    let plan = bench.prepare(&format!("root://occt/{name}.stp")).unwrap();
                    let number = |key: &str| reference(&all, name, key);
                    let made = bench.payloads(&plan);
                    assert_eq!(made.len() as f64, number("solids")[0].max(1.0), "{name}");
                    let faces: usize = made.iter().map(|m| m.1.faces().len()).sum();
                    assert_eq!(faces as f64, number("faces")[0], "{name}");
                    assert!(made.iter().all(|m| m.0.missing_faces == 0), "{name}");
                    assert_eq!(plan.report().dropped_total(), 0, "{name}");
                    // Where the kernel cannot tell the inside of a face the answer says so, and gives no
                    // size of a part of a torus rather than that of the whole torus.
                    let unknown = plan.report().warnings().iter().any(|w| w.code.as_str() == "face_inside_undecided");
                    let whole = ["sphere", "sphere_tilted", "hollow_sphere", "torus"].contains(&name.as_str());
                    let part = ["torus_cut", "torus_part"].contains(&name.as_str());
                    assert!(!unknown || whole || part, "{name}");
                    let crease = plan.report().warnings().iter().any(|w| w.code.as_str() == "face_not_comparable");
                    assert_eq!(crease, name.starts_with("revolve") || *name == "ellipse_prism", "{name}");
                    assert_eq!(plan.comparable(0), !unknown && !crease, "{name}");
                    if part && unknown {
                        assert_eq!(plan.size(0).unwrap().extent, None, "{name}");
                    } else if made.len() == 1 {
                        let size = plan.size(0).unwrap().extent.unwrap();
                        let (lo, hi) = (number("min"), number("max"));
                        // The size is in the unit of the file, the reference in millimetres.
                        let unit = &plan.report().metadata()[&fid_io_reg::Code::new("unit").unwrap()];
                        let mm = [("mm", 1.0), ("in", 25.4), ("m", 1e3)];
                        let mm = mm.iter().find(|u| *unit.text() == fid_io_reg::UntrustedText::new(u.0)).unwrap().1;
                        for k in 0..3 {
                            let want = hi[k] - lo[k];
                            // The reference has its box larger by 1e-7 mm on every side.
                            assert!((size[k] * mm - want).abs() <= 1e-6 * want.max(1.0), "{name} {size:?}");
                        }
                    }
                }
            });
        }
    });
}

/// The files made by hand, each with one trap (`brep/hand/make_cases.py`).
#[test]
fn files_with_one_trap_each_are_imported_or_refused_with_the_reason() {
    let mut names: Vec<String> = std::fs::read_dir(fixtures().join("brep/hand"))
        .unwrap()
        .filter_map(|e| e.unwrap().file_name().into_string().unwrap().strip_suffix(".stp").map(String::from))
        .collect();
    names.sort();
    let mut seen = Vec::new();
    for name in &names {
        let mut bench = Bench::new(ONE);
        seen.push(match bench.prepare(&format!("root://hand/{name}.stp")) {
            Ok(plan) => {
                let made = bench.payloads(&plan);
                let missing: u64 = made.iter().map(|m| m.0.missing_faces).sum();
                (name.as_str(), made.iter().map(|m| m.1.faces().len()).sum(), missing, "")
            }
            Err(e) => (name.as_str(), 0, 0, e.code()),
        });
    }
    assert_eq!(
        seen,
        [
            ("block_with_hole", 7, 0, ""),
            ("cone_vertex_loop", 2, 0, ""),
            ("conics", 1, 0, ""),
            ("cube_ap242", 6, 0, ""),
            ("dome", 3, 0, ""),
            ("faceted", 6, 0, ""),
            ("flat_cap", 3, 0, ""),
            ("half_ball", 2, 0, ""),
            ("knob", 3, 0, ""),
            ("loop_apart", 1, 1, ""),
            ("metres", 6, 0, ""),
            ("non_manifold", 3, 0, ""),
            ("offsets", 3, 0, ""),
            ("open_loop", 2, 0, ""),
            ("skipped_surface", 5, 1, ""),
            ("sphere_poles", 1, 0, ""),
            ("spline_seam", 1, 0, ""),
            ("swept_lines", 4, 0, ""),
            ("unsewn", 6, 0, ""),
            ("void", 12, 0, ""),
            ("wires", 0, 0, "step_no_body"),
        ]
    );
}

/// A wall whose ends are 1.4 um apart in the file: one seam, and the answer names the surface and the gap.
#[test]
fn a_surface_that_nearly_closes_is_told() {
    let dir = std::env::temp_dir().join(format!("fid-io-cad-nearly-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let text = std::fs::read_to_string(fixtures().join("brep/nearly/spline.stp")).unwrap();
    let moved = text.replace("(20.,-2.22044604925E-16,", "(20.001,0.001,");
    assert_ne!(moved, text);
    std::fs::write(dir.join("wall.stp"), moved).unwrap();
    let mut bench = Bench::new(ONE);
    bench.roots.insert(RootId::new("nearly").unwrap(), RootAccess::Import, dir.clone());
    let plan = bench.prepare("root://nearly/wall.stp").unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let told: Vec<String> = plan
        .report()
        .warnings()
        .iter()
        .filter(|w| w.code.as_str() == "surface_nearly_closed")
        .map(|w| w.detail.text().as_display().to_string())
        .collect();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("up to 1.41 um apart") && told[0].ends_with("(#31)"), "{}", told[0]);
}

/// `n` cubes in one file: the entities of one, again and again under other numbers.
fn cubes(n: usize) -> String {
    let one = std::fs::read_to_string(fixtures().join("brep/cube_ap242.stp")).unwrap();
    let (head, rest) = one.split_once("DATA;").unwrap();
    let (data, tail) = rest.split_once("ENDSEC;").unwrap();
    let mut out = format!("{head}DATA;");
    for i in 0..n {
        let mut parts = data.split('#');
        out.push_str(parts.next().unwrap());
        for part in parts {
            let digits = part.find(|c: char| !c.is_ascii_digit()).unwrap();
            let number: usize = part[..digits].parse().unwrap();
            out.push_str(&format!("#{}{}", number + i * 10_000, &part[digits..]));
        }
    }
    out + "ENDSEC;" + tail
}

/// Cancelled in the middle of the work, an import stops soon and has nothing to commit.
#[test]
fn a_cancelled_import_stops_between_bodies() {
    let dir = std::env::temp_dir().join(format!("fid-io-cad-cancel-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("many.stp"), cubes(600)).unwrap();
    let mut bench = Bench::new(ONE);
    bench.roots.insert(RootId::new("many").unwrap(), RootAccess::Import, dir.clone());
    let run = |after: Option<Duration>| {
        let flag = AtomicBool::new(false);
        let begun = Instant::now();
        std::thread::scope(|s| {
            if let Some(after) = after {
                let flag = &flag;
                s.spawn(move || {
                    std::thread::sleep(after);
                    flag.store(true, Ordering::SeqCst);
                });
            }
            let mut env = bench.env(&bench.tree);
            env.cancel = Some(&flag);
            let made = import_command().unwrap().prepare(&env, &ImportParams::new("root://many/many.stp"), None);
            (made.map(|p| p.report().entity_counts().len()).map_err(|e| e.code().to_string()), begun.elapsed())
        })
    };
    let (whole, takes) = run(None);
    assert!(whole.is_ok(), "{whole:?}");
    for part in [4, 2] {
        let after = takes / part;
        let (made, ended) = run(Some(after));
        assert_eq!(made, Err("cancelled".into()));
        assert!(ended < after + Duration::from_secs(2), "{ended:?} of {takes:?}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_common_datum_without_its_brackets_is_named() {
    let plan = Bench::new(ONE).prepare("root://pmi/common_datum.stp").unwrap();
    let said: Vec<String> = plan
        .report()
        .warnings()
        .iter()
        .filter(|w| w.code.as_str() == "common_datum_without_brackets")
        .map(|w| w.detail.text().as_display().to_string())
        .collect();
    assert!(said.len() == 1 && said[0].starts_with("#529: a common datum without the brackets"), "{said:?}");
}

/// The length unit of a file that has it as a conversion: the millimetre in other words, a unit
/// with a name of its own, and a name and a factor that contradict each other.
#[test]
fn a_unit_written_as_a_conversion_is_read_and_a_doubt_is_put_in_words() {
    let dir = std::env::temp_dir().join(format!("fid-io-cad-units-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let cube = std::fs::read_to_string(fixtures().join("brep/cube_ap242.stp")).unwrap();
    let unit = "#9001=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));";
    assert!(cube.contains(unit));
    let run = |name: &str, factor: &str, prefix: &str| {
        let conversion = format!(
            "#9901=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT({prefix},.METRE.));\n\
             #9902=DIMENSIONAL_EXPONENTS(1.,0.,0.,0.,0.,0.,0.);\n\
             #9903=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE({factor}),#9901);\n\
             #9001=(CONVERSION_BASED_UNIT('{name}',#9903)LENGTH_UNIT()NAMED_UNIT(#9902));"
        );
        std::fs::write(dir.join("cube.stp"), cube.replace(unit, &conversion)).unwrap();
        let mut bench = Bench::new(ONE);
        bench.roots.insert(RootId::new("units").unwrap(), RootAccess::Import, dir.clone());
        bench.prepare("root://units/cube.stp").map(|plan| {
            let words =
                |w: &fid_io_reg::report::Warning| format!("{} {}", w.code.as_str(), w.detail.text().as_display());
            let size = plan.size(0).unwrap().extent.unwrap()[0];
            (size, plan.report().warnings().iter().map(words).collect::<Vec<String>>())
        })
    };
    let (size, warned) = run("MILLIMETRE", "1.", ".MILLI.").unwrap();
    assert!((size - 20.0).abs() < 1e-9 && warned.is_empty(), "{size} {warned:?}");
    let (size, warned) = run("SHOP UNIT", "10.", ".MILLI.").unwrap();
    assert!((size - 20.0).abs() < 1e-9, "{size}");
    let [said] = warned.as_slice() else { panic!("{warned:?}") };
    assert!(
        said.starts_with("length_unit_by_factor")
            && said.contains("the unit \"SHOP UNIT\" is not known and is taken as cm, because the file gives it 10 mm"),
        "{said}"
    );
    let refused = run("FOOT", "304.81", ".MILLI.").unwrap_err();
    let said = refused.to_string();
    assert_eq!(refused.code(), "step_unit_contradiction");
    assert!(said.contains("is named \"FOOT\", but the file gives it 304.81 mm"), "{said}");
    // A name that says millimetre, with the factor of the metre, would make the part a thousand times larger.
    for name in ["MM", "MILIMETRO", "INCHES"] {
        assert_eq!(run(name, "1.", "$").unwrap_err().code(), "step_unit_contradiction", "{name}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
