//! Integration & acceptance tests for `ALN.PRE.GLOBAL.HYPO` and `ALN.PRE.GLOBAL.SCORE`, plus
//! full end-to-end arbitrary-pose SE(3) global prealignment -> certified `<= 0.01 pm` ICP.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use core::f64::consts::PI;
use core::sync::atomic::AtomicBool;

use fid_align_solve::constr::{validate, DofLocks, FrameContext, LockFrameRef, WeightSpec};
use fid_align_solve::icp::{bestfit, BestfitParams, Metric, Reference, Scope};
use fid_align_solve::pre_ambig::{filter_candidates, AmbigKind, AmbigOptions, PrealignHints};
use fid_align_solve::pre_hypo::{
    generate, HypoError, HypoMethod, HypoMethods, HypoParams, HypoWarning, Hypothesis, CONSENSUS_ALGORITHM_ID,
    PRINCIPAL_AXES_ALGORITHM_ID,
};
use fid_align_solve::pre_sample::{sample, PointView, SampleParams, SampleSource};
use fid_align_solve::pre_score::{score, ScoreError, ScoreParams};
use fid_align_solve::stop::StopCriteria;
use fid_align_solve::Threshold;
use fid_geo_dist::{MeshTarget, SignTarget};
use fid_geo_frame::xform::{mat_mul, mat_t_vec, mat_vec, transpose};
use fid_geo_frame::{AxisAngle, FrameId, FrameTree, Rigid, Transform};
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::{FrameRef, Mesh, PointSet};

const TEST_FRAME: FrameRef = FrameRef::from_bytes(*b"aln.pre.global.t");

fn apply_point(pose: &Rigid, p: &[f64; 3]) -> [f64; 3] {
    let rp = mat_vec(&pose.r(), p);
    let t = pose.t();
    [rp[0] + t[0], rp[1] + t[1], rp[2] + t[2]]
}

/// Builds a watertight, manifold, outward-oriented, strictly asymmetric L-bracket with an oblique
/// sloped top face (12 vertices, 20 triangles, zero rotational or mirror symmetry).
fn asymmetric_bracket_mesh() -> (Mesh, PrimitiveBvh) {
    let base_2d: [[f64; 2]; 6] =
        [[0.000, 0.000], [0.080, 0.000], [0.080, 0.025], [0.035, 0.025], [0.035, 0.060], [0.000, 0.060]];
    let mut verts = Vec::with_capacity(12);
    for [x, y] in base_2d {
        verts.push([x, y, 0.0]);
    }
    for [x, y] in base_2d {
        let z_top = 0.040 + 0.15 * x + 0.08 * y;
        verts.push([x, y, z_top]);
    }
    let mut tris: Vec<[u64; 3]> = Vec::with_capacity(20);
    // Bottom cap (outward normal -z): fan from reflex vertex 3.
    tris.push([3, 1, 0]);
    tris.push([3, 2, 1]);
    tris.push([3, 5, 4]);
    tris.push([3, 0, 5]);
    // Top cap (outward normal +z-ish): fan from reflex vertex 9 (= 3 + 6).
    tris.push([9, 6, 7]);
    tris.push([9, 7, 8]);
    tris.push([9, 10, 11]);
    tris.push([9, 11, 6]);
    // 6 side walls (outward normals).
    for i in 0u64..6 {
        let j = (i + 1) % 6;
        tris.push([i, j, j + 6]);
        tris.push([i, j + 6, i + 6]);
    }
    let mesh = Mesh::from_points(TEST_FRAME, &verts, &tris).expect("bracket mesh");
    let payload: Vec<u64> = (0..tris.len() as u64).collect();
    let bvh = PrimitiveBvh::build(&mesh, &payload, 1).expect("bracket bvh");
    (mesh, bvh)
}

/// Computes pose error `(translation_m at reference_centre, rotation_deg)` between `got` and `true_pose`.
fn pose_error(got: &Rigid, true_pose: &Rigid, ref_centre: [f64; 3]) -> (f64, f64) {
    // Inverse images of reference_centre in measured frame.
    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let m_got = mat_t_vec(&got.r(), &sub(ref_centre, got.t()));
    let m_true = mat_t_vec(&true_pose.r(), &sub(ref_centre, true_pose.t()));
    let d = sub(m_got, m_true);
    let trans_m = ((d[0] * d[0] + d[1] * d[1]) + d[2] * d[2]).sqrt();

    let mm = mat_mul(&true_pose.r(), &transpose(&got.r()));
    let ax = [mm[2][1] - mm[1][2], mm[0][2] - mm[2][0], mm[1][0] - mm[0][1]];
    let sn = 0.5 * ((ax[0] * ax[0] + ax[1] * ax[1]) + ax[2] * ax[2]).sqrt();
    let cs = 0.5 * (((mm[0][0] + mm[1][1]) + mm[2][2]) - 1.0);
    let deg = sn.atan2(cs) * (180.0 / PI);
    (trans_m, deg)
}

/// Generates deterministic area-uniform surface points across `mesh` (number of points per
/// triangle proportional to triangle area) and transforms them by `true_pose.inverse()` so
/// `true_pose(measured) == reference`.
fn sample_moved_cloud(mesh: &Mesh, true_pose: &Rigid, spacing_m: f64) -> PointSet {
    let inv = match Transform::Rigid(*true_pose).inverse().expect("inv") {
        Transform::Rigid(r) => r,
        Transform::Similarity(_) => unreachable!(),
    };
    let mut pts = Vec::new();
    let target_cell_area = spacing_m * spacing_m;
    let mut rng_state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next_u01 = || -> f64 {
        rng_state = rng_state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((rng_state >> 11) as f64) * (1.0 / 9_007_199_254_740_992.0)
    };
    for ti in 0..mesh.triangle_count() {
        let [ia, ib, ic] = mesh.triangle(ti).expect("tri");
        let a = mesh.vertex(ia).expect("va");
        let b = mesh.vertex(ib).expect("vb");
        let c = mesh.vertex(ic).expect("vc");
        let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let cr = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
        let area = 0.5 * ((cr[0] * cr[0] + cr[1] * cr[1]) + cr[2] * cr[2]).sqrt();
        let count = ((area / target_cell_area).ceil() as usize).max(16);
        for _ in 0..count {
            let r1 = next_u01().sqrt();
            let r2 = next_u01();
            let wa = 1.0 - r1;
            let wb = r1 * (1.0 - r2);
            let wc = r1 * r2;
            let p_ref = [
                a[0] * wa + b[0] * wb + c[0] * wc,
                a[1] * wa + b[1] * wb + c[1] * wc,
                a[2] * wa + b[2] * wb + c[2] * wc,
            ];
            pts.push(apply_point(&inv, &p_ref));
        }
    }
    PointSet::from_points(TEST_FRAME, &pts).expect("measured point set")
}

fn make_rigid(axis: [f64; 3], angle_rad: f64, t: [f64; 3]) -> Rigid {
    let n = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
    let r =
        AxisAngle { axis: [axis[0] / n, axis[1] / n, axis[2] / n], angle: angle_rad }.to_matrix().expect("axis-angle");
    Rigid::new(r, t).expect("rigid")
}

/// Builds a watertight, manifold, outward-oriented machined calibration solid: flat datum base
/// (`z = 0`), vertical machined side walls, and a smoothly sculpted strictly-asymmetric freeform
/// top surface (`nx × ny` grid). Every face is outward-oriented and zero-symmetry.
fn machined_freeform_solid_mesh(nx: usize, ny: usize) -> (Mesh, PrimitiveBvh) {
    let lx = 0.100_f64;
    let ly = 0.024_f64;
    let mut verts: Vec<[f64; 3]> = Vec::with_capacity(2 * nx * ny);
    // Top grid: indices 0 .. nx*ny
    for iy in 0..ny {
        let v = (iy as f64) / ((ny - 1) as f64);
        let y = ly * v;
        for ix in 0..nx {
            let u = (ix as f64) / ((nx - 1) as f64);
            let x = lx * u;
            let z = 0.014
                + 0.009 * (PI * u).sin() * (PI * v).sin()
                + 0.007 * (2.0 * PI * u + 0.4).sin() * (PI * v + 0.2).cos()
                + 0.006 * u * u * (0.3 + v)
                + 0.004 * (2.0 * PI * v).sin() * u;
            verts.push([x, y, z]);
        }
    }
    // Bottom grid: indices nx*ny .. 2*nx*ny (z = 0)
    let bot_off = (nx * ny) as u64;
    for iy in 0..ny {
        let v = (iy as f64) / ((ny - 1) as f64);
        let y = ly * v;
        for ix in 0..nx {
            let u = (ix as f64) / ((nx - 1) as f64);
            let x = lx * u;
            verts.push([x, y, 0.0]);
        }
    }
    let idx = |ix: usize, iy: usize| -> u64 { (iy * nx + ix) as u64 };
    let mut tris: Vec<[u64; 3]> = Vec::new();
    // Top cap (+z outward) and bottom cap (-z outward).
    for iy in 0..(ny - 1) {
        for ix in 0..(nx - 1) {
            let a = idx(ix, iy);
            let b = idx(ix + 1, iy);
            let c = idx(ix + 1, iy + 1);
            let d = idx(ix, iy + 1);
            tris.push([a, b, c]);
            tris.push([a, c, d]);
            tris.push([bot_off + a, bot_off + c, bot_off + b]);
            tris.push([bot_off + a, bot_off + d, bot_off + c]);
        }
    }
    // Side walls (all outward-oriented):
    for ix in 0..(nx - 1) {
        let a = idx(ix, 0);
        let b = idx(ix + 1, 0);
        tris.push([bot_off + a, bot_off + b, b]);
        tris.push([bot_off + a, b, a]);
    }
    for ix in 0..(nx - 1) {
        let a = idx(ix, ny - 1);
        let b = idx(ix + 1, ny - 1);
        tris.push([bot_off + b, bot_off + a, a]);
        tris.push([bot_off + b, a, b]);
    }
    for iy in 0..(ny - 1) {
        let a = idx(nx - 1, iy);
        let b = idx(nx - 1, iy + 1);
        tris.push([bot_off + a, bot_off + b, b]);
        tris.push([bot_off + a, b, a]);
    }
    for iy in 0..(ny - 1) {
        let a = idx(0, iy);
        let b = idx(0, iy + 1);
        tris.push([bot_off + b, bot_off + a, a]);
        tris.push([bot_off + b, a, b]);
    }
    let mesh = Mesh::from_points(TEST_FRAME, &verts, &tris).expect("freeform solid mesh");
    let payload: Vec<u64> = (0..tris.len() as u64).collect();
    let bvh = PrimitiveBvh::build(&mesh, &payload, 1).expect("freeform solid bvh");
    (mesh, bvh)
}

#[test]
fn hypo_ac1_and_score_ac1_end_to_end_180_deg_to_sub_picometre() {
    let (mesh, bvh) = machined_freeform_solid_mesh(16, 10);
    let aabb = mesh.aabb().expect("aabb");
    let mn = aabb.min();
    let mx = aabb.max();
    let ref_centre = [0.5 * mn[0] + 0.5 * mx[0], 0.5 * mn[1] + 0.5 * mx[1], 0.5 * mn[2] + 0.5 * mx[2]];
    let st = SignTarget::new(MeshTarget::new(&mesh, &bvh).expect("mesh target")).expect("sign target");

    // Arbitrary large SE(3) poses including a full 180-degree flip and oblique multi-axis rotations.
    let true_poses = [
        make_rigid([0.3, -0.7, 0.65], PI, [0.25, -0.18, 0.42]),
        make_rigid([-0.8, 0.2, 0.55], 2.35, [-0.14, 0.31, -0.22]),
    ];

    let ref_sampled = sample(&SampleSource::Mesh(&mesh), &SampleParams::reference(aabb), 1).expect("sample ref");
    let voxel = ref_sampled.voxel_size();

    for (case_idx, true_pose) in true_poses.iter().enumerate() {
        let meas_set = sample_moved_cloud(&mesh, true_pose, 0.00075);
        let meas_sampled = sample(&SampleSource::Cloud(PointView::of_set(&meas_set)), &SampleParams::measured(aabb), 1)
            .expect("sample meas");

        // HYPO AC-1: top 8 hypotheses with seed 1 contains a pose within 2 voxels and 2 degrees.
        let hypo_params = HypoParams { iterations: 20_000, threads: 4, ..HypoParams::default() };
        let hypo_out = generate(&meas_sampled, &ref_sampled, &hypo_params, 1).expect("generate hypos");
        assert!(hypo_out.warnings().is_empty(), "unexpected warnings: {:?}", hypo_out.warnings());
        assert!(hypo_out.hypotheses().len() >= 24);
        assert_eq!(hypo_out.counts().principal_axes_emitted, 24);

        let top8 = &hypo_out.hypotheses()[..8.min(hypo_out.hypotheses().len())];
        let top8_errs: Vec<(f64, f64, &'static str, u32)> = top8
            .iter()
            .map(|h| {
                let (t, d) = pose_error(&h.pose, true_pose, ref_centre);
                (t, d, h.method, h.inliers)
            })
            .collect();
        let ac1_ok = top8_errs.iter().any(|&(t, d, _, _)| t <= 2.0 * voxel && d <= 2.0);
        assert!(
            ac1_ok,
            "case {case_idx} HYPO AC-1 failed (voxel={voxel}): top8 = {top8_errs:?}, counts = {:?}",
            hypo_out.counts()
        );

        // SCORE AC-1: top candidate within 0.1 mm and 0.1 degree with inlier_fraction >= 0.95.
        let cancel = AtomicBool::new(false);
        let score_params = ScoreParams { threads: 4, ..ScoreParams::new(TEST_FRAME) };
        let score_out =
            score(hypo_out.hypotheses(), &meas_sampled, Reference::Mesh(&st), &score_params, &cancel).expect("score");
        let top = score_out.candidates().first().expect("top scored candidate");
        let (sc_trans, sc_deg) = pose_error(&top.pose, true_pose, ref_centre);
        assert!(
            sc_trans <= 1e-4 && sc_deg <= 0.1 && top.inlier_fraction >= 0.95,
            "case {case_idx} SCORE AC-1 failed: trans={sc_trans:e} m, deg={sc_deg:e}, inliers={}",
            top.inlier_fraction
        );

        // Pass top K to ALN.PRE.AMBIG -> must select Unique!
        let ambig_cands = score_out.ambig_candidates();
        let ambig =
            filter_candidates(&ambig_cands, &PrealignHints::default(), AmbigOptions::new(score_out.reference_centre()))
                .expect("ambig filter");
        assert_eq!(
            ambig.kind(),
            AmbigKind::Unique,
            "case {case_idx}: asymmetric part must resolve uniquely; candidates={:?}",
            score_out
                .candidates()
                .iter()
                .map(|c| (c.score, c.trimmed_rms, pose_error(&c.pose, true_pose, ref_centre), c.method))
                .collect::<Vec<_>>()
        );

        // Final full-precision ICP certification -> must reach <= 0.01 pm (1e-14 m)!
        let tree = FrameTree::new();
        let fctx = FrameContext { tree: &tree, parent: FrameId::WORLD };
        let cs = validate(
            DofLocks::NONE,
            LockFrameRef::Parent,
            &fctx,
            &top.pose,
            &WeightSpec::default(),
            meas_set.len() as usize,
        )
        .expect("constraints");
        let bf_params = BestfitParams {
            frame: TEST_FRAME,
            scope: Scope::GLOBAL,
            metric: Metric::PointToPlane,
            constraints: &cs,
            outlier: None,
            stop: StopCriteria {
                max_iterations: 40,
                translation_tol: 1e-14,
                rotation_tol: 1e-14,
                ..StopCriteria::default()
            },
            max_corr_distance: None,
            threads: 4,
            cond_threshold: Threshold::default(),
        };
        let bf = bestfit(&meas_set, Reference::Mesh(&st), &bf_params, &cancel).expect("final bestfit");
        let certified = bf.final_pose().expect("final ICP must converge");
        let (final_trans, final_deg) = pose_error(&certified.pose(), true_pose, ref_centre);
        assert!(
            final_trans <= 1e-14 && final_deg <= 1e-11,
            "case {case_idx} final certified ICP failed <= 0.01 pm: trans={final_trans:e} m, deg={final_deg:e}"
        );
    }
}

#[test]
fn hypo_consensus_only_recovers_arbitrary_180_deg_pose_on_freeform_part() {
    // Smooth asymmetric doubly-curved freeform surface (rich local normal variation everywhere,
    // zero symmetry). Disable principal_axes to prove descriptor consensus alone recovers a 180-deg
    // arbitrary SE(3) pose to within 2 voxels and 2 degrees!
    let mut ref_pts = Vec::new();
    let nx = 72usize;
    let ny = 56usize;
    for ix in 0..nx {
        let u = (ix as f64) / ((nx - 1) as f64);
        let x = 0.08 * u;
        for iy in 0..ny {
            let v = (iy as f64) / ((ny - 1) as f64);
            let y = 0.06 * v;
            // Asymmetric multi-frequency freeform height field with distinct local curvature.
            let z = 0.016 * (PI * u).sin() * (PI * v).sin()
                + 0.009 * (2.0 * PI * u + 0.4).sin() * (PI * v + 0.2).cos()
                + 0.006 * u * u * v
                + 0.005 * (3.0 * PI * v).sin() * u;
            ref_pts.push([x, y, z]);
        }
    }
    let true_pose = make_rigid([0.6, -0.5, 0.62], PI, [0.35, -0.22, 0.19]);
    let inv = match Transform::Rigid(true_pose).inverse().expect("inv") {
        Transform::Rigid(r) => r,
        Transform::Similarity(_) => unreachable!(),
    };
    let meas_pts: Vec<[f64; 3]> = ref_pts.iter().map(|p| apply_point(&inv, p)).collect();
    let ref_set = PointSet::from_points(TEST_FRAME, &ref_pts).expect("ref freeform");
    let meas_set = PointSet::from_points(TEST_FRAME, &meas_pts).expect("meas freeform");
    let aabb = ref_set.aabb().expect("freeform aabb");
    let mn = aabb.min();
    let mx = aabb.max();
    let ref_centre = [0.5 * mn[0] + 0.5 * mx[0], 0.5 * mn[1] + 0.5 * mx[1], 0.5 * mn[2] + 0.5 * mx[2]];
    let ref_s = sample(&SampleSource::Cloud(PointView::of_set(&ref_set)), &SampleParams::reference(aabb), 1)
        .expect("ref sample");
    let meas_s = sample(&SampleSource::Cloud(PointView::of_set(&meas_set)), &SampleParams::measured(aabb), 1)
        .expect("meas sample");
    let voxel = ref_s.voxel_size();

    let params = HypoParams {
        iterations: 20_000,
        methods: HypoMethods { consensus: true, principal_axes: false },
        threads: 4,
        ..HypoParams::default()
    };
    let out = generate(&meas_s, &ref_s, &params, 1).expect("consensus only");
    assert_eq!(out.counts().principal_axes_emitted, 0);
    assert!(out.counts().consensus_kept > 0);
    assert!(out.hypotheses().iter().all(|h| h.method == CONSENSUS_ALGORITHM_ID));
    let top8 = &out.hypotheses()[..8.min(out.hypotheses().len())];
    let top8_errs: Vec<_> = top8.iter().map(|h| (pose_error(&h.pose, &true_pose, ref_centre), h.inliers)).collect();
    let ok = top8_errs.iter().any(|&((t, d), _)| t <= 2.0 * voxel && d <= 2.0);
    assert!(
        ok,
        "consensus-only failed (n_meas={}, voxel={voxel}): counts={:?}, top8={top8_errs:?}",
        meas_s.samples().len(),
        out.counts()
    );
}

#[test]
fn hypo_ac2_bit_identical_across_thread_counts() {
    let (mesh, _) = asymmetric_bracket_mesh();
    let aabb = mesh.aabb().expect("aabb");
    let true_pose = make_rigid([0.4, 0.7, -0.5], 1.7, [0.1, -0.05, 0.08]);
    let meas_set = sample_moved_cloud(&mesh, &true_pose, 0.004);
    let voxel = 0.006;
    let ref_s = sample(&SampleSource::Mesh(&mesh), &SampleParams::reference(aabb).with_voxel(voxel), 1).expect("ref");
    let meas_s =
        sample(&SampleSource::Cloud(PointView::of_set(&meas_set)), &SampleParams::measured(aabb).with_voxel(voxel), 1)
            .expect("meas");

    let p1 = HypoParams { iterations: 2048, threads: 1, ..HypoParams::default() };
    let p8 = HypoParams { iterations: 2048, threads: 8, ..HypoParams::default() };
    let out1 = generate(&meas_s, &ref_s, &p1, 1).expect("t1");
    let out8 = generate(&meas_s, &ref_s, &p8, 1).expect("t8");

    assert_eq!(out1.counts(), out8.counts());
    assert_eq!(out1.warnings(), out8.warnings());
    assert_eq!(out1.hypotheses().len(), out8.hypotheses().len());
    for (a, b) in out1.hypotheses().iter().zip(out8.hypotheses()) {
        assert_eq!(a.method, b.method);
        assert_eq!(a.inliers, b.inliers);
        for r in 0..3 {
            for c in 0..3 {
                assert_eq!(a.pose.r()[r][c].to_bits(), b.pose.r()[r][c].to_bits());
            }
            assert_eq!(a.pose.t()[r].to_bits(), b.pose.t()[r].to_bits());
        }
    }
}

#[test]
fn hypo_ac3_sphere_featureless_has_24_principal_axes_poses() {
    // Generate a dense sphere point cloud (featureless uniform curvature everywhere).
    let mut pts = Vec::new();
    let n_lat = 20usize;
    let n_lon = 36usize;
    let r = 0.05_f64;
    for i in 1..n_lat {
        let theta = PI * (i as f64) / (n_lat as f64);
        let st = theta.sin();
        let ct = theta.cos();
        for j in 0..n_lon {
            let phi = 2.0 * PI * (j as f64) / (n_lon as f64);
            pts.push([r * st * phi.cos(), r * st * phi.sin(), r * ct]);
        }
    }
    let set = PointSet::from_points(TEST_FRAME, &pts).expect("sphere set");
    let aabb = set.aabb().expect("sphere aabb");
    let sampled =
        sample(&SampleSource::Cloud(PointView::of_set(&set)), &SampleParams::measured(aabb).with_voxel(0.008), 1)
            .expect("sample sphere");

    let out = generate(&sampled, &sampled, &HypoParams { iterations: 512, ..HypoParams::default() }, 1)
        .expect("generate on sphere");
    let pa: Vec<_> = out.hypotheses().iter().filter(|h| h.method == PRINCIPAL_AXES_ALGORITHM_ID).collect();
    assert_eq!(pa.len(), 24, "AC-3: sphere must have exactly 24 principal_axes poses");
    // Verify all 24 poses are distinct rotations.
    for i in 0..pa.len() {
        for j in (i + 1)..pa.len() {
            assert_ne!(pa[i].pose.r(), pa[j].pose.r(), "principal_axes poses {i} and {j} must differ");
        }
    }
}

#[test]
fn hypo_ac4_fewer_than_three_mutual_pairs_warns_and_returns_only_principal_axes() {
    // Create a flat grid where all points lie on z = 0 (or sparse points with no descriptors on
    // reference so mutual pairs < 3). Specifically: reference has only 2 distant points -> at
    // most 2 descriptors (actually 0 normals/descriptors because < 3 neighbours)!
    let mut meas_pts = Vec::new();
    for ix in 0..12 {
        for iy in 0..12 {
            meas_pts.push([f64::from(ix) * 0.01, f64::from(iy) * 0.01, 0.0]);
        }
    }
    let meas_set = PointSet::from_points(TEST_FRAME, &meas_pts).expect("meas");
    let ref_set = PointSet::from_points(TEST_FRAME, &[[0.0, 0.0, 0.0], [0.1, 0.0, 0.0]]).expect("ref");
    let aabb = meas_set.aabb().expect("aabb");
    let meas_s =
        sample(&SampleSource::Cloud(PointView::of_set(&meas_set)), &SampleParams::measured(aabb).with_voxel(0.009), 1)
            .expect("meas sample");
    let ref_s =
        sample(&SampleSource::Cloud(PointView::of_set(&ref_set)), &SampleParams::reference(aabb).with_voxel(0.009), 1)
            .expect("ref sample");

    let out = generate(&meas_s, &ref_s, &HypoParams::default(), 1).expect("generate with <3 pairs");
    assert!(
        out.warnings().iter().any(|w| w.code() == "no_descriptor_matches"),
        "AC-4: expected no_descriptor_matches warning, got {:?}",
        out.warnings()
    );
    assert_eq!(out.counts().consensus_kept, 0);
    assert_eq!(out.hypotheses().len(), 24);
    assert!(out.hypotheses().iter().all(|h| h.method == PRINCIPAL_AXES_ALGORITHM_ID));
    assert!(matches!(out.warnings()[0], HypoWarning::NoDescriptorMatches { mutual_pairs } if mutual_pairs < 3));
}

#[test]
fn score_ac2_ac3_ac4_merge_topk_determinism_and_error_handling() {
    let (mesh, bvh) = asymmetric_bracket_mesh();
    let aabb = mesh.aabb().expect("aabb");
    let st = SignTarget::new(MeshTarget::new(&mesh, &bvh).expect("mesh target")).expect("sign target");
    let voxel = 0.005;
    let meas_set = sample_moved_cloud(&mesh, &Rigid::IDENTITY, 0.003);
    let meas_s =
        sample(&SampleSource::Cloud(PointView::of_set(&meas_set)), &SampleParams::measured(aabb).with_voxel(voxel), 1)
            .expect("sample meas");
    let cancel = AtomicBool::new(false);

    // AC-2: two hypotheses 0.2 voxel apart merge into one candidate.
    let h0 = Hypothesis {
        pose: Rigid::IDENTITY,
        inliers: meas_s.samples().len() as u32,
        method: CONSENSUS_ALGORITHM_ID,
        method_kind: HypoMethod::Consensus,
    };
    let h1 = Hypothesis {
        pose: make_rigid([0.0, 0.0, 1.0], 0.001, [0.2 * voxel, 0.0, 0.0]),
        inliers: meas_s.samples().len() as u32,
        method: CONSENSUS_ALGORITHM_ID,
        method_kind: HypoMethod::Consensus,
    };
    let merged_out =
        score(&[h0, h1], &meas_s, Reference::Mesh(&st), &ScoreParams::new(TEST_FRAME), &cancel).expect("score merge");
    assert_eq!(merged_out.candidates().len(), 1, "AC-2: two hypotheses 0.2 voxel apart must merge into one");
    assert_eq!(merged_out.merged().len(), 1);

    // AC-3: K = 3 returns exactly 3 distinct candidates in score order; invalid K rejected.
    assert!(matches!(
        score(&[h0], &meas_s, Reference::Mesh(&st), &ScoreParams { k: 0, ..ScoreParams::new(TEST_FRAME) }, &cancel),
        Err(ScoreError::InvalidK { k: 0 })
    ));
    assert!(matches!(
        score(&[h0], &meas_s, Reference::Mesh(&st), &ScoreParams { k: 65, ..ScoreParams::new(TEST_FRAME) }, &cancel),
        Err(ScoreError::InvalidK { k: 65 })
    ));

    // Build 5 well-separated hypotheses across SO(3) (plus 1 bad pose that fails max_corr_distance)
    // and verify K = 3 truncation, descending score order, dropped record, and AC-4 bit-exactness.
    let hyps = vec![
        h0,
        Hypothesis {
            pose: make_rigid([0.0, 0.0, 1.0], PI * 0.5, [0.02, 0.01, 0.0]),
            inliers: 10,
            method: PRINCIPAL_AXES_ALGORITHM_ID,
            method_kind: HypoMethod::PrincipalAxes,
        },
        Hypothesis {
            pose: make_rigid([1.0, 0.0, 0.0], PI, [0.0, 0.05, 0.04]),
            inliers: 10,
            method: PRINCIPAL_AXES_ALGORITHM_ID,
            method_kind: HypoMethod::PrincipalAxes,
        },
        Hypothesis {
            pose: make_rigid([0.0, 1.0, 0.0], PI, [0.08, 0.0, 0.04]),
            inliers: 10,
            method: PRINCIPAL_AXES_ALGORITHM_ID,
            method_kind: HypoMethod::PrincipalAxes,
        },
        Hypothesis {
            pose: make_rigid([0.0, 0.0, 1.0], PI, [0.08, 0.06, 0.0]),
            inliers: 10,
            method: PRINCIPAL_AXES_ALGORITHM_ID,
            method_kind: HypoMethod::PrincipalAxes,
        },
        // Far-away hypothesis that will fail `max_corr_distance = 0.25 m` and be recorded in `dropped`.
        Hypothesis {
            pose: make_rigid([0.0, 0.0, 1.0], 0.0, [50.0, 50.0, 50.0]),
            inliers: 0,
            method: CONSENSUS_ALGORITHM_ID,
            method_kind: HypoMethod::Consensus,
        },
    ];
    let p_k3_t1 = ScoreParams { k: 3, max_corr_distance: Some(0.25), threads: 1, ..ScoreParams::new(TEST_FRAME) };
    let p_k3_t4 = ScoreParams { k: 3, max_corr_distance: Some(0.25), threads: 4, ..ScoreParams::new(TEST_FRAME) };
    let out_t1 = score(&hyps, &meas_s, Reference::Mesh(&st), &p_k3_t1, &cancel).expect("score k=3 t=1");
    let out_t4 = score(&hyps, &meas_s, Reference::Mesh(&st), &p_k3_t4, &cancel).expect("score k=3 t=4");

    assert_eq!(out_t1.candidates().len(), 3, "AC-3: K = 3 must return exactly 3 candidates");
    assert_eq!(out_t1.dropped().len(), 1, "far-away hypothesis should be dropped rather than failing call");
    assert_eq!(out_t1.dropped()[0].index, 5);
    assert_eq!(out_t1.dropped()[0].reason, "insufficient_correspondences");
    for w in out_t1.candidates().windows(2) {
        assert!(w[0].score >= w[1].score, "candidates must be in descending score order");
    }

    // AC-4: bit-identical across thread counts.
    assert_eq!(out_t1.candidates().len(), out_t4.candidates().len());
    for (a, b) in out_t1.candidates().iter().zip(out_t4.candidates()) {
        assert_eq!(a.score.to_bits(), b.score.to_bits());
        assert_eq!(a.trimmed_rms.to_bits(), b.trimmed_rms.to_bits());
        assert_eq!(a.method, b.method);
        for r in 0..3 {
            for c in 0..3 {
                assert_eq!(a.pose.r()[r][c].to_bits(), b.pose.r()[r][c].to_bits());
            }
            assert_eq!(a.pose.t()[r].to_bits(), b.pose.t()[r].to_bits());
        }
    }

    // Input validation checks on generate.
    assert!(matches!(
        generate(&meas_s, &meas_s, &HypoParams { inlier_factor: f64::NAN, ..HypoParams::default() }, 1),
        Err(HypoError::NanInput { field: "inlier_factor" })
    ));
    assert!(matches!(
        generate(
            &meas_s,
            &meas_s,
            &HypoParams { methods: HypoMethods { consensus: false, principal_axes: false }, ..HypoParams::default() },
            1
        ),
        Err(HypoError::InvalidParams { field: "methods", .. })
    ));
}

#[test]
fn score_tie_breaking_and_early_cancellation() {
    let (mesh, bvh) = asymmetric_bracket_mesh();
    let aabb = mesh.aabb().expect("aabb");
    let st = SignTarget::new(MeshTarget::new(&mesh, &bvh).expect("mesh target")).expect("sign target");
    let voxel = 0.005;
    let meas_set = sample_moved_cloud(&mesh, &Rigid::IDENTITY, 0.003);
    let meas_s =
        sample(&SampleSource::Cloud(PointView::of_set(&meas_set)), &SampleParams::measured(aabb).with_voxel(voxel), 1)
            .expect("sample meas");

    // Pre-cancelled run fails immediately with ScoreError::Cancelled.
    let cancelled = AtomicBool::new(true);
    assert!(matches!(
        score(&[], &meas_s, Reference::Mesh(&st), &ScoreParams::new(TEST_FRAME), &cancelled),
        Err(ScoreError::Cancelled)
    ));

    // Equal inlier_fraction (both 1.0 under large inlier_factor) must rank lower trimmed_rms first.
    let cancel = AtomicBool::new(false);
    let flipped = Hypothesis {
        pose: make_rigid([0.0, 0.0, 1.0], PI, [0.08, 0.06, 0.0]),
        inliers: 1,
        method: PRINCIPAL_AXES_ALGORITHM_ID,
        method_kind: HypoMethod::PrincipalAxes,
    };
    let exact = Hypothesis {
        pose: Rigid::IDENTITY,
        inliers: 1,
        method: CONSENSUS_ALGORITHM_ID,
        method_kind: HypoMethod::Consensus,
    };
    let params = ScoreParams { inlier_factor: 100.0, max_iterations: 1, ..ScoreParams::new(TEST_FRAME) };
    let out = score(&[flipped, exact], &meas_s, Reference::Mesh(&st), &params, &cancel).expect("tie break");
    assert_eq!(out.candidates().len(), 2);
    assert_eq!(out.candidates()[0].inlier_fraction, 1.0);
    assert_eq!(out.candidates()[1].inlier_fraction, 1.0);
    assert!(
        out.candidates()[0].trimmed_rms < out.candidates()[1].trimmed_rms,
        "lower trimmed_rms must win equal-inlier tie"
    );
    assert_eq!(out.candidates()[0].source_index, 1, "exact pose (index 1) must rank before flipped pose (index 0)");
}
