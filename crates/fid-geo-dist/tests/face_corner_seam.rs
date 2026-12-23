//! GEO.DIST.FACE.INCID: a wall drawn as one closed spline, like the section of a wing, has a corner where its two
//! ends meet, on its own seam. The two uses of the seam have the normals of the two ends.
//!
//! The expected side is that of the section, taken from the spline itself as a polygon of 6,000 points.
#![allow(clippy::unwrap_used, clippy::panic)]

use fid_geo_cad::{Body, BodyBuilder, Curve2, CurveDef, FaceIx, Frame, Sense, SurfaceDef, SurfaceParams, Vertex};
use fid_geo_dist::{FaceFeature, FaceHit, FaceSetTarget, ProjectionOptions, SignStatus, Unanswered};
use fid_geo_nurbs::{Curve, NurbsCurve, NurbsCurveParts, NurbsSurface, NurbsSurfaceParts, Surface};
use fid_geo_types::FrameRef;

type V2 = [f64; 2];
type V3 = [f64; 3];

const H: f64 = 0.012;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// What the wall's trimming curves say of the seam.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Trims {
    /// Each use its own end.
    Apart,
    /// Both uses the first end, as the import of a file gives them.
    Same,
    /// Nothing at all.
    None,
    /// Each use its own end, but this far beside the place along the seam, metres.
    Beside(f64),
}

struct Wall {
    degrees: f64,
    /// Material ends at the seam, or space does.
    tooth: bool,
    /// The section runs along v.
    along_v: bool,
    trims: Trims,
    /// Both rims are two edges each.
    halves: bool,
    /// How far the upper section is moved, metres, and how much larger it is.
    lean: V2,
    scale: f64,
    /// The wall is two faces on the one surface, cut at the seam and in the middle. Only with `halves`.
    cut: bool,
    /// The end of the section stops this far short of its start, metres.
    open: f64,
}

const PLAIN: Wall = Wall {
    degrees: 30.0,
    tooth: true,
    along_v: false,
    trims: Trims::Same,
    halves: false,
    lean: [0.0; 2],
    scale: 1.0,
    cut: false,
    open: 0.0,
};

impl Wall {
    /// The control points of the section, counter-clockwise from its corner at the seam. Metres.
    fn poles(&self) -> Vec<V2> {
        let a = self.degrees.to_radians() / 2.0;
        let (tip, s, x) = if self.tooth { ([20.0, 0.0], -1.0, 10.0) } else { ([8.0, 0.0], 1.0, 18.0) };
        let up = [tip, [tip[0] + s * 8.0 * a.cos(), 8.0 * a.sin()], [x, 16.0], [-10.0, 16.0], [-20.0, 0.0]];
        let down = up.iter().rev().skip(1).map(|p| [p[0], -p[1]]);
        let mut all: Vec<V2> = up.into_iter().chain(down).map(|p| [p[0] * 1e-3, p[1] * 1e-3]).collect();
        all[8][1] -= self.open;
        all
    }

    /// Where a place of the lowest section is at the height `z`.
    fn at(&self, p: V2, z: f64) -> V3 {
        let (f, k) = (1.0 + (self.scale - 1.0) * z / H, z / H);
        [f * p[0] + k * self.lean[0], f * p[1] + k * self.lean[1], z]
    }

    /// The other way round.
    fn from(&self, p: V3) -> V2 {
        let (f, k) = (1.0 + (self.scale - 1.0) * p[2] / H, p[2] / H);
        [(p[0] - k * self.lean[0]) / f, (p[1] - k * self.lean[1]) / f]
    }

    fn knots(&self) -> Vec<f64> {
        [[0.0; 3].as_slice(), &[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0], &[6.0; 3]].concat()
    }

    fn rim(&self, z: f64) -> NurbsCurve {
        let ctrl = self.poles().iter().map(|&p| self.at(p, z)).collect();
        NurbsCurve::new(NurbsCurveParts { degree: 3, knots: self.knots(), ctrl, weights: None, periodic: false })
            .unwrap()
    }

    fn surface(&self) -> NurbsSurface {
        let poles = self.poles();
        let flat = vec![0.0, 0.0, H, H];
        let parts = if self.along_v {
            NurbsSurfaceParts {
                degree_u: 1,
                degree_v: 3,
                knots_u: flat,
                knots_v: self.knots(),
                n_u: 2,
                n_v: 9,
                ctrl: [0.0, H].iter().flat_map(|&z| poles.iter().map(move |&p| self.at(p, z))).collect(),
                weights: None,
                periodic_u: false,
                periodic_v: self.open == 0.0,
            }
        } else {
            NurbsSurfaceParts {
                degree_u: 3,
                degree_v: 1,
                knots_u: self.knots(),
                knots_v: flat,
                n_u: 9,
                n_v: 2,
                ctrl: poles.iter().flat_map(|&p| [0.0, H].map(|z| self.at(p, z))).collect(),
                weights: None,
                periodic_u: self.open == 0.0,
                periodic_v: false,
            }
        };
        NurbsSurface::new(parts).unwrap()
    }

    fn body(&self) -> Body {
        let mut b = BodyBuilder::new([6; 16]);
        let tip = self.poles()[0];
        let half = self.rim(0.0).eval(3.0, 0).unwrap().p;
        for z in [0.0, H] {
            b.add_vertex(self.at(tip, z), None);
        }
        if self.halves {
            for z in [0.0, H] {
                b.add_vertex(self.at([half[0], half[1]], z), None);
            }
        }
        // Straight up the wall, its parameter the height.
        let rise = |p: V2| {
            let ctrl = [0.0, H].map(|z| self.at(p, z)).to_vec();
            let parts =
                NurbsCurveParts { degree: 1, knots: vec![0.0, 0.0, H, H], ctrl, weights: None, periodic: false };
            Some(CurveDef::nurbs(NurbsCurve::new(parts).unwrap()).unwrap())
        };
        let seam = b.add_edge(rise(tip), 0, 1, [0.0, H], None);
        let pieces: &[[f64; 2]] = if self.halves { &[[0.0, 3.0], [3.0, 6.0]] } else { &[[0.0, 6.0]] };
        let ends = |level: usize, k: usize| match (self.halves, k) {
            (false, _) => (level, level),
            (true, 0) => (level, level + 2),
            _ => (level + 2, level),
        };
        let rims: Vec<Vec<usize>> = [0, 1]
            .map(|level| {
                let curve = CurveDef::nurbs(self.rim(level as f64 * H)).unwrap();
                let one = |(k, r): (usize, &[f64; 2])| {
                    let (from, to) = ends(level, k);
                    b.add_edge(Some(curve.clone()), from, to, *r, None)
                };
                pieces.iter().enumerate().map(one).collect()
            })
            .into();
        // (section, height) in the order of the surface.
        let along_v = self.along_v;
        let trims = self.trims;
        let line = |at: V2, d: V2| {
            let turned = |p: V2| if along_v { [p[1], p[0]] } else { p };
            (trims != Trims::None).then(|| Curve2::line(turned(at), turned(d)).unwrap())
        };
        let end = if trims == Trims::Same { 0.0 } else { 6.0 };
        let beside = if let Trims::Beside(g) = trims { g } else { 0.0 };
        // The normal of the surface leads out of the material when the section runs along u.
        let sense = if along_v { Sense::Reversed } else { Sense::Same };
        // The parts of the rims that a face has, and the edges up at its start and its end.
        let mid = self.cut.then(|| b.add_edge(rise([half[0], half[1]]), 2, 3, [0.0, H], None));
        let shares = match mid {
            Some(mid) => vec![(0..1, (seam, 0.0), (mid, 3.0)), (1..2, (mid, 3.0), (seam, end))],
            None => vec![(0..pieces.len(), (seam, 0.0), (seam, end))],
        };
        let mut faces = Vec::new();
        for (part, first, last) in shares {
            let mut wall: Vec<usize> = rims[0][part.clone()]
                .iter()
                .map(|&e| b.add_coedge(e, Sense::Same, line([0.0, 0.0], [1.0, 0.0]), None))
                .collect();
            wall.push(b.add_coedge(last.0, Sense::Same, line([last.1, beside], [0.0, 1.0]), None));
            let above = rims[1][part].iter().rev();
            wall.extend(above.map(|&e| b.add_coedge(e, Sense::Reversed, line([0.0, H], [1.0, 0.0]), None)));
            wall.push(b.add_coedge(first.0, Sense::Reversed, line([first.1, beside], [0.0, 1.0]), None));
            let lp = b.add_loop(wall, true, None);
            faces.push(b.add_face(SurfaceDef::nurbs(self.surface()).unwrap(), sense, vec![lp], None));
        }
        for (level, z) in [(0, -1.0), (1, 1.0)] {
            let top = level == 1;
            let mut own: Vec<usize> = rims[level].clone();
            if !top {
                own.reverse();
            }
            let s = if top { Sense::Same } else { Sense::Reversed };
            let cs = own.into_iter().map(|e| b.add_coedge(e, s, None, None)).collect();
            let frame = Frame { origin: [0.0, 0.0, level as f64 * H], axis: [0.0, 0.0, z], ref_dir: [1.0, 0.0, 0.0] };
            let lp = b.add_loop(cs, true, None);
            let plane = SurfaceDef::analytic(SurfaceParams::Plane { frame }).unwrap();
            faces.push(b.add_face(plane, Sense::Same, vec![lp], None));
        }
        b.add_shell(faces, true);
        b.build().unwrap()
    }

    fn outline(&self) -> Vec<V2> {
        // Without `open`, which is less than the distances that count.
        let rim = Wall { open: 0.0, ..*self }.rim(0.0);
        let all: Vec<V2> = (0..=6000)
            .map(|k| {
                let p = rim.eval(f64::from(k) / 1000.0, 0).unwrap().p;
                [p[0], p[1]]
            })
            .collect();
        // Nothing can be said of the side of a section that crosses itself.
        let few: Vec<V2> = all.iter().step_by(20).copied().collect();
        let turn = |a: V2, b: V2, c: V2| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        for i in 0..few.len() - 1 {
            for j in i + 2..few.len() - 1 {
                let (a, b, c, d) = (few[i], few[i + 1], few[j], few[j + 1]);
                let cross = turn(a, b, c) * turn(a, b, d) < 0.0 && turn(c, d, a) * turn(c, d, b) < 0.0;
                assert!(!cross, "the section crosses itself");
            }
        }
        all
    }
}

fn top_of_the_seam(w: &Wall, body: &Body) -> Vertex {
    let tip = w.poles()[0];
    body.vertices().iter().find(|v| v.point() == w.at(tip, H)).unwrap().clone()
}

fn within(outline: &[V2], p: V2) -> bool {
    outline.windows(2).fold(false, |r, w| {
        let ([x0, y0], [x1, y1]) = (w[0], w[1]);
        r != ((y0 > p[1]) != (y1 > p[1]) && p[0] < x0 + (p[1] - y0) * (x1 - x0) / (y1 - y0))
    })
}

/// Points around the corner, up to 8 mm from it: how many have the wrong side, and how many have none. Also how
/// many have their foot on the seam, and how many at its ends on an edge or a vertex.
fn count(w: &Wall) -> [usize; 4] {
    let (body, outline) = (w.body(), w.outline());
    let face = |k: usize| match body.lookup(body.faces()[k].id()) {
        Some(fid_geo_cad::EntityIx::Face(f)) => f,
        x => panic!("{x:?}"),
    };
    let faces: Vec<FaceIx> = (0..body.faces().len()).map(face).collect();
    let set = FaceSetTarget::new(&body, FrameRef::from_bytes([1; 16]), &faces).unwrap();
    let tip = w.poles()[0];
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut n = [0; 4];
    for _ in 0..120 {
        let (d, a) = (8e-3 * rng.next() * [0.01, 0.1, 1.0, 1.0][(rng.next() * 4.0) as usize], 7.0 * rng.next());
        let p = w.at([tip[0] + d * a.cos(), tip[1] + d * a.sin()], H * (1.4 * rng.next() - 0.2));
        let (_, hit) = set.closest(p, &ProjectionOptions::default()).unwrap().unwrap();
        // Nearer than what is unsure there are no answers to expect.
        let beside = if let Trims::Beside(g) = w.trims { g.min(1e-6) } else { 0.0 };
        if hit.distance < f64::max(1e-8, 30.0 * w.open.max(beside)) {
            continue;
        }
        let inside = within(&outline, w.from(p)) && (0.0..=H).contains(&p[2]);
        let status = match set.incidence().signed(p, &hit) {
            Ok(s) => s.status,
            Err(e) => {
                assert_eq!(e.of_the_point(), Some(Unanswered::EdgeOffFace), "{e}");
                SignStatus::Undecidable
            }
        };
        match status {
            SignStatus::Inside => n[0] += usize::from(!inside),
            SignStatus::Outside => n[0] += usize::from(inside),
            s => {
                assert!(matches!(s, SignStatus::Undecidable | SignStatus::Undefined(_)), "{s:?}");
                n[1] += 1;
            }
        }
        let foot = w.from(hit.foot);
        if (foot[0] - tip[0]).hypot(foot[1] - tip[1]) < 1e-9 {
            n[if hit.feature == FaceFeature::Interior { 2 } else { 3 }] += 1;
        }
    }
    n
}

#[test]
fn the_side_beyond_a_corner_on_the_seam() {
    for tooth in [true, false] {
        for degrees in [0.2, 5.0, 30.0, 80.0, 170.0] {
            for trims in [Trims::Apart, Trims::Same, Trims::None] {
                for (k, (along_v, halves)) in
                    [(false, false), (true, false), (false, true), (true, true)].into_iter().enumerate()
                {
                    // Every way to say it at two angles, one at the others.
                    if ![5.0, 80.0].contains(&degrees) && (trims != Trims::Same || k != 0) {
                        continue;
                    }
                    let w = Wall { degrees, tooth, along_v, trims, halves, ..PLAIN };
                    let [wrong, open, seam, ends] = count(&w);
                    let what = format!("{degrees} {tooth} {along_v} {trims:?} {halves}: {wrong} {open} {seam} {ends}");
                    assert_eq!((wrong, open), (0, 0), "{what}");
                    // Enough points see the corner.
                    assert!(degrees > 90.0 || seam > 12, "{what}");
                    assert!(degrees > 90.0 || !tooth || ends > 6, "{what}");
                }
            }
        }
    }
}

/// At the vertex the wall is there twice, once for each end, with the angles of its two corners.
#[test]
fn a_vertex_on_the_seam_has_both_ends() {
    for trims in [Trims::Apart, Trims::Same, Trims::None] {
        for along_v in [false, true] {
            let w = Wall { along_v, trims, halves: true, ..PLAIN };
            let body = w.body();
            let incid = fid_geo_dist::Incid::new(&body).unwrap();
            let v = top_of_the_seam(&w, &body);
            let hit = FaceHit {
                foot: v.point(),
                distance: 1e-3,
                face: body.faces()[0].id().clone(),
                uv: if along_v { [H, 0.0] } else { [0.0, H] },
                feature: FaceFeature::Vertex(v.id().clone()),
            };
            let list = incid.incident_at(&hit).unwrap();
            let mut y: Vec<f64> = list.iter().map(|i| i.normal[1]).collect();
            y.sort_by(f64::total_cmp);
            let c = 15f64.to_radians().cos();
            for (y, want) in y.iter().zip([-c, 0.0, c]) {
                assert!((y - want).abs() < 1e-9, "{trims:?} {along_v} {list:?}");
            }
            let mut angles: Vec<f64> = list.iter().map(|i| i.angle.to_degrees()).collect();
            angles.sort_by(f64::total_cmp);
            for (a, want) in angles.iter().zip([30.0, 90.0, 90.0]) {
                assert!((a - want).abs() < 1e-7, "{angles:?}");
            }
            assert_eq!(list.len(), 3);
        }
    }
}

/// Where the ends meet without a corner nothing changes: the wall is there once.
#[test]
fn a_smooth_seam_stays_one_face_at_its_vertex() {
    let w = Wall { degrees: 180.0, halves: true, ..PLAIN };
    let body = w.body();
    let normal = w.surface().eval(0.0, H, 1).unwrap();
    assert!(normal.su.unwrap()[0].abs() < 1e-15);
    let incid = fid_geo_dist::Incid::new(&body).unwrap();
    let v = top_of_the_seam(&w, &body);
    let hit = FaceHit {
        foot: v.point(),
        distance: 1e-3,
        face: body.faces()[0].id().clone(),
        uv: [0.0, H],
        feature: FaceFeature::Vertex(v.id().clone()),
    };
    let mut angles: Vec<f64> = incid.incident_at(&hit).unwrap().iter().map(|i| i.angle.to_degrees()).collect();
    angles.sort_by(f64::total_cmp);
    assert!(angles.len() == 2 && angles.iter().all(|a| (a - 180.0).abs() < 1e-7), "{angles:?}");
}

/// Every one of these walls has the right side everywhere around its corner.
fn all_right(walls: impl IntoIterator<Item = Wall>) {
    let mut bad = Vec::new();
    for w in walls {
        let [wrong, open, ..] = count(&w);
        if (wrong, open) != (0, 0) {
            let Wall { degrees, tooth, along_v, trims, halves, lean, scale, cut, open: off } = w;
            bad.push(format!(
                "{wrong} wrong {open} open: {degrees} {tooth} {along_v} {trims:?} {halves} {lean:?} {scale} {cut} {off}"
            ));
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

fn shapes() -> impl Iterator<Item = Wall> {
    let ways = [(false, false), (true, false), (false, true), (true, true)];
    [18.0, 80.0].into_iter().flat_map(move |degrees| {
        ways.into_iter().map(move |(tooth, along_v)| Wall { degrees, tooth, along_v, ..PLAIN })
    })
}

/// The foot is on the vertex of the seam, and the rim is one closed edge: the point is reported as on the edge, but
/// both ends of the wall are there.
#[test]
fn walls_that_lean() {
    for halves in [false, true] {
        for trims in [Trims::Apart, Trims::Same, Trims::None] {
            all_right(shapes().flat_map(move |w| {
                [([4e-3, 0.0], 1.0), ([-7e-3, 5e-3], 1.0), ([0.0; 2], 0.6), ([3e-3, -2e-3], 1.5)]
                    .map(|(lean, scale)| Wall { lean, scale, trims, halves, ..w })
            }));
        }
    }
}

/// Trimming curves that name the right end of the wall, but lie beside the place along the seam.
#[test]
fn trims_beside_their_place() {
    all_right(shapes().flat_map(|w| [5e-7, 2e-6, 2e-5].map(|g| Wall { trims: Trims::Beside(g), ..w })));
}

/// The same wall as two faces: each is at one end of the surface at the seam.
#[test]
fn a_wall_of_two_faces() {
    for trims in [Trims::Apart, Trims::Same, Trims::None] {
        all_right(shapes().flat_map(move |w| {
            [[0.0; 2], [4e-3, 2e-3]].map(|lean| Wall { trims, lean, cut: true, halves: true, ..w })
        }));
    }
}

/// The ends of the wall do not quite meet. Only trimming curves that name each end can say which part of such a
/// surface the face is: with others GEO.CAD.TOPO finds wrong closest points, which is not the matter here.
#[test]
fn ends_a_little_apart() {
    let trims = Trims::Apart;
    for (halves, cut) in [(false, false), (true, false), (true, true)] {
        for w in shapes() {
            let ends = [5e-7, 1e-6, 3e-6, 1e-5].map(|open| {
                let w = Wall { trims, halves, cut, open, ..w };
                let [wrong, silent, ..] = count(&w);
                assert_eq!(wrong, 0, "{trims:?} {halves} {cut} {open}");
                // As far as an edge may lie off its faces, 1e-4 of the diagonal of the vertices.
                let limit = 1e-4 * if halves { H.hypot(0.02) } else { H };
                assert!(silent == 0 || open > limit, "{trims:?} {halves} {cut} {open}: {silent}");
                silent
            });
            assert!(ends[3] > 0, "{trims:?} {halves} {cut}: {ends:?}");
        }
    }
}

/// A corner of (nearly) no angle on the seam is a knife.
#[test]
fn a_knife_on_the_seam() {
    all_right(shapes().flat_map(|w| [0.01, 0.04].map(|degrees| Wall { degrees, ..w })));
}
