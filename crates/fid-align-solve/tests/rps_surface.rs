//! ALN.RPS.VECTOR.SURF acceptance criteria AC-1 to AC-4 plus REQ-001, REQ-002, REQ-004 and
//! every refusal.
//!
//! Expected values come from outside this crate:
//!
//! - AC-1, AC-2: `fixtures/aln/rps/vector/panel_mesh.json`, written by the independent Python
//!   reference `make_panel_mesh.py` next to it: an analytic sheet-metal panel (skin
//!   z = x^2 / 2 with two planar flanges) tessellated with its vertices on the surface, placed
//!   by an exact rational rigid motion (about 0.1 degree and 0.9 mm), ten vector points (eight
//!   locked) and three more for the misses case, the expected pose (the inverse placement) and
//!   each point's exact rational line-triangle intersection at that pose (the deviation, the
//!   triangles met at the nearest `|s|`, or `no_intersection`). Never from running this crate.
//! - The tie, the search-length boundary and the refusals are hand-labelled from the leaf's
//!   rules on a unit square of two triangles.
//! - AC-4: the same run on 1, 3 and 8 threads, compared bit for bit.
//!
//! AC-1 is met with the default for surfaces, 1e-9 m (D-091).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_align_solve::{
    solve_vector_points, Counterpart, DeviationProvider, MeasuredSource, PointStatus, SourceRef, SurfError,
    SurfaceOutcome, SurfaceParams, SurfaceProvider, SurfaceProvisional, ThresholdBasis, VectorError, VectorOutput,
    VectorParams, VectorPoint, VectorStatus, DEFAULT_SEARCH_LENGTH_M, MAX_VECTOR_POINTS, NO_INTERSECTION,
    SURFACE_BLOCK, SURFACE_DETERMINISM, SURFACE_SIDE_EFFECT,
};
use fid_geo_dist::{MeshTarget, SignTarget};
use fid_geo_frame::{Rigid, Transform};
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::{FrameRef, Mesh, PointSet};
use fid_kci::kci::{to_hex, Sha256};
use fid_types::{Determinism, SideEffect};

type V3 = [f64; 3];
type M3 = [[f64; 3]; 3];

/// AC-1: the locked deviations of the noise-free panel (REQ-ALN.RPS.VECTOR-005).
const LOCKED_TOL: f64 = 1e-9;
/// Pose entries and deviations against the exact construction.
const EXACT_TOL: f64 = 1e-12;
/// The caller-tightened change threshold of the fixture runs. The default 1e-6 m stops before
/// AC-1's 1e-9 m on this panel (pinned in `ac1_at_the_default_for_surfaces`).
const THRESHOLD: f64 = 1e-13;

// ------------------------------------------------------------------ a small JSON reader

#[derive(Debug, Clone, PartialEq)]
enum J {
    Bool(bool),
    Num(String),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

struct P<'a> {
    b: &'a [u8],
    i: usize,
}

impl P<'_> {
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\n' | b'\r' | b'\t') {
            self.i += 1;
        }
    }

    fn lit(&mut self, word: &[u8]) {
        assert_eq!(&self.b[self.i..self.i + word.len()], word);
        self.i += word.len();
    }

    fn value(&mut self) -> J {
        self.ws();
        match self.b[self.i] {
            b'{' => {
                self.i += 1;
                let mut out: Vec<(String, J)> = Vec::new();
                self.ws();
                if self.b[self.i] == b'}' {
                    self.i += 1;
                    return J::Obj(out);
                }
                loop {
                    let J::Str(k) = self.value() else { panic!("object key") };
                    assert!(out.iter().all(|(o, _)| *o != k), "duplicate key {k}");
                    self.ws();
                    assert_eq!(self.b[self.i], b':');
                    self.i += 1;
                    let v = self.value();
                    out.push((k, v));
                    self.ws();
                    let c = self.b[self.i];
                    self.i += 1;
                    match c {
                        b',' => continue,
                        b'}' => return J::Obj(out),
                        _ => panic!("bad object at {}", self.i),
                    }
                }
            }
            b'[' => {
                self.i += 1;
                let mut out = Vec::new();
                self.ws();
                if self.b[self.i] == b']' {
                    self.i += 1;
                    return J::Arr(out);
                }
                loop {
                    out.push(self.value());
                    self.ws();
                    let c = self.b[self.i];
                    self.i += 1;
                    match c {
                        b',' => continue,
                        b']' => return J::Arr(out),
                        _ => panic!("bad array at {}", self.i),
                    }
                }
            }
            b'"' => {
                self.i += 1;
                let start = self.i;
                while self.b[self.i] != b'"' {
                    assert_ne!(self.b[self.i], b'\\', "escapes are not used by the fixture");
                    self.i += 1;
                }
                let s = std::str::from_utf8(&self.b[start..self.i]).unwrap().to_string();
                self.i += 1;
                J::Str(s)
            }
            b't' => {
                self.lit(b"true");
                J::Bool(true)
            }
            b'f' => {
                self.lit(b"false");
                J::Bool(false)
            }
            _ => {
                let start = self.i;
                while self.i < self.b.len() && matches!(self.b[self.i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
                {
                    self.i += 1;
                }
                J::Num(std::str::from_utf8(&self.b[start..self.i]).unwrap().to_string())
            }
        }
    }
}

impl J {
    fn at(&self, key: &str) -> &J {
        match self {
            J::Obj(m) => m.iter().find(|(k, _)| k == key).map(|(_, v)| v).unwrap_or_else(|| panic!("missing {key}")),
            _ => panic!("not an object"),
        }
    }

    fn get(&self, key: &str) -> Option<&J> {
        match self {
            J::Obj(m) => m.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => panic!("not an object"),
        }
    }

    fn arr(&self) -> &[J] {
        match self {
            J::Arr(v) => v,
            _ => panic!("not an array"),
        }
    }

    fn f(&self) -> f64 {
        match self {
            J::Num(s) => s.parse().unwrap(),
            _ => panic!("not a number: {self:?}"),
        }
    }

    fn u(&self) -> u64 {
        match self {
            J::Num(s) => s.parse().unwrap(),
            _ => panic!("not an integer: {self:?}"),
        }
    }

    fn b(&self) -> bool {
        match self {
            J::Bool(b) => *b,
            _ => panic!("not a bool"),
        }
    }

    fn s(&self) -> &str {
        match self {
            J::Str(s) => s,
            _ => panic!("not a string"),
        }
    }

    fn f3(&self) -> V3 {
        let a = self.arr();
        assert_eq!(a.len(), 3);
        [a[0].f(), a[1].f(), a[2].f()]
    }
}

fn load() -> J {
    let rel = "aln/rps/vector/panel_mesh.json";
    let text = std::fs::read(format!("{}/fixtures/{rel}", fid_testkit::WORKSPACE_ROOT)).unwrap();
    let mut p = P { b: &text, i: 0 };
    let v = p.value();
    p.ws();
    assert_eq!(p.i, text.len(), "trailing bytes in {rel}");
    v
}

// ------------------------------------------------------------------ the fixture

fn frame() -> FrameRef {
    FrameRef::from_bytes([7; 16])
}

struct Panel {
    mesh: Mesh,
    bvh: PrimitiveBvh,
    points: Vec<VectorPoint>,
    extra: Vec<VectorPoint>,
    search: f64,
    rotation: M3,
    translation: V3,
    expected: J,
}

fn rows(j: &J) -> Vec<VectorPoint> {
    j.arr()
        .iter()
        .map(|p| VectorPoint {
            name: p.at("name").s().to_string(),
            nominal: p.at("nominal").f3(),
            vector: p.at("vector").f3(),
            locked: p.at("locked").b(),
            source: SourceRef::Surface(1),
        })
        .collect()
}

fn panel() -> Panel {
    let fx = load();
    let verts: Vec<V3> = fx.at("vertices").arr().iter().map(J::f3).collect();
    let tris: Vec<[u64; 3]> = fx
        .at("triangles")
        .arr()
        .iter()
        .map(|t| {
            let a = t.arr();
            [a[0].u(), a[1].u(), a[2].u()]
        })
        .collect();
    let mesh = Mesh::from_points(frame(), &verts, &tris).unwrap();
    let payload: Vec<u64> = (0..tris.len() as u64).collect();
    let bvh = PrimitiveBvh::build(&mesh, &payload, 1).unwrap();
    let r = fx.at("expected_rotation").arr();
    Panel {
        mesh,
        bvh,
        points: rows(fx.at("points")),
        extra: rows(fx.at("extra_points")),
        search: fx.at("search_length_m").f(),
        rotation: [r[0].f3(), r[1].f3(), r[2].f3()],
        translation: fx.at("expected_translation").f3(),
        expected: fx.at("expected").clone(),
    }
}

fn vparams() -> VectorParams {
    VectorParams::new(THRESHOLD, 50).unwrap()
}

fn check_pose(out: &VectorOutput, p: &Panel) {
    let pose = out.final_pose().unwrap().pose();
    for (i, (row, want_row)) in pose.r().iter().zip(&p.rotation).enumerate() {
        for (j, (x, want)) in row.iter().zip(want_row).enumerate() {
            assert!((x - want).abs() <= EXACT_TOL, "R[{i}][{j}] {x} vs {want}");
        }
    }
    for (i, (x, want)) in pose.t().iter().zip(&p.translation).enumerate() {
        assert!((x - want).abs() <= EXACT_TOL, "t[{i}] {x} vs {want}");
    }
}

/// Checks every point of `out` and of the provider's last batch against `expected`.
fn check_points(out: &VectorOutput, provider: &SurfaceProvider<'_, '_>, points: &[VectorPoint], expected: &J) {
    let exp = expected.arr();
    assert_eq!(exp.len(), points.len());
    assert_eq!(out.points().len(), points.len());
    let eval = provider.last_evaluation().unwrap();
    assert_eq!(eval.results().len(), points.len());
    assert_eq!(eval.refused(), 0);
    let mut misses = 0;
    for (i, ((e, r), p)) in exp.iter().zip(out.points()).zip(points).enumerate() {
        assert_eq!(e.at("name").s(), p.name);
        assert_eq!(r.index, i as u64);
        match e.at("status").s() {
            "hit" => {
                let want = e.at("deviation").f();
                let got = r.deviation_m.unwrap();
                assert!((got - want).abs() <= EXACT_TOL, "{}: deviation {got} vs {want}", p.name);
                if p.locked {
                    assert_eq!(r.status, PointStatus::Locked, "{}", p.name);
                    assert!(got.abs() <= LOCKED_TOL, "{}: locked deviation {got}", p.name);
                } else {
                    assert_eq!(r.status, PointStatus::NotLocked, "{}", p.name);
                }
                let Ok(SurfaceOutcome::Hit(h)) = eval.results()[i] else { panic!("{}: not a hit", p.name) };
                let tris: Vec<u64> = e.at("triangles").arr().iter().map(J::u).collect();
                assert!(tris.contains(&h.triangle), "{}: triangle {} not in {tris:?}", p.name, h.triangle);
                if e.at("interior").b() {
                    assert_eq!(h.triangle, tris[0], "{}", p.name);
                    assert_eq!(h.ties, 0, "{}", p.name);
                }
                // The counterpart moved by the pose is the nominal point plus the deviation along
                // the vector (the hit is on the carried line).
                let off = r.offset_m.unwrap();
                for (o, v) in off.iter().zip(&p.vector) {
                    assert!((o - got * v).abs() <= EXACT_TOL, "{}: offset {off:?}", p.name);
                }
            }
            "no_intersection" => {
                misses += 1;
                assert_eq!(
                    r.status,
                    PointStatus::Excluded(fid_align_solve::RejectReason::new(NO_INTERSECTION).unwrap())
                );
                assert_eq!(r.status.code(), NO_INTERSECTION);
                assert!(r.deviation_m.is_none() && r.offset_m.is_none(), "{}", p.name);
                assert_eq!(eval.results()[i], Ok(SurfaceOutcome::NoIntersection), "{}", p.name);
                assert!(out.excluded().contains(&(i as u64)), "{}", p.name);
            }
            s => panic!("status {s}"),
        }
        assert_eq!(e.get("deviation").is_some(), e.at("status").s() == "hit");
    }
    assert_eq!(eval.no_intersection(), misses);
    assert_eq!(out.excluded().len(), misses);
}

fn run(p: &Panel, points: &[VectorPoint], threads: usize) -> (VectorOutput, Vec<u8>) {
    let target = SignTarget::new(MeshTarget::new(&p.mesh, &p.bvh).unwrap()).unwrap();
    let params = SurfaceParams::new(p.search, threads).unwrap();
    let provider = SurfaceProvider::new(MeasuredSource::Mesh(&target), frame(), points, &params).unwrap();
    let out = solve_vector_points(points, &provider, &vparams(), &Rigid::IDENTITY).unwrap();
    let eval = provider.last_evaluation().unwrap();
    let mut bytes = Vec::new();
    for r in eval.results() {
        match r {
            Ok(SurfaceOutcome::Hit(h)) => {
                bytes.push(1);
                for x in h.counterpart {
                    bytes.extend_from_slice(&x.to_bits().to_le_bytes());
                }
                bytes.extend_from_slice(&h.signed_distance.to_bits().to_le_bytes());
                bytes.extend_from_slice(&h.triangle.to_le_bytes());
                bytes.extend_from_slice(&h.ties.to_le_bytes());
            }
            Ok(SurfaceOutcome::NoIntersection) => bytes.push(0),
            Err(e) => panic!("refused: {}", e.code()),
        }
    }
    (out, bytes)
}

/// Every output bit of a run: pose, deviations, offsets, statuses, report and history
/// digests, iteration count.
fn fingerprint(out: &VectorOutput) -> String {
    let mut h = Sha256::new();
    let pose = out.final_pose().unwrap().pose();
    for row in pose.r() {
        for x in row {
            h.update(&x.to_bits().to_le_bytes());
        }
    }
    for x in pose.t() {
        h.update(&x.to_bits().to_le_bytes());
    }
    for r in out.points() {
        if let Some(d) = r.deviation_m {
            h.update(&d.to_bits().to_le_bytes());
        }
        if let Some(o) = r.offset_m {
            for x in o {
                h.update(&x.to_bits().to_le_bytes());
            }
        }
        h.update(r.status.code().as_bytes());
    }
    h.update(out.report().digest().as_str().as_bytes());
    h.update(out.history().digest().as_str().as_bytes());
    h.update(&out.last_iteration().to_le_bytes());
    to_hex(&h.finish())
}

// ------------------------------------------------------------------ AC-1

/// AC-1 with a caller-tightened change threshold (1e-13 m): this shows the provider and loop
/// reach AC-1's 1e-9 m when the caller tightens the threshold. It does not meet AC-1 as
/// written (that names no threshold, so the defaults apply: see
/// `ac1_at_the_default_for_surfaces`).
#[test]
fn ac1_panel_converges_with_a_tightened_threshold() {
    let p = panel();
    assert_eq!(p.points.len(), 10);
    assert_eq!(p.points.iter().filter(|q| q.locked).count(), 8);
    assert_eq!(p.search, DEFAULT_SEARCH_LENGTH_M);
    let target = SignTarget::new(MeshTarget::new(&p.mesh, &p.bvh).unwrap()).unwrap();
    let params = SurfaceParams::new(p.search, 1).unwrap();
    let provider = SurfaceProvider::new(MeasuredSource::Mesh(&target), frame(), &p.points, &params).unwrap();
    assert!(provider.provisional().is_empty(), "a caller-set search length rests on no default");
    let out = solve_vector_points(&p.points, &provider, &vparams(), &Rigid::IDENTITY).unwrap();
    assert_eq!(out.status(), VectorStatus::Converged);
    check_pose(&out, &p);
    check_points(&out, &provider, &p.points, p.expected.at("panel"));
    // REQ-001: the counterparts were re-evaluated at every state, one batch per distinct pose.
    let states = out.iterations().len() as u64;
    assert!(out.last_iteration() >= 2, "the counterparts slide along the skin: more than one solve");
    assert!((2..=states).contains(&provider.batches()), "{} batches, {states} states", provider.batches());
    // The pose the last batch was computed at is the returned one.
    assert_eq!(*provider.last_evaluation().unwrap().pose(), out.final_pose().unwrap().pose());
}

// ------------------------------------------------------------------ AC-2 (REQ-002)

#[test]
fn ac2_points_without_intersection_are_excluded() {
    let p = panel();
    let mut points = p.points.clone();
    points.extend(p.extra.iter().cloned());
    assert_eq!(points.len(), 13);
    let (out, _) = run(&p, &points, 1);
    assert_eq!(out.status(), VectorStatus::Converged);
    // m1 (locked, 6 mm from the mesh) and m2 (its line misses the mesh) are excluded; the
    // remaining locks still fix the pose; m3 (inside the skin) is found behind it.
    check_pose(&out, &p);
    assert_eq!(out.excluded(), &[10, 11]);
    let target = SignTarget::new(MeshTarget::new(&p.mesh, &p.bvh).unwrap()).unwrap();
    let params = SurfaceParams::new(p.search, 1).unwrap();
    let provider = SurfaceProvider::new(MeasuredSource::Mesh(&target), frame(), &points, &params).unwrap();
    let out = solve_vector_points(&points, &provider, &vparams(), &Rigid::IDENTITY).unwrap();
    check_points(&out, &provider, &points, p.expected.at("misses"));
    let m3 = &out.points()[12];
    assert!(m3.deviation_m.unwrap() > 0.0, "REQ-001: the nearest intersection on either side");
}

// ------------------------------------------------------------------ AC-3 (REQ-003)

#[test]
fn ac3_point_cloud_source_is_refused() {
    let p = panel();
    let cloud = PointSet::from_points(frame(), &[[0.0, 0.0, 0.0], [0.1, 0.0, 0.0]]).unwrap();
    let err =
        SurfaceProvider::new(MeasuredSource::Cloud(&cloud), frame(), &p.points, &SurfaceParams::DEFAULT).unwrap_err();
    assert_eq!(err, SurfError::SurfaceSourceRequiresMesh);
    assert_eq!(err.code(), "surface_source_requires_mesh");
    // Checked before anything else: another frame and no points do not displace it.
    let other = PointSet::from_points(FrameRef::from_bytes([9; 16]), &[[0.0; 3]]).unwrap();
    let err = SurfaceProvider::new(MeasuredSource::Cloud(&other), frame(), &[], &SurfaceParams::DEFAULT).unwrap_err();
    assert_eq!(err.code(), "surface_source_requires_mesh");
    assert_eq!(err.to_string(), "surface_source_requires_mesh");
}

// ------------------------------------------------------------------ AC-4 (REQ-005)

#[test]
fn ac4_byte_identical_for_any_thread_count() {
    let p = panel();
    let mut points = p.points.clone();
    points.extend(p.extra.iter().cloned());
    let (a, ea) = run(&p, &points, 1);
    let (b, eb) = run(&p, &points, 8);
    let (c, ec) = run(&p, &points, 3);
    assert_eq!(fingerprint(&a), fingerprint(&b));
    assert_eq!(fingerprint(&a), fingerprint(&c));
    assert_eq!(a, b);
    assert_eq!(ea, eb);
    assert_eq!(ea, ec);
    // More than one block of the worker queue.
    let mut many = Vec::new();
    for k in 0..(2 * SURFACE_BLOCK + 5) {
        let mut q = points[k % points.len()].clone();
        q.name = format!("p{k}");
        many.push(q);
    }
    let (a, ea) = run(&p, &many, 1);
    let (b, eb) = run(&p, &many, 8);
    assert_eq!(fingerprint(&a), fingerprint(&b));
    assert_eq!(ea, eb);
    assert_eq!(SURFACE_DETERMINISM, Determinism::D0);
    assert_eq!(SURFACE_SIDE_EFFECT, SideEffect::R1);
}

// ------------------------------------------------------------------ a unit square

/// The unit square in z = 0 as two triangles split along the diagonal x = y: triangle 0 below
/// it (y < x), triangle 1 above.
fn square() -> (Mesh, PrimitiveBvh) {
    let verts = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]];
    let tris = [[0, 1, 2], [0, 2, 3]];
    let mesh = Mesh::from_points(frame(), &verts, &tris).unwrap();
    let bvh = PrimitiveBvh::build(&mesh, &[0, 1], 1).unwrap();
    (mesh, bvh)
}

fn pt(name: &str, nominal: V3, vector: V3) -> VectorPoint {
    VectorPoint { name: name.to_string(), nominal, vector, locked: true, source: SourceRef::Surface(1) }
}

fn hit(o: &Result<SurfaceOutcome, fid_align_solve::ProviderError>) -> fid_align_solve::SurfaceHit {
    match o {
        Ok(SurfaceOutcome::Hit(h)) => *h,
        other => panic!("not a hit: {other:?}"),
    }
}

#[test]
fn req004_tie_goes_to_the_lowest_triangle_and_is_reported() {
    let (mesh, bvh) = square();
    let target = SignTarget::new(MeshTarget::new(&mesh, &bvh).unwrap()).unwrap();
    let points = [
        pt("diag", [0.5, 0.5, 1.0 / 1024.0], [0.0, 0.0, 1.0]),
        pt("upper", [0.25, 0.75, -1.0 / 1024.0], [0.0, 0.0, 1.0]),
    ];
    let provider =
        SurfaceProvider::new(MeasuredSource::Mesh(&target), frame(), &points, &SurfaceParams::DEFAULT).unwrap();
    assert_eq!(provider.provisional(), vec![SurfaceProvisional::DefaultSearchLength], "D-045");
    assert_eq!(SurfaceProvisional::DefaultSearchLength.as_str(), "default_search_length");
    let eval = provider.evaluate(&Rigid::IDENTITY).unwrap();
    let d = hit(&eval.results()[0]);
    assert_eq!((d.triangle, d.ties), (0, 1), "the diagonal is met by both triangles at the same |s|");
    assert_eq!(d.counterpart, [0.5, 0.5, 0.0]);
    assert_eq!(d.signed_distance, -1.0 / 1024.0, "behind the point along +z (REQ-001: either sign)");
    let u = hit(&eval.results()[1]);
    assert_eq!((u.triangle, u.ties), (1, 0));
    assert_eq!(u.signed_distance, 1.0 / 1024.0);
    assert_eq!(eval.tied_points(), 1);
    assert_eq!(eval.no_intersection(), 0);
    assert_eq!(eval.refused(), 0);
    // Through the trait, the counterparts are the feet.
    assert_eq!(provider.counterpart(0, &Rigid::IDENTITY).unwrap(), Counterpart::At([0.5, 0.5, 0.0]));
    assert_eq!(provider.batches(), 1);
    assert_eq!(provider.counterpart(1, &Rigid::IDENTITY).unwrap(), Counterpart::At([0.25, 0.75, 0.0]));
    assert_eq!(provider.batches(), 1, "the same pose reuses its batch");
    assert_eq!(provider.last_evaluation().unwrap(), eval);
}

#[test]
fn req001_pose_carries_the_line_and_the_search_length_is_inclusive() {
    let (mesh, bvh) = square();
    let target = SignTarget::new(MeshTarget::new(&mesh, &bvh).unwrap()).unwrap();
    // A dyadic search length, so the computed distance of the first point is exact.
    let s: f64 = 1.0 / 256.0;
    let beyond = f64::from_bits(s.to_bits() + 1);
    let points = [
        pt("at", [0.25, 0.125, s], [0.0, 0.0, 1.0]),
        pt("beyond", [0.25, 0.125, beyond], [0.0, 0.0, 1.0]),
        pt("off", [2.0, 0.5, 0.0], [0.0, 0.0, 1.0]),
        pt("parallel", [0.5, 0.25, 0.0], [1.0, 0.0, 0.0]),
    ];
    let params = SurfaceParams::new(s, 1).unwrap();
    let provider = SurfaceProvider::new(MeasuredSource::Mesh(&target), frame(), &points, &params).unwrap();
    let eval = provider.evaluate(&Rigid::IDENTITY).unwrap();
    let at = hit(&eval.results()[0]);
    assert_eq!(at.signed_distance, -s, "exactly the search length is within it");
    assert_eq!(eval.results()[1], Ok(SurfaceOutcome::NoIntersection), "one ulp beyond is not");
    assert_eq!(eval.results()[2], Ok(SurfaceOutcome::NoIntersection), "the line misses the mesh");
    // A line in the plane of the triangles meets them only edge-on (det 0): no intersection.
    assert_eq!(eval.results()[3], Ok(SurfaceOutcome::NoIntersection));
    assert_eq!(eval.no_intersection(), 3);
    let excluded = provider.counterpart(1, &Rigid::IDENTITY).unwrap();
    let Counterpart::Excluded(reason) = excluded else { panic!("not excluded") };
    assert_eq!(reason.as_str(), NO_INTERSECTION);
    // A pose that maps data to the parent frame by -1 mm in z: the line is carried up by
    // 1 mm into the data frame, so the point "at" is now beyond the search length.
    let down = Rigid::new([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], [0.0, 0.0, -0.001]).unwrap();
    let carried = provider.evaluate(&down).unwrap();
    assert_eq!(carried.results()[0], Ok(SurfaceOutcome::NoIntersection));
    assert_eq!(carried.pose(), &down);
    // A rotation about z by 90 degrees (exact): parent = (-y, x, z) of data, so the carried
    // origin is R^T n = (n_y, -n_x, n_z).
    let rz = Rigid::new([[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]], [0.0; 3]).unwrap();
    let pts = [pt("r", [-0.5, 0.25, 0.001], [0.0, 0.0, 1.0])];
    let provider = SurfaceProvider::new(MeasuredSource::Mesh(&target), frame(), &pts, &SurfaceParams::DEFAULT).unwrap();
    let h = hit(&provider.evaluate(&rz).unwrap().results()[0]);
    assert_eq!(h.counterpart, [0.25, 0.5, 0.0]);
    assert_eq!((h.triangle, h.ties), (1, 0));
    assert_eq!(provider.evaluate(&Rigid::IDENTITY).unwrap().results()[0], Ok(SurfaceOutcome::NoIntersection));
}

// ------------------------------------------------------------------ refusals

fn square_points() -> Vec<VectorPoint> {
    vec![pt("a", [0.25, 0.125, 0.001], [0.0, 0.0, 1.0]), pt("b", [0.75, 0.5, 0.001], [0.0, 0.0, 1.0])]
}

fn build_err(target: &SignTarget<'_>, data: FrameRef, points: &[VectorPoint], params: &SurfaceParams) -> SurfError {
    SurfaceProvider::new(MeasuredSource::Mesh(target), data, points, params).unwrap_err()
}

#[test]
fn construction_refusals_in_order() {
    let (mesh, bvh) = square();
    let target = SignTarget::new(MeshTarget::new(&mesh, &bvh).unwrap()).unwrap();
    let ok = square_points();
    let d = SurfaceParams::DEFAULT;
    // 2. frame.
    let e = build_err(&target, FrameRef::from_bytes([9; 16]), &[], &d);
    assert_eq!(e.code(), "frame_mismatch");
    assert!(e.to_string().starts_with("frame_mismatch ("));
    // 4. points.
    let e = build_err(&target, frame(), &[], &d);
    assert_eq!(e, SurfError::NoPoints);
    assert_eq!(e.to_string(), "no_points");
    let many = vec![ok[0].clone(); MAX_VECTOR_POINTS + 1];
    let e = build_err(&target, frame(), &many, &d);
    assert_eq!(e, SurfError::InputLimit { count: MAX_VECTOR_POINTS + 1, max: MAX_VECTOR_POINTS });
    assert_eq!(e.code(), "input_limit");
    assert!(e.to_string().contains("at most"));
    // 5. per point, in index order.
    let mut p = ok.clone();
    p[1].source = SourceRef::Hit(0);
    let e = build_err(&target, frame(), &p, &d);
    assert_eq!(e, SurfError::InvalidSurfaceSource { index: 1, reason: "not_a_surface" });
    assert_eq!(e.code(), "invalid_surface_source");
    assert_eq!(e.to_string(), "invalid_surface_source (point 1: not_a_surface)");
    let mut p = ok.clone();
    p[1].source = SourceRef::Surface(2);
    let e = build_err(&target, frame(), &p, &d);
    assert_eq!(e, SurfError::InvalidSurfaceSource { index: 1, reason: "mixed_surfaces" });
    let mut p = ok.clone();
    p[0].nominal[2] = f64::NAN;
    p[1].source = SourceRef::Hit(0);
    let e = build_err(&target, frame(), &p, &d);
    assert_eq!(e, SurfError::NanInput { index: 0, field: "nominal" }, "point 0 is checked before point 1");
    assert_eq!(e.code(), "nan_input");
    let mut p = ok.clone();
    p[1].vector[0] = f64::INFINITY;
    let e = build_err(&target, frame(), &p, &d);
    assert_eq!(e, SurfError::NanInput { index: 1, field: "vector" });
    assert_eq!(e.to_string(), "nan_input (point 1: vector)");
    let mut p = ok.clone();
    p[1].vector = [0.0, -0.0, 0.0];
    let e = build_err(&target, frame(), &p, &d);
    assert_eq!(e, SurfError::ZeroVector { index: 1 });
    assert_eq!(e.code(), "zero_vector");
    assert_eq!(e.to_string(), "zero_vector (point 1)");
    // 6. resolution: relative (coordinates of about 1 m) and absolute floors.
    let tiny = SurfaceParams::new(1e-14, 1).unwrap();
    let e = build_err(&target, frame(), &ok, &tiny);
    let SurfError::SearchLengthBelowResolution { search_length, floor } = e else { panic!("{e:?}") };
    assert_eq!(search_length, 1e-14);
    assert_eq!(floor, fid_align_solve::THRESHOLD_REL, "2^-44 times the largest coordinate, 1");
    assert_eq!(e.code(), "search_length_below_resolution");
    assert!(e.to_string().contains("below the floor"));
    let micro_mesh =
        Mesh::from_points(frame(), &[[0.0, 0.0, 0.0], [1e-20, 0.0, 0.0], [0.0, 1e-20, 0.0]], &[[0, 1, 2]]).unwrap();
    let micro_bvh = PrimitiveBvh::build(&micro_mesh, &[0], 1).unwrap();
    let micro = SignTarget::new(MeshTarget::new(&micro_mesh, &micro_bvh).unwrap()).unwrap();
    let pts = [pt("m", [1e-21, 1e-21, 1e-21], [0.0, 0.0, 1.0])];
    let e = build_err(&micro, frame(), &pts, &SurfaceParams::new(1e-16, 1).unwrap());
    assert_eq!(
        e,
        SurfError::SearchLengthBelowResolution { search_length: 1e-16, floor: fid_align_solve::THRESHOLD_FLOOR_M }
    );
    // At the floor exactly is accepted.
    let at = SurfaceParams::new(fid_align_solve::THRESHOLD_FLOOR_M, 1).unwrap();
    assert!(SurfaceProvider::new(MeasuredSource::Mesh(&micro), frame(), &pts, &at).is_ok());
    // An unreferenced far vertex counts too.
    let far_mesh =
        Mesh::from_points(frame(), &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1e6, 0.0, 0.0]], &[[0, 1, 2]])
            .unwrap();
    let far_bvh = PrimitiveBvh::build(&far_mesh, &[0], 1).unwrap();
    let far = SignTarget::new(MeshTarget::new(&far_mesh, &far_bvh).unwrap()).unwrap();
    let e = build_err(&far, frame(), &ok, &SurfaceParams::new(1e-9, 1).unwrap());
    assert_eq!(e.code(), "search_length_below_resolution");
}

#[test]
fn params_refusals_and_defaults() {
    assert_eq!(DEFAULT_SEARCH_LENGTH_M, 0.005);
    let d = SurfaceParams::default();
    assert_eq!(d, SurfaceParams::DEFAULT);
    assert_eq!((d.search_length_m(), d.threads(), d.basis()), (0.005, 1, ThresholdBasis::DefaultUnverified));
    let d8 = d.with_threads(8).unwrap();
    assert_eq!((d8.threads(), d8.basis()), (8, ThresholdBasis::DefaultUnverified), "the basis is kept");
    let c = SurfaceParams::new(0.002, 256).unwrap();
    assert_eq!((c.search_length_m(), c.threads(), c.basis()), (0.002, 256, ThresholdBasis::Caller));
    for v in [0.0, -0.0, -1e-3, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let e = SurfaceParams::new(v, 1).unwrap_err();
        assert_eq!(e.code(), "invalid_search_length", "{v}");
        assert!(e.to_string().starts_with("invalid_search_length ("));
    }
    for t in [0, 257] {
        let e = SurfaceParams::new(0.001, t).unwrap_err();
        assert_eq!(e, SurfError::InvalidThreads { threads: t });
        assert_eq!(e.code(), "invalid_threads");
        assert_eq!(e.to_string(), format!("invalid_threads ({t} not in 1..=256)"));
        assert_eq!(d.with_threads(t).unwrap_err(), SurfError::InvalidThreads { threads: t });
    }
    // The search length is checked before the threads.
    assert_eq!(SurfaceParams::new(0.0, 0).unwrap_err().code(), "invalid_search_length");
}

#[test]
fn provider_errors_are_attributed_to_their_point() {
    let (mesh, bvh) = square();
    let target = SignTarget::new(MeshTarget::new(&mesh, &bvh).unwrap()).unwrap();
    let ok = square_points();
    let provider = SurfaceProvider::new(MeasuredSource::Mesh(&target), frame(), &ok, &SurfaceParams::DEFAULT).unwrap();
    assert_eq!(provider.len(), 2);
    assert!(!provider.is_empty());
    assert!(format!("{provider:?}").starts_with("SurfaceProvider"));
    // An index beyond the points, before any work.
    assert_eq!(provider.counterpart(2, &Rigid::IDENTITY).unwrap_err().code(), "point_out_of_range");
    assert_eq!(provider.batches(), 0);
    assert!(provider.last_evaluation().is_none());
    // A carried origin that overflows: n - t = -1e308 - 1e308.
    let mut p = ok.clone();
    p[1].nominal = [-1e308, 0.5, 0.0];
    let params = SurfaceParams::new(1e300, 2).unwrap();
    let provider = SurfaceProvider::new(MeasuredSource::Mesh(&target), frame(), &p, &params).unwrap();
    let shift = Rigid::new([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], [1e308, 0.0, 0.0]).unwrap();
    let eval = provider.evaluate(&shift).unwrap();
    assert_eq!(eval.results()[1].unwrap_err().code(), "line_not_finite");
    assert_eq!(eval.refused(), 2, "point 0 is carried to -1e308: beyond 2^250 m");
    assert_eq!(eval.results()[0].unwrap_err().code(), "query_out_of_range");
    // In the loop, a refusal is reported for the point that caused it, not the first point.
    let mut p = ok.clone();
    p.push(pt("c", [0.5, 0.125, 0.001], [0.0, 0.0, 1.0]));
    p.push(pt("far", [1e80, 0.5, 0.0], [0.0, 0.0, 1.0]));
    let params = SurfaceParams::new(1e70, 1).unwrap();
    let provider = SurfaceProvider::new(MeasuredSource::Mesh(&target), frame(), &p, &params).unwrap();
    let err = solve_vector_points(&p, &provider, &VectorParams::DEFAULT, &Rigid::IDENTITY).unwrap_err();
    let VectorError::Provider { iteration, point, error } = err else { panic!("{err:?}") };
    assert_eq!((iteration, point, error.code()), (0, 3, "query_out_of_range"));
    let last = provider.last_evaluation().unwrap();
    assert!(last.results()[..3].iter().all(|r| r.is_ok()));
    assert_eq!(last.refused(), 1);
}

/// AC-1 with the default for surfaces (D-091). With the default for hits, 1e-6 m, more than 1e-9 m may be left, and
/// with the rule of version 1.0.0 it was.
#[test]
fn ac1_at_the_default_for_surfaces() {
    let p = panel();
    let target = SignTarget::new(MeshTarget::new(&p.mesh, &p.bvh).unwrap()).unwrap();
    let provider =
        SurfaceProvider::new(MeasuredSource::Mesh(&target), frame(), &p.points, &SurfaceParams::DEFAULT).unwrap();
    assert_eq!(provider.provisional(), vec![SurfaceProvisional::DefaultSearchLength]);
    let worst = |params: &VectorParams| {
        let out = solve_vector_points(&p.points, &provider, params, &Rigid::IDENTITY).unwrap();
        assert_eq!(out.status(), VectorStatus::Converged);
        let locked = out.points().iter().zip(&p.points).filter(|(_, q)| q.locked);
        locked.map(|(r, _)| r.deviation_m.unwrap().abs()).fold(0.0, f64::max)
    };
    assert!(worst(&VectorParams::SURFACE_DEFAULT) <= LOCKED_TOL);
    assert!(worst(&VectorParams::DEFAULT.of_version_1_0()) > LOCKED_TOL);
}

/// What a threshold costs and gives on the panel (the numbers of D-091): the largest locked deviation and
/// the number of solves.
#[test]
fn a_tighter_threshold_costs_few_solves() {
    let p = panel();
    let target = SignTarget::new(MeshTarget::new(&p.mesh, &p.bvh).unwrap()).unwrap();
    let mut seen = Vec::new();
    for threshold in [1e-6, 1e-7, 1e-8, 1e-9, 1e-10, 1e-11, 1e-12, 1e-13] {
        let provider =
            SurfaceProvider::new(MeasuredSource::Mesh(&target), frame(), &p.points, &SurfaceParams::DEFAULT).unwrap();
        let params = VectorParams::new(threshold, 50).unwrap();
        let out = solve_vector_points(&p.points, &provider, &params, &Rigid::IDENTITY).unwrap();
        assert_eq!(out.status(), VectorStatus::Converged, "{threshold:e}");
        let locked = out.points().iter().zip(&p.points).filter(|(_, q)| q.locked);
        let worst = locked.map(|(r, _)| r.deviation_m.unwrap().abs()).fold(0.0f64, |m, d| if d > m { d } else { m });
        seen.push((threshold, out.last_iteration(), worst));
    }
    let solves: Vec<_> = seen.iter().map(|s| s.1).collect();
    assert_eq!(solves, [3, 3, 4, 5, 5, 6, 6, 7]);
    for ((threshold, _, worst), most) in seen.iter().zip([2.2e-9, 2.2e-9, 5e-11, 2e-13, 2e-13, 1e-14, 1e-14, 1e-15]) {
        assert!(*worst <= most, "{threshold:e}: {worst:e}");
    }
}

/// A curved panel with a side and an end flange, made here: the skin z = x^2 / (2 r) over |x| <= a, |y| <= b
/// with `n` cells a side and its vertices on the surface, both flanges down to z = -a / 2.
#[derive(Clone, Copy)]
struct Made {
    a: f64,
    b: f64,
    r: f64,
    n: usize,
    /// Where on the skin the four locks along the normal are, as grid indices from the middle.
    clamps: [(i32, i32); 4],
    /// Where along the side flange its three locks are, in parts of `a`.
    side: [f64; 3],
    /// Every vertex is moved by up to this much along each axis, metres, by a rule that depends on `seed`.
    noise: f64,
    seed: u64,
    /// What is next to the first lock.
    next: Next,
    /// How far the first lock is moved along X, metres: across the edge of what is next to it.
    nudge: f64,
}

#[derive(Clone, Copy, PartialEq)]
enum Next {
    Skin,
    /// A hole that begins at the lock and goes this far.
    Hole(f64),
    /// The skin beyond the lock lies this much higher, with a gap or with a wall between.
    Step {
        height: f64,
        wall: bool,
    },
}

const PLAIN: Made = Made {
    a: 0.0,
    b: 0.0,
    r: 0.0,
    n: 0,
    clamps: [(0, 0); 4],
    side: [0.0; 3],
    noise: 0.0,
    seed: 1,
    next: Next::Skin,
    nudge: 0.0,
};

fn made(m: &Made) -> (Mesh, PrimitiveBvh, Vec<VectorPoint>) {
    let z = |x: f64| x * x / (2.0 * m.r);
    let at = |i: usize, half: f64| half * (2.0 * i as f64 / m.n as f64 - 1.0);
    let (mut verts, mut tris): (Vec<V3>, Vec<[u64; 3]>) = (Vec::new(), Vec::new());
    let mut quad = |p: [V3; 4]| {
        let k = verts.len() as u64;
        verts.extend(p);
        tris.extend([[k, k + 1, k + 2], [k, k + 2, k + 3]]);
    };
    let low = -m.a / 2.0;
    let grid = |d: i32| (m.n as i32 / 2 + d) as usize;
    let (edge, middle) = (at(grid(m.clamps[0].0), m.a), at(grid(m.clamps[0].1), m.b));
    for i in 0..m.n {
        let (x0, x1, y0, y1) = (at(i, m.a), at(i + 1, m.a), at(i, m.b), at(i + 1, m.b));
        let beyond = (x0 + x1) / 2.0 > edge;
        let up = if let Next::Step { height, .. } = m.next { height * f64::from(u8::from(beyond)) } else { 0.0 };
        for j in 0..m.n {
            let (v0, v1) = (at(j, m.b), at(j + 1, m.b));
            let inside = matches!(m.next, Next::Hole(far) if beyond && (x0 + x1) / 2.0 < edge + far
                && ((v0 + v1) / 2.0 - middle).abs() < far / 2.0);
            if !inside {
                quad([[x0, v0, z(x0) + up], [x1, v0, z(x1) + up], [x1, v1, z(x1) + up], [x0, v1, z(x0) + up]]);
            }
            if matches!(m.next, Next::Step { wall: true, .. }) && beyond && (x0 - edge).abs() < 1e-9 {
                quad([[x0, v0, z(x0)], [x0, v0, z(x0) + up], [x0, v1, z(x0) + up], [x0, v1, z(x0)]]);
            }
        }
        quad([[x1, m.b, low], [x0, m.b, low], [x0, m.b, z(x0)], [x1, m.b, z(x1)]]);
        quad([[m.a, y0, low], [m.a, y1, low], [m.a, y1, z(m.a)], [m.a, y0, z(m.a)]]);
    }
    // Vertices at the same place move alike, so that the mesh stays closed.
    for v in &mut verts {
        let mix = |h: u64, x: &f64| (h ^ x.to_bits()).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29);
        let h = v.iter().fold(m.seed, mix);
        for (k, c) in v.iter_mut().enumerate() {
            *c += m.noise * (((h >> (20 * k)) & 0xF_FFFF) as f64 / 524_288.0 - 1.0);
        }
    }
    // The data lie about 0.1 degree and 1 mm off.
    let (s, c) = (0.0017f64.sin(), 0.0017f64.cos());
    let turn =
        Transform::Rigid(Rigid::new([[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]], [0.0006, -0.0005, 0.0007]).unwrap());
    let tilt = Transform::Rigid(Rigid::new([[1.0, 0.0, 0.0], [0.0, c, -s], [0.0, s, c]], [0.0; 3]).unwrap());
    let data: Vec<V3> = verts.iter().map(|v| turn.apply_point(&tilt.apply_point(v).unwrap()).unwrap()).collect();
    let mesh = Mesh::from_points(frame(), &data, &tris).unwrap();
    let bvh = PrimitiveBvh::build(&mesh, &(0..tris.len() as u64).collect::<Vec<_>>(), 1).unwrap();
    let mut points = Vec::new();
    let mut lock = |name: String, nominal: V3, vector: V3| {
        points.push(VectorPoint { name, nominal, vector, locked: true, source: SourceRef::Surface(1) });
    };
    for (k, (i, j)) in m.clamps.into_iter().enumerate() {
        let index = |d: i32| (m.n as i32 / 2 + d) as usize;
        let (x, y) = (at(index(i), m.a) + if k == 0 { m.nudge } else { 0.0 }, at(index(j), m.b));
        let size = (1.0 + (x / m.r) * (x / m.r)).sqrt();
        lock(format!("s{k}"), [x, y, z(x)], [-x / m.r / size, 0.0, 1.0 / size]);
    }
    for (k, x) in m.side.into_iter().enumerate() {
        lock(format!("f{k}"), [x * m.a, m.b, low * 0.6], [0.0, 1.0, 0.0]);
    }
    lock("e".into(), [m.a, m.b * 0.1, low * 0.5], [1.0, 0.0, 0.0]);
    (mesh, bvh, points)
}

/// D-091 on panels of other size, curvature, mesh and clamping. When a solve shrinks the deviations by the
/// factor q, a change of at most T leaves at most `T q / (1 - q)`, which is below T for every q below 1/2.
/// So 1e-9 m meets REQ-ALN.RPS.VECTOR-005 there, and the default 1e-6 m does not have to.
#[test]
fn the_change_threshold_bounds_the_deviation_on_other_panels() {
    let panels = [
        // A small bracket, strongly curved and coarsely meshed, clamped close to the middle.
        Made {
            a: 0.06,
            b: 0.04,
            r: 0.08,
            n: 8,
            clamps: [(-1, -1), (1, -1), (-1, 1), (2, 1)],
            side: [-0.2, 0.1, 0.3],
            ..PLAIN
        },
        // A large panel, nearly flat, clamped at the corners.
        Made {
            a: 1.2,
            b: 0.7,
            r: 9.0,
            n: 24,
            clamps: [(-11, -11), (11, -11), (-11, 11), (11, 11)],
            side: [-0.9, 0.0, 0.9],
            ..PLAIN
        },
        // The same with all clamps on one side: soft against turning.
        Made {
            a: 1.2,
            b: 0.7,
            r: 9.0,
            n: 24,
            clamps: [(8, -2), (10, -2), (8, 2), (10, 2)],
            side: [0.6, 0.7, 0.8],
            ..PLAIN
        },
    ];
    for (k, m) in panels.iter().enumerate() {
        let (mesh, bvh, points) = made(m);
        let target = SignTarget::new(MeshTarget::new(&mesh, &bvh).unwrap()).unwrap();
        for threshold in [1e-6, 1e-9, 1e-12] {
            let provider =
                SurfaceProvider::new(MeasuredSource::Mesh(&target), frame(), &points, &SurfaceParams::DEFAULT).unwrap();
            let params = VectorParams::new(threshold, 50).unwrap();
            let out = solve_vector_points(&points, &provider, &params, &Rigid::IDENTITY).unwrap();
            let changes: Vec<f64> = out.iterations().iter().filter_map(|i| i.max_change_m).collect();
            let worst = out.points().iter().map(|r| r.deviation_m.unwrap().abs()).fold(0.0, f64::max);
            assert_eq!(out.status(), VectorStatus::Converged, "panel {k} at {threshold:e}");
            let n = changes.len();
            // The factor differs from solve to solve: the largest one of the run bounds what is left.
            let q = changes.windows(2).map(|w| w[1] / w[0]).fold(0.0, f64::max);
            assert!(q < 0.1, "panel {k}: {q}");
            // 1e-14 m is above the rounding of coordinates of 1 m.
            assert!(worst <= changes[n - 1] * q / (1.0 - q) + 1e-14, "panel {k} at {threshold:e}: {worst:e}");
            assert!(worst <= threshold);
            if threshold == 1e-6 {
                // The small bracket is what the default threshold is too coarse for.
                assert_eq!(worst > 1e-9, k == 0, "panel {k}: {worst:e}");
            }
        }
    }
}

/// D-091 on noisy meshes, where a line meets another facet from solve to solve. The mesh is closed, so the
/// counterparts move without a jump, and every run settles to 1e-9 m. The factor grows with the slope of the
/// facets: 0.2 mm of noise on cells of 1.9 mm is far more than a scan has.
#[test]
fn noisy_meshes_settle_as_well() {
    let bracket = Made { a: 0.06, b: 0.04, r: 0.08, side: [-0.2, 0.1, 0.3], ..PLAIN };
    let panel = Made { a: 1.2, b: 0.7, r: 9.0, side: [0.6, 0.7, 0.8], ..PLAIN };
    let (near, far) = ([(-1, -1), (1, -1), (-1, 1), (2, 1)], [(8, -2), (10, -2), (8, 2), (10, 2)]);
    let meshes = [
        Made { n: 8, clamps: near, ..bracket },
        Made { n: 64, clamps: [(-9, -9), (9, -9), (-9, 9), (17, 9)], ..bracket },
        Made { n: 24, clamps: far, ..panel },
    ];
    let mut worst = (0, 0.0);
    for (k, m) in meshes.iter().enumerate() {
        for noise in [1e-5, 5e-5, 2e-4] {
            for seed in 1..=10 {
                let (mesh, bvh, points) = made(&Made { noise, seed, ..*m });
                let target = SignTarget::new(MeshTarget::new(&mesh, &bvh).unwrap()).unwrap();
                let source = MeasuredSource::Mesh(&target);
                let provider = SurfaceProvider::new(source, frame(), &points, &SurfaceParams::DEFAULT).unwrap();
                let params = VectorParams::new(1e-9, 50).unwrap();
                let out = solve_vector_points(&points, &provider, &params, &Rigid::IDENTITY).unwrap();
                assert_eq!(out.status(), VectorStatus::Converged, "mesh {k}, noise {noise:e}, seed {seed}");
                let changes: Vec<f64> = out.iterations().iter().filter_map(|i| i.max_change_m).collect();
                let q = changes.windows(2).filter(|w| w[0] > 1e-12).map(|w| w[1] / w[0]).fold(0.0, f64::max);
                worst = (out.last_iteration().max(worst.0), f64::max(q, worst.1));
            }
        }
    }
    assert!(worst.0 <= 15 && worst.1 > 0.3 && worst.1 < 0.7, "{worst:?}");
}

/// D-091 next to a hole or a step: the edge is moved across the first lock. Every run settles, or ends
/// `not_converged` and names that lock. What it says to be left is checked against a run with a threshold a
/// thousand times smaller.
#[test]
fn locks_next_to_holes_and_steps() {
    let bracket = Made { a: 0.06, b: 0.04, r: 0.08, side: [-0.2, 0.1, 0.3], noise: 2e-5, ..PLAIN };
    let panel = Made { a: 1.2, b: 0.7, r: 9.0, side: [0.6, 0.7, 0.8], noise: 2e-5, ..PLAIN };
    let coarse = Made { n: 8, clamps: [(-1, -1), (1, -1), (-1, 1), (2, 1)], ..bracket };
    let panel = Made { n: 120, clamps: [(40, -10), (50, -10), (40, 10), (50, 10)], ..panel };
    let step = |wall| Next::Step { height: 1e-3, wall };
    let mut cases: Vec<Made> = Vec::new();
    for next in [Next::Hole(0.02), step(false), step(true)] {
        cases.extend((-10..=10).map(|k| Made { next, nudge: 1.5e-4 * f64::from(k), ..coarse }));
    }
    // The lock finds the surface at one pose and loses it at the next.
    for (nudge, seed) in [(2.5e-5, 1), (2.5e-5, 2), (2.5e-5, 3), (5e-5, 1), (5e-5, 2), (5e-5, 3)] {
        cases.push(Made { next: Next::Hole(0.02), nudge, seed, ..panel });
    }
    let (mut open, mut lost) = (0, 0);
    for m in &cases {
        let (mesh, bvh, points) = made(m);
        let target = SignTarget::new(MeshTarget::new(&mesh, &bvh).unwrap()).unwrap();
        let source = MeasuredSource::Mesh(&target);
        let provider = SurfaceProvider::new(source, frame(), &points, &SurfaceParams::DEFAULT).unwrap();
        let run = |p: &VectorParams| solve_vector_points(&points, &provider, p, &Rigid::IDENTITY).unwrap();
        let out = run(&VectorParams::SURFACE_DEFAULT);
        lost += usize::from(!out.excluded().is_empty());
        if out.status() != VectorStatus::Converged {
            assert_eq!(out.unsettled(), [0], "only the lock at the edge");
            assert!(out.final_pose().is_none() && out.advice().unwrap().contains("holes and edges"));
            open += 1;
            continue;
        }
        let tight = run(&VectorParams::new(1e-12, 200).unwrap());
        assert_eq!((tight.status(), out.unsettled().len()), (VectorStatus::Converged, 0));
        let pairs = out.points().iter().zip(tight.points());
        let off = pairs.filter_map(|(a, b)| Some((a.deviation_m? - b.deviation_m?).abs())).fold(0.0, f64::max);
        assert!(off <= out.rest().unwrap() + 1e-14 && out.rest().unwrap() <= 1e-9, "{off:e} of {:?}", out.rest());
    }
    assert!(open >= 1 && lost >= 5, "{open} {lost}");
}

/// Where a point lies on the surface depends on the pose, so that a solve only makes `1 - q` of the way.
struct Sliding<'a> {
    points: &'a [VectorPoint],
    q: f64,
}
impl DeviationProvider for Sliding<'_> {
    fn counterpart(&self, i: usize, pose: &Rigid) -> Result<Counterpart, fid_align_solve::ProviderError> {
        let (p, to) = (&self.points[i], Transform::Rigid(*pose));
        let y = to.apply_point(&[p.nominal[0] + 3e-4, p.nominal[1] - 2e-4, p.nominal[2] + 4e-4]).unwrap();
        let e: f64 = (0..3).map(|k| (y[k] - p.nominal[k]) * p.vector[k]).sum();
        let y: V3 = std::array::from_fn(|k| y[k] - self.q * e * p.vector[k]);
        Ok(Counterpart::At(to.inverse().unwrap().apply_point(&y).unwrap()))
    }
}

/// D-091: a small change does not mean that little is left. The rule of version 1.0.0 stopped with more than the
/// threshold left, and runs that are recorded with it still do.
#[test]
fn a_sliding_surface_is_not_done_early() {
    let (_, _, points) = made(&Made { a: 0.06, b: 0.04, r: 0.08, n: 8, side: [-0.2, 0.1, 0.3], ..PLAIN });
    // Four locks at different places along the skin, or six locks in all.
    let mut points = points;
    for (p, (x, y)) in points.iter_mut().zip([(-0.03, -0.02), (0.03, -0.02), (-0.03, 0.02), (0.04, 0.03)]) {
        p.nominal = [x, y, x * x / 0.16];
    }
    let six: Vec<VectorPoint> = points[..3].iter().chain(&points[4..6]).chain(&points[7..]).cloned().collect();
    for points in [&points, &six] {
        for q in [0.3, 0.75, 0.97] {
            let provider = Sliding { points, q };
            let left = |o: &VectorOutput| o.points().iter().map(|p| p.deviation_m.unwrap().abs()).fold(0.0, f64::max);
            let params = VectorParams::new(1e-9, 1000).unwrap();
            let out = solve_vector_points(points, &provider, &params, &Rigid::IDENTITY).unwrap();
            assert_eq!(out.status(), VectorStatus::Converged);
            assert!(left(&out) <= out.rest().unwrap() && out.rest().unwrap() <= 1e-9, "{q}: {:e}", left(&out));
            let old = solve_vector_points(points, &provider, &params.of_version_1_0(), &Rigid::IDENTITY).unwrap();
            assert_eq!((old.status(), old.rest()), (VectorStatus::Converged, None));
            assert_eq!(left(&old) > 1e-9, q > 0.5, "{q}: {:e}", left(&old));
        }
    }
}

/// Every lock slides by its own part `q`, and a deviation `off` stays.
struct Rates<'a> {
    points: &'a [VectorPoint],
    q: Vec<f64>,
    off: Vec<f64>,
}
impl DeviationProvider for Rates<'_> {
    fn counterpart(&self, i: usize, pose: &Rigid) -> Result<Counterpart, fid_align_solve::ProviderError> {
        let (p, to) = (&self.points[i], Transform::Rigid(*pose));
        let y = to.apply_point(&p.nominal).unwrap();
        let e: f64 = (0..3).map(|k| (y[k] - p.nominal[k]) * p.vector[k]).sum();
        let y: V3 = std::array::from_fn(|k| y[k] - (self.q[i] * e - self.off[i]) * p.vector[k]);
        Ok(Counterpart::At(to.inverse().unwrap().apply_point(&y).unwrap()))
    }
}

/// D-091: with more than six locks some slide and others do not. The fast ones hide the slow ones: such runs were
/// `converged` with up to 2.2e-6 m left and 8.5e-7 m stated.
#[test]
fn locks_with_their_own_rates_are_not_done_early() {
    let mut state = 11u64;
    let mut side = || {
        state = state.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(0x1405_7B7E_F767_814F);
        ((state >> 33) as f64 / f64::from(1u32 << 30)) - 1.0
    };
    let mut converged = 0;
    for case in 0..240usize {
        let n = 7 + case % 4;
        let points: Vec<VectorPoint> = (0..n)
            .map(|i| {
                let axis = [2, 2, 2, 1, 1, 0, 2, 1, 0, 2][i];
                let v: V3 = std::array::from_fn(|k| if k == axis { 1.0 } else { 0.05 * side() });
                let size = v.iter().map(|x| x * x).sum::<f64>().sqrt();
                let nominal = [0.3 * side(), 0.2 * side(), 0.15 * side()];
                let (name, vector) = (format!("p{i}"), v.map(|x| x / size));
                VectorPoint { name, nominal, vector, locked: true, source: SourceRef::Surface(1) }
            })
            .collect();
        let slow = 1 + case / 4 % n;
        let q = (0..n).map(|i| if i < slow { [0.9, 0.97, 0.99][case % 3] } else { 0.0 }).collect();
        let off = (0..n).map(|_| 2e-5 * side()).collect();
        let provider = Rates { points: &points, q, off };
        let (s, c) = (2e-5 * side()).sin_cos();
        let start = [2e-5 * side(), 2e-5 * side(), 2e-5 * side()];
        let start = Rigid::new([[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]], start).unwrap();
        let run = |threshold: f64, from: &Rigid| {
            solve_vector_points(&points, &provider, &VectorParams::new(threshold, 3000).unwrap(), from).unwrap()
        };
        let out = run(1e-6, &start);
        let Some(pose) = out.final_pose() else { continue };
        converged += 1;
        // The answer: from there on until next to nothing is left.
        let end = run(1e-10, &pose.pose());
        assert_eq!(end.status(), VectorStatus::Converged);
        let pairs = out.points().iter().zip(end.points());
        let left = pairs.map(|(a, b)| (a.deviation_m.unwrap() - b.deviation_m.unwrap()).abs()).fold(0.0, f64::max);
        assert!(left <= out.rest().unwrap() && out.rest().unwrap() <= 1e-6, "{case}: {left:e} of {:?}", out.rest());
    }
    assert!(converged >= 230, "{converged}");
}
