//! No CONFORMS without a complete proof, and no NONCONFORMS without a bad place (`fid_gdt::conform`).
//!
//! Three kinds of test: good parts that get their CONFORMS, and lose it as soon as one row of the
//! proof is missing; the parts of the reviews, by name; and a random search over parts whose true
//! shape is known.
#![allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]

use fid_gdt::conform::{self, Extent, Face, Orientation, Proof, Question, Reference, Tube, Who};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

#[path = "conform/search.rs"]
mod search;

type V3 = [f64; 3];
type Limits = (Option<f64>, Option<f64>);

/// One unit is a millimetre here, and a metre in the library.
const MM: f64 = 1e-3;
const U: f64 = 0.004;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Conforms,
    Nonconforms,
    Open,
}

/// The verdict under simple acceptance, and why there is none.
/// With no point further off than half of U.
fn verdict(proof: &Proof, limits: Limits, u: f64, of_this_value: bool) -> (Verdict, Vec<&'static str>) {
    judged(proof, limits, u, of_this_value, Some(u / 2.0))
}

/// When a person has stated that all points are from one setup.
fn judged(
    proof: &Proof,
    limits: Limits,
    u: f64,
    of_this_value: bool,
    point: Option<f64>,
) -> (Verdict, Vec<&'static str>) {
    let mut proof = proof.clone();
    proof.from_one_setup(Who::Person);
    raw(&proof, limits, u, of_this_value, point)
}

fn raw(proof: &Proof, limits: Limits, u: f64, of_this_value: bool, point: Option<f64>) -> (Verdict, Vec<&'static str>) {
    let limits = (limits.0.map(|x| x * MM), limits.1.map(|x| x * MM));
    let q = Question { limits, u: u * MM, of_this_value, point_error: point.map(|e| e * MM), open: &[] };
    let mut accept = |v: f64| limits.0.is_none_or(|l| v >= l - 1e-12) && limits.1.is_none_or(|h| v <= h + 1e-12);
    let good = conform::prove(proof, &q, &mut accept);
    let bad = conform::refute(proof, &q);
    assert!(good.is_err() || bad.is_none(), "both at once");
    match (good, bad) {
        (Ok(e), _) => {
            assert_eq!(e.outcome(), "CONFORMS");
            // Nobody sees the surface between the points, and the outcome says what it is taken to be.
            let what = ["only leans, bows and twists", "only lean, bow and twist", "waves per turn"];
            assert!(what.iter().any(|w| e.holds_if().contains(w)), "{}", e.holds_if());
            (Verdict::Conforms, Vec::new())
        }
        (_, Some(e)) => {
            assert_eq!(e.outcome(), "NONCONFORMS");
            (Verdict::Nonconforms, Vec::new())
        }
        (Err(gaps), None) => {
            assert!(gaps.iter().all(|g| !g.text.is_empty() && !g.next.is_empty()), "{gaps:?}");
            (Verdict::Open, gaps.iter().map(|g| g.code).collect())
        }
    }
}

/// `rows` by `columns` points that reach over `reach` of a face of `size` millimetres, at the height
/// `z(x, y)`.
fn grid(size: [f64; 2], count: [usize; 2], reach: f64, z: impl Fn(f64, f64) -> f64) -> Vec<V3> {
    let at = |i: usize, k: usize| (i as f64 / (count[k] - 1) as f64 - 0.5) * reach * size[k];
    (0..count[0])
        .flat_map(|i| (0..count[1]).map(move |j| (i, j)))
        .map(|(i, j)| (at(i, 0), at(j, 1)))
        .map(|(x, y)| [x * MM, y * MM, z(x, y) * MM])
        .collect()
}

/// Sections of `n` points at the heights `z`, with the radius `r(angle, z)`.
fn rings(z: &[f64], n: usize, r: impl Fn(f64, f64) -> f64) -> Vec<Vec<V3>> {
    let point = |i: usize, z: f64| {
        let a = TAU * i as f64 / n as f64;
        [r(a, z) * a.cos() * MM, r(a, z) * a.sin() * MM, z * MM]
    };
    z.iter().map(|z| (0..n).map(|i| point(i, *z)).collect()).collect()
}

fn rect(length: f64, width: f64) -> Option<Extent> {
    Some(Extent::Rect { length: length * MM, width: width * MM, empty: 0 })
}

fn face<'a>(name: &'a str, points: &'a [V3], extent: Option<Extent>) -> Face<'a> {
    Face { name, points, extent }
}

/// The greatest less the least height of the points: the value of a check for a face that is level.
fn span(points: &[V3], k: usize) -> f64 {
    let (l, h) = points.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), p| (l.min(p[k]), h.max(p[k])));
    h - l
}

const AXIS: (V3, V3) = ([0.0; 3], [0.0, 0.0, 1.0]);
const WHOLE: [f64; 3] = [1.0, 15.0, 29.0];

fn tube(length: f64) -> Tube {
    Tube { length: Some(length * MM), waves: conform::WAVES }
}

/// What can be missing, by name, and the proof without it.
type Row = (&'static str, Proof, Limits, f64, bool);

/// Every row of `rows` keeps the CONFORMS away, and the reason is the one it is named after.
fn dropped(name: &str, whole: &Proof, limits: Limits, rows: Vec<Row>) {
    assert_eq!(verdict(whole, limits, U, true), (Verdict::Conforms, Vec::new()), "{name}");
    let of_all = [
        ("uncertainty_of_something_else", whole.clone(), limits, U, false),
        ("uncertainty_too_large", whole.clone(), limits, 1.0, true),
    ];
    for (code, proof, limits, u, of_this_value) in rows.into_iter().chain(of_all) {
        let (v, codes) = verdict(&proof, limits, u, of_this_value);
        assert_ne!(v, Verdict::Conforms, "{name} without {code}");
        assert!(codes.contains(&code), "{name} without {code}: {codes:?}");
    }
}

#[test]
fn flatness_needs_every_row() {
    let limits = (None, Some(0.05));
    let level = |x: f64, y: f64| 0.001 * (x / 50.0).powi(2) - 0.001 * (y / 25.0);
    let of = |points: &[V3], extent| conform::flatness(&face("the face", points, extent), span(points, 2), false);
    let size = [100.0, 50.0];
    let good = grid(size, [4, 4], 0.95, level);
    let hole: Vec<V3> = grid(size, [5, 5], 0.95, level).into_iter().filter(|p| p[0].hypot(p[1]) > 12e-3).collect();
    let empty = |empty| Some(Extent::Rect { length: 0.1, width: 0.05, empty });
    dropped(
        "flatness",
        &of(&good, rect(100.0, 50.0)),
        limits,
        vec![
            ("extent_unknown", of(&good, None), limits, U, true),
            ("extent_unknown", of(&good, rect(100.0, 0.0)), limits, U, true),
            ("extent_unknown", of(&good, Some(Extent::Tube { length: 0.1 })), limits, U, true),
            ("size_contradicted", of(&good, rect(80.0, 50.0)), limits, U, true),
            ("surface_not_covered", of(&good, rect(200.0, 50.0)), limits, U, true),
            ("surface_not_covered", of(&hole, empty(0)), limits, U, true),
            ("too_few_places", of(&grid(size, [2, 4], 0.95, level), rect(100.0, 50.0)), limits, U, true),
            ("range_not_within", of(&good, rect(100.0, 50.0)), (None, Some(0.0015)), 0.0001, true),
        ],
    );
    // A hole that is stated, and a round face with eight points around and one in the middle.
    assert_eq!(verdict(&of(&hole, empty(1)), limits, U, true).0, Verdict::Conforms);
    let round: Vec<V3> = rings(&[0.0], 8, |_, _| 19.0).concat().into_iter().chain([[0.0; 3]]).collect();
    let disc = Some(Extent::Disc { diameter: 0.04, empty: 0 });
    assert_eq!(verdict(&of(&round, disc), limits, U, true).0, Verdict::Conforms);
    assert_eq!(verdict(&of(&round, rect(40.0, 40.0)), limits, U, true).0, Verdict::Open);
}

#[test]
fn orientation_needs_every_row() {
    let limits = (None, Some(0.05));
    let (size, r) = ([100.0, 50.0], rect(100.0, 50.0));
    let (low, high) = (grid(size, [4, 4], 0.95, |_, _| 0.0), grid(size, [4, 4], 0.95, |x, _| 30.0 + 0.002 * x / 50.0));
    let of = |a: &[V3], ra, b: &[V3], rb, separate| {
        let to = Orientation { angle: 0.0, separate };
        conform::orientation(&face("the face", a, ra), &face("datum A", b, rb), to, span(a, 2))
    };
    let patch = grid([2.0, 2.0], [3, 3], 0.95, |_, _| 0.0);
    // The same face measured again, half a micrometre off, and at other places.
    let again = grid(size, [5, 4], 0.93, |_, _| 0.0005);
    dropped(
        "parallelism",
        &of(&high, r, &low, r, false),
        limits,
        vec![
            ("extent_unknown", of(&high, None, &low, r, false), limits, U, true),
            ("extent_unknown", of(&high, r, &low, None, false), limits, U, true),
            ("surface_not_covered", of(&high, r, &patch, r, false), limits, U, true),
            ("surface_not_covered", of(&patch, r, &low, r, true), limits, U, true),
            ("same_surface_as_datum", of(&again, r, &low, r, false), limits, U, true),
            ("another_angle", of(&grid(size, [4, 4], 0.95, |x, _| 30.0 + x), r, &low, r, false), limits, U, true),
        ],
    );
    assert_eq!(verdict(&of(&again, r, &low, r, true), limits, U, true).0, Verdict::Conforms);
    // A wall of 100 x 30 mm on the same datum.
    let wall: Vec<V3> = grid([100.0, 30.0], [4, 4], 0.95, |_, _| 25.0).iter().map(|p| [p[0], p[2], p[1]]).collect();
    let to = Orientation { angle: FRAC_PI_2, separate: false };
    let square =
        |rb| conform::orientation(&face("the face", &wall, rect(100.0, 30.0)), &face("datum A", &low, rb), to, 0.0);
    assert_eq!(verdict(&square(r), limits, U, true).0, Verdict::Conforms);
    assert_eq!(verdict(&square(None), limits, U, true).0, Verdict::Open);
}

#[test]
fn a_thickness_needs_every_row() {
    let limits = (Some(19.95), Some(20.05));
    let (size, r) = ([40.0, 30.0], rect(40.0, 30.0));
    let plate = |h: f64, lean: f64| grid(size, [4, 4], 0.95, move |x, _| h + lean * x / 20.0);
    let (low, high) = (plate(0.0, 0.0), plate(20.0, 0.002));
    let of = |a: &[V3], ra, b: &[V3], rb| conform::between(&face("face a", a, ra), &face("face b", b, rb), true, 0.02);
    let aside: Vec<V3> = high.iter().map(|p| [p[0] + 0.03, p[1], p[2]]).collect();
    let steep: Vec<V3> = plate(20.0, 8.0);
    dropped(
        "thickness",
        &of(&low, r, &high, r),
        limits,
        vec![
            ("extent_unknown", of(&low, None, &high, r), limits, U, true),
            ("extent_unknown", of(&low, r, &high, None), limits, U, true),
            ("surface_not_covered", of(&low, r, &grid([2.0, 2.0], [3, 3], 0.9, |_, _| 20.0), r), limits, U, true),
            ("faces_not_opposite", of(&low, r, &aside, r), limits, U, true),
            ("faces_not_parallel", of(&low, r, &steep, r), limits, U, true),
            ("range_not_within", of(&low, r, &plate(20.0, 0.051), r), limits, U, true),
        ],
    );
    // Two single points make no face, and neither does a line.
    let point = [[0.0, 0.0, 0.02]];
    assert_eq!(verdict(&of(&low, r, &point, r), limits, U, true), (Verdict::Open, vec!["surface_not_covered"]));
}

#[test]
fn a_diameter_needs_every_row() {
    let limits = (Some(19.95), Some(20.05));
    let of = |rings: &[Vec<V3>], tube| conform::diameter(&rings.concat(), AXIS, tube, 0.02);
    let good = |a: f64, _| 10.0 + 0.001 * (2.0 * a).cos();
    let part = rings(&WHOLE, 16, good);
    let half: Vec<Vec<V3>> = part.iter().map(|s| s.iter().filter(|p| p[1] >= -1e-9).copied().collect()).collect();
    dropped(
        "diameter",
        &of(&part, tube(30.0)),
        limits,
        vec![
            ("extent_unknown", of(&part, Tube { length: None, waves: 5 }), limits, U, true),
            ("size_contradicted", of(&part, tube(20.0)), limits, U, true),
            ("too_few_sections", of(&part[..2], tube(30.0)), limits, U, true),
            ("ends_not_measured", of(&part, tube(60.0)), limits, U, true),
            ("ends_not_measured", of(&rings(&[1.0, 3.0, 29.0], 16, good), tube(30.0)), limits, U, true),
            ("part_of_circle_only", of(&half, tube(30.0)), limits, U, true),
            ("part_of_circle_only", of(&rings(&WHOLE, 8, good), tube(30.0)), limits, U, true),
            ("range_not_within", of(&rings(&WHOLE, 16, |_, z| 9.9955 + 0.001 * z), tube(30.0)), limits, U, true),
        ],
    );
    // Eight points are enough for a part that somebody knows to be no more than oval.
    let eight = of(&rings(&WHOLE, 8, good), Tube { length: Some(0.03), waves: 2 });
    assert_eq!(verdict(&eight, limits, U, true).0, Verdict::Conforms);
    assert!(eight.judged_on().iter().any(|s| s.contains("waves up to 2 per turn")), "{:?}", eight.judged_on());
}

#[test]
fn roundness_and_cylindricity_need_every_row() {
    let limits = (None, Some(0.05));
    let good = |a: f64, _| 10.0 + 0.001 * (3.0 * a).cos();
    let part = rings(&WHOLE, 24, good);
    let round = |s: &[Vec<V3>], tube| conform::roundness(s, tube, 2e-6, false);
    let tubular = |s: &[Vec<V3>], tube| conform::cylindricity(&s.concat(), AXIS, tube, 2e-6, Reference::Unknown);
    for (name, of) in [("roundness", &round as &dyn Fn(&[Vec<V3>], Tube) -> Proof), ("cylindricity", &tubular)] {
        dropped(
            name,
            &of(&part, tube(30.0)),
            limits,
            vec![
                ("extent_unknown", of(&part, Tube { length: None, waves: 5 }), limits, U, true),
                ("too_few_sections", of(&part[..1], tube(30.0)), limits, U, true),
                ("ends_not_measured", of(&part, tube(60.0)), limits, U, true),
                ("part_of_circle_only", of(&rings(&WHOLE, 10, good), tube(30.0)), limits, U, true),
                ("range_not_within", of(&part, tube(30.0)), (None, Some(0.0021)), 0.0001, true),
            ],
        );
    }
}

/// Whoever states that a part has no more than one wave in a turn states that it is not oval, and that is
/// what the check has to find out. All four points of each section of this bore, which is 0.1 mm out of
/// round, are at one distance from the axis.
#[test]
fn an_oval_cannot_be_stated_away() {
    let of = |n: usize, waves: usize| {
        let s = rings(&WHOLE, n, |a: f64, _| 10.0 + 0.050 * (2.0 * (a - PI / 4.0)).cos());
        let tube = Tube { length: Some(30.0 * MM), waves };
        let value = |v: f64| if n == 4 { 0.0 } else { v };
        [
            conform::roundness(&s, tube, value(0.1 * MM), false),
            conform::cylindricity(&s.concat(), AXIS, tube, value(0.1 * MM), Reference::Least),
            conform::diameter(&s.concat(), AXIS, tube, 20.0 * MM),
        ]
    };
    let limits = |i: usize, t: f64| if i < 2 { (None, Some(t)) } else { (Some(20.0 - t), Some(20.0 + t)) };
    for waves in [0, 1, 2] {
        for (i, p) in of(4, waves).iter().enumerate() {
            for t in [0.0023, 0.02, 0.09, 0.5] {
                let said = verdict(p, limits(i, t), 0.001, true);
                assert_eq!(said, (Verdict::Open, vec!["part_of_circle_only"]), "{waves} {i} {t}");
            }
        }
        // With enough points the oval is found.
        for (i, p) in of(12, waves).iter().enumerate() {
            assert_ne!(verdict(p, limits(i, 0.09), 0.001, true).0, Verdict::Conforms, "{waves} {i}");
            assert_eq!(verdict(p, limits(i, 0.2), 0.001, true).0, Verdict::Conforms, "{waves} {i}");
        }
    }
}

/// The parts of the reviews.
#[test]
fn bad_parts_that_once_passed() {
    let r = rect(100.0, 50.0);
    let size = [100.0, 50.0];
    let (low, limits) = (grid(size, [4, 4], 0.95, |_, _| 0.0), (None, Some(0.012)));
    // A top that leans by 40 um over its length, measured on 10 mm of it: the points show 4 um.
    let lean = |x: f64, _: f64| 30.0 + 0.04 * x / 100.0;
    let top = grid([10.0, 10.0], [4, 4], 1.0, lean);
    let to = Orientation { angle: 0.0, separate: false };
    let p = conform::orientation(&face("the face", &top, r), &face("datum A", &low, r), to, span(&top, 2));
    assert!(span(&top, 2) < 5e-6);
    assert_eq!(verdict(&p, limits, U, true).0, Verdict::Open);
    // The same measured over the whole of it is bad, and one bad place needs no size of the face. That
    // of the datum it does need: on one end of a bent datum a good face leans.
    let top = grid(size, [4, 4], 0.95, lean);
    let of = |datum| {
        let p = conform::orientation(&face("the face", &top, None), &face("datum A", &low, datum), to, span(&top, 2));
        verdict(&p, limits, U, true).0
    };
    assert_eq!((of(r), of(None)), (Verdict::Nonconforms, Verdict::Open));
    // A patch of 0.02 mm is always flat.
    let patch = grid([0.02, 0.02], [4, 4], 1.0, |_, _| 0.0);
    let flat = |e| verdict(&conform::flatness(&face("the face", &patch, e), 0.0, true), limits, U, true).0;
    assert_eq!((flat(None), flat(r)), (Verdict::Open, Verdict::Open));
    // An oval of 20 um, measured in opposite halves at two heights.
    let oval = |a: f64, _| 10.0 + 0.01 * (2.0 * a).cos();
    let two = rings(&[5.0, 25.0], 24, oval);
    let halves: Vec<Vec<V3>> =
        [1.0, -1.0].iter().zip(&two).map(|(s, r)| r.iter().filter(|p| s * p[1] > 0.0).copied().collect()).collect();
    let bounds = (Some(19.99), Some(20.01));
    let p = conform::diameter(&halves.concat(), AXIS, tube(30.0), 0.02);
    assert_eq!(verdict(&p, bounds, U, true).0, Verdict::Open);
    // Four waves read as none at eight even points that sit where they cross zero.
    let four = rings(&WHOLE, 8, |a, _| 10.0 + 0.05 * (4.0 * a + FRAC_PI_2).cos());
    let p = conform::diameter(&four.concat(), AXIS, tube(30.0), 0.02);
    assert!(four.concat().iter().all(|p| (p[0].hypot(p[1]) - 0.01).abs() < 1e-12));
    assert_eq!(verdict(&p, bounds, U, true), (Verdict::Open, vec!["part_of_circle_only"]));
    // A barrel is 1.56 times as far off at its ends as at a tenth of its length.
    let barrel = rings(&[3.0, 15.0, 27.0], 24, |_, z| 10.0 - 0.02 * ((z - 15.0) / 15.0).powi(2));
    let p = conform::diameter(&barrel.concat(), AXIS, tube(30.0), 0.02);
    let (least, _) = p.range(0.0).unwrap();
    assert!(least < 0.01996 + 1e-9, "{least}");
    // A taper of 9.95 to 10.05 is bad for 10 +-0.03, though its mean is 10, and nobody has to state a
    // length for that.
    let taper = rings(&WHOLE, 16, |_, z| 5.0 + 0.05 * (z - 15.0) / 28.0);
    let p = conform::diameter(&taper.concat(), AXIS, Tube { length: None, waves: 5 }, 0.01);
    assert_eq!(verdict(&p, (Some(9.97), Some(10.03)), U, true).0, Verdict::Nonconforms);
    // An oval bore of 50 mm looks round when it is cut at an angle; seen along its axis it is not.
    let e = 0.005_f64;
    let lean = ((25.0 - e) / (25.0 + e)).acos().tan();
    let cut = |z: f64| -> Vec<V3> {
        (0..24)
            .map(|i| TAU * i as f64 / 24.0)
            .map(|a| [(25.0 - e) * a.cos(), (25.0 + e) * a.sin()])
            .map(|[x, y]| [x * MM, y * MM, (z + lean * x) * MM])
            .collect()
    };
    let sections = [cut(4.0), cut(25.0), cut(46.0)];
    let p = conform::roundness(&sections, tube(50.0), 0.0, true);
    assert!(p.range(0.0).unwrap().1 > 0.0099 * MM, "{:?}", p.range(0.0));
    assert_eq!(verdict(&p, (None, Some(0.008)), 0.001, true).0, Verdict::Open);
}

/// The parts of the review of the bounds between the places that were measured. The limits are below
/// what is true of each of these parts.
#[test]
fn a_bound_is_not_below_what_is_true() {
    let bent = |a: f64, z: f64| 10.0 + 0.009375 * (z / 50.0).powi(2) * a.cos();
    let at = [-40.0, 0.0, 40.0];
    let hundred = Tube { length: Some(0.1), waves: conform::WAVES };
    let zone = |points: &[V3], x: f64| {
        let (l, h) = points
            .iter()
            .map(|p| (p[0] - x).hypot(p[1]))
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), r| (l.min(r), h.max(r)));
        h - l
    };
    // A bow of 9.375 um, seen at 0.8 of its length: the axis with the narrowest zone of the points is
    // halfway, and that of least squares at two thirds.
    let seen = 0.64 * 9.375e-6;
    for (n, x, tolerance, u, by) in [
        (72, seen / 2.0, 0.007, 0.0001, Reference::Least),
        (36, seen / 2.0, 0.008, 0.0003, Reference::Least),
        (72, seen * 2.0 / 3.0, 0.008, 0.0001, Reference::LeastSquares),
    ] {
        let points = rings(&at, n, bent).concat();
        let p = conform::cylindricity(&points, ([x, 0.0, 0.0], AXIS.1), hundred, zone(&points, x), by);
        assert_eq!(verdict(&p, (None, Some(tolerance)), u, true).0, Verdict::Open, "{n} {tolerance}");
        let whole = zone(&rings(&[-50.0, 0.0, 50.0], 360, bent).concat(), x);
        assert!(p.range(0.0).unwrap().1 >= whole, "{:?} {whole}", p.range(0.0));
    }
    // An oval that is one way in the middle and the other way at the ends.
    let oval = |a: f64, z: f64| 10.0 + 0.002 * (2.0 * (z / 40.0).powi(2) - 1.0) * (2.0 * a).cos();
    let part = rings(&at, 72, oval);
    let ends = 2.0 * 0.002 * (2.0 * 1.25_f64.powi(2) - 1.0);
    assert!(ends > 0.0084);
    let p = conform::diameter(&part.concat(), AXIS, hundred, 0.02);
    assert_eq!(verdict(&p, (Some(19.995), Some(20.005)), 0.0001, true).0, Verdict::Open);
    assert!(p.range(0.0).unwrap().1 >= 0.02 + ends * MM);
    let p = conform::roundness(&part, hundred, 0.004 * MM, true);
    assert!(p.range(0.0).unwrap().1 >= ends * MM, "{:?}", p.range(0.0));

    // A face with a bow of 40 um whose top is at 1/8 of its half: between the steps of a grid.
    let size = [100.0, 50.0];
    let bow = |x: f64, _: f64| 30.0 - 0.080 * (x / 50.0).powi(2) + 0.020 * (x / 50.0);
    let (top, low) = (grid(size, [5, 5], 1.0, bow), grid(size, [5, 5], 1.0, |_, _| 0.0));
    let (feature, datum) = (face("the face", &top, rect(100.0, 50.0)), face("datum A", &low, rect(100.0, 50.0)));
    let to = Orientation { angle: 0.0, separate: false };
    let p = conform::orientation(&feature, &datum, to, span(&top, 2));
    let true_value: f64 = 0.080 + 0.020 + 0.020 * 0.020 / (4.0 * 0.080);
    assert!((true_value - 0.10125).abs() < 1e-12);
    assert!(p.range(0.0).unwrap().1 >= true_value * MM - 1e-12, "{:?}", p.range(0.0));
    assert_eq!(verdict(&p, (None, Some(0.101)), 0.0002, true).0, Verdict::Open);
}

/// The uncertainty of a mean can be far below the error of one point, and the size at one place depends
/// on that error.
#[test]
fn a_decision_needs_the_error_of_a_point() {
    let points = rings(&[-49.0, 0.0, 49.0], 36, |_, _| 10.0).concat();
    let tube = Tube { length: Some(0.1), waves: conform::WAVES };
    let p = conform::diameter(&points, AXIS, tube, 0.02);
    let limits = (Some(19.990), Some(20.010));
    assert_eq!(judged(&p, limits, 0.001, true, Some(0.0005)).0, Verdict::Conforms);
    assert_eq!(judged(&p, limits, 0.001, true, None), (Verdict::Open, vec!["point_error_unknown"]));
    for wrong in [-0.001, f64::NAN, f64::INFINITY] {
        assert_eq!(judged(&p, limits, 0.001, true, Some(wrong)).0, Verdict::Open, "{wrong}");
    }
    let face_points = grid([100.0, 100.0], [6, 6], 1.0, |_, _| 0.0);
    let flat = conform::flatness(&face("the face", &face_points, rect(100.0, 100.0)), 0.0, true);
    assert_eq!(judged(&flat, (None, Some(0.05)), 0.001, true, Some(0.0005)).0, Verdict::Conforms);
    assert_eq!(judged(&flat, (None, Some(0.05)), 0.001, true, None), (Verdict::Open, vec!["point_error_unknown"]));
    // Two points that are 6 um off can hide a place that is 12 um too large.
    assert_eq!(judged(&p, limits, 0.001, true, Some(0.006)).0, Verdict::Open);
    // Neither is a part bad when only points with such an error say so.
    let narrow = (Some(20.004), Some(20.010));
    assert_eq!(judged(&p, narrow, 0.001, true, Some(0.0005)).0, Verdict::Nonconforms);
    assert_eq!(judged(&p, narrow, 0.001, true, Some(0.006)).0, Verdict::Open);
    // Before a part is rejected, the worst place is named and measured again.
    let burr = |a: f64, z: f64| if z == 0.0 && a.cos() > 0.999 { 10.03 } else { 10.0 };
    let points = rings(&[-49.0, 0.0, 49.0], 36, burr).concat();
    let p = conform::cylindricity(&points, AXIS, tube, 0.03 * MM, Reference::Least);
    let q = Question {
        limits: (None, Some(0.010 * MM)),
        u: 0.001 * MM,
        of_this_value: true,
        point_error: Some(0.0005 * MM),
        open: &[],
    };
    assert!(conform::refute(&p, &q).is_none(), "nobody has stated that the points are from one setup");
    let mut p = p;
    p.from_one_setup(Who::Person);
    let advice = conform::refute(&p, &q).unwrap().advice();
    assert!(advice.contains("measure it once more") && advice.contains("burr"), "{advice}");
    assert!(advice.contains("x 10.030, y 0.000, z 0.000 mm"), "{advice}");
}

/// Eight points of an octagon fit into a square two ways, and only one of them has the corners where the
/// part has them.
#[test]
fn a_face_can_lie_another_way_than_its_points() {
    let h = |x: f64, y: f64| 0.020 * ((x + y) / 50.0).powi(2);
    let mut at = vec![[0.0, 0.0]];
    for r in [50.0 / (PI / 8.0).cos(), 25.0] {
        at.extend((0..8).map(|i| (f64::from(i) + 0.5) * PI / 4.0).map(|a: f64| [r * a.cos(), r * a.sin()]));
    }
    let points: Vec<V3> = at.iter().map(|[x, y]| [x * MM, y * MM, h(*x, *y) * MM]).collect();
    let p = conform::flatness(&face("the face", &points, rect(100.0, 100.0)), span(&points, 2), false);
    // From the middle to a corner it is 80 um.
    assert_eq!(p.missing(), &[], "{p:?}");
    assert!(p.range(0.0).unwrap().1 >= 0.080 * MM, "{:?}", p.range(0.0));
}

/// The fact about the points stands beside the decision and is none.
#[test]
fn the_points_are_counted() {
    let p = grid([100.0, 50.0], [3, 3], 0.95, |x, y| if x > 1.0 && y > 1.0 { 0.03 } else { 0.0 });
    let f = conform::flatness(&face("the face", &p, None), span(&p, 2), false);
    assert_eq!(f.points_outside((None, Some(0.05e-3))), (9, 0));
    // One corner is 0.03 mm up and pulls the least-squares plane over: three points are out of a zone of 0.01 mm
    // along it. About the middle of the highest and the lowest point it would be all nine.
    assert_eq!(f.points_outside((None, Some(0.01e-3))), (9, 3));
    let s = rings(&WHOLE, 12, |a, _| if a < 0.1 { 10.1 } else { 10.0 });
    let d = conform::diameter(&s.concat(), AXIS, tube(30.0), 0.02);
    assert_eq!(d.points_outside((Some(0.01995), Some(0.02005))), (36, 3));
}

/// A top that leans by 80 um over its length. It was measured after the
/// part had been turned over, and then best-fitted to its nominal place: that takes the lean
/// out, and the points look perfect. No number in them shows it, so without the statement of
/// a person there is no decision, and neither for a good part that a best fit has made look bad.
#[test]
fn a_best_fit_leads_to_no_decision() {
    let (r, size) = (rect(100.0, 50.0), [100.0, 50.0]);
    let low = grid(size, [4, 4], 0.95, |_, _| 0.0);
    let to = Orientation { angle: 0.0, separate: false };
    let leaning = |by: f64| grid(size, [4, 4], 0.95, move |x, _| 30.0 + by * x / 100.0);
    // What the fit leaves of the bad part, and what a bad fit makes of a good one.
    for (seen, limits, looks) in [
        (leaning(0.0), (None, Some(0.03)), Verdict::Conforms),
        (leaning(0.08), (None, Some(0.03)), Verdict::Nonconforms),
    ] {
        let p = conform::orientation(&face("the face", &seen, r), &face("datum A", &low, r), to, span(&seen, 2));
        assert_eq!(verdict(&p, limits, U, true).0, looks);
        let (verdict, why) = raw(&p, limits, U, true, Some(U / 2.0));
        assert!(verdict == Verdict::Open && why.contains(&"setup_unknown"), "{verdict:?} {why:?}");
    }
    let thick = |seen: &[V3]| conform::between(&face("face a", &low, r), &face("face b", seen, r), true, 30.0 * MM);
    let p = thick(&leaning(0.0));
    let limits = (Some(29.98), Some(30.02));
    assert_eq!(verdict(&p, limits, U, true).0, Verdict::Conforms);
    assert_eq!(raw(&p, limits, U, true, Some(U / 2.0)), (Verdict::Open, vec!["setup_unknown"]));
}

/// The next step names what helps the most for these points, and what it gives. Every number of it is
/// checked by measuring the same round hole in that way.
#[test]
fn a_refusal_names_what_would_help_the_most() {
    let ring = |n: usize, z: f64, off: f64| -> Vec<V3> {
        (0..n)
            .map(|i| {
                let a = std::f64::consts::TAU * i as f64 / n as f64;
                let r = (10.0 + if i % 2 == 0 { off } else { -off }) * MM;
                [r * a.cos(), r * a.sin(), z * MM]
            })
            .collect()
    };
    let hole = |n: usize, heights: &[f64], off: f64| {
        let points: Vec<V3> = heights.iter().flat_map(|z| ring(n, *z, off)).collect();
        let mut p = conform::diameter(&points, AXIS, tube(30.0), 0.02);
        p.from_one_setup(Who::Person);
        p
    };
    let next = |p: &Proof, limit: f64, u: f64, point: f64| {
        let limits = (Some((20.0 - limit) * MM), Some((20.0 + limit) * MM));
        let q = Question { limits, u: u * MM, of_this_value: true, point_error: Some(point * MM), open: &[] };
        let mut accept = |v: f64| limits.0.is_none_or(|l| v >= l) && limits.1.is_none_or(|h| v <= h);
        // The points of these holes are up and down by turns, which no wall of five waves is, and the answer says
        // that first. Here it is about what it says next, or that nothing else is missing.
        let other = |g: Vec<conform::Gap>| g.into_iter().find(|g| g.code != "points_not_smooth").map(|g| g.next);
        conform::prove(p, &q, &mut accept).map(|_| String::new()).unwrap_or_else(|g| other(g).unwrap_or_default())
    };
    let heights = [1.0, 15.0, 29.0];
    // 13 points for 5 waves leave gaps of 28 degrees: 4 um at the points can be 1 / cos(69 degrees) =
    // 2.8 times that between them, and with 26 points 1.2 times.
    let few = hole(13, &heights, 0.004);
    let said = next(&few, 0.02, 0.001, 0.0005);
    assert!(said.starts_with("26 points evenly around in each section instead of 13 would be enough"), "{said}");
    assert_eq!(next(&hole(26, &heights, 0.004), 0.02, 0.001, 0.0005), "");
    // Many points, and what a point can be off is too much.
    let many = hole(40, &heights, 0.0005);
    let said = next(&many, 0.008, 0.002, 0.004);
    assert!(said.starts_with("An uncertainty of 0.0010 mm and an error of a point of 0.0020 mm, half"), "{said}");
    assert!(said.contains("would be enough"), "{said}");
    assert_eq!(next(&many, 0.008, 0.001, 0.002), "");
    // Nothing of that alone is enough.
    let said = next(&few, 0.010, 0.001, 0.0005);
    assert!(said.contains("would help the most, but that alone is not enough"), "{said}");
}

/// A dent that a measured point lies in: the points cannot be those of a surface that only leans, bows and twists,
/// so the bounds say nothing about the part. The dent can be far deeper between the points.
#[test]
fn points_that_show_a_dent_leave_the_part_open() {
    let limits = (None, Some(0.05));
    let size = [100.0, 50.0];
    let dent = |deep: f64| move |x: f64, y: f64| -deep * (-((x - 28.5).powi(2) + (y - 11.875).powi(2)) / 100.0).exp();
    let flat = |deep: f64| {
        let p = grid(size, [6, 5], 0.95, dent(deep));
        verdict(&conform::flatness(&face("the face", &p, rect(100.0, 50.0)), span(&p, 2), true), limits, U, true)
    };
    // One point is 8 um down. No such surface is within 2 um of all points, which is what is stated.
    assert_eq!(flat(0.008), (Verdict::Open, vec!["points_not_smooth"]));
    assert_eq!(flat(0.001).0, Verdict::Conforms);
    // Where it is so deep that a point is outside, that place is bad whatever the rest is.
    assert_eq!(flat(0.1).0, Verdict::Nonconforms);

    // A point on a grain of dirt: the answer says where to measure again, how many points and how far away, and
    // with these the part gets its decision.
    let mut p = grid(size, [6, 5], 0.95, |_, _| 0.0);
    let (at, _) = p.iter().enumerate().find(|(_, p)| p[0].abs() < 20.0 * MM && p[1] == 0.0).unwrap();
    p[at][2] += 0.008 * MM;
    let proof = |p: &[V3]| {
        let mut proof = conform::flatness(&face("the face", p, rect(100.0, 50.0)), span(p, 2), true);
        proof.from_one_setup(Who::Person);
        proof
    };
    let q = Question {
        limits: (None, Some(0.05 * MM)),
        u: U * MM,
        of_this_value: true,
        point_error: Some(U * MM / 2.0),
        open: &[],
    };
    let mut accept = |v: f64| v <= 0.05 * MM;
    let gaps = conform::prove(&proof(&p), &q, &mut accept).unwrap_err();
    let near = |q: &V3| ((q[0] - p[at][0]).powi(2) + (q[1] - p[at][1]).powi(2)).sqrt();
    let half = p.iter().map(near).filter(|d| *d > 0.0).fold(f64::MAX, f64::min) / 2.0;
    let place = format!("Clean the place at x {:.3}, y {:.3}, z 0.008 mm", p[at][0] * 1e3, p[at][1] * 1e3);
    let more = format!("and four more points around it, {:.4} mm away", half * 1e3);
    assert!(gaps[0].next.starts_with(&place) && gaps[0].next.contains(&more), "{place} {more}: {gaps:?}");
    p[at][2] = 0.0;
    for [x, y] in [[1.0, 0.0], [-1.0, 0.0], [0.0, 1.0], [0.0, -1.0]] {
        p.push([p[at][0] + half * x, p[at][1] + half * y, 0.0]);
    }
    assert!(conform::prove(&proof(&p), &q, &mut accept).is_ok());

    // Seven waves in a bore that is taken to have no more than five.
    let limits = (Some(19.95), Some(20.05));
    let bore = |high: f64, waves: usize| {
        let points = rings(&WHOLE, 24, |a, _| 10.0 + high * (7.0 * a).cos()).concat();
        let tube = Tube { length: Some(30.0 * MM), waves };
        verdict(&conform::diameter(&points, AXIS, tube, 20.0 * MM), limits, U, true)
    };
    assert_eq!(bore(0.004, 5), (Verdict::Open, vec!["points_not_smooth"]));
    assert_eq!(bore(0.004, 7).0, Verdict::Conforms);
    assert_eq!(bore(0.001, 5).0, Verdict::Conforms);
    // Also about an axis that is 0.2 mm beside the bore, where the radii differ by a hundred times as much.
    let points = rings(&WHOLE, 24, |a, _| 10.0 + 0.004 * (7.0 * a).cos()).concat();
    let tube = Tube { length: Some(30.0 * MM), waves: 5 };
    let aside = ([0.2 * MM, 0.0, 0.0], AXIS.1);
    let gaps = verdict(&conform::diameter(&points, aside, tube, 20.0 * MM), limits, U, true).1;
    assert!(gaps.contains(&"points_not_smooth"), "{gaps:?}");
}

/// Every section of this tapered bore is a circle, and the pairs of points stand 0.95 mm above and below
/// its height, where the radius is 0.475 um more and less. So the points need a zone of 0.95 um, and the
/// part has a roundness of 0. An oval of 40 um in such a bore is
/// found all the same when the points are 0.2 mm off.
#[test]
fn a_taper_is_no_roundness() {
    let bore = |oval: f64, off: f64| -> Vec<Vec<V3>> {
        let ring = |z: f64| {
            (0..16)
                .map(|i| {
                    let a = std::f64::consts::TAU * f64::from(i) / 16.0;
                    let z = z + if i % 4 < 2 { off } else { -off };
                    let r = (20.0 + 0.020 * z / 40.0 + oval * (2.0 * a).cos()) * MM;
                    [r * a.cos(), r * a.sin(), z * MM]
                })
                .collect()
        };
        [1.0, 20.0, 39.0].map(ring).to_vec()
    };
    for turn in [false, true] {
        for u in [0.0001, 0.001] {
            for tolerance in [0.0001, 0.0003, 0.0005, 0.00085] {
                let mut p = conform::roundness(&bore(0.0, 0.95), tube(40.0), 0.00095 * MM, turn);
                p.from_one_setup(Who::Person);
                assert_ne!(verdict(&p, (None, Some(tolerance)), u, true).0, Verdict::Nonconforms, "{tolerance} {u}");
            }
        }
    }
    // Without its length nobody knows how steep the bore is.
    let bad = bore(0.020, 0.2);
    let of = |tube| verdict(&conform::roundness(&bad, tube, 0.040 * MM, true), (None, Some(0.010)), 0.001, true).0;
    assert_eq!(of(tube(40.0)), Verdict::Nonconforms);
    assert_eq!(of(Tube { length: None, waves: 5 }), Verdict::Open);
}

/// The fit of a cylinder proves its zone to be the narrowest within 1 %. A part whose limit is in that
/// 1 % may be good.
#[test]
fn a_zone_of_a_cylinder_can_be_narrower_by_one_percent() {
    let oval = rings(&WHOLE, 24, |a: f64, _| 10.0 + 0.0495 * (2.0 * a).cos()).concat();
    // Its narrowest zone is 0.099 mm wide, and the fit may say 0.1 mm.
    let p = conform::cylindricity(&oval, AXIS, tube(30.0), 0.0999 * MM, Reference::Least);
    for (tolerance, outcome) in [(0.0995, Verdict::Open), (0.0991, Verdict::Open), (0.0980, Verdict::Nonconforms)] {
        assert_eq!(verdict(&p, (None, Some(tolerance)), 0.0002, true).0, outcome, "{tolerance}");
    }
    // The answer says why there is none.
    let near = judged(&p, (None, Some(0.0995)), 0.0002, true, Some(0.0001));
    assert_eq!(near, (Verdict::Open, vec!["narrowest_zone_not_proven"]));
}
