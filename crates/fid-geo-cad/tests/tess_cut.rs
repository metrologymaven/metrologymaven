//! GEO.CAD.TESS.FACE on faces that no polygon of the chart bounds: they are cut open, and the
//! mesh is joined again along the cuts. Balls cut beside a pole are meshed about another axis.
//! Every solid must come out closed, with its volume.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/solids.rs"]
mod solids;
#[path = "common/torus.rs"]
mod torus;

use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::{FRAC_PI_2, FRAC_PI_3, FRAC_PI_6, PI, TAU};

use fid_geo_cad::{
    derive_pcurves, mesh_face, tessellate_edges, Body, BodyBuilder, CurveDef, CurveParams, EdgeTessParams,
    FaceFailReason, FaceIx, FaceMeshParams, FaceNote, Frame, Sense, SurfaceDef, SurfaceParams, VertexRef,
    DEFAULT_TOL_M,
};
use fid_geo_nurbs::{NurbsSurface, NurbsSurfaceParts, Surface};
use solids::{add, cross, diff, dot, len, metres, sc, turns, Place, Rng, Shape, IDENTITY, P3, SKEW};
use torus::{band_face, torus_face, Band, Rect};

/// Chordal tolerance of the solids, metres.
const T: f64 = 1e-4;
/// Chordal tolerance of the torus faces, metres.
const COARSE: f64 = 1e-4;

/// How often the triangles use each directed edge.
fn edges_of(tris: &[[usize; 3]]) -> BTreeMap<(usize, usize), usize> {
    let mut n = BTreeMap::new();
    for t in tris {
        for k in 0..3 {
            *n.entry((t[k], t[(k + 1) % 3])).or_default() += 1;
        }
    }
    n
}

/// The joined mesh of a body, metres.
#[derive(Default)]
struct Joined {
    points: Vec<P3>,
    tris: Vec<[usize; 3]>,
    cuts: usize,
    /// The largest [`fid_geo_cad::FaceMesh::deviation_m`], and the faces that got closer seeds.
    deviation: f64,
    closer: usize,
}

impl Joined {
    fn of(body: &Body, t: f64) -> Result<Joined, FaceFailReason> {
        let pc = derive_pcurves(body, DEFAULT_TOL_M).unwrap();
        let edges = tessellate_edges(body, &pc, &EdgeTessParams::new(t, 0.2).unwrap()).unwrap();
        let mut out = Joined { points: edges.points.clone(), ..Joined::default() };
        for f in body.loops().iter().map(|l| l.face()).collect::<BTreeSet<FaceIx>>() {
            let m = mesh_face(body, &pc, &edges, f, &FaceMeshParams::new(t).unwrap()).map_err(|e| e.reason)?;
            let mut at: Vec<usize> = Vec::new();
            for v in m.verts() {
                match *v {
                    VertexRef::Boundary { index, .. } => at.push(index as usize),
                    VertexRef::Interior { xyz, .. } => {
                        at.push(out.points.len());
                        out.points.push(xyz);
                    }
                }
            }
            for &[a, b] in m.twins() {
                let (a, b) = (at[a as usize], b as usize);
                assert_eq!(out.points[a], out.points[at[b]], "twins are one point");
                at[b] = a;
            }
            out.cuts +=
                m.notes().iter().map(|n| if let FaceNote::CutOpen { cuts } = n { *cuts } else { 0 }).sum::<usize>();
            out.deviation = out.deviation.max(m.deviation_m());
            out.closer += m.notes().iter().filter(|n| matches!(n, FaceNote::SeedsCloser { .. })).count();
            let first = out.tris.len();
            out.tris.extend(m.tris().iter().map(|t| t.map(|v| at[v as usize])));
            let once = edges_of(&out.tris[first..]).values().all(|&c| c == 1);
            assert!(once, "a face uses an edge twice in one direction");
        }
        Ok(out)
    }

    /// Directed edges with fewer opposites than uses. (Two faces that meet in a plane curve may each
    /// have a triangle on the same three samples of it, so an edge can occur more than once.)
    fn open_edges(&self) -> BTreeSet<(usize, usize)> {
        let n = edges_of(&self.tris);
        n.iter().filter(|((a, b), c)| n.get(&(*b, *a)).is_none_or(|d| d < c)).map(|(e, _)| *e).collect()
    }

    fn area(&self) -> f64 {
        self.tris.iter().map(|t| 0.5 * len(self.normal(t))).sum()
    }

    fn normal(&self, t: &[usize; 3]) -> P3 {
        let [a, b, c] = t.map(|i| self.points[i]);
        cross(diff(b, a), diff(c, a))
    }

    fn volume(&self) -> f64 {
        let o = self.points[0];
        self.tris.iter().map(|t| dot(self.normal(t), diff(self.points[t[0]], o)) / 6.0).sum()
    }
}

/// The largest `off` (metres) at 28 points of every triangle.
fn farthest(m: &Joined, off: impl Fn(P3) -> f64) -> f64 {
    let mut worst = 0.0f64;
    for t in &m.tris {
        let [a, b, c] = t.map(|i| m.points[i]);
        for i in 0..=6 {
            for j in 0..=6 - i {
                let (u, v) = (f64::from(i) / 6.0, f64::from(j) / 6.0);
                worst = worst.max(off(add(a, add(sc(diff(b, a), u), sc(diff(c, a), v)))).abs());
            }
        }
    }
    worst
}

/// The round face of a pointed cone, radius `r` at z = 0 and apex at `h`, as an open body: with a
/// window (azimuths, and parts of the height), or with a seam that has a vertex at a part of it.
fn cone_face(at: Place, r: f64, h: f64, window: Option<[[f64; 2]; 2]>, joint: Option<f64>) -> Body {
    let frame = |z: f64| Frame {
        origin: at_m(&at, [0.0, 0.0, z]),
        axis: at.dir([0.0, 0.0, -1.0]),
        ref_dir: at.dir([1.0, 0.0, 0.0]),
    };
    let point = |u: f64, w: f64| at_m(&at, [r * (1.0 - w) * u.cos(), -r * (1.0 - w) * u.sin(), h * w]);
    let mut b = BodyBuilder::new(*b"cone-with-window");
    let arc = |w: f64| {
        CurveDef::analytic(CurveParams::Circle { frame: frame(h * w), radius: r * (1.0 - w) / 1000.0 }).unwrap()
    };
    // Up a ruling, by its length.
    let ruling = |u: f64, w: [f64; 2]| {
        let (from, to) = (point(u, w[0]), point(u, w[1]));
        let l = len(diff(to, from));
        let across = at.dir([u.sin(), u.cos(), 0.0]);
        let frame = Frame { origin: from, axis: across, ref_dir: sc(diff(to, from), 1.0 / l) };
        (CurveDef::analytic(CurveParams::Line { frame }).unwrap(), [0.0, l])
    };
    let foot = b.add_vertex(point(0.0, 0.0), None);
    let rim = b.add_edge(Some(arc(0.0)), foot, foot, [0.0, TAU], None);
    let mut walks = vec![vec![(rim, Sense::Reversed)]];
    if let Some(joint) = joint {
        let (mid, top) = (b.add_vertex(point(0.0, joint), None), b.add_vertex(point(0.0, 1.0), None));
        let mut up = |from, to, w| {
            let (c, range) = ruling(0.0, w);
            b.add_edge(Some(c), from, to, range, None)
        };
        let (low, high) = (up(foot, mid, [0.0, joint]), up(mid, top, [joint, 1.0]));
        walks[0].extend([(low, Sense::Same), (high, Sense::Same), (high, Sense::Reversed), (low, Sense::Reversed)]);
    }
    if let Some([u, w]) = window {
        let vs = [(u[0], w[0]), (u[1], w[0]), (u[1], w[1]), (u[0], w[1])].map(|(u, w)| b.add_vertex(point(u, w), None));
        let low = b.add_edge(Some(arc(w[0])), vs[0], vs[1], u, None);
        let high = b.add_edge(Some(arc(w[1])), vs[3], vs[2], u, None);
        let [left, right] = [(u[0], vs[0], vs[3]), (u[1], vs[1], vs[2])].map(|(u, from, to)| {
            let (c, range) = ruling(u, w);
            b.add_edge(Some(c), from, to, range, None)
        });
        // Up the cone is towards smaller v: the material is on the left, round the window.
        walks.push(vec![(low, Sense::Same), (right, Sense::Same), (high, Sense::Reversed), (left, Sense::Reversed)]);
    }
    let loops = walks.iter().enumerate().map(|(k, walk)| {
        let cs = walk.iter().map(|&(e, s)| b.add_coedge(e, s, None, None)).collect();
        b.add_loop(cs, k == 0, None)
    });
    let loops = loops.collect();
    let surface = SurfaceParams::Cone { frame: frame(0.0), radius: r / 1000.0, half_angle: (r / h).atan() };
    let f = b.add_face(SurfaceDef::analytic(surface).unwrap(), Sense::Same, loops, None);
    b.add_shell(vec![f], false);
    b.build().unwrap()
}

fn at_m(at: &Place, p: P3) -> P3 {
    metres(at.point(p))
}

/// No triangle may run through the inside of a cone: the face is meshed close to its surface or
/// refused.
#[test]
fn cones_with_windows_and_joints() {
    let (r, h) = (5.0, 13.0);
    let windows = [[[1.0, 1.6], [0.3, 0.6]], [[-0.7, 0.9], [0.5, 0.95]], [[2.0, 5.5], [0.05, 0.1]]];
    let cases = windows.map(|w| (Some(w), None)).into_iter().chain([0.2, 0.8, 0.97].map(|j| (None, Some(j))));
    for (window, joint) in cases {
        for at in places() {
            let body = cone_face(at, r, h, window, joint);
            for t in [1e-4, 2e-6] {
                let name = format!("{window:?} {joint:?} {t} {at:?}");
                match Joined::of(&body, t) {
                    Ok(m) => {
                        let slope = (r / h).atan().cos();
                        let off = |p: P3| {
                            let [x, y, z] = at.local(sc(p, 1000.0));
                            (x.hypot(y) - r * (1.0 - z / h)) * slope / 1000.0
                        };
                        let far = farthest(&m, off);
                        assert!(far <= 10.0 * t, "{name}: {far:e} m off");
                    }
                    Err(e) => assert!(matches!(e, FaceFailReason::FarFromSurface { .. }), "{name}: {e:?}"),
                }
            }
        }
    }
}

/// On a ring whose hole is small against its tube the chart stretches most: the seeds are set
/// closer until the mesh is as near as elsewhere, and what it says of itself is so.
#[test]
fn fat_tori() {
    let mut closer = 0;
    for (big, small) in [(20.0, 10.0), (20.0, 15.0), (20.0, 17.0), (20.0, 19.0)] {
        let t = 2e-4;
        let shape = Shape::Torus(big, small);
        let m = Joined::of(&shape.body(SKEW).unwrap().body, t).unwrap();
        assert!(m.open_edges().is_empty());
        let far = farthest(&m, |p| shape.sdf(SKEW.local(sc(p, 1000.0))) / 1000.0);
        assert!(far <= 10.0 * t, "{shape:?}: {far:e} m off");
        let said = m.deviation;
        assert!(said <= 1.000001 * far && far <= 1.5 * said, "{shape:?}: {far:e} m off, not {said:e}");
        closer += m.closer;
    }
    assert!(closer > 0);
}

/// A square sheet of 100 mm with 40 x 40 knot spans, flat but for the control point `at`, which is
/// `up` metres high: a bump four spans wide, 4/9 `up` high away from the rim.
fn sheet(at: (usize, usize), up: f64) -> (Body, NurbsSurface) {
    let (spans, n) = (40, 43);
    let mut knots = vec![0.0; 3];
    knots.extend((0..=spans).map(|k| f64::from(k) / f64::from(spans)));
    knots.extend([1.0; 3]);
    // At the Greville places x and y are linear in u and v.
    let place = |i: usize| 0.1 * (knots[i + 1] + knots[i + 2] + knots[i + 3]) / 3.0;
    let high = |i, j| if (i, j) == at { up } else { 0.0 };
    let ctrl = (0..n * n).map(|k| (k / n, k % n)).map(|(i, j)| [place(i), place(j), high(i, j)]).collect();
    let s = NurbsSurface::new(NurbsSurfaceParts {
        degree_u: 3,
        degree_v: 3,
        knots_u: knots.clone(),
        knots_v: knots.clone(),
        n_u: n,
        n_v: n,
        ctrl,
        weights: None,
        periodic_u: false,
        periodic_v: false,
    })
    .unwrap();
    let mut b = BodyBuilder::new(*b"sheet-with-bump.");
    let corners = [[0.0, 0.0, 0.0], [0.1, 0.0, 0.0], [0.1, 0.1, 0.0], [0.0, 0.1, 0.0]];
    let vs = corners.map(|p| b.add_vertex(p, None));
    let cs = (0..4).map(|k| {
        let (p, q) = (corners[k], corners[(k + 1) % 4]);
        let frame = Frame { origin: p, axis: [0.0, 0.0, 1.0], ref_dir: sc(diff(q, p), 1.0 / len(diff(q, p))) };
        let line = CurveDef::analytic(CurveParams::Line { frame }).unwrap();
        let e = b.add_edge(Some(line), vs[k], vs[(k + 1) % 4], [0.0, 0.1], None);
        b.add_coedge(e, Sense::Same, None, None)
    });
    let cs = cs.collect();
    let l = b.add_loop(cs, true, None);
    let f = b.add_face(SurfaceDef::nurbs(s.clone()).unwrap(), Sense::Same, vec![l], None);
    b.add_shell(vec![f], false);
    (b.build().unwrap(), s)
}

/// Meshes [`sheet`] and compares the heights over the bump. The surface is nowhere farther from the
/// mesh than the mesh says, and that is within what the mesher allows.
fn bump(at: (usize, usize), up: f64, t: f64) {
    let (body, s) = sheet(at, up);
    let m = Joined::of(&body, t).unwrap();
    // The height of the mesh over (x, y), and how much a distance shrinks from there to the plane.
    let height = |x: f64, y: f64| {
        m.tris.iter().find_map(|t| {
            let [a, b, c] = t.map(|i| m.points[i]);
            let side = |p: P3, q: P3| (q[0] - p[0]) * (y - p[1]) - (q[1] - p[1]) * (x - p[0]);
            let (wa, wb, wc) = (side(b, c), side(c, a), side(a, b));
            let n = cross(diff(b, a), diff(c, a));
            (wa.min(wb).min(wc) >= -1e-18)
                .then(|| ((wa * a[2] + wb * b[2] + wc * c[2]) / (wa + wb + wc), n[2] / len(n)))
        })
    };
    // The place of the control point is the top of the bump.
    let top = [at.0, at.1].map(|i| (i as f64 - 1.0).clamp(0.0, 40.0));
    let mut far = 0.0f64;
    for i in -14..=14 {
        for j in -14..=14 {
            let [u, v] =
                [top[0] + f64::from(i) / 7.0, top[1] + f64::from(j) / 7.0].map(|x| (x / 40.0).clamp(1e-3, 0.999));
            let p = s.eval(u, v, 0).unwrap().p;
            let (z, slope) = height(p[0], p[1]).unwrap();
            far = far.max((p[2] - z).abs() * slope);
        }
    }
    let name = format!("{at:?} {up} {t} {} triangles, {far:e} m off, says {:e}", m.tris.len(), m.deviation);
    println!("{name}");
    assert!(far <= m.deviation * (1.0 + 1e-9) + 1e-15, "{name}");
    assert!(m.deviation <= 8.0 * t, "{name}");
    // Nothing of the surface is farther away than the point is raised.
    assert!(m.deviation <= 1.1 * up.abs(), "{name}");
}

/// A detail that lies between the corners, the middles of the sides and the centroids of large
/// triangles is seen: the mesh follows it, or says how far it is off.
#[test]
fn a_bump_narrower_than_a_triangle() {
    for up in [2e-3, 2e-4, 5e-5] {
        for t in [1e-5, 1e-4] {
            bump((17, 9), up, t);
        }
    }
}

/// Single raised points anywhere on the sheet but on its rim, up or down, high and low against the
/// chord.
#[test]
fn single_raised_points() {
    let mut rng = Rng::new("raised");
    for k in 0..60 {
        let at = (1 + rng.within(0.0, 41.0) as usize, 1 + rng.within(0.0, 41.0) as usize);
        let up = 1e-4 * 10f64.powf(rng.within(-1.0, 1.3)) * if k % 2 == 0 { 1.0 } else { -1.0 };
        bump(at, up, 1e-4);
    }
}

/// Volume in closed form, cubic millimetres.
fn volume(shape: Shape) -> f64 {
    let ball = |r: f64| 4.0 * PI * r * r * r / 3.0;
    match shape {
        Shape::Cylinder(r, h) => PI * r * r * h,
        Shape::SlitCone(r, h, ..) => volume(Shape::Cone(r, 0.0, h)),
        Shape::SlitPin(r, h, ..) => volume(Shape::Pin(r, h, 0.0, 0.0)),
        Shape::Cone(r, q, h) => PI * h * (r * r + r * q + q * q) / 3.0,
        Shape::HalfCone(r, h) => PI * r * r * h / 6.0,
        Shape::Sphere(r) | Shape::Ball(r, ..) | Shape::Slit(r, ..) => ball(r),
        Shape::Cut(r, h, ..) => ball(r) - PI * (r - h) * (r - h) * (2.0 * r + h) / 3.0,
        Shape::Pin(r, h, ..) => PI * r * r * h + ball(r) / 2.0,
        Shape::Torus(m, r) => 2.0 * PI * PI * m * r * r,
        _ => unreachable!(),
    }
}

fn places() -> impl Iterator<Item = Place> {
    [IDENTITY, SKEW].into_iter().chain(turns(1))
}

/// Meshes the solid at several placements: closed, and its volume right to within two chordal
/// tolerances (one per direction of the seed grid) over its area. Returns the cuts made.
fn solid(shape: Shape) -> usize {
    let mut cuts = 0;
    for at in places() {
        let name = format!("{shape:?} {at:?}");
        let m = Joined::of(&shape.body(at).unwrap().body, T).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert!(m.open_edges().is_empty(), "{name}: open");
        let (got, want) = (m.volume(), volume(shape) * 1e-9);
        assert!((got - want).abs() <= 2.0 * T * m.area(), "{name}: volume {got:e}, exact {want:e}");
        cuts += m.cuts;
    }
    cuts
}

#[test]
fn balls_cut_by_one_circle() {
    let mut cuts = 0;
    for tilt in [0.0, FRAC_PI_6, FRAC_PI_2, 2.5] {
        for h in [-12.0, 0.0, 9.0] {
            cuts += solid(Shape::Cut(17.0, h, tilt, 0.4));
        }
    }
    assert!(cuts > 0);
}

/// The circle passes through one pole of the surface, or both, or beside it: nearer than the
/// chords are to their curve, about as near, and farther.
#[test]
fn balls_cut_at_a_pole() {
    for tilt in [FRAC_PI_2, FRAC_PI_3] {
        for miss in [0.0, 1e-6, -1e-6, 1e-2, -1e-2, 0.3, -0.3] {
            solid(Shape::Cut(17.0, 17.0 * tilt.cos() + miss, tilt, 0.0));
        }
    }
}

#[test]
fn pointed_cones() {
    for (r, h) in [(9.0, 14.0), (2.0, 40.0), (40.0, 2.0)] {
        solid(Shape::Cone(r, 0.0, h));
        solid(Shape::HalfCone(r, h));
    }
}

/// Features that are small against the chord have few cells for the segments of their circles.
#[test]
fn frustums_small_against_the_chord() {
    let mut rng = Rng::new("frustums");
    for k in 0..40 {
        let r: f64 = [1.24, 1.0, 0.3, 5.0][k % 4];
        let h = r * rng.within(0.3, 12.0);
        let half_angle = [1.4f64, rng.within(0.1, 5.0), rng.within(5.0, 60.0)][k % 3].to_radians();
        let top = (r - h * half_angle.tan()).max(0.2 * r);
        solid(Shape::Cone(r, top, h));
    }
}

#[test]
fn pins_and_seamed_solids() {
    for tilt in [0.0, 0.3, FRAC_PI_6, FRAC_PI_2, PI] {
        solid(Shape::Pin(5.0, 12.0, tilt, 0.0));
        solid(Shape::Ball(17.0, tilt, 0.0));
    }
    // A meridian that ends in the ball, at a pole of it, and beyond.
    for range in [[-1.0, 1.0], [-1.0, FRAC_PI_2], [-1.0, 2.0], [-2.0, 2.0]] {
        solid(Shape::Slit(17.0, range[0], range[1]));
    }
    // Seams that run on beyond a pole or an apex.
    for turn in [0.0, FRAC_PI_2, 0.9] {
        solid(Shape::SlitPin(5.0, 12.0, turn, 0.7, false));
        solid(Shape::SlitPin(5.0, 12.0, turn, 0.7, true));
    }
    // A pointed cone gets no points of its own, so the tip of a slit in it would be joined to one
    // point of the rim both ways round: two edges between two points are refused.
    let cone = Shape::SlitCone(4.9, 13.0, 0.0, 0.4).body(IDENTITY).unwrap().body;
    assert_eq!(Joined::of(&cone, T).err(), Some(FaceFailReason::BoundaryNotConforming));
    solid(Shape::Cylinder(12.5, 30.0));
    solid(Shape::Cone(15.0, 6.0, 20.0));
    solid(Shape::Sphere(17.0));
    solid(Shape::Torus(30.0, 7.0));
}

/// Area of `[u0, u1] x [v0, v1]` on the torus of radii 30 and 10, square metres.
fn patch(u: [f64; 2], v: [f64; 2]) -> f64 {
    10.0 * (u[1] - u[0]) * (30.0 * (v[1] - v[0]) + 10.0 * (v[1].sin() - v[0].sin())) * 1e-6
}

/// Meshes the one face of an open body: its open edges are as many as its loops' samples, and its
/// area is right to within three times `t / r` of itself, `r` the smaller radius (a chord of sagitta
/// `t` loses a third of `t / r` of its arc, and diagonals less than twice as much), and `t` along its
/// boundary, `t` being [`COARSE`].
fn face(body: &Body, want: f64, name: &str) -> usize {
    let m = Joined::of(body, COARSE).unwrap_or_else(|e| panic!("{name}: {e:?}"));
    let open = m.open_edges();
    let rim: f64 = open.iter().map(|&(a, b)| len(diff(m.points[a], m.points[b]))).sum();
    let ends: BTreeMap<usize, usize> = open.iter().copied().collect();
    assert_eq!(ends.len(), open.len(), "{name}: a rim point has two ways on");
    assert!(ends.values().all(|e| ends.contains_key(e)), "{name}: the rim is not closed");
    let got = m.area();
    assert!((got - want).abs() <= 3.0 * COARSE / 0.01 * want + COARSE * rim, "{name}: area {got:e}, exact {want:e}");
    m.cuts
}

/// A torus with windows and no other edge needs one cut each way round. All windows but one
/// are holes in what is cut open.
#[test]
fn tori_with_windows() {
    let windows = [
        Rect::new([0.5, 0.9], [-0.4, 0.4], true),
        Rect::new([-0.6, 0.3], [2.6, 3.9], true),
        Rect::new([3.0, 5.0], [1.0, 2.0], true),
    ];
    for at in places() {
        for n in 1..=3 {
            for sense in [Sense::Same, Sense::Reversed] {
                let body = torus_face(at, 30.0, 10.0, sense, &windows[..n], false).unwrap();
                let less: f64 = windows[..n].iter().map(|w| patch(w.u, w.v)).sum();
                let name = format!("{at:?} {n} {sense:?}");
                // The two ways round; the other windows are holes.
                assert_eq!(face(&body, patch([0.0, TAU], [0.0, TAU]) - less, &name), 2, "{name}");
            }
        }
    }
}

/// An outer loop, and its window written in another copy of the chart. No cut is needed.
#[test]
fn a_window_in_another_copy() {
    let (outer, mut hole) = (Rect::new([0.2, 1.4], [-0.9, 0.8], false), Rect::new([0.5, 0.9], [-0.4, 0.4], true));
    for shift in [[0, 0], [1, 0], [-1, 1]] {
        hole.shift = shift;
        let body = torus_face(SKEW, 30.0, 10.0, Sense::Same, &[outer, hole], true).unwrap();
        let cuts = face(&body, patch(outer.u, outer.v) - patch(hole.u, hole.v), &format!("{shift:?}"));
        assert_eq!(cuts, 0, "{shift:?}");
    }
}

#[test]
fn bands_of_a_torus() {
    for at in places() {
        for round in [0, 1] {
            for range in [[0.3, 1.4], [0.2, 6.2], [0.0, FRAC_PI_2], [-PI, 0.0]] {
                for seam in [false, true] {
                    for windows in [
                        vec![],
                        vec![[2.0, 2.9]],
                        vec![[2.0, 2.9], [3.0, 4.4]],
                        vec![[0.9, 2.0], [2.5, 3.9], [4.0, 6.0]],
                    ] {
                        let across = [range[0] + 0.3 * (range[1] - range[0]), range[0] + 0.6 * (range[1] - range[0])];
                        let order = |along: [f64; 2], across: [f64; 2]| {
                            if round == 1 {
                                [across, along]
                            } else {
                                [along, across]
                            }
                        };
                        let whole = order([0.0, TAU], range);
                        let mut want = patch(whole[0], whole[1]);
                        let holes: Vec<Rect> = windows
                            .iter()
                            .map(|&along| {
                                let [u, v] = order(along, across);
                                want -= patch(u, v);
                                Rect::new(u, v, true)
                            })
                            .collect();
                        let band = Band { round, range, start: 0.7, seam };
                        let name = format!("{at:?} {band:?} {holes:?}");
                        let body = band_face(at, 30.0, 10.0, Sense::Same, band, &holes).unwrap();
                        let cuts = face(&body, want, &name);
                        assert_eq!(cuts, usize::from(!seam), "{name}");
                    }
                }
            }
        }
    }
}

/// A ball of radius 17 bored through in several directions, without a seam: a circle at each end of a
/// bore. Direction and radius of each bore.
fn bored(at: Place, bores: &[(P3, f64)]) -> (Body, f64) {
    let r = 17.0;
    let mut b = BodyBuilder::new(*b"ball-bored-test0");
    let mut area = 4.0 * PI * r * r;
    let mut loops = Vec::new();
    for &(d, bore) in bores {
        let d = sc(d, 1.0 / len(d));
        let side = if d[0].abs() < 0.6 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
        let x = cross(d, side);
        let x = sc(x, 1.0 / len(x));
        let deep = f64::sqrt(r * r - bore * bore);
        area -= 4.0 * PI * r * (r - deep);
        for sign in [1.0, -1.0] {
            let (axis, centre) = (sc(d, sign), sc(d, sign * deep));
            let frame = Frame { origin: metres(at.point(centre)), axis: at.dir(axis), ref_dir: at.dir(x) };
            let c = CurveDef::analytic(CurveParams::Circle { frame, radius: bore * 1e-3 }).unwrap();
            let v = b.add_vertex(metres(at.point(add(centre, sc(x, bore)))), None);
            let e = b.add_edge(Some(c), v, v, [0.0, TAU], None);
            // Seen from outside the circle runs round what is bored away.
            let c = b.add_coedge(e, Sense::Reversed, None, None);
            loops.push(b.add_loop(vec![c], loops.is_empty(), None));
        }
    }
    let frame =
        Frame { origin: metres(at.point([0.0; 3])), axis: at.dir([0.0, 0.0, 1.0]), ref_dir: at.dir([1.0, 0.0, 0.0]) };
    let s = SurfaceDef::analytic(SurfaceParams::Sphere { frame, radius: r * 1e-3 }).unwrap();
    let f = b.add_face(s, Sense::Same, loops, None);
    b.add_shell(vec![f], false);
    (b.build().unwrap(), area * 1e-6)
}

#[test]
fn bored_balls_without_a_seam() {
    let mut rng = Rng::new("bored");
    for at in places() {
        // Along the axis of the surface, across it, beside the poles, and the rim through a pole.
        for tilt in [0.0f64, 0.1, 0.3, 0.6, 1.0, FRAC_PI_2, 4f64.atan2(273f64.sqrt())] {
            let (body, area) = bored(at, &[([tilt.sin(), 0.0, tilt.cos()], 4.0)]);
            face(&body, area, &format!("{at:?} {tilt}"));
        }
        for k in 0..20 {
            let d = [(); 3].map(|()| rng.within(-1.0, 1.0));
            let bore = rng.within(0.5, 15.0);
            let (body, area) = bored(at, &[(d, bore)]);
            face(&body, area, &format!("{at:?} {k} {d:?} {bore}"));
        }
        // Three bores at right angles that stay apart.
        let q = 1.0 / f64::sqrt(2.0);
        let (body, area) = bored(at, &[([q, 0.0, q], 5.0), ([0.0, 1.0, 0.0], 6.0), ([q, 0.0, -q], 4.0)]);
        face(&body, area, &format!("{at:?} three"));
    }
}
