//! ALN.PRE.GLOBAL.SAMPLE acceptance criteria AC-1 to AC-4, REQ-001..007 and every refusal.
//!
//! Expected values come from outside this crate:
//!
//! - `fixtures/aln/pre/global/sample-expected.json` is written by the independent stdlib
//!   Python reference `make_sample_fixtures.py` next to it: the AC-1 voxel choice (pinned in
//!   floats and checked in exact rational arithmetic), descriptors from its own normals and
//!   k-nearest search (AC-2), the geometry digests of the seed-9 area sampling (AC-3, its own
//!   Philox checked against the KRN.NUM.RNG known answers) and the AC-4 count. Never from
//!   running this crate.
//! - The full-output digests of AC-3 (normals, statuses, descriptors) are regression pins
//!   recorded from this code (`FULL_PINS`): no independent bit-exact model of the Jacobi
//!   eigensolver path exists here, so they show that the bytes agree on every CI target
//!   (Linux, Windows, macOS, wasm32) and thread count, while AC-1, AC-2 and the geometry
//!   digests check correctness.
//! - Everything else is hand-labelled from the module rules with exactly representable inputs
//!   (integers, powers of two), or counted by a brute-force loop in this file over the pinned
//!   squared distance.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

use fid_align_solve::pre_sample::{
    sample, DescriptorStatus, NormalIssue, NormalStatus, OrientationBasis, PointView, Role, SampleError, SampleParams,
    SampleSource, SampledCloud, TessView, UnorientedReason, VoxelBasis, VoxelIssue, VoxelSize, AREA_STREAM,
    DESCRIPTOR_LEN, MAX_AREA_DRAWS, MIN_MEASURED_SAMPLES,
};
use fid_geo_types::{Aabb, AttributeSet, FrameRef, Mesh, PointBuffer, PointSet};
use fid_testkit::{sha256_hex, WORKSPACE_ROOT};

// ------------------------------------------------------------------ a small JSON reader

#[derive(Debug, Clone, PartialEq)]
enum J {
    Num(String),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

impl J {
    fn at(&self, key: &str) -> &J {
        match self {
            J::Obj(m) => m.iter().find(|(k, _)| k == key).map(|(_, v)| v).unwrap_or_else(|| panic!("missing {key}")),
            _ => panic!("not an object"),
        }
    }

    fn arr(&self) -> &[J] {
        match self {
            J::Arr(a) => a,
            _ => panic!("not an array"),
        }
    }

    fn f(&self) -> f64 {
        match self {
            J::Num(s) => s.parse().unwrap(),
            _ => panic!("not a number"),
        }
    }

    fn i(&self) -> i64 {
        match self {
            J::Num(s) => s.parse().unwrap(),
            _ => panic!("not an integer"),
        }
    }

    fn s(&self) -> &str {
        match self {
            J::Str(s) => s,
            _ => panic!("not a string"),
        }
    }

    fn p3(&self) -> [f64; 3] {
        let a = self.arr();
        [a[0].f(), a[1].f(), a[2].f()]
    }
}

fn parse(text: &str) -> J {
    let b = text.as_bytes();
    let mut i = 0;
    let v = value(b, &mut i);
    ws(b, &mut i);
    assert_eq!(i, b.len());
    v
}

fn ws(b: &[u8], i: &mut usize) {
    while *i < b.len() && b[*i].is_ascii_whitespace() {
        *i += 1;
    }
}

fn value(b: &[u8], i: &mut usize) -> J {
    ws(b, i);
    match b[*i] {
        b'{' => {
            *i += 1;
            let mut m = Vec::new();
            ws(b, i);
            if b[*i] == b'}' {
                *i += 1;
                return J::Obj(m);
            }
            loop {
                let k = match value(b, i) {
                    J::Str(s) => s,
                    _ => panic!("key"),
                };
                ws(b, i);
                assert_eq!(b[*i], b':');
                *i += 1;
                m.push((k, value(b, i)));
                ws(b, i);
                *i += 1;
                if b[*i - 1] == b'}' {
                    return J::Obj(m);
                }
            }
        }
        b'[' => {
            *i += 1;
            let mut a = Vec::new();
            ws(b, i);
            if b[*i] == b']' {
                *i += 1;
                return J::Arr(a);
            }
            loop {
                a.push(value(b, i));
                ws(b, i);
                *i += 1;
                if b[*i - 1] == b']' {
                    return J::Arr(a);
                }
            }
        }
        b'"' => {
            *i += 1;
            let s = *i;
            while b[*i] != b'"' {
                assert_ne!(b[*i], b'\\', "escapes are not used by the fixtures");
                *i += 1;
            }
            *i += 1;
            J::Str(String::from_utf8(b[s..*i - 1].to_vec()).unwrap())
        }
        _ => {
            let s = *i;
            while *i < b.len() && (b[*i] == b'-' || b[*i] == b'+' || b[*i] == b'.' || b[*i].is_ascii_alphanumeric()) {
                *i += 1;
            }
            J::Num(String::from_utf8(b[s..*i].to_vec()).unwrap())
        }
    }
}

fn load(name: &str) -> J {
    let p = format!("{WORKSPACE_ROOT}/fixtures/aln/pre/global/{name}");
    parse(&std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{p}: {e}")))
}

// ------------------------------------------------------------------ inputs

const FRAME: FrameRef = FrameRef::from_bytes([7; 16]);

fn points_of(name: &str) -> Vec<[f64; 3]> {
    load(name).at("points").arr().iter().map(J::p3).collect()
}

fn set(points: &[[f64; 3]]) -> PointSet {
    PointSet::from_points(FRAME, points).unwrap()
}

fn mesh_of(name: &str) -> Mesh {
    let j = load(name);
    let v: Vec<[f64; 3]> = j.at("vertices").arr().iter().map(J::p3).collect();
    let t: Vec<[u64; 3]> = j
        .at("triangles")
        .arr()
        .iter()
        .map(|t| {
            let a = t.arr();
            [a[0].i() as u64, a[1].i() as u64, a[2].i() as u64]
        })
        .collect();
    Mesh::from_points(FRAME, &v, &t).unwrap()
}

fn unit_box() -> Aabb {
    Aabb::new([0.0; 3], [1.0; 3]).unwrap()
}

fn run_set(ps: &PointSet, role: Role, voxel: f64) -> Result<SampledCloud, SampleError> {
    let params = SampleParams { role, voxel: VoxelSize::Explicit(voxel) };
    sample(&SampleSource::Cloud(PointView::of_set(ps)), &params, 0)
}

fn grid(nx: usize, ny: usize, spacing: f64) -> Vec<[f64; 3]> {
    let mut v = Vec::new();
    for j in 0..ny {
        for i in 0..nx {
            v.push([i as f64 * spacing, j as f64 * spacing, 0.0]);
        }
    }
    v
}

fn d2(p: [f64; 3], q: [f64; 3]) -> f64 {
    let (dx, dy, dz) = (p[0] - q[0], p[1] - q[1], p[2] - q[2]);
    (dx * dx + dy * dy) + dz * dz
}

// ------------------------------------------------------------------ digests

fn geometry_digest(out: &SampledCloud) -> String {
    let mut b = b"fid.aln.pre.sample.geometry/1".to_vec();
    b.extend_from_slice(&(out.samples().len() as u64).to_be_bytes());
    b.extend_from_slice(&out.voxel_size().to_bits().to_be_bytes());
    for s in out.samples() {
        for k in s.voxel() {
            b.extend_from_slice(&k.to_be_bytes());
        }
        b.extend_from_slice(&s.source_index().to_be_bytes());
        for x in s.position() {
            b.extend_from_slice(&x.to_bits().to_be_bytes());
        }
    }
    sha256_hex(&b).trim_start_matches("sha256:").to_string()
}

/// Everything the result carries, for the AC-3 regression pins.
fn full_digest(out: &SampledCloud) -> String {
    let mut b = geometry_digest(out).into_bytes();
    b.extend_from_slice(
        format!("{:?}|{:?}|{:?}|{:?}", out.counts(), out.area(), out.grid_origin(), out.voxel_basis()).as_bytes(),
    );
    for s in out.samples() {
        b.extend_from_slice(
            format!("{:?}|{:?}|{:?}|{:?}", s.triangle(), s.normal_status(), s.descriptor_status(), s.neighbours())
                .as_bytes(),
        );
        if let Some(n) = s.normal() {
            for x in n {
                b.extend_from_slice(&x.to_bits().to_be_bytes());
            }
        }
        if let Some(d) = s.descriptor() {
            for x in d {
                b.extend_from_slice(&x.to_bits().to_be_bytes());
            }
        }
    }
    sha256_hex(&b)
}

// ------------------------------------------------------------------ fixtures

#[test]
fn fixtures_are_what_they_claim() {
    for name in ["box_mesh.json", "cylinder_mesh.json"] {
        let f = mesh_of(name).facts();
        assert!(f.closed && f.oriented, "{name}: {f:?}");
        assert_eq!((f.degenerate, f.boundary_edges, f.nonmanifold_edges), (0, 0, 0), "{name}");
    }
    assert_eq!(points_of("sphere_cloud.json").len(), 4000);
    assert_eq!(points_of("sphere_cloud_moved.json").len(), 4000);
    let ascii: Vec<u8> = "ALN.PRES".bytes().collect();
    assert_eq!(AREA_STREAM.to_be_bytes().to_vec(), ascii);
}

// ------------------------------------------------------------------ AC-1

#[test]
fn ac1_one_point_per_voxel_nearest_the_centre_in_key_order() {
    let exp = load("sample-expected.json");
    let ac1 = exp.at("ac1");
    let pts = points_of("sphere_cloud.json");
    let ps = set(&pts);
    let out = run_set(&ps, Role::Measured, ac1.at("voxel").f()).unwrap();
    assert_eq!(out.voxel_size(), 0.001);
    assert_eq!(out.voxel_basis(), VoxelBasis::Explicit);
    assert_eq!(out.grid_origin(), ac1.at("grid_origin").p3());
    assert_eq!(out.counts().voxel_ties as i64, ac1.at("voxel_ties").i());
    let want: Vec<([i64; 3], u64)> = ac1
        .at("samples")
        .arr()
        .iter()
        .map(|r| {
            let a = r.arr();
            ([a[0].i(), a[1].i(), a[2].i()], a[3].i() as u64)
        })
        .collect();
    let got: Vec<([i64; 3], u64)> = out.samples().iter().map(|s| (s.voxel(), s.source_index())).collect();
    assert_eq!(got.len(), want.len());
    assert_eq!(got, want);
    assert_eq!(out.counts().samples, want.len() as u64);
    assert_eq!(out.counts().base_points, 4000);
    // Each occupied voxel once, ascending (ix, iy, iz), and the sample is the input point.
    for w in got.windows(2) {
        assert!(w[0].0 < w[1].0);
    }
    for s in out.samples() {
        assert_eq!(s.position(), pts[s.source_index() as usize]);
        assert_eq!(s.triangle(), None);
    }
    assert!(out.provisional());
    assert!(!out.below_minimum());
}

// ------------------------------------------------------------------ AC-2

fn by_source(out: &SampledCloud) -> BTreeMap<u64, usize> {
    out.samples().iter().enumerate().map(|(k, s)| (s.source_index(), k)).collect()
}

fn max_bin_diff(a: &[f64; DESCRIPTOR_LEN], b: &[f64]) -> f64 {
    let mut m = 0.0_f64;
    for (x, y) in a.iter().zip(b) {
        let d = (x - y).abs();
        if d > m {
            m = d;
        }
    }
    m
}

#[test]
fn ac2_descriptors_of_corresponding_samples_agree_under_a_rigid_motion() {
    let exp = load("sample-expected.json");
    let ac2 = exp.at("ac2");
    let tol = ac2.at("descriptor_tolerance").f();
    assert_eq!(tol, 1e-9);
    let a = run_set(&set(&points_of("sphere_cloud.json")), Role::Measured, 0.001).unwrap();
    let b = run_set(&set(&points_of("sphere_cloud_moved.json")), Role::Measured, 0.001).unwrap();
    assert_eq!(b.samples().len() as i64, ac2.at("moved_samples").i());
    let (ia, ib) = (by_source(&a), by_source(&b));
    // The rotation matrix M / 30 of the quaternion (1, 2, 3, 4).
    let m = [[-20.0, 4.0, 22.0], [20.0, -10.0, 20.0], [10.0, 28.0, 4.0]];
    let mut compared = 0;
    let mut worst = 0.0_f64;
    for (src, &ka) in &ia {
        let Some(&kb) = ib.get(src) else { continue };
        let (sa, sb) = (&a.samples()[ka], &b.samples()[kb]);
        assert_eq!(sa.descriptor_status(), DescriptorStatus::Computed, "source {src}");
        assert_eq!(sb.descriptor_status(), DescriptorStatus::Computed, "source {src}");
        let d = max_bin_diff(sa.descriptor().unwrap(), sb.descriptor().unwrap());
        assert!(d <= tol, "source {src}: bin difference {d:e}");
        if d > worst {
            worst = d;
        }
        // The normal moves with the data, up to its sign (the cloud is unoriented).
        let (na, nb) = (sa.normal().unwrap(), sb.normal().unwrap());
        let r = [0, 1, 2].map(|i| (m[i][0] * na[0] + m[i][1] * na[1] + m[i][2] * na[2]) / 30.0);
        let dp = r[0] * nb[0] + r[1] * nb[1] + r[2] * nb[2];
        assert!((dp.abs() - 1.0).abs() <= 1e-9, "source {src}: |R n_a . n_b| = {dp}");
        compared += 1;
    }
    assert_eq!(compared as i64, ac2.at("common_source_indices").i());
    assert!(compared >= 100, "{compared}");
    assert!(worst <= tol);
    // A rotation alone (the AC's wording), applied here in f64 to the fixture points.
    let rot: Vec<[f64; 3]> = points_of("sphere_cloud.json")
        .iter()
        .map(|p| [0, 1, 2].map(|i| ((m[i][0] * p[0] + m[i][1] * p[1]) + m[i][2] * p[2]) / 30.0))
        .collect();
    let c = run_set(&set(&rot), Role::Measured, 0.001).unwrap();
    let ic = by_source(&c);
    let mut rotated = 0;
    for (src, &ka) in &ia {
        let Some(&kc) = ic.get(src) else { continue };
        let d = max_bin_diff(a.samples()[ka].descriptor().unwrap(), c.samples()[kc].descriptor().unwrap());
        assert!(d <= tol, "rotation only, source {src}: {d:e}");
        rotated += 1;
    }
    assert!(rotated >= 50, "{rotated}");
    // The descriptors are not all alike, so the comparison has teeth.
    let first = a.samples()[0].descriptor().unwrap();
    assert!(a.samples().iter().any(|s| max_bin_diff(first, s.descriptor().unwrap()) > 1e-2));
    // Every block of a computed descriptor sums to 1.
    for s in a.samples() {
        let d = s.descriptor().unwrap();
        for blk in 0..3 {
            let mut t = 0.0;
            for x in &d[blk * 11..blk * 11 + 11] {
                t += x;
            }
            assert!((t - 1.0).abs() <= 1e-12, "{t}");
        }
    }
}

#[test]
fn ac2_holds_with_the_default_voxel() {
    // Default parameters: the voxel is 1 % of a reference box, the same for both runs (the
    // reference does not move with the measured data); here the original cloud's box.
    let pts = points_of("sphere_cloud.json");
    let (pa, pb) = (set(&pts), set(&points_of("sphere_cloud_moved.json")));
    let reference = SampleSource::Cloud(PointView::of_set(&pa)).aabb().unwrap();
    let params = SampleParams::measured(reference);
    let a = sample(&SampleSource::Cloud(PointView::of_set(&pa)), &params, 0).unwrap();
    let b = sample(&SampleSource::Cloud(PointView::of_set(&pb)), &params, 0).unwrap();
    assert_eq!(a.voxel_size(), b.voxel_size());
    assert!(matches!(a.voxel_basis(), VoxelBasis::ReferenceDefault { .. }));
    let ib = by_source(&b);
    let mut compared = 0;
    for sa in a.samples() {
        let Some(&kb) = ib.get(&sa.source_index()) else { continue };
        let sb = &b.samples()[kb];
        let (Some(da), Some(db)) = (sa.descriptor(), sb.descriptor()) else {
            assert_eq!(sa.descriptor_status(), sb.descriptor_status(), "source {}", sa.source_index());
            continue;
        };
        let d = max_bin_diff(da, db);
        assert!(d <= 1e-9, "source {}: {d:e}", sa.source_index());
        compared += 1;
    }
    assert!(compared >= 1000, "{compared}");
}

#[test]
fn ac2_descriptors_match_the_independent_reference() {
    let exp = load("sample-expected.json");
    let ac2 = exp.at("ac2");
    let tol = ac2.at("descriptor_tolerance").f();
    let out = run_set(&set(&points_of("sphere_cloud.json")), Role::Measured, 0.001).unwrap();
    let idx = by_source(&out);
    let rows = ac2.at("descriptors").arr();
    assert!(rows.len() >= 100);
    for row in rows {
        let src = row.at("source_index").i() as u64;
        let s = &out.samples()[idx[&src]];
        assert_eq!(s.neighbours().used as i64, row.at("used").i(), "source {src}");
        let want: Vec<f64> = row.at("bins").arr().iter().map(J::f).collect();
        assert_eq!(want.len(), DESCRIPTOR_LEN);
        let d = max_bin_diff(s.descriptor().unwrap(), &want);
        assert!(d <= tol, "source {src}: {d:e}");
        assert_eq!(s.normal_status(), NormalStatus::Unoriented { reason: UnorientedReason::NoReference });
    }
    let c = out.counts();
    assert_eq!((c.normals_undefined, c.descriptors_missing, c.oriented, c.orientation_checks), (0, 0, 0, 0));
    assert_eq!(c.unoriented, c.samples);
    assert_eq!(c.descriptors, c.samples);
    assert_eq!(c.knn_ties, 0);
    // The fixture is certified away from the descriptor's decision points (module docs, rule
    // 9): no 16th/17th near tie here, and the reference script's bounds hold.
    assert_eq!((c.knn_near_ties, c.normals_crowded), (0, 0));
    assert_eq!(c.knn_queries, c.normals_computed);
    assert!(ac2.at("knn_rel_gap_min").f() > 1e6 * fid_align_solve::pre_sample::NEAR_TIE_REL);
    assert!(ac2.at("gap_ratio_min").f() > 2.0 * fid_align_solve::pre_sample::NORMAL_GAP_MIN);
    assert!(ac2.at("total_weight_min").f() > 1.0);
}

// ------------------------------------------------------------------ AC-3

/// Full-output digests recorded from this code (regression pins, see the file docs).
/// The box is closed and consistently wound, so as a mesh and as CAD it gives the same bytes.
const FULL_PINS: [(&str, &str); 4] = [
    ("box", "sha256:2b1935016d24b7034d9e2053291521bab4713f9105faed0c8337e883e7993276"),
    ("cylinder", "sha256:89437165bc3be6e0f9db74f3b0050e647ec713014f9754a90eeb6c8ee0dd006c"),
    ("box_cad", "sha256:2b1935016d24b7034d9e2053291521bab4713f9105faed0c8337e883e7993276"),
    ("sphere_cloud", "sha256:16b5e40c8be081ba16af45145473ca4347cb7368832925bc98846d3237976195"),
];

fn pin(name: &str) -> &'static str {
    FULL_PINS.iter().find(|(n, _)| *n == name).unwrap().1
}

fn ac3_case(name: &str) -> SampledCloud {
    match name {
        "box" | "cylinder" => {
            let m = mesh_of(&format!("{name}_mesh.json"));
            let params = SampleParams { role: Role::Reference, voxel: VoxelSize::Explicit(0.002) };
            sample(&SampleSource::Mesh(&m), &params, 9).unwrap()
        }
        "box_cad" => {
            let m = mesh_of("box_mesh.json");
            let params = SampleParams { role: Role::Reference, voxel: VoxelSize::Explicit(0.002) };
            sample(&SampleSource::Cad(TessView::new(&m)), &params, 9).unwrap()
        }
        _ => {
            let ps = set(&points_of("sphere_cloud.json"));
            let params = SampleParams { role: Role::Measured, voxel: VoxelSize::Explicit(0.001) };
            sample(&SampleSource::Cloud(PointView::of_set(&ps)), &params, 9).unwrap()
        }
    }
}

#[test]
fn ac3_seed_9_geometry_matches_the_reference_and_bytes_match_the_pins() {
    let exp = load("sample-expected.json");
    let ac3 = exp.at("ac3");
    let mut pins_seen = Vec::new();
    for name in ["box", "cylinder", "box_cad", "sphere_cloud"] {
        let out = ac3_case(name);
        let key = if name == "box_cad" { "box" } else { name };
        let e = ac3.at(key);
        assert_eq!(geometry_digest(&out), e.at("geometry_sha256").s(), "{name}");
        assert_eq!(out.samples().len() as i64, e.at("samples").i(), "{name}");
        assert_eq!(out.seed(), 9);
        if name != "sphere_cloud" {
            let area = out.area().unwrap();
            assert_eq!(area.draws as i64, e.at("draws").i(), "{name}");
            assert_eq!(out.counts().voxel_ties as i64, e.at("voxel_ties").i(), "{name}");
            assert_eq!((area.degenerate, area.zero_area, area.oriented), (0, 0, true), "{name}");
            assert_eq!(out.counts().base_points, area.draws);
        }
        pins_seen.push((name, full_digest(&out)));
    }
    let want: Vec<(&str, String)> = FULL_PINS.iter().map(|(n, d)| (*n, d.to_string())).collect();
    assert_eq!(pins_seen, want);
}

#[test]
fn ac3_one_and_eight_threads_give_the_same_bytes() {
    for name in ["box", "sphere_cloud"] {
        let one = full_digest(&ac3_case(name));
        assert_eq!(one, pin(name));
        // Eight concurrent runs; on a target without threads (wasm32-wasip1) the spawn fails and
        // the runs go sequentially, which the digests cover the same way.
        let outs: Vec<String> = std::thread::scope(|sc| {
            let handles: Vec<_> =
                (0..8).map(|_| std::thread::Builder::new().spawn_scoped(sc, || full_digest(&ac3_case(name)))).collect();
            handles
                .into_iter()
                .map(|h| match h {
                    Ok(h) => h.join().unwrap(),
                    Err(_) => full_digest(&ac3_case(name)),
                })
                .collect()
        });
        assert_eq!(outs.len(), 8);
        for o in outs {
            assert_eq!(o, one, "{name}");
        }
    }
}

#[test]
fn ac3_seed_changes_the_area_sampling_but_not_a_cloud() {
    let m = mesh_of("box_mesh.json");
    let params = SampleParams { role: Role::Reference, voxel: VoxelSize::Explicit(0.002) };
    let a = sample(&SampleSource::Mesh(&m), &params, 9).unwrap();
    let b = sample(&SampleSource::Mesh(&m), &params, 10).unwrap();
    assert_ne!(geometry_digest(&a), geometry_digest(&b));
    assert_eq!(a.area().unwrap().draws, b.area().unwrap().draws);
    let ps = set(&points_of("sphere_cloud.json"));
    let c = run_set(&ps, Role::Measured, 0.001).unwrap();
    let params = SampleParams { role: Role::Measured, voxel: VoxelSize::Explicit(0.001) };
    let d = sample(&SampleSource::Cloud(PointView::of_set(&ps)), &params, 12345).unwrap();
    assert_eq!(full_digest(&c), full_digest(&ac3_case("sphere_cloud")));
    assert_eq!(geometry_digest(&c), geometry_digest(&d));
    assert_eq!((c.seed(), d.seed()), (0, 12345));
}

// ------------------------------------------------------------------ AC-4 and REQ-006

#[test]
fn ac4_fifty_points_fail_with_insufficient_data() {
    let exp = load("sample-expected.json");
    let ac4 = exp.at("ac4");
    let pts: Vec<[f64; 3]> = points_of("sphere_cloud.json").into_iter().take(50).collect();
    assert_eq!(ac4.at("samples").i(), 50);
    let ps = set(&pts);
    let src = SampleSource::Cloud(PointView::of_set(&ps));
    let params = SampleParams::measured(src.aabb().unwrap());
    let err = sample(&src, &params, 0).unwrap_err();
    assert_eq!(err, SampleError::InsufficientData { count: 50 });
    assert_eq!(err.code(), "insufficient_data");
    assert_eq!(err.to_string(), "insufficient_data: 50 measured samples remain, at least 100 are needed");
    // The same 50 points as a reference are sampled, and flagged.
    let r = sample(&src, &SampleParams::reference(src.aabb().unwrap()), 0).unwrap();
    assert_eq!(r.samples().len(), 50);
    assert!(r.below_minimum());
    assert_eq!(r.voxel_size(), ac4.at("default_voxel").f());
}

#[test]
fn ac4_holds_at_extreme_magnitudes() {
    let pts: Vec<[f64; 3]> = points_of("sphere_cloud.json").into_iter().take(50).collect();
    // Powers of two: 2^1020 makes coordinates near 2^1015, 2^-1040 makes them subnormal.
    for scale in
        [f64::from_bits((1023 + 1020) << 52), f64::from_bits((1023 - 1000) << 52) * f64::from_bits((1023 - 40) << 52)]
    {
        let big: Vec<[f64; 3]> = pts.iter().map(|p| [p[0] * scale, p[1] * scale, p[2] * scale]).collect();
        let ps = set(&big);
        let src = SampleSource::Cloud(PointView::of_set(&ps));
        let err = sample(&src, &SampleParams::measured(src.aabb().unwrap()), 0).unwrap_err();
        assert_eq!(err, SampleError::InsufficientData { count: 50 }, "scale {scale:e}");
    }
}

#[test]
fn req006_boundary_at_one_hundred_samples() {
    // Points at distinct unit voxels along x: 100 voxels pass, 99 fail.
    let line = |n: usize| -> Vec<[f64; 3]> { (0..n).map(|i| [i as f64 + 0.5, 0.0, 0.0]).collect() };
    let ok = run_set(&set(&line(100)), Role::Measured, 1.0).unwrap();
    assert_eq!(ok.samples().len() as u64, MIN_MEASURED_SAMPLES);
    assert!(!ok.below_minimum());
    // Collinear points have no normal, so no descriptor either; both are reported.
    for s in ok.samples() {
        assert!(matches!(s.normal_status(), NormalStatus::Undefined { issue: NormalIssue::NoUniqueDirection { .. } }));
        assert_eq!(s.normal(), None);
        assert_eq!(s.descriptor(), None);
        assert_eq!(s.descriptor_status(), DescriptorStatus::NoNormal);
    }
    let c = ok.counts();
    assert_eq!((c.normals_undefined, c.descriptors_missing, c.descriptors, c.descriptor_pairs), (100, 100, 0, 0));
    assert_eq!(run_set(&set(&line(99)), Role::Measured, 1.0).unwrap_err(), SampleError::InsufficientData { count: 99 });
    // An empty measured source has no sample at all.
    assert_eq!(run_set(&set(&[]), Role::Measured, 1.0).unwrap_err(), SampleError::InsufficientData { count: 0 });
}

// ------------------------------------------------------------------ REQ-001 voxel size

#[test]
fn req001_default_voxel_is_one_percent_of_the_reference_diagonal_and_recorded() {
    let ps = set(&grid(12, 12, 1.0));
    let reference = Aabb::new([1.0, 2.0, 3.0], [7.0, 10.0, 3.0]).unwrap();
    let out = sample(&SampleSource::Cloud(PointView::of_set(&ps)), &SampleParams::measured(reference), 0).unwrap();
    // Half extents (3, 4, 0): half diagonal 5, voxel 5 * 0.02 = 2 * 5 * 0.01.
    assert_eq!(out.voxel_basis(), VoxelBasis::ReferenceDefault { half_diagonal: 5.0, fraction: 0.01 });
    assert_eq!(out.voxel_size(), 5.0 * 0.02);
    assert_eq!(out.voxel_size(), 10.0 * 0.01);
    // User-set and recorded as such.
    let out =
        sample(&SampleSource::Cloud(PointView::of_set(&ps)), &SampleParams::measured(reference).with_voxel(0.5), 0)
            .unwrap();
    assert_eq!((out.voxel_size(), out.voxel_basis()), (0.5, VoxelBasis::Explicit));
    assert_eq!(out.samples().len(), 144);
}

#[test]
fn req001_voxel_size_refusals() {
    let ps = set(&grid(12, 12, 1.0));
    let src = SampleSource::Cloud(PointView::of_set(&ps));
    let p = SampleParams::measured(unit_box());
    assert_eq!(sample(&src, &p.with_voxel(f64::NAN), 0).unwrap_err(), SampleError::NanInput { field: "voxel_size" });
    for (v, issue) in [
        (f64::INFINITY, VoxelIssue::NotFinite),
        (f64::NEG_INFINITY, VoxelIssue::NotFinite),
        (0.0, VoxelIssue::NotPositive),
        (-0.0, VoxelIssue::NotPositive),
        (-1.0, VoxelIssue::NotPositive),
    ] {
        let e = sample(&src, &p.with_voxel(v), 0).unwrap_err();
        assert_eq!(e, SampleError::InvalidVoxelSize { voxel: v, issue }, "{v}");
        assert_eq!(e.code(), "invalid_voxel_size");
    }
    // A point reference has no diagonal.
    let pt = Aabb::new([1.0; 3], [1.0; 3]).unwrap();
    assert_eq!(
        sample(&src, &SampleParams::measured(pt), 0).unwrap_err(),
        SampleError::InvalidVoxelSize { voxel: 0.0, issue: VoxelIssue::ZeroReferenceDiagonal }
    );
    // Half diagonal 2^-1071: the voxel 2^-1071 * 0.02 underflows to zero.
    let tiny = Aabb::new([0.0; 3], [f64::from_bits(1 << 4), 0.0, 0.0]).unwrap();
    assert_eq!(
        sample(&src, &SampleParams::measured(tiny), 0).unwrap_err(),
        SampleError::InvalidVoxelSize { voxel: 0.0, issue: VoxelIssue::NotPositive }
    );
    // The smallest subnormal voxel against coordinates near 11: zero at the work scale.
    assert_eq!(
        sample(&src, &p.with_voxel(f64::from_bits(1)), 0).unwrap_err(),
        SampleError::InvalidVoxelSize { voxel: f64::from_bits(1), issue: VoxelIssue::Unrepresentable }
    );
}

#[test]
fn req002_key_limit_is_two_to_the_fifty_inclusive() {
    let limit = (1u64 << 50) as f64;
    // x - o = 2^50 voxels exactly: accepted (then too few samples).
    let at = set(&[[0.0, 0.0, 0.0], [limit, 0.0, 0.0]]);
    assert_eq!(run_set(&at, Role::Measured, 1.0).unwrap_err(), SampleError::InsufficientData { count: 2 });
    let r = run_set(&at, Role::Reference, 1.0).unwrap();
    assert_eq!(r.samples()[1].voxel(), [1 << 50, 0, 0]);
    // The next double above 2^50 is 2^50 + 0.25: refused, naming the point and the value.
    let over = set(&[[0.0, 0.0, 0.0], [limit + 0.25, 0.0, 0.0]]);
    assert_eq!(
        run_set(&over, Role::Measured, 1.0).unwrap_err(),
        SampleError::InvalidVoxelSize { voxel: 1.0, issue: VoxelIssue::TooFine { index: 1, steps: limit + 0.25 } }
    );
}

// ------------------------------------------------------------------ REQ-002 ties

#[test]
fn req002_ties_go_to_the_lowest_index_and_are_counted() {
    // Voxel 1 from origin 0: (0.75, .5, .5) and (0.25, .5, .5) are both 0.25 from the centre.
    let pts = [[0.0, 0.0, 0.0], [0.75, 0.5, 0.5], [0.25, 0.5, 0.5], [3.5, 0.5, 0.5]];
    let out = run_set(&set(&pts), Role::Reference, 1.0).unwrap();
    let got: Vec<([i64; 3], u64)> = out.samples().iter().map(|s| (s.voxel(), s.source_index())).collect();
    assert_eq!(got, [([0, 0, 0], 1), ([3, 0, 0], 3)]);
    assert_eq!(out.counts().voxel_ties, 1);
    // Swapping the two tied points swaps the choice: the rule is by index, not position.
    let swapped = [pts[0], pts[2], pts[1], pts[3]];
    let out = run_set(&set(&swapped), Role::Reference, 1.0).unwrap();
    assert_eq!(out.samples()[0].position(), [0.25, 0.5, 0.5]);
    assert_eq!(out.samples()[0].source_index(), 1);
    // No tie: the nearer point wins regardless of its index.
    let pts = [[0.0, 0.0, 0.0], [0.9, 0.5, 0.5], [0.4, 0.5, 0.5]];
    let out = run_set(&set(&pts), Role::Reference, 1.0).unwrap();
    assert_eq!(out.samples()[0].source_index(), 2);
    assert_eq!(out.counts().voxel_ties, 0);
}

// ------------------------------------------------------------------ REQ-004 normals

fn cloud_with(points: &[[f64; 3]], attrs: AttributeSet) -> PointSet {
    PointSet::new(FRAME, PointBuffer::from_points(points), attrs).unwrap()
}

#[test]
fn req004_orientation_toward_input_normal_and_sensor() {
    let pts = grid(10, 10, 1.0);
    let n = pts.len();
    // Input normals -Z: the eigenvector (0, 0, 1) is flipped to (0, 0, -1).
    let attrs = AttributeSet { normal: Some([vec![0.0; n], vec![0.0; n], vec![-1.0; n]]), ..AttributeSet::default() };
    let out = run_set(&cloud_with(&pts, attrs), Role::Reference, 0.5).unwrap();
    for s in out.samples() {
        assert_eq!(s.normal(), Some([0.0, 0.0, -1.0]));
        assert_eq!(s.normal_status(), NormalStatus::Oriented { basis: OrientationBasis::InputNormal });
    }
    assert_eq!((out.counts().oriented, out.counts().orientation_checks), (100, 100));
    // Scanner 0 at z = +2, scanner 1 without a recorded origin, scanner 2 in the plane.
    let ids: Vec<u32> = (0..n as u32).map(|i| i % 3).collect();
    let attrs = AttributeSet {
        scanner_id: Some(ids),
        scan_origins: vec![(0, [4.5, 4.5, 2.0]), (2, [100.0, 3.0, 0.0])],
        ..AttributeSet::default()
    };
    let out = run_set(&cloud_with(&pts, attrs), Role::Reference, 0.5).unwrap();
    let (mut seen0, mut seen1, mut seen2) = (0, 0, 0);
    for s in out.samples() {
        match s.source_index() % 3 {
            0 => {
                assert_eq!(s.normal(), Some([0.0, 0.0, 1.0]));
                assert_eq!(s.normal_status(), NormalStatus::Oriented { basis: OrientationBasis::SensorOrigin });
                seen0 += 1;
            }
            1 => {
                let reason = UnorientedReason::NoSensorOrigin { scanner_id: 1 };
                assert_eq!(s.normal_status(), NormalStatus::Unoriented { reason });
                seen1 += 1;
            }
            _ => {
                // n . (o - p) = 0 exactly: the sign cannot be certified.
                let reason = UnorientedReason::Ambiguous { basis: OrientationBasis::SensorOrigin };
                assert_eq!(s.normal_status(), NormalStatus::Unoriented { reason });
                assert_eq!(s.normal().map(|v| v[2].abs()), Some(1.0));
                seen2 += 1;
            }
        }
    }
    assert_eq!((seen0, seen1, seen2), (34, 33, 33));
    assert_eq!((out.counts().oriented, out.counts().unoriented, out.counts().orientation_checks), (34, 66, 67));
    // No attributes: unoriented with the reason.
    let out = run_set(&set(&pts), Role::Reference, 0.5).unwrap();
    for s in out.samples() {
        assert_eq!(s.normal_status(), NormalStatus::Unoriented { reason: UnorientedReason::NoReference });
    }
}

fn tri_normal(m: &Mesh, t: u64) -> [f64; 3] {
    let tr = m.triangle(t).unwrap();
    let (a, b, c) = (m.vertex(tr[0]).unwrap(), m.vertex(tr[1]).unwrap(), m.vertex(tr[2]).unwrap());
    let (e, f) = ([b[0] - a[0], b[1] - a[1], b[2] - a[2]], [c[0] - a[0], c[1] - a[1], c[2] - a[2]]);
    [e[1] * f[2] - e[2] * f[1], e[2] * f[0] - e[0] * f[2], e[0] * f[1] - e[1] * f[0]]
}

#[test]
fn req004_mesh_and_cad_orientation() {
    let m = mesh_of("box_mesh.json");
    let params = SampleParams { role: Role::Reference, voxel: VoxelSize::Explicit(0.002) };
    let out = sample(&SampleSource::Mesh(&m), &params, 9).unwrap();
    let mut oriented = 0;
    for s in out.samples() {
        let t = s.triangle().unwrap();
        if let NormalStatus::Oriented { basis } = s.normal_status() {
            assert_eq!(basis, OrientationBasis::SurfaceNormal);
            let n = s.normal().unwrap();
            let w = tri_normal(&m, t);
            assert!(n[0] * w[0] + n[1] * w[1] + n[2] * w[2] > 0.0);
            oriented += 1;
        }
    }
    assert_eq!(oriented, out.counts().oriented);
    assert!(oriented > out.samples().len() as u64 / 2);
    // One flipped triangle: the mesh is not oriented, so no sample is; as CAD (the face sense
    // orients every triangle) the samples are oriented by their own triangle.
    let v: Vec<[f64; 3]> = (0..m.vertex_count()).map(|i| m.vertex(i).unwrap()).collect();
    let mut t: Vec<[u64; 3]> = m.triangles().collect();
    t[0] = [t[0][0], t[0][2], t[0][1]];
    let flipped = Mesh::from_points(FRAME, &v, &t).unwrap();
    assert!(!flipped.facts().oriented);
    let out = sample(&SampleSource::Mesh(&flipped), &params, 9).unwrap();
    assert_eq!(out.counts().oriented, 0);
    assert!(!out.area().unwrap().oriented);
    for s in out.samples() {
        if s.normal().is_some() {
            assert_eq!(s.normal_status(), NormalStatus::Unoriented { reason: UnorientedReason::MeshNotOriented });
        }
    }
    let cad = sample(&SampleSource::Cad(TessView::new(&flipped)), &params, 9).unwrap();
    assert!(cad.area().unwrap().oriented);
    assert!(cad.counts().oriented > 0);
    for s in cad.samples() {
        if let Some(n) = s.normal() {
            if s.oriented() {
                let w = tri_normal(&flipped, s.triangle().unwrap());
                assert!(n[0] * w[0] + n[1] * w[1] + n[2] * w[2] > 0.0);
            }
        }
    }
}

#[test]
fn req004_undefined_normals_carry_their_reason() {
    // 20 coincident points: one voxel, every offset zero.
    let out = run_set(&set(&[[1.0, 2.0, 3.0]; 20]), Role::Reference, 1.0).unwrap();
    assert_eq!(out.samples().len(), 1);
    assert!(out.below_minimum());
    assert_eq!(out.samples()[0].normal_status(), NormalStatus::Undefined { issue: NormalIssue::Coincident });
    assert_eq!(out.samples()[0].descriptor_status(), DescriptorStatus::NoNormal);
    // Two points: two neighbours only.
    let out = run_set(&set(&[[0.0; 3], [1.0, 0.0, 0.0]]), Role::Reference, 0.5).unwrap();
    for s in out.samples() {
        assert_eq!(s.normal_status(), NormalStatus::Undefined { issue: NormalIssue::TooFewNeighbours { found: 2 } });
    }
    assert_eq!(out.counts().normals_undefined, 2);
}

#[test]
fn req004_sixteenth_neighbour_ties_are_counted() {
    // A 6 x 6 unit grid: every point is a sample (voxel 0.5) and many 16th/17th neighbours tie.
    let pts = grid(6, 6, 1.0);
    let out = run_set(&set(&pts), Role::Reference, 0.5).unwrap();
    assert_eq!(out.counts().normals_computed, 36);
    let mut ties = 0;
    for p in &pts {
        let mut d: Vec<f64> = pts.iter().map(|q| d2(*q, *p)).collect();
        d.sort_by(f64::total_cmp);
        if d[15] == d[16] {
            ties += 1;
        }
    }
    assert!(ties > 0);
    assert_eq!(out.counts().knn_ties, ties);
}

// ------------------------------------------------------------------ REQ-005 descriptor paths

#[test]
fn req005_weights_vanish_at_the_radius() {
    // Grid spacing 5 = the radius (voxel 1): axis neighbours sit exactly at s = 1, weight zero.
    let pts = grid(4, 5, 5.0);
    let out = run_set(&set(&pts), Role::Reference, 1.0).unwrap();
    let mut zero = 0;
    for s in out.samples() {
        let nc = s.neighbours();
        assert_eq!((nc.used, nc.without_normal, nc.coincident), (0, 0, 0));
        assert_eq!(nc.within_radius, nc.zero_weight);
        zero += nc.zero_weight;
        assert_eq!(s.descriptor_status(), DescriptorStatus::NoWeightedNeighbours);
        assert_eq!(s.descriptor(), None);
    }
    // 15 horizontal and 16 vertical adjacent pairs, each seen from both ends.
    assert_eq!(zero, 62);
    assert_eq!(out.counts().descriptors_missing, 20);
}

#[test]
fn req005_coincident_and_normal_less_neighbours_are_skipped_and_counted() {
    // A unit plane grid, one point duplicated, and a dense line 3 above it (no normals there).
    let mut pts = grid(20, 20, 1.0);
    pts.push([5.0, 5.0, 0.0]);
    let line0 = pts.len();
    for i in 0..60 {
        pts.push([2.0 + 0.1 * i as f64, 7.0, 3.0]);
    }
    let out = run_set(&set(&pts), Role::Reference, 2.0).unwrap();
    let r = 5.0 * 2.0;
    let mut want_coincident = 0;
    let mut want_without = 0;
    let mut got_without = 0;
    for s in out.samples() {
        let i = s.source_index() as usize;
        let p = pts[i];
        let nc = s.neighbours();
        if i >= line0 {
            assert_eq!(s.descriptor_status(), DescriptorStatus::NoNormal);
            continue;
        }
        let mut within = 0;
        let mut coincident = 0;
        let mut line = 0;
        for (j, q) in pts.iter().enumerate() {
            if j == i || d2(*q, p) > r * r {
                continue;
            }
            within += 1;
            if d2(*q, p) == 0.0 {
                coincident += 1;
            } else if j >= line0 {
                line += 1;
            }
        }
        assert_eq!(nc.within_radius, within);
        assert_eq!(nc.coincident, coincident);
        assert_eq!(nc.without_normal, line);
        assert_eq!(nc.used + nc.zero_weight + nc.without_normal + nc.coincident, nc.within_radius);
        want_coincident += coincident;
        want_without += line;
        got_without += nc.without_normal;
    }
    assert!(want_coincident > 0 && want_without > 0, "{want_coincident} {want_without}");
    assert_eq!(got_without, want_without);
}

// ------------------------------------------------------------------ refusals

#[test]
fn empty_and_arealess_sources() {
    assert_eq!(run_set(&set(&[]), Role::Reference, 1.0).unwrap_err(), SampleError::EmptySource);
    // One triangle with a repeated index and one collinear triangle.
    let v = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]];
    let m = Mesh::from_points(FRAME, &v, &[[0, 0, 1], [0, 1, 2]]).unwrap();
    let params = SampleParams { role: Role::Reference, voxel: VoxelSize::Explicit(0.1) };
    let e = sample(&SampleSource::Mesh(&m), &params, 9).unwrap_err();
    assert_eq!(e, SampleError::NoArea { triangles: 2, degenerate: 1, zero_area: 1 });
    assert_eq!(e.code(), "no_area");
    let params = SampleParams { role: Role::Measured, ..params };
    assert_eq!(sample(&SampleSource::Mesh(&m), &params, 9).unwrap_err(), SampleError::InsufficientData { count: 0 });
    let nothing = set(&[]);
    assert_eq!(SampleSource::Cloud(PointView::of_set(&nothing)).aabb(), None);
}

#[test]
fn area_sample_budget_refusal() {
    // Unit cube: twelve triangles of twice-area 1, W = 12; voxel 2^-12 gives q = 24 * 2^24.
    let v: Vec<[f64; 3]> = (0..8).map(|k| [(k & 1) as f64, ((k >> 1) & 1) as f64, ((k >> 2) & 1) as f64]).collect();
    let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    let mut t = Vec::new();
    for q in quads {
        t.push([q[0], q[1], q[2]]);
        t.push([q[0], q[2], q[3]]);
    }
    let m = Mesh::from_points(FRAME, &v, &t).unwrap();
    let params = SampleParams { role: Role::Reference, voxel: VoxelSize::Explicit(1.0 / 4096.0) };
    let e = sample(&SampleSource::Mesh(&m), &params, 9).unwrap_err();
    assert_eq!(e, SampleError::AreaSampleBudget { draws: 24.0 * 16_777_216.0, limit: MAX_AREA_DRAWS });
    // Just above the limit: two unit triangles (W = 2) and a voxel a little below 2^-11.
    let sq = Mesh::from_points(FRAME, &v[0..4], &[[0, 1, 3], [0, 3, 2]]).unwrap();
    let vx = f64::from_bits((1.0_f64 / 2048.0).to_bits() - 1);
    let params = SampleParams { role: Role::Reference, voxel: VoxelSize::Explicit(vx) };
    match sample(&SampleSource::Mesh(&sq), &params, 9).unwrap_err() {
        SampleError::AreaSampleBudget { draws, limit } => {
            assert_eq!(limit, 1 << 24);
            assert!(draws > (1u64 << 24) as f64);
            assert_eq!(draws, 4.0 / (vx * vx));
        }
        other => panic!("{other:?}"),
    }
    // A coarse voxel: q = 2 W / v^2 = 24 / 4 = 6 draws exactly, and q < 1 still draws once.
    let params = SampleParams { role: Role::Reference, voxel: VoxelSize::Explicit(2.0) };
    assert_eq!(sample(&SampleSource::Mesh(&m), &params, 9).unwrap().area().unwrap().draws, 6);
    let params = SampleParams { role: Role::Reference, voxel: VoxelSize::Explicit(8.0) };
    let one = sample(&SampleSource::Mesh(&m), &params, 9).unwrap();
    assert_eq!((one.area().unwrap().draws, one.samples().len()), (1, 1));
}

#[test]
fn error_codes_and_messages() {
    let cases = [
        (SampleError::EmptySource, "empty_source", "empty_source: the reference has no point"),
        (SampleError::WorkBudget { limit: 7 }, "work_budget", "work_budget: more than 7 descriptor radius hits"),
        (SampleError::AllocationFailed, "allocation_failed", "allocation_failed"),
        (SampleError::TooManyPoints { count: 9, limit: 8 }, "too_many_points", "too_many_points: 9 > 8"),
        (SampleError::Internal { code: "x" }, "internal", "internal: x"),
        (SampleError::NanInput { field: "voxel_size" }, "nan_input", "nan_input: voxel_size"),
    ];
    for (e, code, msg) in cases {
        assert_eq!(e.code(), code);
        assert_eq!(e.to_string(), msg);
    }
    for (i, code) in [
        (VoxelIssue::NotPositive, "not_positive"),
        (VoxelIssue::NotFinite, "not_finite"),
        (VoxelIssue::ZeroReferenceDiagonal, "zero_reference_diagonal"),
        (VoxelIssue::TooFine { index: 0, steps: 1.0 }, "too_fine"),
        (VoxelIssue::Unrepresentable, "unrepresentable"),
    ] {
        assert_eq!(i.code(), code);
    }
}

#[test]
fn req005_a_weight_that_underflows_is_skipped_and_counted() {
    // Coordinates below 2 keep the work scale at 1. With voxel 0.4, p = 0 and
    // q = (2^-537, 0, 0) are alone in the first voxel, at the same rounded distance from its
    // centre; q has the lower index and is the sample (a counted tie). d2(p, q) = 2^-1074 > 0, but s = 2^-537 / 2 squares to zero, so p has weight
    // zero. Of the 0.5-spaced 4 x 4 grid, all but (1.5, 1.5) lie within R = 5 * 0.4 = 2 (at
    // most sqrt(3.25)): 15 within, p skipped, 14 used.
    let q = f64::from_bits((1023 - 537) << 52);
    let mut pts = vec![[q, 0.0, 0.0]];
    pts.extend(grid(4, 4, 0.5));
    let out = run_set(&set(&pts), Role::Reference, 0.4).unwrap();
    assert_eq!(out.counts().voxel_ties, 1);
    let s = out.samples().iter().find(|s| s.source_index() == 0).unwrap();
    assert_eq!(s.voxel(), [0, 0, 0]);
    let nc = s.neighbours();
    assert_eq!((nc.within_radius, nc.zero_weight, nc.used, nc.coincident, nc.without_normal), (15, 1, 14, 0, 0));
    assert_eq!(s.descriptor_status(), DescriptorStatus::Computed);
}

#[test]
fn req004_an_input_normal_in_the_plane_is_ambiguous() {
    let pts = grid(10, 10, 1.0);
    let n = pts.len();
    let attrs = AttributeSet { normal: Some([vec![1.0; n], vec![0.0; n], vec![0.0; n]]), ..AttributeSet::default() };
    let out = run_set(&cloud_with(&pts, attrs), Role::Reference, 0.5).unwrap();
    let reason = UnorientedReason::Ambiguous { basis: OrientationBasis::InputNormal };
    for s in out.samples() {
        assert_eq!(s.normal_status(), NormalStatus::Unoriented { reason });
        assert_eq!(s.normal(), Some([0.0, 0.0, 1.0]));
    }
    assert_eq!((out.counts().orientation_checks, out.counts().oriented), (100, 0));
}

#[test]
fn source_bounding_boxes() {
    let m = mesh_of("box_mesh.json");
    let want = Aabb::new([0.005, -0.01, 0.0], [0.005 + 0.04, -0.01 + 0.03, 0.02]).unwrap();
    assert_eq!(SampleSource::Mesh(&m).aabb(), Some(want));
    assert_eq!(SampleSource::Cad(TessView::new(&m)).aabb(), Some(want));
    let ps = set(&[[1.0, -2.0, 3.0], [-1.0, 5.0, 0.5]]);
    let b = SampleSource::Cloud(PointView::of_set(&ps)).aabb().unwrap();
    assert_eq!((b.min(), b.max()), ([-1.0, -2.0, 0.5], [1.0, 5.0, 3.0]));
}

// ------------------------------------------------------------------ bounded work on clusters

#[test]
fn duplicate_clusters_are_decided_without_queries() {
    // A 10 x 10 plane grid (spacing 0.1) with 20000 exact copies of one point among it and
    // 1000 distinct points within 2^-590 of the grid corner (pairwise d2 = 0: their squared
    // differences underflow). Without the crowding rule every one of them would run a
    // 17-nearest query visiting the whole cluster, n * m work.
    let mut pts = grid(10, 10, 0.1);
    let copies = 20_000;
    for _ in 0..copies {
        pts.push([0.45, 0.45, 0.0]);
    }
    let tiny = f64::from_bits((1023 - 600) << 52);
    for j in 1..=1000 {
        pts.push([j as f64 * tiny, 0.0, 0.0]);
    }
    let out = run_set(&set(&pts), Role::Reference, 0.1).unwrap();
    let c = out.counts();
    // Every copy and near copy is a descriptor neighbour of some grid sample, so each has its
    // normal decided once; so has the grid corner, which shares their cell.
    assert_eq!(c.normals_crowded, copies + 1000 + 1);
    assert_eq!(c.normals_computed, c.knn_queries + c.normals_crowded);
    // Queries ran only for the other 99 grid points (at most).
    assert!(c.knn_queries <= 99, "{}", c.knn_queries);
    assert!(c.knn_ties >= c.normals_crowded);
    let corner = out.samples().iter().find(|s| s.source_index() == 0).unwrap();
    assert_eq!(corner.normal_status(), NormalStatus::Undefined { issue: NormalIssue::Coincident });
    // Grid samples skip the copies as normal-less neighbours.
    assert!(out.samples().iter().any(|s| s.neighbours().without_normal >= copies));
}

#[test]
fn crowding_starts_at_seventeen_and_changes_no_result() {
    // 16 copies: queried (the 17th neighbour is a grid point, no tie); 17 copies: decided
    // from the cell, with the tie the query would have found. Both are Coincident.
    for (copies, crowded) in [(16_u64, 0_u64), (17, 17)] {
        let mut pts = vec![[0.45, 0.45, 0.0]; copies as usize];
        pts.extend(grid(10, 10, 0.1));
        let out = run_set(&set(&pts), Role::Reference, 0.1).unwrap();
        let s = out.samples().iter().find(|s| s.source_index() == 0).unwrap();
        assert_eq!(s.normal_status(), NormalStatus::Undefined { issue: NormalIssue::Coincident }, "{copies}");
        let c = out.counts();
        assert_eq!(c.normals_crowded, crowded, "{copies}");
        assert_eq!(c.normals_computed, c.knn_queries + c.normals_crowded, "{copies}");
        // Each crowded point counts the 16th tie its query would have found.
        assert!(c.knn_ties >= crowded, "{copies}");
    }
}

#[test]
fn near_ties_at_the_sixteenth_neighbour_are_counted() {
    // 15 points at x = 0..14, then x = 16 and 16 + 2^-46: 17 points, so a query's 16th and
    // 17th neighbours are its two farthest. From x = j that is the pair (16 - j, 16 - j +
    // 2^-46, relative gap about 2^-45 / (16 - j), below 1e-12) while 16 - j >= j, so for
    // j = 0..8; from j >= 9 the point x = 0 is the farthest. The pair's own queries end at
    // x = 1 and x = 0, distinct.
    let mut pts: Vec<[f64; 3]> = (0..15).map(|i| [i as f64, 0.0, 0.0]).collect();
    pts.push([16.0, 0.0, 0.0]);
    pts.push([16.0 + f64::from_bits((1023 - 46) << 52), 0.0, 0.0]);
    let out = run_set(&set(&pts), Role::Reference, 0.5).unwrap();
    let c = out.counts();
    // 16 samples (the last two share a voxel); collinear, so no descriptor asks for more.
    assert_eq!((c.samples, c.normals_computed, c.knn_queries), (16, 16, 16));
    assert_eq!((c.knn_near_ties, c.knn_ties), (9, 0));
}
