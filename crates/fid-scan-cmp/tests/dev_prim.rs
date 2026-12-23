//! SCAN.CMP.DEV.PRIM: the signed deviation primitive and its batch form.
//!
//! Expected values come from `fixtures/scan/cmp/make_dev_prim_fixtures.py` (closed forms in
//! exact fractions; nothing there uses these crates) or are worked out by hand in the test.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use core::f64::consts::{FRAC_PI_2, FRAC_PI_4, FRAC_PI_6, PI};
use core::sync::atomic::AtomicBool;

use fid_geo_cad::{
    Body, BodyBuilder, CurveDef, CurveParams, EntityIx, FaceIx, Frame, Sense, SurfaceDef, SurfaceParams,
};
use fid_geo_dist::{BatchConfig, FaceSetTarget, MeshTarget, SignTarget};
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::{AttributeSet, ElementKind, FrameRef, Mesh, PointBuffer, PointSet};
use fid_kci::AlgorithmId;
use fid_scan_cmp::{
    deviation, deviation_field, DevError, DevParams, DevResult, DevStatus, DeviationField, FieldProvenance, Method,
    NoMatchReason, NominalRef,
};
use fid_types::Digest;

type V3 = [f64; 3];
const TOL: f64 = 1e-12;

// ------------------------------------------------------------------ fixtures

struct Row {
    label: String,
    point: V3,
    /// One expected value per remaining column; `None` for `off_edge`.
    values: Vec<Option<f64>>,
}

fn rows(name: &str) -> Vec<Row> {
    let text = std::fs::read_to_string(format!("{}/fixtures/scan/cmp/{name}", fid_testkit::WORKSPACE_ROOT)).unwrap();
    let hex = |s: &str| f64::from_bits(u64::from_str_radix(s, 16).unwrap());
    let out: Vec<Row> = text
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            Row {
                label: c[0].to_string(),
                point: [hex(c[1]), hex(c[2]), hex(c[3])],
                values: c[4..].iter().map(|s| (*s != "off_edge").then(|| hex(s))).collect(),
            }
        })
        .collect();
    assert!(!out.is_empty());
    out
}

// ------------------------------------------------------------------ nominals

fn frame() -> FrameRef {
    FrameRef::from_bytes([7; 16])
}

fn plane(origin: V3, axis: V3, ref_dir: V3) -> SurfaceDef {
    SurfaceDef::analytic(SurfaceParams::Plane { frame: Frame { origin, axis, ref_dir } }).unwrap()
}

/// Adds the line edge between vertices `s` and `e` at `a` and `b`, which differ on axis `k`.
fn line(bb: &mut BodyBuilder, s: usize, e: usize, a: V3, b: V3, k: usize) {
    let (mut dir, mut perp) = ([0.0; 3], [0.0; 3]);
    dir[k] = 1.0;
    perp[(k + 1) % 3] = 1.0;
    let c = CurveDef::analytic(CurveParams::Line { frame: Frame { origin: a, axis: perp, ref_dir: dir } }).unwrap();
    bb.add_edge(Some(c), s, e, [0.0, b[k] - a[k]], None);
}

/// The cube `[lo, hi]^3`; faces -x, +x, -y, +y, -z, +z.
fn cube_body(lo: f64, hi: f64) -> Body {
    const EDGES: [(usize, usize, usize); 12] = [
        (0, 1, 0),
        (2, 3, 0),
        (4, 5, 0),
        (6, 7, 0),
        (0, 2, 1),
        (1, 3, 1),
        (4, 6, 1),
        (5, 7, 1),
        (0, 4, 2),
        (1, 5, 2),
        (2, 6, 2),
        (3, 7, 2),
    ];
    // Loops of the faces: edge and whether it runs along its own direction.
    const LOOPS: [[(usize, bool); 4]; 6] = [
        [(8, true), (6, true), (10, false), (4, false)],
        [(5, true), (11, true), (7, false), (9, false)],
        [(0, true), (9, true), (2, false), (8, false)],
        [(10, true), (3, true), (11, false), (1, false)],
        [(4, true), (1, true), (5, false), (0, false)],
        [(2, true), (7, true), (3, false), (6, false)],
    ];
    let at = |v: usize| [0, 1, 2].map(|k| if (v >> k) & 1 == 1 { hi } else { lo });
    let mut bb = BodyBuilder::new([0x43; 16]);
    for v in 0..8 {
        bb.add_vertex(at(v), None);
    }
    for (s, e, k) in EDGES {
        line(&mut bb, s, e, at(s), at(e), k);
    }
    let mut faces = Vec::new();
    for (f, l) in LOOPS.into_iter().enumerate() {
        for (e, same) in l {
            bb.add_coedge(e, if same { Sense::Same } else { Sense::Reversed }, None, None);
        }
        let lp = bb.add_loop((4 * f..4 * f + 4).collect(), true, None);
        let (mut axis, mut ref_dir) = ([0.0; 3], [0.0; 3]);
        axis[f / 2] = if f % 2 == 0 { -1.0 } else { 1.0 };
        ref_dir[(f / 2 + 1) % 3] = 1.0;
        faces.push(bb.add_face(plane(at(if f % 2 == 0 { 0 } else { 7 }), axis, ref_dir), Sense::Same, vec![lp], None));
    }
    bb.add_shell(faces, true);
    bb.build().unwrap()
}

/// The open square `[0, s]^2` in `z = 0`, normal +z.
fn plate_body(s: f64) -> Body {
    let at = [[0.0, 0.0, 0.0], [s, 0.0, 0.0], [s, s, 0.0], [0.0, s, 0.0]];
    let mut bb = BodyBuilder::new([0x50; 16]);
    for p in at {
        bb.add_vertex(p, None);
    }
    for (a, b, k, sense) in
        [(0, 1, 0, Sense::Same), (1, 2, 1, Sense::Same), (3, 2, 0, Sense::Reversed), (0, 3, 1, Sense::Reversed)]
    {
        line(&mut bb, a, b, at[a], at[b], k);
        bb.add_coedge(bb_edges(a, b), sense, None, None);
    }
    let lp = bb.add_loop(vec![0, 1, 2, 3], true, None);
    let f = bb.add_face(plane([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]), Sense::Same, vec![lp], None);
    bb.add_shell(vec![f], false);
    bb.build().unwrap()
}

/// The position of the plate's edge between two corners.
fn bb_edges(a: usize, b: usize) -> usize {
    match (a, b) {
        (0, 1) => 0,
        (1, 2) => 1,
        (3, 2) => 2,
        _ => 3,
    }
}

const Z: V3 = [0.0, 0.0, 1.0];
const X: V3 = [1.0, 0.0, 0.0];

/// A whole sphere: one face whose loop runs up and down one meridian.
fn sphere_body(radius: f64) -> Body {
    let mut bb = BodyBuilder::new([0x53; 16]);
    bb.add_vertex([0.0, 0.0, -radius], None);
    bb.add_vertex([0.0, 0.0, radius], None);
    let frame = Frame { origin: [0.0; 3], axis: [0.0, -1.0, 0.0], ref_dir: X };
    let c = CurveDef::analytic(CurveParams::Circle { frame, radius }).unwrap();
    bb.add_edge(Some(c), 0, 1, [-FRAC_PI_2, FRAC_PI_2], None);
    bb.add_coedge(0, Sense::Same, None, None);
    bb.add_coedge(0, Sense::Reversed, None, None);
    let l = bb.add_loop(vec![0, 1], true, None);
    let s = SurfaceParams::Sphere { frame: Frame { origin: [0.0; 3], axis: Z, ref_dir: X }, radius };
    let f = bb.add_face(SurfaceDef::analytic(s).unwrap(), Sense::Same, vec![l], None);
    bb.add_shell(vec![f], false);
    bb.build().unwrap()
}

/// A solid cone: apex at the origin, opening along +z to the disc `z = 1`, radius 1.
fn cone_body() -> Body {
    let top = Frame { origin: Z, axis: Z, ref_dir: X };
    let mut bb = BodyBuilder::new([0x4b; 16]);
    bb.add_vertex([1.0, 0.0, 1.0], None);
    let c = CurveDef::analytic(CurveParams::Circle { frame: top, radius: 1.0 }).unwrap();
    bb.add_edge(Some(c), 0, 0, [0.0, 2.0 * PI], None);
    bb.add_coedge(0, Sense::Reversed, None, None);
    bb.add_coedge(0, Sense::Same, None, None);
    let l0 = bb.add_loop(vec![0], true, None);
    let l1 = bb.add_loop(vec![1], true, None);
    let side = SurfaceParams::Cone { frame: top, radius: 1.0, half_angle: FRAC_PI_4 };
    let side = bb.add_face(SurfaceDef::analytic(side).unwrap(), Sense::Same, vec![l0], None);
    let disc = bb.add_face(plane(Z, Z, X), Sense::Same, vec![l1], None);
    bb.add_shell(vec![side, disc], true);
    bb.build().unwrap()
}

fn face_set<'b>(body: &'b Body, faces: &[usize]) -> FaceSetTarget<'b> {
    let ix: Vec<FaceIx> = faces
        .iter()
        .map(|&f| match body.lookup(body.faces()[f].id()) {
            Some(EntityIx::Face(i)) => i,
            other => panic!("{other:?}"),
        })
        .collect();
    FaceSetTarget::new(body, frame(), &ix).unwrap()
}

fn whole(body: &Body) -> FaceSetTarget<'_> {
    face_set(body, &(0..body.faces().len()).collect::<Vec<_>>())
}

/// Runs `f` with the mesh as a nominal.
fn with_mesh<T>(vertices: &[V3], triangles: &[[u64; 3]], f: impl FnOnce(NominalRef<'_, '_>) -> T) -> T {
    let mesh = Mesh::from_points(frame(), vertices, triangles).unwrap();
    let ids: Vec<u64> = (0..mesh.triangle_count()).collect();
    let bvh = PrimitiveBvh::build(&mesh, &ids, 1).unwrap();
    let sign = SignTarget::new(MeshTarget::new(&mesh, &bvh).unwrap()).unwrap();
    f(NominalRef::Mesh(&sign))
}

const CUBE_TRIS: [[u64; 3]; 12] = [
    [0, 4, 6],
    [0, 6, 2],
    [1, 3, 7],
    [1, 7, 5],
    [0, 1, 5],
    [0, 5, 4],
    [2, 6, 7],
    [2, 7, 3],
    [0, 2, 3],
    [0, 3, 1],
    [4, 5, 7],
    [4, 7, 6],
];

fn cube_points(lo: f64, hi: f64) -> Vec<V3> {
    (0..8).map(|v: usize| [0, 1, 2].map(|k| if (v >> k) & 1 == 1 { hi } else { lo })).collect()
}

const PLATE_TRIS: [[u64; 3]; 2] = [[0, 1, 2], [0, 2, 3]];

fn plate_points(s: f64) -> [V3; 4] {
    [[0.0, 0.0, 0.0], [s, 0.0, 0.0], [s, s, 0.0], [0.0, s, 0.0]]
}

// ------------------------------------------------------------------ helpers

fn params(method: Method, max_distance: f64) -> DevParams {
    DevParams { method, max_distance, max_angle: PI }
}

fn dev(p: V3, nominal: NominalRef<'_, '_>, method: Method) -> DevResult {
    deviation(p, None, nominal, &params(method, 10.0)).unwrap()
}

#[track_caller]
fn close(got: DevResult, want: f64, what: &str) {
    match got {
        DevResult::Valid(v) => assert!((v - want).abs() <= TOL, "{what}: got {v:e}, expected {want:e}"),
        other => panic!("{what}: got {other:?}, expected {want:e}"),
    }
}

const OFF_EDGE: DevResult = DevResult::NoMatch(NoMatchReason::OffEdge);
const NO_SIDE: DevResult = DevResult::NoMatch(NoMatchReason::NoSide);
const ANGLE: DevResult = DevResult::NoMatch(NoMatchReason::Angle);
const BEYOND: DevResult = DevResult::NoMatch(NoMatchReason::BeyondDistance);

fn provenance(method: Method, max_distance_m: f64, nominal_kind: ElementKind) -> FieldProvenance {
    let d = |b: u8| Digest::from_bytes([b; 32]);
    FieldProvenance {
        method,
        max_distance_m,
        max_angle_rad: PI,
        alignment_id: "aln-1".to_string(),
        alignment_digest: d(1),
        actual_digest: d(2),
        nominal_digest: d(3),
        nominal_kind,
        actual_selection: None,
        nominal_selection: None,
        algorithm_id: AlgorithmId::parse(method.algorithm()).unwrap(),
        kernel_version: "0.0.1".to_string(),
    }
}

fn field(points: &[V3], nominal: NominalRef<'_, '_>, config: BatchConfig) -> Result<DeviationField, DevError> {
    let set = PointSet::from_points(frame(), points).unwrap();
    let prov = provenance(Method::Shortest, 10.0, nominal.kind());
    deviation_field(&set, nominal, prov, &config, &AtomicBool::new(false))
}

// ------------------------------------------------------------------ AC-1 to AC-3: fixtures

#[test]
fn ac1_sphere() {
    let body = sphere_body(0.05);
    let set = whole(&body);
    for r in rows("dev_sphere.tsv") {
        for m in Method::ALL {
            let what = format!("{} {:?} {m}", r.label, r.point);
            close(dev(r.point, NominalRef::Cad(&set), m), r.values[0].unwrap(), &what);
        }
    }
}

#[test]
fn ac2_cube_faces_edges_corners() {
    let body = cube_body(-0.01, 0.01);
    let set = whole(&body);
    let rows = rows("dev_cube_edges.tsv");
    for label in ["inside", "surface", "face", "edge", "corner", "rim"] {
        assert!(rows.iter().any(|r| r.label == label), "no {label}");
    }
    let check = |nominal: NominalRef<'_, '_>| {
        for r in &rows {
            let what = format!("{:?} {} {:?}", nominal.kind(), r.label, r.point);
            close(dev(r.point, nominal, Method::Shortest), r.values[0].unwrap(), &format!("shortest {what}"));
            // Above a rim, CAD may count the foot to the face (GEO.DIST.FACE.ONE's tie rule).
            let got = dev(r.point, nominal, Method::Normal);
            let face = r.values[2].unwrap();
            if nominal.kind() == ElementKind::CadBodyRef
                && matches!(got, DevResult::Valid(v) if (v - face).abs() <= TOL)
            {
                continue;
            }
            close(got, r.values[1].unwrap(), &format!("normal {what}"));
        }
    };
    check(NominalRef::Cad(&set));
    with_mesh(&cube_points(-0.01, 0.01), &CUBE_TRIS, check);
}

#[test]
fn ac3_open_plate() {
    let body = plate_body(0.05);
    let set = whole(&body);
    let rows = rows("dev_open_plate.tsv");
    let check = |nominal: NominalRef<'_, '_>| {
        for r in &rows {
            let what = format!("{:?} {} {:?}", nominal.kind(), r.label, r.point);
            if r.label == "rim" && nominal.kind() == ElementKind::CadBodyRef {
                // CAD counts a point above the rim as inside the face.
                for m in Method::ALL {
                    close(dev(r.point, nominal, m), r.point[2], &what);
                }
                continue;
            }
            close(dev(r.point, nominal, Method::Shortest), r.values[0].unwrap(), &format!("shortest {what}"));
            match r.values[1] {
                Some(v) => close(dev(r.point, nominal, Method::Normal), v, &format!("normal {what}")),
                None => assert_eq!(dev(r.point, nominal, Method::Normal), OFF_EDGE, "{what}"),
            }
        }
    };
    check(NominalRef::Cad(&set));
    with_mesh(&plate_points(0.05), &PLATE_TRIS, check);
}

// ------------------------------------------------------------------ AC-4: cutoffs

fn both_plates(check: impl Fn(NominalRef<'_, '_>)) {
    let body = plate_body(1.0);
    check(NominalRef::Cad(&whole(&body)));
    with_mesh(&plate_points(1.0), &PLATE_TRIS, &check);
}

#[test]
fn ac4_search_distance() {
    both_plates(|n| {
        for m in Method::ALL {
            let at = |z: f64| deviation([0.4, 0.3, z], None, n, &params(m, 0.001)).unwrap();
            assert_eq!(at(0.002), BEYOND);
            assert_eq!(at(-0.002), BEYOND);
            close(at(0.0009), 0.0009, "within");
            // The limit itself is within.
            close(at(-0.001), -0.001, "at the limit");
        }
    });
}

#[test]
fn ac4_angle() {
    let h = 0.5_f64.sqrt();
    let tilted = [h, 0.0, h];
    both_plates(|n| {
        for method in Method::ALL {
            let at = |p: V3, normal: Option<V3>, max_angle: f64| {
                deviation(p, normal, n, &DevParams { method, max_distance: 1.0, max_angle }).unwrap()
            };
            let p = [0.4, 0.3, 0.01];
            assert_eq!(at(p, Some(tilted), FRAC_PI_6), ANGLE);
            close(at(p, Some(tilted), FRAC_PI_4 + 1e-6), 0.01, "wider cutoff");
            assert_eq!(at(p, Some(tilted), FRAC_PI_4 - 1e-6), ANGLE);
            // Points without a normal skip the test.
            close(at(p, None, 0.0), 0.01, "no normal");
            close(at(p, Some([0.0, 0.0, 1.0]), 0.0), 0.01, "same normal");
            assert_eq!(at(p, Some([0.0, 0.0, -1.0]), 3.0), ANGLE);
            close(at(p, Some([0.0, 0.0, -1.0]), PI), 0.01, "every angle");
            // Distance first, then the border, then the angle.
            assert_eq!(at([0.4, 0.3, 2.0], Some(tilted), FRAC_PI_6), BEYOND);
        }
        // On the border, `shortest` tests against the hit face's normal.
        let at = |method, max_angle| {
            deviation([1.1, 0.3, 0.0], Some(tilted), n, &DevParams { method, max_distance: 1.0, max_angle }).unwrap()
        };
        assert_eq!(at(Method::Normal, FRAC_PI_6), OFF_EDGE);
        assert_eq!(at(Method::Shortest, FRAC_PI_6), ANGLE);
        close(at(Method::Shortest, 1.0), 0.1, "border");
    });
}

/// At an edge the angle is taken from the pseudo-normal, not from one of the faces.
#[test]
fn angle_at_an_edge() {
    let body = cube_body(0.0, 1.0);
    let set = whole(&body);
    let check = |n: NominalRef<'_, '_>| {
        let at = |normal: V3| {
            let p = DevParams { method: Method::Shortest, max_distance: 1.0, max_angle: 0.1 };
            deviation([1.3, 1.4, 0.5], Some(normal), n, &p).unwrap()
        };
        let h = 0.5_f64.sqrt();
        close(at([h, h, 0.0]), 0.5, "edge");
        assert_eq!(at([1.0, 0.0, 0.0]), ANGLE);
        assert_eq!(at([0.0, 1.0, 0.0]), ANGLE);
    };
    check(NominalRef::Cad(&set));
    with_mesh(&cube_points(0.0, 1.0), &CUBE_TRIS, check);
}

// ------------------------------------------------------------------ borders of a face set

/// Of a cube only the faces +x and +z are the nominal. Their common edge is not a border, the
/// other six are.
#[test]
fn face_set_border() {
    let body = cube_body(0.0, 1.0);
    let set = face_set(&body, &[1, 5]);
    let n = NominalRef::Cad(&set);
    let both = |p: V3| (dev(p, n, Method::Shortest), dev(p, n, Method::Normal));

    let (s, v) = both([1.3, 0.5, 1.4]);
    close(s, 0.5, "common edge, shortest");
    close(v, 0.7 * 0.5_f64.sqrt(), "common edge, normal");
    for z in [1.2, 0.8] {
        let (s, v) = both([0.4, 0.5, z]);
        close(s, z - 1.0, "face +z");
        close(v, z - 1.0, "face +z");
    }
    // Beyond the edge to -x, and beyond a corner whose three faces are not all in the set.
    for (p, d) in [([-0.3, 0.5, 1.4], 0.5), ([1.2, 1.1, 1.2], 0.3)] {
        let (s, v) = both(p);
        close(s, d, "border");
        assert_eq!(v, OFF_EDGE);
    }
    // Outside the body beside the face -x: the rule of the body's edge would call this inside,
    // since the edge is not the body's closest point.
    let (s, v) = both([-0.3, 0.5, 0.6]);
    close(s, 0.5, "beside the body");
    assert_eq!(v, OFF_EDGE);

    // The whole body has no border.
    let all = whole(&body);
    close(dev([1.2, 1.1, 1.2], NominalRef::Cad(&all), Method::Normal), 0.5 / 3.0_f64.sqrt(), "corner of the body");
    close(dev([-0.3, 0.5, 0.6], NominalRef::Cad(&all), Method::Shortest), 0.3, "face -x");
}

// ------------------------------------------------------------------ no side

#[test]
fn no_side_gives_no_value() {
    // Two triangles of one square with opposite turning directions.
    with_mesh(&plate_points(1.0), &[[0, 1, 2], [0, 3, 2]], |n| {
        for m in Method::ALL {
            assert_eq!(dev([0.4, 0.3, 0.1], n, m), NO_SIDE, "misoriented {m}");
            assert_eq!(deviation([0.4, 0.3, 0.1], None, n, &params(m, 0.01)).unwrap(), BEYOND);
        }
    });
    // Three triangles on one edge.
    let v = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.5, 1.0, 0.0], [0.5, -1.0, 0.0], [0.5, 0.0, 1.0]];
    with_mesh(&v, &[[0, 1, 2], [1, 0, 3], [0, 1, 4]], |n| {
        for m in Method::ALL {
            assert_eq!(dev([0.5, 0.3, -0.1], n, m), NO_SIDE, "non-manifold {m}");
        }
    });
    // Two triangles that touch only at a corner: the corner is on their border.
    let v = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, -1.0, 0.0]];
    with_mesh(&v, &[[0, 1, 2], [0, 3, 4]], |n| {
        assert_eq!(dev([0.0, 0.0, 0.3], n, Method::Normal), OFF_EDGE);
        close(dev([0.0, 0.0, 0.3], n, Method::Shortest), 0.3, "bow tie");
    });
    // Two closed tetrahedra that touch only at a corner: every edge has two faces, the corner
    // has no side.
    let v = [
        [0.0, 0.0, 0.0],
        [-1.0, -1.0, 1.0],
        [-1.0, 1.0, 1.0],
        [-2.0, 0.0, 1.0],
        [-1.0, -1.0, -1.0],
        [-1.0, 1.0, -1.0],
        [-2.0, 0.0, -1.0],
    ];
    let t = [[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3], [0, 4, 5], [0, 6, 4], [0, 5, 6], [4, 6, 5]];
    with_mesh(&v, &t, |n| {
        for m in Method::ALL {
            assert_eq!(dev([0.3, 0.0, 0.0], n, m), NO_SIDE, "shared corner {m}");
            close(dev([-1.5, 0.0, 1.2], n, m), 0.2, "top face");
        }
    });
    // The apex of a cone: the normal depends on the generator.
    let body = cone_body();
    let set = whole(&body);
    for m in Method::ALL {
        assert_eq!(dev([0.0, 0.0, -0.1], NominalRef::Cad(&set), m), NO_SIDE, "apex {m}");
        // Elsewhere the same cone has a side.
        close(dev([0.5, 0.0, 0.5 - 0.02_f64.sqrt()], NominalRef::Cad(&set), m), 0.1, "side");
        close(dev([0.1, 0.2, 0.95], NominalRef::Cad(&set), m), -0.05, "under the disc");
    }
}

// ------------------------------------------------------------------ AC-5: batch

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn cloud(n: usize) -> Vec<V3> {
    let mut r = Rng(5);
    (0..n).map(|_| [0, 1, 2].map(|_| r.next() * 0.03 - 0.015)).collect()
}

fn same_digest_for_every_schedule(points: &[V3], nominal: NominalRef<'_, '_>) {
    let mut first = None;
    for threads in [1, 3, 16] {
        for block in [64, 4096] {
            let f = field(points, nominal, BatchConfig { threads, block }).unwrap();
            assert_eq!(f.len(), points.len());
            let d = f.digest();
            assert_eq!(first.get_or_insert(d), &d, "{threads} threads, block {block}");
        }
    }
}

#[test]
fn ac5_schedule_does_not_matter() {
    let body = cube_body(-0.01, 0.01);
    same_digest_for_every_schedule(&cloud(5_000), NominalRef::Cad(&whole(&body)));
    with_mesh(&cube_points(-0.01, 0.01), &CUBE_TRIS, |n| same_digest_for_every_schedule(&cloud(20_000), n));
}

/// AC-5 at its full size. Run with `cargo test --release -- --ignored`.
#[test]
#[ignore = "a million points, six times"]
fn ac5_a_million_points() {
    with_mesh(&cube_points(-0.01, 0.01), &CUBE_TRIS, |n| same_digest_for_every_schedule(&cloud(1_000_000), n));
}

/// Every entry of a field is the result of the single-point form, the point set's own normals
/// included.
#[test]
fn field_holds_the_single_results() {
    let pts = cloud(3_000);
    let mut r = Rng(9);
    let normals: Vec<V3> = pts
        .iter()
        .map(|_| loop {
            let v = [0, 1, 2].map(|_| r.next() * 2.0 - 1.0);
            let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            if l > 0.1 {
                break v.map(|x| x / l);
            }
        })
        .collect();
    let attrs = AttributeSet {
        normal: Some([0, 1, 2].map(|k| normals.iter().map(|n| n[k]).collect())),
        ..AttributeSet::default()
    };
    let set = PointSet::new(frame(), PointBuffer::from_points(&pts), attrs).unwrap();
    with_mesh(&cube_points(-0.01, 0.01), &CUBE_TRIS, |n| {
        for m in Method::ALL {
            let mut prov = provenance(m, 0.004, ElementKind::Mesh);
            prov.max_angle_rad = 1.2;
            let p = DevParams::of(&prov);
            assert_eq!(p, DevParams { method: m, max_distance: 0.004, max_angle: 1.2 });
            let f = deviation_field(&set, n, prov, &BatchConfig { threads: 2, block: 64 }, &AtomicBool::new(false));
            let f = f.unwrap();
            let (mut valid, mut angle, mut beyond) = (0, 0, 0);
            for (i, (a, b)) in pts.iter().zip(&normals).enumerate() {
                match deviation(*a, Some(*b), n, &p).unwrap() {
                    DevResult::Valid(v) => {
                        valid += 1;
                        assert_eq!((f.status(i), f.values()[i].to_bits()), (Some(DevStatus::Valid), v.to_bits()));
                    }
                    r => {
                        angle += usize::from(r == ANGLE);
                        beyond += usize::from(r == BEYOND);
                        assert_eq!((f.status(i), f.values()[i].to_bits()), (Some(DevStatus::NoMatch), 0), "{r:?}");
                    }
                }
            }
            assert!(valid > 100 && angle > 100 && beyond > 100, "{valid} {angle} {beyond}");
        }
    });
}

// ------------------------------------------------------------------ refusals

#[test]
fn refusals() {
    both_plates(|n| {
        let p = [0.4, 0.3, 0.1];
        let code = |r: Result<DevResult, DevError>| r.unwrap_err().code();
        for d in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(code(deviation(p, None, n, &params(Method::Normal, d))), "scan.cmp.invalid_parameter");
        }
        for a in [-1e-9, 3.2, f64::NAN] {
            let p1 = DevParams { method: Method::Normal, max_distance: 1.0, max_angle: a };
            assert_eq!(code(deviation(p, None, n, &p1)), "scan.cmp.invalid_parameter");
        }
        let ok = params(Method::Shortest, 1.0);
        assert_eq!(code(deviation([f64::NAN, 0.0, 0.0], None, n, &ok)), "scan.cmp.non_finite");
        assert_eq!(code(deviation([1e80, 0.0, 0.0], None, n, &ok)), "scan.cmp.query_out_of_range");
        assert_eq!(code(deviation(p, Some([0.0; 3]), n, &ok)), "scan.cmp.invalid_normal");
        assert_eq!(code(deviation(p, Some([0.0, 0.0, 2.0]), n, &ok)), "scan.cmp.invalid_normal");

        let one = BatchConfig::default();
        let set = PointSet::from_points(frame(), &[p]).unwrap();
        let prov = || provenance(Method::Shortest, 1.0, n.kind());
        let run = |s: &PointSet, v: FieldProvenance, c: &BatchConfig, cancel: bool| {
            deviation_field(s, n, v, c, &AtomicBool::new(cancel)).unwrap_err()
        };
        let other = PointSet::from_points(FrameRef::from_bytes([8; 16]), &[p]).unwrap();
        assert_eq!(run(&other, prov(), &one, false).code(), "geo.frame.mismatch");
        let mut wrong = prov();
        wrong.nominal_kind = ElementKind::PointCloud;
        assert_eq!(run(&set, wrong, &one, false), DevError::InvalidParameter { name: "nominal_kind" });
        let mut wrong = prov();
        wrong.algorithm_id = AlgorithmId::parse(Method::Normal.algorithm()).unwrap();
        assert_eq!(run(&set, wrong, &one, false), DevError::InvalidParameter { name: "algorithm_id" });
        let mut wrong = prov();
        wrong.alignment_id.clear();
        assert_eq!(run(&set, wrong, &one, false).code(), "scan.cmp.invalid_parameter");
        let far = PointSet::from_points(frame(), &[p, p, [0.0, -1e80, 0.0]]).unwrap();
        assert_eq!(run(&far, prov(), &one, false), DevError::QueryOutOfRange { index: 2 });
        for (config, name) in [
            (BatchConfig { threads: 0, block: 64 }, "threads"),
            (BatchConfig { threads: 257, block: 64 }, "threads"),
            (BatchConfig { threads: 1, block: 65 }, "block"),
            (BatchConfig { threads: 1, block: 0 }, "block"),
        ] {
            assert_eq!(run(&set, prov(), &config, false), DevError::InvalidParameter { name });
        }
        assert_eq!(run(&set, prov(), &one, true), DevError::Cancelled);

        let none = PointSet::from_points(frame(), &[]).unwrap();
        assert!(deviation_field(&none, n, prov(), &one, &AtomicBool::new(false)).unwrap().is_empty());
    });
}

#[test]
fn shortest_open_actual_mesh_uses_winding_on_the_edge_and_vertex() {
    let points = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]];
    for (triangle, sign) in [([0, 1, 2], 1.), ([0, 2, 1], -1.)] {
        with_mesh(&points, &[triangle], |nominal| {
            let NominalRef::Mesh(target) = nominal else { panic!() };
            for z in [-0.00015, 0.00015] {
                for x in [0., 0.5] {
                    let p = [x, 0., z];
                    let actual = NominalRef::ActualMesh(target);
                    close(dev(p, actual, Method::Shortest), sign * z, "open actual");
                    close(dev(p, nominal, Method::Shortest), z.abs(), "nominal border remains unsigned");
                }
            }
        });
    }
}

/// The rim of a measured mesh is a part of it: right above it there is a value, beside it there is none, on an edge and
/// at a corner. `shortest` keeps the distance to the rim, with the sign of the winding.
#[test]
fn normal_open_actual_mesh_ends_at_its_rim() {
    let points = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]];
    with_mesh(&points, &[[0, 1, 2]], |nominal| {
        let NominalRef::Mesh(target) = nominal else { panic!() };
        let actual = NominalRef::ActualMesh(target);
        for z in [-0.00015, 0., 0.00015] {
            for x in [0., 0.5] {
                close(dev([x, 0., z], actual, Method::Normal), z, "above the rim");
                for beside in [1e-7, 1e-5, 1e-3] {
                    let p = [x - if x == 0. { beside } else { 0. }, -beside, z];
                    assert_eq!(dev(p, actual, Method::Normal), DevResult::NoMatch(NoMatchReason::OffEdge), "{p:?}");
                    assert!(matches!(dev(p, actual, Method::Shortest), DevResult::Valid(v) if v.abs() >= beside));
                }
            }
        }
    });
}

// ------------------------------------------------------------------ nearest points and lines (SCAN.CMP.CPT)

/// A line meets a sphere where the closed form says, at the side that faces as the line does.
#[test]
fn a_line_meets_a_sphere() {
    use fid_scan_cmp::dev::place::{crossing, nearest, Crossing};
    let body = sphere_body(1.0);
    let set = whole(&body);
    let n = NominalRef::Cad(&set);
    let least = 45f64.to_radians().cos();
    for d in [[0., 0., 1.], [0.6, 0., 0.8], [0.36, 0.48, 0.8]] {
        // Beside the line through the middle, along a direction across it.
        let side = [d[2], 0., -d[0]];
        let len = side.iter().map(|x| x * x).sum::<f64>().sqrt();
        for beside in [0., 0.2, 0.5, 0.7] {
            let from = [0, 1, 2].map(|k| 0.9 * d[k] + beside * side[k] / len);
            let up = (1. - beside * beside).sqrt();
            let Crossing::At(t) = crossing(from, d, n, [-0.5, 0.5], least).unwrap() else { panic!("{d:?} {beside}") };
            assert!((t - (up - 0.9)).abs() < 3e-6, "{d:?} {beside}: {t}");
            let near = nearest(from, n, 10.).unwrap().unwrap();
            let r = (0.81 + beside * beside).sqrt();
            assert!((near.distance - (r - 1.)).abs() < 1e-7, "{near:?}");
            assert!((0..3).all(|k| (near.foot[k] - from[k] / r).abs() < 1e-7), "{near:?}");
        }
        // Steeper than allowed, on the far side, out of reach.
        let at = |beside: f64, up: f64| [0, 1, 2].map(|k| up * d[k] + beside * side[k] / len);
        assert_eq!(crossing(at(0.8, 0.6), d, n, [-0.5, 0.5], least).unwrap(), Crossing::Nothing);
        assert_eq!(crossing(at(0., -1.), d, n, [-0.5, 0.5], least).unwrap(), Crossing::Nothing);
        assert_eq!(crossing(at(0., 0.4), d, n, [-0.5, 0.5], least).unwrap(), Crossing::Nothing);
    }
}

/// Between two levels a line meets the nearer one, on a mesh and on CAD faces alike.
#[test]
fn a_line_meets_the_nearer_face_of_a_cube() {
    use fid_scan_cmp::dev::place::{crossing, Crossing};
    let body = cube_body(0.0, 1.0);
    let set = whole(&body);
    let check = |n: NominalRef<'_, '_>| {
        for (z, least, want) in [
            (0.9, 0.7, Some(0.1)),
            (0.3, 0.7, Some(0.7)),
            (0.3, -1., Some(-0.3)),
            (1.4, 0.7, Some(-0.4)),
            (-0.2, 0.7, None),
        ] {
            let found = crossing([0.41, 0.37, z], [0., 0., 1.], n, [-0.8, 0.8], least).unwrap();
            match (found, want) {
                (Crossing::At(t), Some(w)) => assert!((t - w).abs() < 3e-6, "{z}: {t}"),
                (Crossing::Nothing, None) => {}
                _ => panic!("{z} {least}: {found:?}"),
            }
        }
    };
    check(NominalRef::Cad(&set));
    with_mesh(&cube_points(0., 1.), &CUBE_TRIS, check);
}
