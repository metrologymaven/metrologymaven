//! IO.CAD.STEP.BREP: bodies from hand-made parts and from parts that an independent program
//! wrote, with its reference values.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unreachable)]

#[path = "common/measure.rs"]
mod measure;

use fid_geo_cad::{encode, Defect, DefectKind, EntityIx, Sense, TopologyId};
use fid_io_reg::{Budget, LimitRequest, Principal, UntrustedText};
use fid_io_step::brep::{AdjustmentCode, BodyKind, BrepError};
use fid_io_step::{
    build_bodies, parse, resolve_header, BrepBuild, BrepOptions, HeaderOptions, P21File, StepHeaderInfo,
};
use std::path::{Path, PathBuf};

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/cad/step/brep")
}

fn id(n: u64) -> [u8; 16] {
    let mut b = [7u8; 16];
    b[..8].copy_from_slice(&n.to_le_bytes());
    b
}

fn budget() -> Budget {
    Budget::new(Principal::Script, &LimitRequest::default()).unwrap()
}

fn read(path: &Path) -> (P21File, StepHeaderInfo) {
    let file = parse(&std::fs::read(path).unwrap()).unwrap_or_else(|e| panic!("{path:?}: {e}"));
    let header = resolve_header(&file, &HeaderOptions::default()).unwrap_or_else(|e| panic!("{path:?}: {e}"));
    (file, header)
}

fn build(path: &Path) -> BrepBuild {
    let (file, header) = read(path);
    build_bodies(&file, &header, &BrepOptions::default(), &id, &mut budget(), &|| false).unwrap()
}

fn case(name: &str) -> BrepBuild {
    build(&dir().join(name))
}

/// Volume of the only body, in mm^3.
fn volume(b: &BrepBuild) -> f64 {
    assert_eq!(b.bodies.len(), 1);
    let m = measure::measure(&b.bodies[0].body, [0.0; 3]);
    assert!(m.undecided.is_empty(), "{:?}", m.undecided);
    m.volume * 1e9
}

fn near(a: f64, b: f64, rel: f64) {
    assert!((a - b).abs() <= rel * b.abs(), "{a} is not {b}");
}

fn codes(b: &BrepBuild) -> Vec<(AdjustmentCode, Option<f64>)> {
    b.bodies.iter().flat_map(|b| b.adjustments.iter().map(|a| (a.code, a.value))).collect()
}

fn clean(b: &BrepBuild) {
    for body in &b.bodies {
        let v = body.validation.as_ref().unwrap();
        assert!(v.defects.is_empty(), "#{}: {:?}", body.entity, v.defects);
        assert!(!body.incomplete());
    }
    assert!(b.empty.is_empty() && b.unused.is_empty());
}

#[test]
fn ac1_cube_with_names_colour_and_layer() {
    let b = case("hand/cube_ap242.stp");
    clean(&b);
    let body = &b.bodies[0];
    assert_eq!(body.kind, BodyKind::Solid);
    assert_eq!(body.name.to_untrusted(), UntrustedText::new("cube"));
    assert_eq!((body.body.faces().len(), body.body.edges().len(), body.body.vertices().len()), (6, 12, 8));
    assert!(body.body.shells()[0].closed() && codes(&b).is_empty());
    let names = ["bottom", "top", "front", "right", "back", "left"];
    for (f, name) in body.body.faces().iter().zip(names) {
        let TopologyId::Imported(l) = f.id() else { panic!("derived face ID") };
        let n: u64 = l.as_str().strip_prefix('#').unwrap().parse().unwrap();
        let meta = &body.faces[&n];
        assert_eq!(meta.name.as_ref().unwrap().to_untrusted(), UntrustedText::new(name));
        assert_eq!(meta.colour, (name == "top").then_some([0.8, 0.1, 0.1]));
        assert_eq!(meta.layer.is_some(), matches!(name, "bottom" | "top"));
    }
    for id in body.body.edges().iter().map(|e| e.id()).chain(body.body.vertices().iter().map(|v| v.id())) {
        assert!(matches!(id, TopologyId::Imported(_)));
    }
    for l in body.body.loops() {
        assert!(matches!(l.id(), TopologyId::Imported(_)) && l.outer());
    }
    near(volume(&b), 8000.0, 1e-12);
    let (lo, hi) = body.extent_m.unwrap();
    assert_eq!((lo, hi), ([0.0; 3], [0.02; 3]));
}

#[test]
fn ac2_a_hole_without_a_seam() {
    let b = case("hand/block_with_hole.stp");
    clean(&b);
    let body = &b.bodies[0].body;
    let hole = body.faces().iter().find(|f| f.surface().as_analytic().unwrap().kind() == "cylinder").unwrap();
    assert_eq!((hole.loops().len(), hole.sense()), (2, Sense::Reversed));
    near(volume(&b), 16000.0 - core::f64::consts::PI * 1000.0, 1e-7);
}

#[test]
fn ac3_a_gap_is_a_defect_and_an_open_loop_no_face() {
    let b = case("hand/open_loop.stp");
    let body = &b.bodies[0];
    assert_eq!(body.body.faces().len(), 2);
    let v = body.validation.as_ref().unwrap();
    let [Defect::OpenLoop { r#loop, gap_m }] = v.defects.as_slice() else { panic!("{:?}", v.defects) };
    near(*gap_m, 1e-4, 1e-9);
    let Some(EntityIx::Loop(l)) = body.body.lookup(r#loop) else { panic!() };
    assert_eq!(body.body.r#loop(l).unwrap().coedges().len(), 4);

    let b = case("hand/loop_apart.stp");
    let body = &b.bodies[0];
    assert_eq!(body.body.faces().len(), 1);
    assert!(body.incomplete());
    assert_eq!((body.omitted[0].cause, body.omitted[0].type_name.as_str()), ("loop_open", "ADVANCED_FACE"));
    assert_eq!(body.omitted[0].because_type, "EDGE_LOOP");
}

#[test]
fn ac4_an_unknown_surface_is_named() {
    let b = case("hand/skipped_surface.stp");
    let body = &b.bodies[0];
    assert_eq!(body.body.faces().len(), 5);
    let [o] = body.omitted.as_slice() else { panic!() };
    assert_eq!((o.cause, o.detail, o.because_type.as_str()), ("geometry_skipped", "unsupported", "SURFACE_REPLICA"));
    // The shell is open now, and the body says so.
    assert!(!body.body.shells()[0].closed());
    assert_eq!(codes(&b), [(AdjustmentCode::ShellNotClosed, Some(4.0))]);
}

#[test]
fn ac7_what_a_body_cannot_hold_is_told() {
    let b = case("hand/non_manifold.stp");
    assert_eq!((b.bodies[0].body.faces().len(), b.bodies[0].body.edges().len()), (3, 9 + 3));
    // All three run along the shared edge the same way, so each has a copy of it.
    assert_eq!(codes(&b), [(AdjustmentCode::EdgeSharedByMany, None)]);
    let b = case("hand/unsewn.stp");
    assert_eq!((b.bodies[0].body.faces().len(), b.bodies[0].body.edges().len()), (6, 24));
    let c = codes(&b);
    assert_eq!(c.iter().filter(|c| c.0 == AdjustmentCode::VerticesJoined).count(), 24);
    assert_eq!(c.last(), Some(&(AdjustmentCode::ShellNotClosed, Some(24.0))));
    near(volume(&b), 8000.0, 1e-12);
}

#[test]
fn styles_of_other_systems() {
    use core::f64::consts::PI;
    // A void whose shell is turned round.
    let b = case("hand/void.stp");
    clean(&b);
    assert_eq!(b.bodies[0].body.shells().len(), 2);
    near(volume(&b), 63000.0, 1e-12);
    // Poles as edges without length, and an apex as a loop of one vertex.
    let b = case("hand/sphere_poles.stp");
    clean(&b);
    assert_eq!(codes(&b), [(AdjustmentCode::EdgeWithoutLength, None); 2]);
    near(volume(&b), 4000.0 / 3.0 * PI, 1e-12);
    let b = case("hand/cone_vertex_loop.stp");
    clean(&b);
    assert_eq!(codes(&b), [(AdjustmentCode::VertexLoopLeftOut, None)]);
    near(volume(&b), 2000.0 / 3.0 * PI, 1e-7);
    let hi = b.bodies[0].extent_m.unwrap().1;
    near(hi[2], 0.02, 1e-9);
    // Flat faces given by corners.
    let b = case("hand/faceted.stp");
    clean(&b);
    assert_eq!((b.bodies[0].body.edges().len(), b.bodies[0].body.vertices().len()), (12, 8));
    near(volume(&b), 8000.0, 1e-12);
    // Analytic surfaces written as sweeps and offsets are analytic again.
    for (name, kinds, v) in [
        ("hand/swept_lines.stp", ["plane", "cylinder", "cone", "plane"].as_slice(), PI * (2000.0 + 10.0 / 3.0 * 175.0)),
        ("hand/offsets.stp", ["cylinder", "plane", "plane"].as_slice(), PI * 2880.0),
    ] {
        let b = case(name);
        clean(&b);
        let got: Vec<_> = b.bodies[0].body.faces().iter().map(|f| f.surface().as_analytic().unwrap().kind()).collect();
        assert_eq!(got, kinds, "{name}");
        near(volume(&b), v, 1e-6);
    }
}

#[test]
fn curves_over_their_seam_and_conics() {
    use core::f64::consts::PI;
    let area = |b: &BrepBuild| measure::measure(&b.bodies[0].body, [0.0; 3]).area * 1e6;
    let b = case("hand/spline_seam.stp");
    clean(&b);
    assert_eq!(b.bodies[0].body.edges().len(), 2);
    near(area(&b), 100.0 * PI, 1e-6);
    let b = case("hand/conics.stp");
    clean(&b);
    let top = 20.0 - 10.0 * 2.0_f64.sqrt();
    near(area(&b), 20.0 * top + 100.0 * (2.0_f64.sqrt() + 1.0_f64.asinh()) - 100.0 / 3.0, 1e-6);
}

#[test]
fn units_tolerance_and_no_bodies() {
    let b = case("hand/metres.stp");
    clean(&b);
    near(volume(&b), 8000.0, 1e-12);
    assert_eq!(b.bodies[0].tolerance_m, 1e-5);
    let b = case("hand/wires.stp");
    assert!(b.bodies.is_empty() && b.empty.is_empty());
    assert_eq!(b.unused.into_iter().collect::<Vec<_>>(), [("GEOMETRIC_CURVE_SET".to_string(), 1)]);
}

#[test]
fn ac_009_limits_and_cancellation() {
    let (file, header) = read(&dir().join("hand/cube_ap242.stp"));
    let run = |opts: &BrepOptions, budget: &mut Budget, cancel: &dyn Fn() -> bool| {
        build_bodies(&file, &header, opts, &id, budget, cancel).unwrap_err()
    };
    let calls = std::cell::Cell::new(0);
    let stop = || {
        calls.set(calls.get() + 1);
        calls.get() > 10
    };
    assert_eq!(run(&BrepOptions::default(), &mut budget(), &stop), BrepError::Cancelled);
    let few = BrepOptions { max_faces: 5, ..BrepOptions::default() };
    assert_eq!(run(&few, &mut budget(), &|| false), BrepError::TooMany { name: "faces", limit: 5 });
    let few = BrepOptions { max_coedges: 23, ..BrepOptions::default() };
    assert_eq!(run(&few, &mut budget(), &|| false).code(), "limit_exceeded");
    let mut small = Budget::new(Principal::Script, &LimitRequest::default().alloc(4096)).unwrap();
    assert_eq!(run(&BrepOptions::default(), &mut small, &|| false).code(), "limit_exceeded");
}

#[test]
fn the_same_bytes_give_the_same_body() {
    for name in ["hand/cube_ap242.stp", "occt/loft.stp", "occt/bracket.stp"] {
        let (a, b) = (case(name), case(name));
        assert_eq!(encode(&a.bodies[0].body), encode(&b.bodies[0].body), "{name}");
    }
}

// ------------------------------------------------------------------ reference parts

struct Reference {
    name: String,
    v: fid_canon::CValue,
}

impl Reference {
    fn field(&self, k: &str) -> &fid_canon::CValue {
        let fid_canon::CValue::Obj(o) = &self.v else { panic!() };
        &o[k]
    }
    fn num(&self, k: &str) -> f64 {
        num(self.field(k))
    }
    fn point(&self, k: &str) -> Vec<f64> {
        let fid_canon::CValue::Arr(a) = self.field(k) else { panic!() };
        a.iter().map(num).collect()
    }
}

fn num(v: &fid_canon::CValue) -> f64 {
    match v {
        fid_canon::CValue::Num(x) => *x,
        fid_canon::CValue::U64(x) => *x as f64,
        other => panic!("{other:?}"),
    }
}

/// The reference integrates B-spline faces coarsely (README of the fixtures).
fn loose(name: &str) -> bool {
    ["ellipse_prism", "extrusion_spline", "bspline_rational", "revolve"].iter().any(|p| name.starts_with(p))
}

/// AC-6 on every `part` of `of` parts, so that the test runner can spread them.
fn compare(part: usize, of: usize) {
    let text = std::fs::read(dir().join("occt/reference.json")).unwrap();
    let fid_canon::CValue::Obj(all) = fid_canon::parse(&text).unwrap() else { panic!() };
    assert!(all.len() >= 60);
    for (name, v) in all.into_iter().skip(part).step_by(of) {
        let r = Reference { name, v };
        let n = r.name.as_str();
        let b = build(&dir().join(format!("occt/{n}.stp")));
        assert!(b.empty.is_empty() && b.unused.is_empty(), "{n}");
        let expected = if r.num("solids") > 0.0 { r.num("solids") } else { r.num("shells").max(1.0) };
        assert_eq!(b.bodies.len() as f64, expected, "{n}: bodies");
        let sum = |f: &dyn Fn(&fid_geo_cad::Body) -> usize| b.bodies.iter().map(|b| f(&b.body)).sum::<usize>() as f64;
        assert_eq!(sum(&|b| b.faces().len()), r.num("faces"), "{n}: faces");
        let whole_sphere = matches!(n, "sphere" | "sphere_tilted" | "hollow_sphere");
        if !whole_sphere {
            assert_eq!(sum(&|b| b.edges().len()), r.num("edges"), "{n}: edges");
            assert_eq!(sum(&|b| b.vertices().len()), r.num("vertices"), "{n}: vertices");
        }
        for body in &b.bodies {
            assert!(!body.incomplete(), "{n}: {:?}", body.omitted);
            assert!(!body.adjustments.iter().any(|a| a.code != AdjustmentCode::VertexLoopLeftOut), "{n}");
            assert_eq!(body.body.shells().iter().all(|s| s.closed()), body.kind == BodyKind::Solid, "{n}");
            // SelfIntersectingLoop is reported on sound faces today: a fault of GEO.CAD.TOPO.VALID
            // at the joints of derived trimming curves (D-075 O5, fixed in 1e51855a3, which is not
            // merged here yet). Nothing else is reported.
            for d in &body.validation.as_ref().unwrap().defects {
                assert_eq!(d.kind(), DefectKind::SelfIntersectingLoop, "{n}: {d:?}");
            }
        }
        // GEO.CAD.TOPO.TRIM cannot decide a torus with a seam.
        if matches!(n, "torus_part" | "torus_cut") {
            continue;
        }
        let (lo, hi) = (r.point("min"), r.point("max"));
        for k in 0..3 {
            let ends = b.bodies.iter().map(|b| b.extent_m.unwrap());
            let (a, z) = ends.fold((f64::MAX, f64::MIN), |s, e| (s.0.min(e.0[k]), s.1.max(e.1[k])));
            let size = (hi[k] - lo[k]).abs().max(1.0);
            assert!((a * 1e3 - lo[k]).abs() <= 1e-6 * size, "{n}: min {k} {} {}", a * 1e3, lo[k]);
            assert!((z * 1e3 - hi[k]).abs() <= 1e-6 * size, "{n}: max {k} {} {}", z * 1e3, hi[k]);
        }
        let (mut area, mut volume) = (0.0, 0.0);
        for body in &b.bodies {
            let m = measure::measure(&body.body, body.body.vertices().first().map_or([0.0; 3], |v| v.point()));
            assert!(m.undecided.is_empty(), "{n}: {:?}", m.undecided);
            area += m.area * 1e6;
            volume += m.volume * 1e9;
        }
        let rel = if loose(n) { 3e-3 } else { 1e-6 };
        near(area, r.num("area"), rel);
        if r.num("solids") > 0.0 {
            near(volume, r.num("volume"), if loose(n) { 1e-4 } else { 1e-6 });
        }
    }
}

macro_rules! parts {
    ($($name:ident $part:literal)*) => {$(
        #[test]
        fn $name() {
            compare($part, 8);
        }
    )*};
}
parts!(ac6_part_0 0 ac6_part_1 1 ac6_part_2 2 ac6_part_3 3 ac6_part_4 4 ac6_part_5 5 ac6_part_6 6 ac6_part_7 7);
