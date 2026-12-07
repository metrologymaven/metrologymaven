//! GEO.CAD.NOMINAL.MERGE acceptance and path tests. Fixtures and expected values:
//! `fixtures/geo/cad/nominal/{split_faces,merge_cases,merge_expected}.json`, written by
//! `fixtures/geo/cad/nominal/make_merge_fixtures.py` (independent stdlib Python: the expected
//! groups come from the generating analytic values, never from Rust output).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use core::f64::consts::{FRAC_PI_2, PI, TAU};

use common::J;
use fid_geo_cad::nominal::{ABS_FLOOR, MAX_PAIR_TESTS, MERGE_ANG_TOL_RAD, MERGE_LEN_TOL_M, REL_FLOOR};
use fid_geo_cad::{
    map_edge, map_face, map_vertex, propose_merges, Body, BodyBuilder, CurveDef, CurveParams, DirectResult, EntityIx,
    Extent, Frame, Label, Material, MergeError, MergeParams, MergeReport, Method, NominalElement, NominalKind,
    NominalParams, RecogParams, Recogniser, Recognition, Sense, SurfaceDef, SurfaceParams, TopologyId,
};
use fid_num::rng::{shuffle, Address, Cursor};

// ---------------------------------------------------------------- helpers

fn id(label: &str) -> TopologyId {
    TopologyId::Imported(Label::new(label).unwrap())
}

fn ids(labels: &[&str]) -> Vec<TopologyId> {
    labels.iter().map(|l| id(l)).collect()
}

fn element_of(r: DirectResult) -> NominalElement {
    match r {
        DirectResult::Element(e) => e,
        other => panic!("not an element: {other:?}"),
    }
}

/// The element of every entity of `body` whose label is in `labels` (faces recognised, edges
/// and vertices mapped directly).
fn elements_of(body: &Body, labels: &[String]) -> Vec<NominalElement> {
    let any_nurbs = body.faces().iter().any(|f| f.surface().as_nurbs().is_some());
    let rec = if any_nurbs { Some(Recogniser::new(body).unwrap()) } else { None };
    labels
        .iter()
        .map(|l| match body.lookup(&id(l)) {
            Some(EntityIx::Face(ix)) if rec.is_none() => element_of(map_face(body, ix).unwrap()),
            Some(EntityIx::Face(ix)) => match rec.as_ref().unwrap().recognise_face(ix, RecogParams::default()).unwrap()
            {
                Recognition::Recognised { element, .. } => element,
                Recognition::Direct(r) => element_of(r),
                other => panic!("{l}: {other:?}"),
            },
            Some(EntityIx::Edge(ix)) => element_of(map_edge(body, ix).unwrap()),
            Some(EntityIx::Vertex(ix)) => element_of(map_vertex(body, ix).unwrap()),
            other => panic!("{l}: {other:?}"),
        })
        .collect()
}

fn labels_of(script: &J, keys: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for k in keys {
        for x in script.get(k).arr() {
            out.push(x.get("label").str().to_string());
        }
    }
    out
}

fn split_faces() -> (Body, Vec<String>) {
    let script = common::load("../nominal/split_faces.json");
    (common::builder(&script).build().unwrap(), labels_of(&script, &["faces"]))
}

fn case(name: &str, keys: &[&str]) -> (Body, Vec<String>) {
    let script = common::load("../nominal/merge_cases.json").get("bodies").get(name).clone();
    (common::builder(&script).build().unwrap(), labels_of(&script, keys))
}

fn expected(name: &str) -> J {
    common::load("../nominal/merge_expected.json").get(name).clone()
}

fn tol(len: f64) -> MergeParams {
    MergeParams { len_tol_m: len, ..MergeParams::default() }
}

fn near(a: f64, b: f64, what: &str) {
    assert!((a - b).abs() <= 1e-15, "{what}: {a} vs {b}");
}

/// The report matches the oracle's groups, kinds, sides, methods and merged extents.
fn check_against(r: &MergeReport, exp: &J, members_by_label: &[(String, NominalElement)]) {
    let ps = exp.get("proposals").arr();
    assert_eq!(r.proposals().len(), ps.len());
    for (p, e) in r.proposals().iter().zip(ps) {
        let want: Vec<TopologyId> = e.get("members").arr().iter().map(|m| id(m.str())).collect();
        assert_eq!(p.members(), &want[..]);
        // Single-source inputs: the merged sources are the members, ascending.
        assert_eq!(p.element().sources(), &want[..]);
        assert_eq!(p.element().kind().as_str(), e.get("kind").str());
        let mat = match p.element().material() {
            None => "null",
            Some(Material::Outside) => "outside",
            Some(Material::Inside) => "inside",
        };
        let want_mat = if e.get("material").is_null() { "null" } else { e.get("material").str() };
        assert_eq!(mat, want_mat);
        let method = match p.element().method() {
            Method::Direct => "direct",
            Method::Recognised => "recognised",
            Method::Merged => "merged",
        };
        assert_eq!(method, e.get("method").str());
        // The deviation bounds the oracle's exact distance from every member to the
        // representative, and for these aligned members exceeds it only by rounding and the
        // members' own (sample) deviations.
        let truth = e.get("true_deviation_m").f();
        let dev = p.element().max_deviation_m();
        assert!(dev >= truth && dev <= truth + 1e-14, "deviation {dev} vs exact {truth}");
        let mut worst = members_by_label.iter().find(|(l, _)| id(l) == want[0]).unwrap().1.max_deviation_m();
        for c in p.checks() {
            if c.dev_bound_m() > worst {
                worst = c.dev_bound_m();
            }
        }
        assert_eq!(dev.to_bits(), worst.to_bits(), "the element's deviation is the largest bound");
        // The representative's parameters, bit for bit.
        let rep = &members_by_label.iter().find(|(l, _)| id(l) == want[0]).unwrap().1;
        assert_eq!(p.element().params(), rep.params());
        assert_eq!(p.checks().len(), want.len() - 1);
        for (c, m) in p.checks().iter().zip(&want[1..]) {
            assert_eq!(c.member(), m);
            assert!(c.len_dev_m() <= r.len_tol_m() && c.ang_dev_rad() <= r.ang_tol_rad());
        }
        let x = e.get("extent");
        match (x.get("type").str(), p.element().extent()) {
            ("not_defined", Extent::NotDefined) => {}
            ("planar", Extent::Planar { u, v }) => {
                let (eu, ev) = (x.get("u").v2(), x.get("v").v2());
                for (a, b) in u.iter().chain(v).zip(eu.iter().chain(&ev)) {
                    near(*a, *b, "planar extent");
                }
            }
            ("axial", Extent::Axial { h_min, h_max }) => {
                let h = x.get("h").v2();
                near(*h_min, h[0], "h_min");
                near(*h_max, h[1], "h_max");
            }
            ("angular", Extent::Angular { a0, a1 }) => {
                let a = x.get("a").v2();
                assert_eq!((a0.to_bits(), a1.to_bits()), (a[0].to_bits(), a[1].to_bits()));
            }
            (t, got) => panic!("extent {t} vs {got:?}"),
        }
    }
    let singles: Vec<TopologyId> = exp.get("singles").arr().iter().map(|m| id(m.str())).collect();
    assert_eq!(r.singles(), &singles[..]);
    assert_eq!(r.len_tol_m().to_bits(), exp.get("len_tol_m").f().to_bits());
    assert_eq!(r.ang_tol_rad(), MERGE_ANG_TOL_RAD);
}

fn run_case(body: &Body, labels: &[String], params: MergeParams, exp: &str) -> MergeReport {
    let els = elements_of(body, labels);
    let r = propose_merges(&els, params).unwrap();
    let by: Vec<(String, NominalElement)> = labels.iter().cloned().zip(els).collect();
    check_against(&r, &expected(exp), &by);
    r
}

// ---------------------------------------------------------------- acceptance criteria

#[test]
fn ac1_split_hole_and_plane_merge_boss_single() {
    let (body, labels) = split_faces();
    let r = run_case(&body, &labels, MergeParams::default(), "split_faces");
    assert_eq!(r.proposals().len(), 2);
    assert_eq!(r.proposals()[0].members(), &ids(&["f.hole.a", "f.hole.b"])[..]);
    assert_eq!(r.proposals()[1].members(), &ids(&["f.top.1", "f.top.2", "f.top.3"])[..]);
    assert_eq!(r.singles(), &ids(&["f.boss"])[..]);
    assert!(r.ties().is_empty());
    // Recognised halves: the merged deviation is at least each member's own deviation.
    let hole = r.proposals()[0].element();
    assert_eq!(hole.method(), Method::Merged);
    assert_eq!(hole.kind(), NominalKind::Cylinder);
    let els = elements_of(&body, &labels);
    for (e, l) in els.iter().zip(&labels) {
        if l.starts_with("f.hole") {
            assert_eq!(e.method(), Method::Recognised);
            assert!(hole.max_deviation_m() >= e.max_deviation_m());
        }
    }
    assert!(hole.max_deviation_m() > 0.0);
    // f.top.3 (axis -Z, Inside) joined f.top.1 (axis +Z, Outside): same out-of-material normal.
    assert_eq!(r.proposals()[1].element().plane_normal_out_of_material(), Some([0.0, 0.0, 1.0]));
}

#[test]
fn ac2_shuffled_input_gives_identical_proposals() {
    let (body, labels) = split_faces();
    let els = elements_of(&body, &labels);
    let base = propose_merges(&els, MergeParams::default()).unwrap();
    let mut shuffled = els.clone();
    shuffle(&mut shuffled, &mut Cursor::new(Address { seed: 4, stream: 0 }, 0)).unwrap();
    assert_ne!(shuffled, els, "seed 4 must actually reorder the input");
    assert_eq!(propose_merges(&shuffled, MergeParams::default()).unwrap(), base);
    let mut rev = els.clone();
    rev.reverse();
    assert_eq!(propose_merges(&rev, MergeParams::default()).unwrap(), base);
    for seed in 0..32 {
        let mut s = els.clone();
        shuffle(&mut s, &mut Cursor::new(Address { seed, stream: 0 }, 0)).unwrap();
        assert_eq!(propose_merges(&s, MergeParams::default()).unwrap(), base, "seed {seed}");
    }
}

#[test]
fn ac3_opposite_material_never_merges() {
    let (body, labels) = case("material", &["faces"]);
    let r = run_case(&body, &labels, MergeParams::default(), "material");
    assert!(r.proposals().is_empty());
    // Not even at a huge tolerance: the material side is not a tolerance question.
    let els = elements_of(&body, &labels);
    let r = propose_merges(&els, MergeParams { len_tol_m: 1.0, ang_tol_rad: 4.0 }).unwrap();
    assert!(r.proposals().is_empty());
    assert_eq!(r.singles().len(), 4);
}

#[test]
fn ac4_radius_difference_at_default_and_loose_tolerance() {
    let (body, labels) = case("radius", &["faces"]);
    let r = run_case(&body, &labels, MergeParams::default(), "radius_default");
    assert!(r.proposals().is_empty());
    assert_eq!(r.singles(), &ids(&["f.half.a", "f.half.b"])[..]);
    let r = run_case(&body, &labels, tol(1e-6), "radius_1e-6");
    assert_eq!(r.proposals().len(), 1);
    let d = r.proposals()[0].checks()[0].len_dev_m();
    let want = expected("ac4_radius_difference_m").f();
    assert!((d - want).abs() < 1e-15, "{d} vs {want}");
}

#[test]
fn bands_circles_seams_and_vertices_merge_with_hull_extents() {
    let (body, labels) = case("bands", &["faces", "edges", "vertices"]);
    let r = run_case(&body, &labels, MergeParams::default(), "bands");
    assert_eq!(r.proposals().len(), 4);
}

// ---------------------------------------------------------------- synthetic bodies

const Z: [f64; 3] = [0.0, 0.0, 1.0];
const X: [f64; 3] = [1.0, 0.0, 0.0];
const Y: [f64; 3] = [0.0, 1.0, 0.0];

fn fr(origin: [f64; 3], axis: [f64; 3], ref_dir: [f64; 3]) -> Frame {
    Frame { origin, axis, ref_dir }
}

fn neg(v: [f64; 3]) -> [f64; 3] {
    [0.0 - v[0], 0.0 - v[1], 0.0 - v[2]]
}

/// Loop-less analytic faces and edges on a carrier face, mapped by GEO.CAD.NOMINAL.DIRECT.
struct Synth {
    b: BodyBuilder,
    faces: Vec<usize>,
    loops: Vec<usize>,
    labels: Vec<String>,
}

impl Synth {
    fn new() -> Synth {
        Synth { b: BodyBuilder::new([9; 16]), faces: Vec::new(), loops: Vec::new(), labels: Vec::new() }
    }

    fn face(&mut self, s: SurfaceParams, sense: Sense, label: &str) -> &mut Synth {
        let f = self.b.add_face(SurfaceDef::analytic(s).unwrap(), sense, vec![], Some(label));
        self.faces.push(f);
        self.labels.push(label.to_string());
        self
    }

    /// An edge with its own end vertices (`label.s`, `label.e`, or one `label.v` when closed).
    fn edge(&mut self, c: CurveParams, p0: [f64; 3], p1: Option<[f64; 3]>, range: [f64; 2], label: &str) -> &mut Synth {
        let v0 = self.b.add_vertex(p0, Some(&format!("{label}.s")));
        let v1 = match p1 {
            Some(p) => self.b.add_vertex(p, Some(&format!("{label}.e"))),
            None => v0,
        };
        let e = self.b.add_edge(Some(CurveDef::analytic(c).unwrap()), v0, v1, range, Some(label));
        let cs = if p1.is_some() {
            vec![self.b.add_coedge(e, Sense::Same, None, None), self.b.add_coedge(e, Sense::Reversed, None, None)]
        } else {
            vec![self.b.add_coedge(e, Sense::Same, None, None)]
        };
        self.loops.push(self.b.add_loop(cs, false, None));
        self.labels.push(label.to_string());
        self
    }

    fn line(&mut self, o: [f64; 3], dir: [f64; 3], perp: [f64; 3], len: f64, label: &str) -> &mut Synth {
        let end = [o[0] + len * dir[0], o[1] + len * dir[1], o[2] + len * dir[2]];
        self.edge(CurveParams::Line { frame: fr(o, perp, dir) }, o, Some(end), [0.0, len], label)
    }

    fn arc(&mut self, frame: Frame, r: f64, a0: f64, a1: f64, label: &str) -> &mut Synth {
        let at = |t: f64| {
            let (c, s) = (fid_num::f::cos(t).unwrap(), fid_num::f::sin(t).unwrap());
            let y = cross(frame.axis, frame.ref_dir);
            core::array::from_fn(|i| frame.origin[i] + r * (c * frame.ref_dir[i] + s * y[i]))
        };
        self.edge(CurveParams::Circle { frame, radius: r }, at(a0), Some(at(a1)), [a0, a1], label)
    }

    fn body(mut self) -> (Body, Vec<String>) {
        if !self.loops.is_empty() {
            let s = SurfaceParams::Plane { frame: fr([0.0; 3], Z, X) };
            let f =
                self.b.add_face(SurfaceDef::analytic(s).unwrap(), Sense::Same, self.loops.clone(), Some("zz.carrier"));
            self.faces.push(f);
        }
        self.b.add_shell(self.faces.clone(), false);
        (self.b.build().unwrap(), self.labels)
    }

    fn elements(self) -> Vec<NominalElement> {
        let (body, labels) = self.body();
        elements_of(&body, &labels)
    }
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn groups(r: &MergeReport) -> Vec<Vec<TopologyId>> {
    r.proposals().iter().map(|p| p.members().to_vec()).collect()
}

fn merged(els: &[NominalElement], p: MergeParams) -> Vec<Vec<TopologyId>> {
    groups(&propose_merges(els, p).unwrap())
}

const L: f64 = 1.0 / 1_048_576.0; // 2^-20

fn lp() -> MergeParams {
    MergeParams { len_tol_m: L, ang_tol_rad: 1e-6 }
}

fn cyl(o: [f64; 3], axis: [f64; 3], r: f64) -> SurfaceParams {
    let rd = if axis[0] == 0.0 && axis[1] == 0.0 { X } else { Z };
    SurfaceParams::Cylinder { frame: fr(o, axis, rd), radius: r }
}

#[test]
fn plane_rules() {
    let mut s = Synth::new();
    s.face(SurfaceParams::Plane { frame: fr([0.0; 3], Z, X) }, Sense::Same, "a");
    // Same plane, origin elsewhere in it, turned in-plane: merged.
    s.face(SurfaceParams::Plane { frame: fr([5.0, -3.0, 0.5 * L], Z, Y) }, Sense::Same, "b");
    // Offset by 1.5 L: not.
    s.face(SurfaceParams::Plane { frame: fr([1.0, 1.0, 1.5 * L], Z, X) }, Sense::Same, "c");
    // Axis -Z, Inside: same out-of-material normal, merged.
    s.face(SurfaceParams::Plane { frame: fr([2.0, 0.0, 0.0], neg(Z), X) }, Sense::Reversed, "d");
    // Axis +Z, Inside: opposite side, coplanar: never merged.
    s.face(SurfaceParams::Plane { frame: fr([3.0, 0.0, 0.0], Z, X) }, Sense::Reversed, "e");
    let els = s.elements();
    let r = propose_merges(&els, lp()).unwrap();
    assert_eq!(groups(&r), vec![ids(&["a", "b", "d"])]);
    assert_eq!(r.singles(), &ids(&["c", "e"])[..]);
    assert_eq!(r.proposals()[0].checks()[0].len_dev_m(), 0.5 * L);
    // Tilted normal: angle 2e-6 > 1e-6 not merged, merged at 3e-6.
    let t = 2e-6;
    let c = fid_num::f::sqrt(1.0 - t * t).unwrap();
    let mut s = Synth::new();
    s.face(SurfaceParams::Plane { frame: fr([0.0; 3], Z, X) }, Sense::Same, "a");
    s.face(SurfaceParams::Plane { frame: fr([0.0; 3], [t, 0.0, c], [c, 0.0, -t]) }, Sense::Same, "b");
    let els = s.elements();
    assert!(merged(&els, lp()).is_empty());
    let r = propose_merges(&els, MergeParams { ang_tol_rad: 3e-6, ..lp() }).unwrap();
    assert_eq!(groups(&r), vec![ids(&["a", "b"])]);
    // Unbounded planes 2e-6 rad apart are arbitrarily far apart somewhere: no finite bound.
    assert_eq!(r.proposals()[0].element().max_deviation_m(), f64::INFINITY);
    assert_eq!(r.proposals()[0].checks()[0].dev_bound_m(), f64::INFINITY);
}

#[test]
fn cylinder_cone_sphere_torus_rules() {
    let mut s = Synth::new();
    s.face(cyl([0.0; 3], Z, 1.0), Sense::Same, "c.a");
    s.face(cyl([0.0, 0.0, 7.0], neg(Z), 1.0), Sense::Same, "c.b"); // antiparallel, merged
    s.face(cyl([1.5 * L, 0.0, 0.0], Z, 1.0), Sense::Same, "c.c"); // off axis
    s.face(cyl([0.0; 3], Z, 1.0 + 1.5 * L), Sense::Same, "c.d"); // radius
    s.face(cyl([0.0; 3], Z, 1.0), Sense::Reversed, "c.e"); // material
                                                           // Cones, half-angle pi/4 (tan = 1 within rounding).
    let cone = |o: [f64; 3], axis: [f64; 3], r: f64, a: f64| SurfaceParams::Cone {
        frame: fr(o, axis, X),
        radius: r,
        half_angle: a,
    };
    let q = core::f64::consts::FRAC_PI_4;
    s.face(cone([0.0; 3], Z, 1.0, q), Sense::Same, "k.a");
    s.face(cone([0.0, 0.0, 0.5], Z, 1.5, q), Sense::Same, "k.b"); // the same cone, origin moved up
    s.face(cone([0.0, 0.0, 0.5], Z, 1.0, q), Sense::Same, "k.c"); // same r0 at another height: not
    s.face(cone([0.0; 3], neg(Z), 1.0, q), Sense::Same, "k.d"); // opening the other way: not
    s.face(cone([0.0; 3], Z, 1.0, q + 2e-6), Sense::Same, "k.e"); // half-angle: not
    let sph = |o: [f64; 3], r: f64| SurfaceParams::Sphere { frame: fr(o, Z, X), radius: r };
    s.face(sph([1.0, 2.0, 3.0], 0.5), Sense::Same, "s.a");
    s.face(sph([1.0, 2.0, 3.0 + 0.5 * L], 0.5), Sense::Same, "s.b");
    s.face(sph([1.0, 2.0, 3.0 + 1.5 * L], 0.5), Sense::Same, "s.c");
    let tor = |axis: [f64; 3], big: f64, small: f64| SurfaceParams::Torus {
        frame: fr([0.0; 3], axis, X),
        major_radius: big,
        minor_radius: small,
    };
    s.face(tor(Z, 2.0, 0.5), Sense::Reversed, "t.a");
    s.face(tor(neg(Z), 2.0, 0.5), Sense::Reversed, "t.b"); // flipped axis: same torus
    s.face(tor(Z, 2.0, 0.5 + 1.5 * L), Sense::Reversed, "t.c");
    s.face(tor(Z, 2.0 + 1.5 * L, 0.5), Sense::Reversed, "t.d");
    let els = s.elements();
    let r = propose_merges(&els, lp()).unwrap();
    assert_eq!(
        groups(&r),
        vec![ids(&["c.a", "c.b"]), ids(&["k.a", "k.b"]), ids(&["s.a", "s.b"]), ids(&["t.a", "t.b"])]
    );
    assert_eq!(r.singles(), &ids(&["c.c", "c.d", "c.e", "k.c", "k.d", "k.e", "s.c", "t.c", "t.d"])[..]);
    // Each group's exact distance from the member to the representative: s.b is 0.5 L off, the
    // others describe the same primitive (0). Never `Direct` with deviation 0.
    for (p, truth) in r.proposals().iter().zip([0.0, 0.0, 0.5 * L, 0.0]) {
        // Loop-less analytic faces: Unbounded (planes, cylinders, cones) or NotDefined.
        assert!(matches!(p.element().extent(), Extent::Unbounded | Extent::NotDefined));
        assert_eq!(p.element().method(), Method::Merged);
        let dev = p.element().max_deviation_m();
        assert!(dev > 0.0 && dev >= truth && dev <= truth + 1e-13, "{dev} vs {truth}");
        assert_eq!(dev, p.checks()[0].dev_bound_m());
    }
    // Antiparallel cylinder axes measure angle 0, so the unbounded cylinder's bound is finite.
    assert_eq!(r.proposals()[0].checks()[0].ang_dev_rad(), 0.0);
}

#[test]
fn line_circle_point_rules_and_extents() {
    let mut s = Synth::new();
    s.line([0.0; 3], X, Z, 1.0, "l.a");
    s.line([3.0, 0.0, 0.0], neg(X), Z, 1.0, "l.b"); // collinear, reversed: merged
    s.line([0.0, 1.5 * L, 0.0], X, Z, 1.0, "l.c"); // parallel, offset
    let rot = fr([0.0, 0.0, 5.0], Z, Y); // the same circle placed with X turned by pi/2
    s.arc(fr([0.0, 0.0, 5.0], Z, X), 1.0, 0.0, FRAC_PI_2, "o.a");
    s.arc(rot, 1.0, 0.0, FRAC_PI_2, "o.b");
    s.arc(fr([0.0, 0.0, 5.0], neg(Z), X), 1.0, 0.0, FRAC_PI_2, "o.c"); // flipped: [-pi/2, 0]
    s.arc(fr([0.0, 0.0, 5.0], Z, X), 1.0 + 1.5 * L, 0.0, 1.0, "o.d");
    let (body, labels) = s.body();
    let els = elements_of(&body, &labels);
    let r = propose_merges(&els, lp()).unwrap();
    assert_eq!(groups(&r), vec![ids(&["l.a", "l.b"]), ids(&["o.a", "o.b", "o.c"])]);
    assert_eq!(r.singles(), &ids(&["l.c", "o.d"])[..]);
    // Line hull along l.a's X: l.b covers [2, 3].
    assert_eq!(r.proposals()[0].element().extent(), &Extent::Axial { h_min: 0.0, h_max: 3.0 });
    // Arcs [0, pi/2], [pi/2, pi], [-pi/2, 0]: the largest gap is (pi, 3 pi / 2), so the cover
    // starts at 3 pi / 2 and spans 3 pi / 2.
    match *r.proposals()[1].element().extent() {
        Extent::Angular { a0, a1 } => {
            assert!((a0 - 3.0 * FRAC_PI_2).abs() < 4e-15, "{a0}");
            assert!((a1 - a0 - 3.0 * FRAC_PI_2).abs() < 4e-15, "{a1}");
        }
        ref e => panic!("{e:?}"),
    }
    assert!(!r.proposals()[1].arc_tie());
    // Points: the vertices of the lines; l.a.e = (1,0,0), l.b.s = (3,0,0), l.b.e = (2,0,0).
    let vlabels: Vec<String> = ["l.a.s", "l.a.e", "l.b.s", "l.b.e", "l.c.s"].iter().map(|x| x.to_string()).collect();
    let vs = elements_of(&body, &vlabels);
    assert!(merged(&vs, lp()).is_empty());
    let r = propose_merges(&vs, MergeParams { len_tol_m: 1.0, ..lp() }).unwrap();
    // Sorted: l.a.e (1,0,0), l.a.s (0,0,0), l.b.e (2,0,0), l.b.s (3,0,0), l.c.s (0,L',0).
    // l.b.s is 2 from l.a.e and l.c.s more than 1 from both representatives.
    assert_eq!(groups(&r), vec![ids(&["l.a.e", "l.a.s", "l.b.e"])]);
    assert_eq!(r.singles(), &ids(&["l.b.s", "l.c.s"])[..]);
    assert_eq!(r.proposals()[0].element().extent(), &Extent::NotDefined);
}

#[test]
fn circle_cover_full_turn_and_tied_gaps() {
    let o = fr([0.0; 3], Z, X);
    // Two halves touching: full turn from the representative's a0.
    let mut s = Synth::new();
    s.arc(o, 1.0, 0.0, PI, "a").arc(o, 1.0, PI, TAU, "b");
    let r = propose_merges(&s.elements(), lp()).unwrap();
    assert_eq!(r.proposals()[0].element().extent(), &Extent::Angular { a0: 0.0, a1: TAU });
    // Arcs [0, 1] and [pi, pi + 1]: the gaps (1, pi) and (pi + 1, 2 pi) are both pi - 1 exactly;
    // the gap ending at the smaller angle (0, across) is taken and the tie reported.
    let mut s = Synth::new();
    s.arc(o, 1.0, 0.0, 1.0, "a").arc(o, 1.0, PI, PI + 1.0, "b");
    let r = propose_merges(&s.elements(), lp()).unwrap();
    assert_eq!(r.proposals()[0].element().extent(), &Extent::Angular { a0: 0.0, a1: PI + 1.0 });
    assert!(r.proposals()[0].arc_tie());
    // Gaps (1, 2) and (3, 4) tie, the gap across 0 is smaller: the first-found gap (ending at 2)
    // is kept.
    let mut s = Synth::new();
    s.arc(o, 1.0, 0.0, 1.0, "a").arc(o, 1.0, 2.0, 3.0, "b").arc(o, 1.0, 4.0, 6.0, "c");
    let r = propose_merges(&s.elements(), lp()).unwrap();
    assert_eq!(r.proposals()[0].element().extent(), &Extent::Angular { a0: 2.0, a1: 2.0 + (TAU - 1.0) });
    assert!(r.proposals()[0].arc_tie());
    // A representative arc across 0 ([-1, 1], split at 0) and [1, 2]: the cover is [2 pi - 1, ..]
    // spanning 3.
    let mut s = Synth::new();
    s.arc(o, 1.0, -1.0, 1.0, "a").arc(o, 1.0, 1.0, 2.0, "b");
    let r = propose_merges(&s.elements(), lp()).unwrap();
    match *r.proposals()[0].element().extent() {
        Extent::Angular { a0, a1 } => {
            assert_eq!(a0, TAU - 1.0);
            assert!((a1 - a0 - 3.0).abs() < 4e-15, "{a1}");
        }
        ref e => panic!("{e:?}"),
    }
    assert!(!r.proposals()[0].arc_tie());
    // A partial representative and a closed full circle: one full turn from the representative's a0.
    let mut s = Synth::new();
    s.arc(o, 1.0, 0.5, 1.0, "a");
    s.edge(CurveParams::Circle { frame: o, radius: 1.0 }, [1.0, 0.0, 0.0], None, [0.0, TAU], "b");
    let r = propose_merges(&s.elements(), lp()).unwrap();
    assert_eq!(r.proposals()[0].element().extent(), &Extent::Angular { a0: 0.5, a1: 0.5 + TAU });
}

#[test]
fn exact_tolerance_boundary() {
    let sph = |r: f64| SurfaceParams::Sphere { frame: fr([0.0; 3], Z, X), radius: r };
    let mut s = Synth::new();
    s.face(sph(1.0), Sense::Same, "a").face(sph(1.0 + L), Sense::Same, "b");
    let els = s.elements();
    assert_eq!(merged(&els, tol(L)), vec![ids(&["a", "b"])]);
    assert!(merged(&els, tol(f64::from_bits(L.to_bits() - 1))).is_empty());
}

#[test]
fn ties_are_reported_and_order_never_matters() {
    // a and b are 1.5 L apart (two groups); c lies 0.75 L from both and joins a.
    let sph = |r: f64| SurfaceParams::Sphere { frame: fr([0.0; 3], Z, X), radius: r };
    let mut s = Synth::new();
    s.face(sph(1.0), Sense::Same, "a").face(sph(1.0 + 1.5 * L), Sense::Same, "b");
    s.face(sph(1.0 + 0.75 * L), Sense::Same, "c");
    let els = s.elements();
    let base = propose_merges(&els, lp()).unwrap();
    assert_eq!(groups(&base), vec![ids(&["a", "c"])]);
    assert_eq!(base.singles(), &ids(&["b"])[..]);
    assert_eq!(base.ties().len(), 1);
    let t = &base.ties()[0];
    assert_eq!((t.element(), t.joined(), t.also()), (&id("c"), &id("a"), &ids(&["b"])[..]));
    // Every permutation: in input order a greedy pass would group differently (c first would
    // take both a and b), here it never does.
    for p in [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]] {
        let v: Vec<NominalElement> = p.iter().map(|&k| els[k].clone()).collect();
        assert_eq!(propose_merges(&v, lp()).unwrap(), base, "{p:?}");
    }
    // The same with the later group found first: centres a at 2.5 L (cell 1), b at 1.0 L and c
    // at 1.75 L (cell 0 of size 2 L).
    let ball = |x: f64| SurfaceParams::Sphere { frame: fr([x, 0.0, 0.0], Z, X), radius: 1.0 };
    let mut s = Synth::new();
    s.face(ball(2.5 * L), Sense::Same, "a").face(ball(L), Sense::Same, "b").face(ball(1.75 * L), Sense::Same, "c");
    let r = propose_merges(&s.elements(), lp()).unwrap();
    assert_eq!(groups(&r), vec![ids(&["a", "c"])]);
    let t = &r.ties()[0];
    assert_eq!((t.element(), t.joined(), t.also()), (&id("c"), &id("a"), &ids(&["b"])[..]));
}

#[test]
fn errors_in_order() {
    let sph = SurfaceParams::Sphere { frame: fr([0.0; 3], Z, X), radius: 1.0 };
    let mut s = Synth::new();
    s.face(sph, Sense::Same, "a").face(sph, Sense::Same, "b");
    let els = s.elements();
    let bad = |len: f64, ang: f64| propose_merges(&els, MergeParams { len_tol_m: len, ang_tol_rad: ang }).unwrap_err();
    for v in [0.0, -1.0, f64::NAN, f64::INFINITY, -0.0] {
        match bad(v, 1e-9) {
            MergeError::BadParameter { name: "len_tol_m", value } => assert_eq!(value.to_bits(), v.to_bits()),
            e => panic!("{e:?}"),
        }
        match bad(1e-7, v) {
            MergeError::BadParameter { name: "ang_tol_rad", value } => assert_eq!(value.to_bits(), v.to_bits()),
            e => panic!("{e:?}"),
        }
    }
    assert!(matches!(bad(f64::NAN, f64::NAN), MergeError::BadParameter { name: "len_tol_m", .. }));
    // Parameters are checked before the input.
    assert!(matches!(propose_merges(&[], tol(0.0)), Err(MergeError::BadParameter { .. })));
    assert_eq!(propose_merges(&[], MergeParams::default()), Err(MergeError::EmptyInput));
    // The same element twice; two duplicated sources name the smaller.
    let twice = [els[1].clone(), els[0].clone(), els[1].clone(), els[0].clone()];
    assert_eq!(propose_merges(&twice, MergeParams::default()), Err(MergeError::DuplicateSource { source: id("a") }));
    assert_eq!(MergeError::EmptyInput.code(), "EmptyInput");
    assert_eq!(MergeError::WorkLimit { limit: 1 }.to_string(), "more than 1 compatibility tests needed");
    // A merged element fed back with one of its own members.
    let r = propose_merges(&els, MergeParams::default()).unwrap();
    let m = r.proposals()[0].element().clone();
    assert_eq!(m.sources(), &ids(&["a", "b"])[..]);
    assert_eq!(
        propose_merges(&[m.clone(), els[1].clone()], MergeParams::default()),
        Err(MergeError::DuplicateSource { source: id("b") })
    );
    // ...and with a new compatible element: one proposal over all three sources.
    let mut s = Synth::new();
    s.face(sph, Sense::Same, "c");
    let c = s.elements();
    let r = propose_merges(&[c[0].clone(), m], MergeParams::default()).unwrap();
    assert_eq!(r.proposals()[0].element().sources(), &ids(&["a", "b", "c"])[..]);
    assert_eq!(r.proposals()[0].members(), &ids(&["a", "c"])[..]);
}

#[test]
fn single_element_is_a_single() {
    let mut s = Synth::new();
    s.face(cyl([0.0; 3], Z, 1.0), Sense::Same, "a");
    let r = propose_merges(&s.elements(), MergeParams::default()).unwrap();
    assert!(r.proposals().is_empty());
    assert_eq!(r.singles(), &ids(&["a"])[..]);
    assert_eq!(r.tests(), 0);
    assert_eq!(r.len_tol_m(), MERGE_LEN_TOL_M);
}

#[test]
fn floors_and_extreme_magnitudes() {
    let sph = |c: [f64; 3], r: f64| SurfaceParams::Sphere { frame: fr(c, Z, X), radius: r };
    // M = 2^40: the relative floor 2^-47 M = 2^-7 is applied above len_tol_m.
    let m = 1_099_511_627_776.0;
    let mut s = Synth::new();
    s.face(sph([m, 0.0, 0.0], 1.0), Sense::Same, "a");
    s.face(sph([m - 0.00390625, 0.0, 0.0], 1.0), Sense::Same, "b"); // 2^-8 apart: merged
    s.face(sph([m - 0.25, 0.0, 0.0], 1.0), Sense::Same, "c"); // 2^-2 from a: not
    let r = propose_merges(&s.elements(), MergeParams::default()).unwrap();
    assert_eq!(r.len_tol_m(), 0.0078125);
    assert_eq!(groups(&r), vec![ids(&["a", "b"])]);
    // Tiny: the absolute floor 2^-1000 is applied above a subnormal len_tol_m. Parallel lines
    // 1e-305 long (analytic radii that small are refused upstream), 1e-303 and 1e-300 apart.
    let t = 1e-305;
    let mut s = Synth::new();
    s.line([0.0, t, 0.0], X, Z, t, "a");
    s.line([0.0, t + 1e-303, 0.0], X, Z, t, "b"); // 1e-303 < 2^-1000: merged
    s.line([0.0, t + 1e-300, 0.0], X, Z, t, "c"); // not
    let r = propose_merges(&s.elements(), MergeParams { len_tol_m: 1e-310, ang_tol_rad: 1e-30 }).unwrap();
    assert_eq!(r.len_tol_m(), ABS_FLOOR);
    assert_eq!(r.ang_tol_rad(), REL_FLOOR);
    assert_eq!(groups(&r), vec![ids(&["a", "b"])]);
    // M = 2^1000: lengths are scaled by an exact power of two; the floor is 2^953 exactly.
    let big = f64::from_bits((1023_u64 + 1000) << 52);
    let mut s = Synth::new();
    s.face(sph([big, 0.0, 0.0], 1.0), Sense::Same, "a");
    s.face(sph([big - big / 2f64.powi(48), 0.0, 0.0], 1.0), Sense::Same, "b");
    let r = propose_merges(&s.elements(), MergeParams::default()).unwrap();
    assert_eq!(r.len_tol_m(), f64::from_bits((1023_u64 + 953) << 52));
    assert_eq!(groups(&r), vec![ids(&["a", "b"])]);
    assert_eq!(r.proposals()[0].checks()[0].len_dev_m(), big / 2f64.powi(48));
    // Near f64::MAX on both sides: differences would overflow unscaled; nothing merges.
    let mut s = Synth::new();
    s.face(sph([1.5e308, 0.0, 0.0], 1.0), Sense::Same, "a");
    s.face(sph([-1.5e308, 0.0, 0.0], 1.0), Sense::Same, "b");
    s.face(cyl([1.5e308, 1.0e308, 0.0], Z, 1.0), Sense::Same, "c");
    s.face(cyl([-1.5e308, -1.0e308, 0.0], Z, 1.0), Sense::Same, "d");
    let r = propose_merges(&s.elements(), MergeParams::default()).unwrap();
    assert!(r.proposals().is_empty());
    assert_eq!(r.singles().len(), 4);
}

/// A square plane patch of half-width `h` around `o` in the plane z = 0.
fn square(s: &mut Synth, o: [f64; 3], h: f64, label: &str) {
    let c =
        [[o[0] - h, o[1] - h, 0.0], [o[0] + h, o[1] - h, 0.0], [o[0] + h, o[1] + h, 0.0], [o[0] - h, o[1] + h, 0.0]];
    let vs: Vec<usize> =
        c.iter().enumerate().map(|(k, p)| s.b.add_vertex(*p, Some(&format!("{label}.v{k}")))).collect();
    let dirs = [X, Y, neg(X), neg(Y)];
    let mut cs = Vec::new();
    for (k, (p, d)) in c.iter().zip(dirs).enumerate() {
        let line = CurveParams::Line { frame: fr(*p, Z, d) };
        let e = s.b.add_edge(Some(CurveDef::analytic(line).unwrap()), vs[k], vs[(k + 1) % 4], [0.0, 2.0 * h], None);
        cs.push(s.b.add_coedge(e, Sense::Same, None, None));
    }
    let lp = s.b.add_loop(cs, true, None);
    let f = s.b.add_face(
        SurfaceDef::analytic(SurfaceParams::Plane { frame: fr(o, Z, X) }).unwrap(),
        Sense::Same,
        vec![lp],
        Some(label),
    );
    s.faces.push(f);
    s.labels.push(label.to_string());
}

#[test]
fn merged_extent_that_overflows_is_refused() {
    // Two coplanar patches at x = -1.5e308 and +1.5e308: compatible (offset 0), but the second
    // patch's box in the first's placement reaches 3e308.
    let h = f64::from_bits((1023_u64 + 1000) << 52);
    let mut s = Synth::new();
    square(&mut s, [-1.5e308, 0.0, 0.0], h, "a");
    square(&mut s, [1.5e308, 0.0, 0.0], h, "b");
    let els = s.elements();
    assert!(matches!(els[0].extent(), Extent::Planar { .. }));
    assert_eq!(propose_merges(&els, MergeParams::default()), Err(MergeError::NonFinite { source: id("a") }));
    // The same patches nearer: merged, the box spanning both.
    let mut s = Synth::new();
    square(&mut s, [0.0, 0.0, 0.0], 1.0, "a");
    square(&mut s, [4.0, 0.0, 0.0], 1.0, "b");
    let r = propose_merges(&s.elements(), MergeParams::default()).unwrap();
    assert_eq!(r.proposals()[0].element().extent(), &Extent::Planar { u: [-1.0, 5.0], v: [-1.0, 1.0] });
}

#[test]
fn mixed_methods_and_extents() {
    // A recognised half (from the fixture) and a loop-less analytic copy of its cylinder.
    let (body, labels) = case("radius", &["faces"]);
    let els = elements_of(&body, &labels);
    let rec = els[0].clone();
    let frame = *rec.params().frame().unwrap();
    let NominalParams::Cylinder { radius, .. } = *rec.params() else { panic!() };
    let mut s = Synth::new();
    s.face(SurfaceParams::Cylinder { frame, radius }, Sense::Reversed, "z.copy");
    let copy = s.elements().remove(0);
    let r = propose_merges(&[copy, rec.clone()], MergeParams::default()).unwrap();
    let e = r.proposals()[0].element();
    assert_eq!(e.method(), Method::Merged);
    assert!(e.max_deviation_m() >= rec.max_deviation_m() && e.max_deviation_m().is_finite());
    assert_eq!(e.extent(), &Extent::Unbounded); // the copy has no boundary
}

#[test]
fn rigid_motion_does_not_change_the_groups() {
    // Rotation by the 3-4-5 frame (rows exact rationals rounded once), then a translation.
    let rm = [[0.6, 0.8, 0.0], [-0.64, 0.48, 0.6], [0.48, -0.36, 0.8]];
    let mv = |p: [f64; 3], t: [f64; 3]| -> [f64; 3] {
        core::array::from_fn(|i| ((rm[i][0] * p[0] + rm[i][1] * p[1]) + rm[i][2] * p[2]) + t[i])
    };
    let dir = |d: [f64; 3]| mv(d, [0.0; 3]);
    let build = |t: [f64; 3], moved: bool| {
        let (m, d) = (|p: [f64; 3]| if moved { mv(p, t) } else { p }, |v: [f64; 3]| if moved { dir(v) } else { v });
        let mut s = Synth::new();
        s.face(SurfaceParams::Plane { frame: fr(m([0.0; 3]), d(Z), d(X)) }, Sense::Same, "p.a");
        s.face(SurfaceParams::Plane { frame: fr(m([4.0, 1.0, 0.5 * L]), d(Z), d(Y)) }, Sense::Same, "p.b");
        s.face(SurfaceParams::Plane { frame: fr(m([1.0, 1.0, 1.5 * L]), d(Z), d(X)) }, Sense::Same, "p.c");
        s.face(SurfaceParams::Cylinder { frame: fr(m([0.0; 3]), d(Z), d(X)), radius: 1.0 }, Sense::Same, "c.a");
        s.face(
            SurfaceParams::Cylinder { frame: fr(m([0.5 * L, 0.0, 3.0]), d(Z), d(X)), radius: 1.0 },
            Sense::Same,
            "c.b",
        );
        s.face(
            SurfaceParams::Cylinder { frame: fr(m([1.5 * L, 0.0, 3.0]), d(Z), d(X)), radius: 1.0 },
            Sense::Same,
            "c.c",
        );
        s.elements()
    };
    let base = merged(&build([0.0; 3], false), lp());
    assert_eq!(base, vec![ids(&["c.a", "c.b"]), ids(&["p.a", "p.b"])]);
    for t in [[0.0; 3], [10.0, -20.0, 30.0], [1000.0, 0.0, -1000.0]] {
        assert_eq!(merged(&build(t, true), lp()), base, "{t:?}");
    }
}

/// `n` lines through the world origin in the xy-plane, pairwise more than 1e-3 rad apart: every
/// one is a representative in the same cell.
fn radial_lines(n: usize) -> Vec<NominalElement> {
    let mut s = Synth::new();
    for k in 0..n {
        let a = PI * (k as f64) / (n as f64);
        let d = [fid_num::f::cos(a).unwrap(), fid_num::f::sin(a).unwrap(), 0.0];
        s.line([0.0; 3], d, Z, 1.0, &format!("r{k:05}"));
    }
    s.elements()
}

#[test]
fn work_limit_boundary() {
    // n (n - 1) / 2 tests: 2896 lines need 4_191_960 <= 2^22, 2897 need 4_194_856 > 2^22.
    assert_eq!(MAX_PAIR_TESTS, 4_194_304);
    let els = radial_lines(2897);
    let r = propose_merges(&els[..2896], MergeParams::default()).unwrap();
    assert_eq!(r.tests(), 4_191_960);
    assert_eq!(r.singles().len(), 2896);
    assert_eq!(propose_merges(&els, MergeParams::default()), Err(MergeError::WorkLimit { limit: MAX_PAIR_TESTS }));
}

#[test]
fn many_split_holes_take_one_test_each() {
    // 5000 holes on a 1 mm grid, each split in two identical loop-less faces: 10^4 elements,
    // one compatibility test per second half, none across holes.
    let mut s = Synth::new();
    for k in 0..5000 {
        let o = [(k % 100) as f64 * 1e-3, (k / 100) as f64 * 1e-3, 0.0];
        for half in ["a", "b"] {
            s.face(cyl(o, Z, 2.5e-4), Sense::Reversed, &format!("h{k:04}.{half}"));
        }
    }
    let r = propose_merges(&s.elements(), MergeParams::default()).unwrap();
    assert_eq!(r.tests(), 5000);
    assert_eq!(r.proposals().len(), 5000);
    assert!(r.singles().is_empty());
}

#[test]
fn tilted_bounded_members_bound_by_angle_times_reach() {
    // A circle of radius 2 and the same circle tilted by 1e-7 rad about its x axis: every point of
    // the tilted one is within 2 sin(1e-7) of the first, which the bound must cover with little
    // more than rounding.
    let t = 1e-7;
    let (c, s) = (fid_num::f::cos(t).unwrap(), fid_num::f::sin(t).unwrap());
    let mut syn = Synth::new();
    syn.arc(fr([0.0; 3], Z, X), 2.0, 0.0, PI, "a");
    syn.arc(fr([0.0; 3], [0.0, 0.0 - s, c], X), 2.0, 0.0, PI, "b");
    let r = propose_merges(&syn.elements(), lp()).unwrap();
    let dev = r.proposals()[0].element().max_deviation_m();
    let truth = 2.0 * s;
    assert!(dev >= truth && dev <= truth * (1.0 + 1e-6) + 1e-14, "{dev} vs {truth}");
}

impl Synth {
    /// A cone band between wrapping circles at heights `z0 < z1` of the cone `(frame, r0, a)`.
    fn cone_band(&mut self, frame: Frame, r0: f64, a: f64, z0: f64, z1: f64, label: &str) -> &mut Synth {
        let t = fid_num::f::tan(a).unwrap();
        let at = |z: f64| {
            let r = r0 + z * t;
            ([frame.origin[0] + r, frame.origin[1], frame.origin[2] + z], r)
        };
        let ((p0, r_lo), (p1, r_hi)) = (at(z0), at(z1));
        let v0 = self.b.add_vertex(p0, Some(&format!("{label}.v0")));
        let v1 = self.b.add_vertex(p1, Some(&format!("{label}.v1")));
        let circle = |z: f64, r: f64| {
            let f = fr([frame.origin[0], frame.origin[1], frame.origin[2] + z], Z, X);
            CurveDef::analytic(CurveParams::Circle { frame: f, radius: r }).unwrap()
        };
        let lo = self.b.add_edge(Some(circle(z0, r_lo)), v0, v0, [0.0, TAU], None);
        let hi = self.b.add_edge(Some(circle(z1, r_hi)), v1, v1, [0.0, TAU], None);
        let d = [p1[0] - p0[0], 0.0, p1[2] - p0[2]];
        let n = fid_num::f::hypot(d[0], d[2]).unwrap();
        let seam = CurveParams::Line { frame: fr(p0, Y, [d[0] / n, 0.0, d[2] / n]) };
        let se = self.b.add_edge(Some(CurveDef::analytic(seam).unwrap()), v0, v1, [0.0, n], None);
        let cs = vec![
            self.b.add_coedge(lo, Sense::Same, None, None),
            self.b.add_coedge(se, Sense::Same, None, None),
            self.b.add_coedge(hi, Sense::Reversed, None, None),
            self.b.add_coedge(se, Sense::Reversed, None, None),
        ];
        let lp = self.b.add_loop(cs, true, None);
        let s = SurfaceParams::Cone { frame, radius: r0, half_angle: a };
        let f = self.b.add_face(SurfaceDef::analytic(s).unwrap(), Sense::Same, vec![lp], Some(label));
        self.faces.push(f);
        self.labels.push(label.to_string());
        self
    }
}

#[test]
fn cone_bands_bound_the_half_angle_difference() {
    // Two cone bands on one axis, radius 1 at the origin, half-angles pi/4 and pi/4 + 5e-7, over
    // heights 0 to 2: at height z the radii differ by z (tan a_b - tan a_a), about 2e-6 at the rim.
    let q = core::f64::consts::FRAC_PI_4;
    let o = fr([0.0; 3], Z, X);
    let mut s = Synth::new();
    s.cone_band(o, 1.0, q, 0.0, 2.0, "a").cone_band(o, 1.0, q + 5e-7, 0.0, 2.0, "b");
    let els = s.elements();
    assert!(matches!(els[1].extent(), Extent::Axial { .. }));
    let r = propose_merges(&els, lp()).unwrap();
    assert_eq!(groups(&r), vec![ids(&["a", "b"])]);
    let dev = r.proposals()[0].element().max_deviation_m();
    let dtan = fid_num::f::tan(q + 5e-7).unwrap() - fid_num::f::tan(q).unwrap();
    // The rim's radial difference, times cos a, is a distance the bound must cover.
    let truth = 2.0 * dtan * fid_num::f::cos(q + 5e-7).unwrap();
    assert!(dev.is_finite() && dev >= truth, "{dev} vs {truth}");
    assert_eq!(r.proposals()[0].element().extent(), &Extent::Axial { h_min: 0.0, h_max: 2.0 });
}

#[test]
fn many_coaxial_steps_stay_in_separate_cells() {
    // 3000 coaxial cylinders of distinct radii and 3000 coaxial cones of distinct half-angles:
    // the radius and half-angle key coordinates keep every representative in its own cell.
    let mut s = Synth::new();
    for k in 0..3000 {
        s.face(cyl([0.0; 3], Z, 1.0 + (k as f64) * 1e-3), Sense::Same, &format!("c{k:04}"));
        let a = 0.1 + (k as f64) * 1e-4;
        s.face(
            SurfaceParams::Cone { frame: fr([0.0; 3], Z, X), radius: 1.0, half_angle: a },
            Sense::Same,
            &format!("k{k:04}"),
        );
    }
    let r = propose_merges(&s.elements(), MergeParams::default()).unwrap();
    assert_eq!(r.tests(), 0);
    assert_eq!(r.singles().len(), 6000);
}
