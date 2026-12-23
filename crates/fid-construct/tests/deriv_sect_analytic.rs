//! Tests of `KRN.CONS.DERIV.SECT.ANALYTIC` for planes and cylinders. The expected numbers are those
//! the node states, or closed forms of the shapes; every body is cut as drawn and turned to a place
//! where no axis stays along another one.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::excessive_precision)]

use fid_construct::contract::{ConstructError, Measure, UndefinedReason};
use fid_construct::deriv_sect::{
    cut_analytic_face, cut_cad_body, cut_single_analytic_face, FaceSegment, SectionParams, SectionPlane,
};
use fid_geo_cad::{
    derive_pcurves, Body, BodyBuilder, CurveDef, CurveParams, EntityIx, FaceIx, Frame, Sense, SurfaceDef,
    SurfaceParams, DEFAULT_TOL_M,
};
use std::f64::consts::TAU;

type V3 = [f64; 3];

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn norm(a: V3) -> f64 {
    dot(a, a).sqrt()
}
fn unit(a: V3) -> V3 {
    a.map(|x| x / norm(a) + 0.)
}
/// Distance of `p` from the line through `a` along the unit vector `d`.
fn off_line(p: V3, a: V3, d: V3) -> f64 {
    norm(cross(sub(p, a), d))
}

/// A rotation and a shift.
#[derive(Clone, Copy)]
struct Pose(bool);
const POSES: [Pose; 2] = [Pose(false), Pose(true)];
impl Pose {
    fn dir(self, [x, y, z]: V3) -> V3 {
        if !self.0 {
            return [x, y, z];
        }
        let (s, c) = (40. / 41., 9. / 41.);
        let (x, y) = (c * x - s * y, s * x + c * y);
        [x, 0.6 * y - 0.8 * z, 0.8 * y + 0.6 * z]
    }
    fn at(self, p: V3) -> V3 {
        let q = self.dir(p);
        if self.0 {
            [q[0] + 0.31, q[1] - 0.17, q[2] + 0.055]
        } else {
            q
        }
    }
    fn frame(self, origin: V3, axis: V3, ref_dir: V3) -> Frame {
        Frame { origin: self.at(origin), axis: unit(self.dir(axis)), ref_dir: unit(self.dir(ref_dir)) }
    }
    fn plane(self, origin: V3, normal: V3) -> SectionPlane {
        SectionPlane::new(self.at(origin), self.dir(normal), None).unwrap()
    }
}
fn params(chord: f64, graze: f64, depth: u32) -> SectionParams {
    SectionParams::new(chord, graze, 1e-6, depth, 1.).unwrap()
}
fn standard() -> SectionParams {
    params(1e-6, 1e-3, 30)
}

fn face(b: &Body, name: &str) -> FaceIx {
    let id = b.faces().iter().find(|f| format!("{:?}", f.id()).contains(&format!("\"{name}\""))).unwrap().id();
    let Some(EntityIx::Face(ix)) = b.lookup(id) else { panic!() };
    ix
}
fn cut(b: &Body, name: &str, plane: &SectionPlane, p: &SectionParams) -> Result<Vec<FaceSegment>, ConstructError> {
    cut_analytic_face(b, &derive_pcurves(b, DEFAULT_TOL_M).unwrap(), face(b, name), plane, p)
}

/// Polygons with straight edges, corners counter-clockwise from outside; the last ring, if any, is a
/// round hole (centre, radius) in the first face.
fn polygons(pose: Pose, corners: &[V3], faces: &[Vec<usize>], hole: Option<(V3, f64)>) -> Body {
    let mut b = BodyBuilder::new([0x51; 16]);
    corners.iter().for_each(|c| {
        b.add_vertex(pose.at(*c), None);
    });
    let mut edges = std::collections::BTreeMap::new();
    let (mut made, mut coedges) = (Vec::new(), 0);
    for (k, ring) in faces.iter().enumerate() {
        let [p, q, r] = [corners[ring[0]], corners[ring[1]], corners[ring[2]]];
        let (x, axis) = (unit(sub(q, p)), unit(cross(sub(q, p), sub(r, q))));
        let mut list = Vec::new();
        for (i, &from) in ring.iter().enumerate() {
            let to = ring[(i + 1) % ring.len()];
            let (lo, hi) = (from.min(to), from.max(to));
            let next = edges.len();
            let edge = *edges.entry((lo, hi)).or_insert_with(|| {
                let d = sub(corners[hi], corners[lo]);
                let frame = pose.frame(corners[lo], axis, unit(d));
                let line = CurveDef::analytic(CurveParams::Line { frame }).unwrap();
                b.add_edge(Some(line), lo, hi, [0., norm(d)], None);
                next
            });
            b.add_coedge(edge, if from == lo { Sense::Same } else { Sense::Reversed }, None, None);
            list.push(coedges);
            coedges += 1;
        }
        let mut loops = vec![b.add_loop(list, true, None)];
        if let (0, Some((c, radius))) = (k, hole) {
            let frame = pose.frame(c, axis, x);
            let v = b.add_vertex(pose.at([c[0] + radius * x[0], c[1] + radius * x[1], c[2] + radius * x[2]]), None);
            let circle = CurveDef::analytic(CurveParams::Circle { frame, radius }).unwrap();
            let e = b.add_edge(Some(circle), v, v, [0., TAU], Some("hole"));
            edges.insert((usize::MAX, 0), e);
            let c = b.add_coedge(e, Sense::Reversed, None, None);
            coedges += 1;
            loops.push(b.add_loop(vec![c], false, None));
        }
        let plane = SurfaceParams::Plane { frame: pose.frame(p, axis, x) };
        made.push(b.add_face(SurfaceDef::analytic(plane).unwrap(), Sense::Same, loops, Some(&format!("f{k}"))));
    }
    b.add_shell(made, faces.len() > 3);
    b.build().unwrap()
}
/// A square of side `size` around `p` in the plane with normal `n`.
fn square(pose: Pose, p: V3, n: V3, size: f64, hole: Option<f64>) -> Body {
    let n = unit(n);
    let x = unit(cross(n, if n[0].abs() < 0.5 { [1., 0., 0.] } else { [0., 1., 0.] }));
    let y = cross(n, x);
    let s = 0.5 * size;
    let at = |u: f64, v: f64| std::array::from_fn(|k| p[k] + u * x[k] + v * y[k]);
    polygons(pose, &[at(-s, -s), at(s, -s), at(s, s), at(-s, s)], &[vec![0, 1, 2, 3]], hole.map(|r| (p, r)))
}
fn cube(pose: Pose, side: f64) -> Body {
    let corners: Vec<V3> = (0..8).map(|i| [i & 1, (i >> 1) & 1, i >> 2].map(|b| side * f64::from(b))).collect();
    let faces = [[1, 3, 7, 5], [0, 4, 6, 2], [2, 6, 7, 3], [0, 1, 5, 4], [4, 5, 7, 6], [0, 2, 3, 1]];
    polygons(pose, &corners, &faces.map(|f| f.to_vec()), None)
}
/// A capped cylinder about z from `lo` to `hi`, whose seam is at the azimuth 0 of `ref_dir`.
fn cylinder(pose: Pose, radius: f64, [lo, hi]: [f64; 2]) -> Body {
    let (axis, x) = ([0., 0., 1.], unit([0.8, 0.6, 0.]));
    let mut b = BodyBuilder::new([0x52; 16]);
    let v = [lo, hi].map(|z| b.add_vertex(pose.at([radius * x[0], radius * x[1], z]), None));
    let rings = [(lo, "low"), (hi, "high")].map(|(z, name)| {
        let frame = pose.frame([0., 0., z], axis, x);
        CurveDef::analytic(CurveParams::Circle { frame, radius }).map(|c| (c, name)).unwrap()
    });
    let e: Vec<usize> =
        rings.into_iter().zip(v).map(|((c, name), v)| b.add_edge(Some(c), v, v, [0., TAU], Some(name))).collect();
    let frame = pose.frame([radius * x[0], radius * x[1], lo], x, axis);
    let seam = CurveDef::analytic(CurveParams::Line { frame }).unwrap();
    let seam = b.add_edge(Some(seam), v[0], v[1], [0., hi - lo], Some("seam"));
    let side = [(e[0], Sense::Same), (seam, Sense::Same), (e[1], Sense::Reversed), (seam, Sense::Reversed)]
        .map(|(e, s)| b.add_coedge(e, s, None, None));
    let side = b.add_loop(side.to_vec(), true, None);
    let caps = [(e[0], Sense::Reversed), (e[1], Sense::Same)].map(|(e, s)| b.add_coedge(e, s, None, None));
    let caps = caps.map(|c| b.add_loop(vec![c], true, None));
    let round = SurfaceParams::Cylinder { frame: pose.frame([0.; 3], axis, x), radius };
    let mut faces = vec![b.add_face(SurfaceDef::analytic(round).unwrap(), Sense::Same, vec![side], Some("side"))];
    for (l, (z, up, name)) in caps.into_iter().zip([(lo, -1., "bottom"), (hi, 1., "top")]) {
        let flat = SurfaceParams::Plane { frame: pose.frame([0., 0., z], [0., 0., up], x) };
        faces.push(b.add_face(SurfaceDef::analytic(flat).unwrap(), Sense::Same, vec![l], Some(name)));
    }
    b.add_shell(faces, true);
    b.build().unwrap()
}

#[test]
fn two_planes_meet_in_the_stated_line() {
    let (ps, ns) = ([0.01, -0.02, 0.03], [1., 2., 3.]);
    let (pc, nc) = ([0.05, 0.04, -0.01], [-2., 1., 2.]);
    let through = [4.0666666666666667e-2, 3.4666666666666667e-2, -1.6666666666666667e-2];
    let dir = [1.0540925533894598e-1, -8.4327404271156782e-1, 5.2704627669472989e-1];
    for pose in POSES {
        let cutting = pose.plane(pc, nc);
        let pieces = cut(&square(pose, ps, ns, 1., None), "f0", &cutting, &standard()).unwrap();
        assert_eq!((pieces.len(), pieces[0].xyz.len(), pieces[0].closed), (1, 2, false));
        for (p, q) in pieces[0].xyz.iter().zip(&pieces[0].uv) {
            assert!(off_line(*p, pose.at(through), pose.dir(dir)) < 1e-11);
            assert!(cutting.distance(*p).unwrap().abs() < 1e-15);
            assert!(norm(sub(cutting.unproject_from_2d(*q).unwrap(), *p)) < 1e-15);
        }
        assert!(norm(sub(pieces[0].xyz[0], pieces[0].xyz[1])) > 1.);
    }
}

#[test]
fn a_ten_metre_face_at_a_ten_thousandth_of_a_radian() {
    for pose in POSES {
        let tilted = |angle: f64| pose.plane([1., 0., 0.], [angle.sin(), 0., angle.cos()]);
        let plate = square(pose, [0.; 3], [0., 0., 1.], 10., None);
        let pieces = cut(&plate, "f0", &tilted(1.0001e-4), &params(1e-6, 1e-4, 30)).unwrap();
        for p in &pieces[0].xyz {
            assert!(tilted(1.0001e-4).distance(*p).unwrap().abs() < 1e-9);
            // On the line x = 1 m of the face.
            assert!(dot(sub(*p, pose.at([1., 0., 0.])), pose.dir([0., 0., 1.])).abs() < 1e-9);
            assert!(dot(sub(*p, pose.at([1., 0., 0.])), pose.dir([1., 0., 0.])).abs() < 1e-9);
        }
        // Flatter than asked for, and in the plane itself.
        for plane in [tilted(1e-5), pose.plane([0.; 3], [0., 0., 1.])] {
            let Err(ConstructError::IllConditioned(c)) = cut(&plate, "f0", &plane, &standard()) else { panic!() };
            assert_eq!(c.measure(), Measure::Angle);
        }
        let beside = cut(&plate, "f0", &pose.plane([0., 0., 1e-3], [0., 0., 1.]), &standard()).unwrap();
        assert!(beside.is_empty());
    }
}

/// Points of the ellipse with semi-axes `a`, `b` between two of its points, at most `limit` from their
/// chord. The points are in coordinates along the axes.
fn chord_holds(p: [f64; 2], q: [f64; 2], a: f64, b: f64, limit: f64) {
    let angle = |p: [f64; 2]| (p[1] / b).atan2(p[0] / a);
    let (s, mut e) = (angle(p), angle(q));
    if (e - s).abs() > TAU / 2. {
        e += if e < s { TAU } else { -TAU };
    }
    let d = [q[0] - p[0], q[1] - p[1]];
    let l = d[0].hypot(d[1]);
    for k in 1..10 {
        let t = s + (e - s) * f64::from(k) / 10.;
        let r = [a * t.cos() - p[0], b * t.sin() - p[1]];
        assert!((r[0] * d[1] - r[1] * d[0]).abs() / l <= limit * (1. + 1e-3), "{p:?} {q:?}");
    }
}

#[test]
fn a_cylinder_gives_circles_and_ellipses() {
    let b = 0.02;
    let cases = [(0f64, 0.02), (30., 2.309401076758503e-2), (60., 0.04), (89.9, 1.1459161720382705e1)];
    for pose in POSES {
        let body = cylinder(pose, b, [-12., 12.]);
        for (degrees, a) in cases {
            let (s, c) = degrees.to_radians().sin_cos();
            let centre = [0., 0., 0.05];
            let cutting = pose.plane(centre, [s, 0., c]);
            let pieces = cut(&body, "side", &cutting, &standard()).unwrap();
            assert_eq!(pieces.len(), 1);
            let piece = &pieces[0];
            assert!(piece.closed && piece.start.is_none() && piece.end.is_none());
            // The long axis runs along (c, 0, -s), the short one along y.
            let (long, short) = (pose.dir([c, 0., -s]), pose.dir([0., 1., 0.]));
            let flat: Vec<[f64; 2]> = piece
                .xyz
                .iter()
                .map(|p| {
                    assert!(cutting.distance(*p).unwrap().abs() < 1e-9);
                    assert!((off_line(*p, pose.at([0.; 3]), pose.dir([0., 0., 1.])) - b).abs() < 1e-9);
                    let d = sub(*p, pose.at(centre));
                    let q = [dot(d, long), dot(d, short)];
                    // On the ellipse, to first order in the distance from it.
                    let g = [q[0] / (a * a), q[1] / (b * b)];
                    let out = (q[0] / a).powi(2) + (q[1] / b).powi(2) - 1.;
                    let off = out / (2. * g[0].hypot(g[1]));
                    assert!(off.abs() < if degrees < 89. { 1e-11 } else { 1e-9 }, "{degrees}: {off}");
                    q
                })
                .collect();
            for i in 0..flat.len() {
                chord_holds(flat[i], flat[(i + 1) % flat.len()], a, b, 1e-6);
            }
        }
    }
}

#[test]
fn a_plane_along_the_axis_gives_two_lines_that_the_caps_continue() {
    for pose in POSES {
        let body = cylinder(pose, 0.02, [0., 0.1]);
        let cutting = pose.plane([0.012, 0., 0.05], [1., 0., 0.]);
        let mut pieces = cut(&body, "side", &cutting, &standard()).unwrap();
        assert_eq!(pieces.len(), 2);
        for (piece, y) in pieces.iter().zip([0.016, -0.016]) {
            assert_eq!(piece.xyz.len(), 2);
            for p in &piece.xyz {
                assert!(off_line(*p, pose.at([0.012, y, 0.]), pose.dir([0., 0., 1.])) < 1e-11);
            }
            assert!((norm(sub(piece.xyz[0], piece.xyz[1])) - 0.1).abs() < 1e-12);
        }
        for name in ["bottom", "top"] {
            pieces.extend(cut(&body, name, &cutting, &standard()).unwrap());
        }
        assert_eq!(pieces.len(), 4);
        meet(&pieces);
        // A plane beside the cylinder, and one that touches it.
        let far = pose.plane([0.022, 0., 0.05], [1., 0., 0.]);
        let pcurves = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
        let missed = cut_single_analytic_face(&body, &pcurves, face(&body, "side"), &far, &standard());
        let Err(ConstructError::Undefined { reason }) = missed else { panic!() };
        assert_eq!(reason, UndefinedReason::PlaneMissesSurface);
        let near = pose.plane([0.02 * (1. - 1e-9), 0., 0.05], [1., 0., 0.]);
        let Err(ConstructError::IllConditioned(c)) = cut(&body, "side", &near, &standard()) else { panic!() };
        assert_eq!(c.measure(), Measure::Angle);
        // Two halvings are not enough for the chord tolerance.
        let round = pose.plane([0., 0., 0.05], [0., 0.1, 1.]);
        let Err(ConstructError::IllConditioned(c)) = cut(&body, "side", &round, &params(1e-6, 1e-3, 2)) else {
            panic!()
        };
        assert_eq!(c.measure(), Measure::Ratio);
    }
}

/// Every open end is the end of exactly two pieces: the same edge, parameter and bits.
fn meet(pieces: &[FaceSegment]) {
    let mut ends: Vec<(u32, u64, [u64; 3])> = Vec::new();
    for s in pieces.iter().filter(|s| !s.closed) {
        for (e, p) in [(s.start, s.xyz[0]), (s.end, *s.xyz.last().unwrap())] {
            let e = e.unwrap();
            assert_eq!(e.xyz, p);
            ends.push((e.edge.unwrap(), e.edge_t.unwrap().to_bits(), p.map(f64::to_bits)));
        }
    }
    ends.sort();
    assert!(!ends.is_empty() && ends.len() % 2 == 0);
    for pair in ends.chunks(2) {
        assert_eq!(pair[0], pair[1]);
    }
    assert!(ends.windows(3).all(|w| w[0] != w[2]));
}
fn all(b: &Body, plane: &SectionPlane) -> Vec<FaceSegment> {
    let pcurves = derive_pcurves(b, DEFAULT_TOL_M).unwrap();
    let faces = b.faces().iter().map(|f| match b.lookup(f.id()) {
        Some(EntityIx::Face(ix)) => ix,
        _ => panic!(),
    });
    faces.flat_map(|f| cut_analytic_face(b, &pcurves, f, plane, &standard()).unwrap()).collect()
}

#[test]
fn the_pieces_of_a_whole_body_close() {
    for pose in POSES {
        // The hexagon of a cube, and an ellipse cut off by one cap and by both.
        let hexagon = all(&cube(pose, 0.1), &pose.plane([0.05; 3], [1., 2., 2.]));
        assert_eq!(hexagon.len(), 6);
        meet(&hexagon);
        let area: V3 = hexagon.iter().fold([0.; 3], |sum, s| {
            // Every piece oriented about the centre.
            let (a, b) = (sub(s.xyz[0], pose.at([0.05; 3])), sub(s.xyz[1], pose.at([0.05; 3])));
            let c = cross(a, b);
            let sign = dot(c, pose.dir([1., 2., 2.])).signum();
            std::array::from_fn(|k| sum[k] + 0.5 * sign * c[k])
        });
        assert!((norm(area) - 1.3125e-2).abs() < 1e-14);
        let body = cylinder(pose, 0.02, [0., 0.1]);
        for (at, normal, pieces) in [([0., 0., 0.09], [1., 0.3, 1.], 2), ([0., 0., 0.05], [1., 0.1, 0.1], 4)] {
            let cut = all(&body, &pose.plane(at, normal));
            assert_eq!(cut.len(), pieces);
            meet(&cut);
        }
    }
}

#[test]
fn a_hole_splits_the_line_and_a_seam_does_not_split_the_circle() {
    for pose in POSES {
        let plate = square(pose, [0.; 3], [0., 0., 1.], 0.1, Some(0.02));
        let pieces = cut(&plate, "f0", &pose.plane([0., 0.012, 0.], [0., 1., 0.]), &standard()).unwrap();
        assert_eq!(pieces.len(), 2);
        let mut hole = 0;
        for s in &pieces {
            assert!((norm(sub(s.xyz[0], s.xyz[1])) - 0.034).abs() < 1e-12);
            for e in [s.start.unwrap(), s.end.unwrap()] {
                if (norm(sub(e.xyz, pose.at([0.; 3]))) - 0.02).abs() < 1e-12 {
                    // The angle on the hole is that of (0.016, 0.012), up to where its circle starts.
                    let edge = plate.edges().iter().position(|x| format!("{:?}", x.id()).contains("hole")).unwrap();
                    assert_eq!(e.edge, Some(edge as u32));
                    assert!((0. ..=TAU).contains(&e.edge_t.unwrap()));
                    hole += 1;
                }
            }
        }
        assert_eq!(hole, 2);
        let level = pose.plane([0., 0., 0.03], [0., 0., 1.]);
        let ring = cut(&cylinder(pose, 0.02, [0., 0.1]), "side", &level, &standard()).unwrap();
        assert!(ring.len() == 1 && ring[0].closed);
        // A plane that only touches the hole leaves the line whole.
        let touch = cut(&plate, "f0", &pose.plane([0., 0.02, 0.], [0., 1., 0.]), &standard()).unwrap();
        assert_eq!(touch.len(), 1);
    }
}

/// A plane through edges and corners of a cube: the diagonal runs from corner to corner, and the edges
/// that lie in the plane belong to both of their faces.
#[test]
fn planes_through_edges_and_corners() {
    for pose in POSES {
        let body = cube(pose, 0.1);
        let pieces = all(&body, &pose.plane([0.; 3], [1., -1., 0.]));
        let mut lengths: Vec<f64> = pieces.iter().map(|s| norm(sub(s.xyz[0], s.xyz[1]))).collect();
        lengths.sort_by(f64::total_cmp);
        // Two upright edges, each from two faces, and two diagonals.
        assert_eq!(lengths.len(), 6);
        assert!(lengths[..4].iter().all(|l| (l - 0.1).abs() < 1e-12));
        assert!(lengths[4..].iter().all(|l| (l - 0.02f64.sqrt()).abs() < 1e-12));
    }
}

/// Whole bodies: one closed curve with the area of the shape, however the plane meets edges and corners.
#[test]
fn a_body_gives_closed_curves() {
    let area = |uv: &[[f64; 2]]| {
        let n = uv.len();
        0.5 * (0..n).map(|i| uv[i][0] * uv[(i + 1) % n][1] - uv[(i + 1) % n][0] * uv[i][1]).sum::<f64>()
    };
    for pose in POSES {
        let cube = cube(pose, 0.1);
        let round = cylinder(pose, 0.02, [0., 0.1]);
        let level = cut_cad_body(&round, None, &pose.plane([0., 0., 0.03], [0., 0., 1.]), &standard()).unwrap();
        // Chords of a circle within a micrometre: slightly less than its area.
        let circle = TAU / 2. * 0.0004;
        assert!(area(&level.branches[0].uv) < circle && area(&level.branches[0].uv) > circle * (1. - 2e-4));
        // Through four edges, through two edges of the cube, and through three of its corners.
        let cases: [(&Body, V3, V3, usize, f64); 5] = [
            (&cube, [0.05; 3], [1., 2., 2.], 6, 1.3125e-2),
            (&cube, [0.05; 3], [0., 0., 1.], 4, 0.01),
            (&cube, [0.; 3], [1., -1., 0.], 4, 0.01 * 2f64.sqrt()),
            (&cube, [0.1, 0., 0.], [1., 1., 1.], 3, 0.005 * 3f64.sqrt()),
            (&round, [0.012, 0., 0.], [1., 0., 0.], 4, 0.0032),
        ];
        for (body, at, normal, corners, want) in cases {
            let cut = cut_cad_body(body, None, &pose.plane(at, normal), &standard()).unwrap();
            assert_eq!(cut.branches.len(), 1, "{normal:?}");
            let b = &cut.branches[0];
            assert!(b.closed && b.uv.len() == corners && b.source_ids.len() == corners, "{normal:?} {}", b.uv.len());
            assert!((area(&b.uv) - want).abs() < 1e-13, "{normal:?} {}", area(&b.uv));
        }
        // Two boxes of one body would give two; one face alone gives an open curve.
        let one = cut_cad_body(&cube, Some(&[face(&cube, "f0")]), &pose.plane([0.05; 3], [0., 0., 1.]), &standard());
        assert!(matches!(&one.unwrap().branches[..], [b] if !b.closed && b.uv.len() == 2));
        let missed = cut_cad_body(&cube, None, &pose.plane([0., 0., 0.2], [0., 0., 1.]), &standard()).unwrap_err();
        assert!(matches!(missed, ConstructError::Undefined { reason: UndefinedReason::PlaneMissesSurface }));
        // A face in the plane has no curve of its own.
        assert!(matches!(
            cut_cad_body(&cube, None, &pose.plane([0.; 3], [0., 0., 1.]), &standard()),
            Err(ConstructError::IllConditioned(_))
        ));
    }
}
