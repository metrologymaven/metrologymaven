//! GEO.DIST.FACE.INCID: a wall drawn as one closed spline, like the section of a wing, has a corner where its two
//! ends meet, on its own seam. The two uses of the seam have the normals of the two ends.
//!
//! The expected side is that of the section, taken from the spline itself as a polygon of 6,000 points.
#![allow(clippy::unwrap_used, clippy::panic)]

use fid_geo_cad::{
    Body, BodyBuilder, Curve2, CurveDef, CurveParams, FaceIx, Frame, Sense, SurfaceDef, SurfaceParams, Vertex,
};
use fid_geo_dist::{FaceFeature, FaceHit, FaceSetTarget, ProjectionOptions, SignStatus};
use fid_geo_nurbs::{Curve, NurbsCurve, NurbsCurveParts, NurbsSurface, NurbsSurfaceParts, Surface};
use fid_geo_types::FrameRef;

type V2 = [f64; 2];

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
}

impl Wall {
    /// The control points of the section, counter-clockwise from its corner at the seam. Metres.
    fn poles(&self) -> Vec<V2> {
        let a = self.degrees.to_radians() / 2.0;
        let (tip, s, x) = if self.tooth { ([20.0, 0.0], -1.0, 10.0) } else { ([8.0, 0.0], 1.0, 18.0) };
        let up = [tip, [tip[0] + s * 8.0 * a.cos(), 8.0 * a.sin()], [x, 16.0], [-10.0, 16.0], [-20.0, 0.0]];
        let down = up.iter().rev().skip(1).map(|p| [p[0], -p[1]]);
        up.into_iter().chain(down).map(|p| [p[0] * 1e-3, p[1] * 1e-3]).collect()
    }

    fn knots(&self) -> Vec<f64> {
        [[0.0; 3].as_slice(), &[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0], &[6.0; 3]].concat()
    }

    fn rim(&self, z: f64) -> NurbsCurve {
        let ctrl = self.poles().iter().map(|p| [p[0], p[1], z]).collect();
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
                ctrl: [0.0, H].iter().flat_map(|&z| poles.iter().map(move |p| [p[0], p[1], z])).collect(),
                weights: None,
                periodic_u: false,
                periodic_v: true,
            }
        } else {
            NurbsSurfaceParts {
                degree_u: 3,
                degree_v: 1,
                knots_u: self.knots(),
                knots_v: flat,
                n_u: 9,
                n_v: 2,
                ctrl: poles.iter().flat_map(|p| [0.0, H].map(|z| [p[0], p[1], z])).collect(),
                weights: None,
                periodic_u: true,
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
            b.add_vertex([tip[0], tip[1], z], None);
        }
        if self.halves {
            for z in [0.0, H] {
                b.add_vertex([half[0], half[1], z], None);
            }
        }
        let (x, up) = ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        let frame = Frame { origin: [tip[0], tip[1], 0.0], axis: x, ref_dir: up };
        let seam = b.add_edge(Some(CurveDef::analytic(CurveParams::Line { frame }).unwrap()), 0, 1, [0.0, H], None);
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
        let mut wall: Vec<usize> =
            rims[0].iter().map(|&e| b.add_coedge(e, Sense::Same, line([0.0, 0.0], [1.0, 0.0]), None)).collect();
        wall.push(b.add_coedge(seam, Sense::Same, line([end, 0.0], [0.0, 1.0]), None));
        wall.extend(rims[1].iter().rev().map(|&e| b.add_coedge(e, Sense::Reversed, line([0.0, H], [1.0, 0.0]), None)));
        wall.push(b.add_coedge(seam, Sense::Reversed, line([0.0, 0.0], [0.0, 1.0]), None));
        let lp = b.add_loop(wall, true, None);
        // The normal of the surface leads out of the material when the section runs along u.
        let sense = if along_v { Sense::Reversed } else { Sense::Same };
        let mut faces = vec![b.add_face(SurfaceDef::nurbs(self.surface()).unwrap(), sense, vec![lp], None)];
        for (level, z) in [(0, -1.0), (1, 1.0)] {
            let top = level == 1;
            let mut own: Vec<usize> = rims[level].clone();
            if !top {
                own.reverse();
            }
            let s = if top { Sense::Same } else { Sense::Reversed };
            let cs = own.into_iter().map(|e| b.add_coedge(e, s, None, None)).collect();
            let frame = Frame { origin: [0.0, 0.0, level as f64 * H], axis: [0.0, 0.0, z], ref_dir: x };
            let lp = b.add_loop(cs, true, None);
            let plane = SurfaceDef::analytic(SurfaceParams::Plane { frame }).unwrap();
            faces.push(b.add_face(plane, Sense::Same, vec![lp], None));
        }
        b.add_shell(faces, true);
        b.build().unwrap()
    }

    fn outline(&self) -> Vec<V2> {
        let rim = self.rim(0.0);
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
    body.vertices().iter().find(|v| v.point() == [tip[0], tip[1], H]).unwrap().clone()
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
    let faces: Vec<FaceIx> = (0..3).map(face).collect();
    let set = FaceSetTarget::new(&body, FrameRef::from_bytes([1; 16]), &faces).unwrap();
    let tip = w.poles()[0];
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut n = [0; 4];
    for _ in 0..120 {
        let (d, a) = (8e-3 * rng.next() * [0.01, 0.1, 1.0, 1.0][(rng.next() * 4.0) as usize], 7.0 * rng.next());
        let p = [tip[0] + d * a.cos(), tip[1] + d * a.sin(), H * (1.4 * rng.next() - 0.2)];
        let (_, hit) = set.closest(p, &ProjectionOptions::default()).unwrap().unwrap();
        if hit.distance < 1e-8 {
            continue;
        }
        let inside = within(&outline, [p[0], p[1]]) && (0.0..=H).contains(&p[2]);
        match set.incidence().signed(p, &hit).unwrap().status {
            SignStatus::Inside => n[0] += usize::from(!inside),
            SignStatus::Outside => n[0] += usize::from(inside),
            s => {
                assert!(matches!(s, SignStatus::Undecidable | SignStatus::Undefined(_)), "{s:?}");
                n[1] += 1;
            }
        }
        if (hit.foot[0] - tip[0]).hypot(hit.foot[1] - tip[1]) < 1e-9 {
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
                    let w = Wall { degrees, tooth, along_v, trims, halves };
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
            let w = Wall { degrees: 30.0, tooth: true, along_v, trims, halves: true };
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
    let w = Wall { degrees: 180.0, tooth: true, along_v: false, trims: Trims::Same, halves: true };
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

/// A corner of (nearly) no angle on the seam is a knife, or a slit: the wall turns away from it soon.
#[test]
fn a_knife_on_the_seam() {
    for tooth in [true, false] {
        for degrees in [0.01, 0.04] {
            for along_v in [false, true] {
                for halves in [false, true] {
                    let w = Wall { degrees, tooth, along_v, trims: Trims::Same, halves };
                    let [wrong, open, ..] = count(&w);
                    assert_eq!((wrong, open), (0, 0), "{tooth} {degrees} {along_v} {halves}");
                }
            }
        }
    }
}
