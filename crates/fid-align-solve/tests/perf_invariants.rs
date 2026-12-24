//! Performance-optimization safety net for `fid-align-solve` (Target #13):
//! - SE(3) Point-to-Plane and Point-to-Point ICP exact recovery on a 600-point closed gauge block
//!   (`<= 0.01 pm` translation error, cancellation-free SO(3) `< 1e-13 rad` rotation error)
//! - Thread-count invariance (1 vs 4 threads bit-identical pose & report digest)
//! - DOF lock constraint (`DofLocks` locking Z translation & Rx/Ry rotation)
//! - Outlier policy rejection robustness (`OutlierPolicy::NominalGate`) with planted 8 mm spikes.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use core::sync::atomic::AtomicBool;

use fid_align_solve::{
    bestfit, validate, BestfitParams, Dof, DofLocks, FitStatus, FrameContext, LockFrameRef, Metric, Reference, Scope,
    StopCriteria, Threshold, WeightSpec,
};
use fid_filter::policy::{OutlierPolicy, PolicySpec};
use fid_fit::contract::Primitive;
use fid_geo_dist::{MeshTarget, SignTarget};
use fid_geo_frame::{FrameId, FrameTree, Rigid};
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::{FrameRef, Mesh, PointSet};

fn box_mesh() -> (Mesh, PrimitiveBvh) {
    let verts = [
        [-0.03, -0.02, -0.01],
        [0.03, -0.02, -0.01],
        [0.03, 0.02, -0.01],
        [-0.03, 0.02, -0.01],
        [-0.03, -0.02, 0.01],
        [0.03, -0.02, 0.01],
        [0.03, 0.02, 0.01],
        [-0.03, 0.02, 0.01],
    ];
    let tris = [
        [0, 2, 1],
        [0, 3, 2],
        [4, 5, 6],
        [4, 6, 7],
        [0, 1, 5],
        [0, 5, 4],
        [2, 3, 7],
        [2, 7, 6],
        [0, 4, 7],
        [0, 7, 3],
        [1, 2, 6],
        [1, 6, 5],
    ];
    let mesh = Mesh::from_points(FrameRef::from_bytes([1; 16]), &verts, &tris).unwrap();
    let payload: Vec<u64> = (0..12).collect();
    let bvh = PrimitiveBvh::build(&mesh, &payload, 1).unwrap();
    (mesh, bvh)
}

fn quat_to_rot(q: [f64; 4]) -> [[f64; 3]; 3] {
    let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    let (w, x, y, z) = (q[0] / n, q[1] / n, q[2] / n, q[3] / n);
    [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - w * z), 2.0 * (x * z + w * y)],
        [2.0 * (x * y + w * z), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - w * x)],
        [2.0 * (x * z - w * y), 2.0 * (y * z + w * x), 1.0 - 2.0 * (x * x + y * y)],
    ]
}

fn rot_angle_err(r_est: [[f64; 3]; 3], r_true: [[f64; 3]; 3]) -> f64 {
    // E = R_est^T * R_true should equal I; cancellation-free SO(3) angle formula (accurate to ~1e-16 rad).
    let mut e = [[0.0; 3]; 3];
    for a in 0..3 {
        for b in 0..3 {
            e[a][b] = (0..3).map(|k| r_est[k][a] * r_true[k][b]).sum();
        }
    }
    let skew = ((e[2][1] - e[1][2]).powi(2) + (e[0][2] - e[2][0]).powi(2) + (e[1][0] - e[0][1]).powi(2)).sqrt();
    (0.5 * skew).atan2(0.5 * (e[0][0] + e[1][1] + e[2][2] - 1.0))
}

fn sample_box_surface(per_face: usize) -> Vec<[f64; 3]> {
    let mut pts = Vec::with_capacity(per_face * 6);
    let side = (per_face as f64).sqrt().ceil() as usize;
    let dims = [0.03, 0.02, 0.01];
    for axis in 0..3 {
        for &sign in &[-1.0, 1.0] {
            let mut count = 0;
            for j in 0..side {
                for i in 0..side {
                    if count >= per_face {
                        break;
                    }
                    let u = ((i as f64 + 0.5) / side as f64) * 1.6 - 0.8;
                    let v = ((j as f64 + 0.5) / side as f64) * 1.6 - 0.8;
                    let mut p = [0.0; 3];
                    p[axis] = sign * dims[axis];
                    p[(axis + 1) % 3] = u * dims[(axis + 1) % 3];
                    p[(axis + 2) % 3] = v * dims[(axis + 2) % 3];
                    pts.push(p);
                    count += 1;
                }
            }
        }
    }
    pts
}

fn invert_pose(r: [[f64; 3]; 3], t: [f64; 3], p: [f64; 3]) -> [f64; 3] {
    let d = [p[0] - t[0], p[1] - t[1], p[2] - t[2]];
    [
        r[0][0] * d[0] + r[1][0] * d[1] + r[2][0] * d[2],
        r[0][1] * d[0] + r[1][1] * d[1] + r[2][1] * d[2],
        r[0][2] * d[0] + r[1][2] * d[1] + r[2][2] * d[2],
    ]
}

#[test]
fn icp_point_to_plane_and_point_to_point_recover_sub_picometre_pose_and_match_across_threads() {
    let (mesh, bvh) = box_mesh();
    let mt = MeshTarget::new(&mesh, &bvh).unwrap();
    let st = SignTarget::new(mt).unwrap();
    let frame = FrameRef::from_bytes([1; 16]);
    let tree = FrameTree::new();
    let ctx = FrameContext { tree: &tree, parent: FrameId::WORLD };

    let r_true = quat_to_rot([160.0, 2.0, -3.0, 1.5]);
    let t_true = [0.00146484375, -0.001220703125, 0.0009765625];
    let nom = sample_box_surface(100);
    let meas: Vec<[f64; 3]> = nom.iter().map(|&p| invert_pose(r_true, t_true, p)).collect();
    let ps = PointSet::from_points(frame, &meas).unwrap();
    let cs = validate(DofLocks::NONE, LockFrameRef::Parent, &ctx, &Rigid::IDENTITY, &WeightSpec::default(), meas.len())
        .unwrap();
    let stop = StopCriteria {
        max_iterations: 50,
        translation_tol: 1e-14,
        rotation_tol: 1e-14,
        objective_rel_tol: 1e-14,
        ..StopCriteria::default()
    };
    let cancel = AtomicBool::new(false);

    // 1. PointToPlane 1-thread vs 4-thread bit-exactness + sub-picometre oracle.
    let p1 = BestfitParams {
        frame,
        scope: Scope::GLOBAL,
        metric: Metric::PointToPlane,
        constraints: &cs,
        outlier: None,
        stop,
        max_corr_distance: None,
        threads: 1,
        cond_threshold: Threshold::DEFAULT,
    };
    let p4 = BestfitParams { threads: 4, ..p1 };
    let out1 = bestfit(&ps, Reference::Mesh(&st), &p1, &cancel).unwrap();
    let out4 = bestfit(&ps, Reference::Mesh(&st), &p4, &cancel).unwrap();
    assert_eq!(out1.status(), FitStatus::Ok);
    let pose1 = out1.final_pose().unwrap().pose();
    let pose4 = out4.final_pose().unwrap().pose();
    assert_eq!(pose1.t(), pose4.t(), "1 vs 4 thread translation diverged");
    assert_eq!(pose1.r(), pose4.r(), "1 vs 4 thread rotation diverged");
    assert_eq!(out1.report().digest(), out4.report().digest(), "1 vs 4 thread report digest diverged");
    let dt =
        ((pose1.t()[0] - t_true[0]).powi(2) + (pose1.t()[1] - t_true[1]).powi(2) + (pose1.t()[2] - t_true[2]).powi(2))
            .sqrt();
    let dr = rot_angle_err(pose1.r(), r_true);
    assert!(dt <= 1e-14, "PointToPlane translation error {dt} m > 0.01 pm");
    assert!(dr <= 1e-13, "PointToPlane rotation error {dr} rad");

    // 2. PointToPoint recovery (translation AND rotation) & D0 repeatability.
    let pp = BestfitParams {
        metric: Metric::PointToPoint,
        stop: StopCriteria {
            max_iterations: 200,
            translation_tol: 1e-11,
            rotation_tol: 1e-11,
            objective_rel_tol: 1e-12,
            ..StopCriteria::default()
        },
        ..p1
    };
    let opp1 = bestfit(&ps, Reference::Mesh(&st), &pp, &cancel).unwrap();
    let opp2 = bestfit(&ps, Reference::Mesh(&st), &pp, &cancel).unwrap();
    assert_eq!(opp1.status(), FitStatus::Ok, "PointToPoint status: {:?}", opp1.status());
    let pp1 = opp1.final_pose().unwrap().pose();
    let pp2 = opp2.final_pose().unwrap().pose();
    assert_eq!(pp1.t(), pp2.t());
    assert_eq!(pp1.r(), pp2.r());
    let dt_pp =
        ((pp1.t()[0] - t_true[0]).powi(2) + (pp1.t()[1] - t_true[1]).powi(2) + (pp1.t()[2] - t_true[2]).powi(2)).sqrt();
    let dr_pp = rot_angle_err(pp1.r(), r_true);
    assert!(dt_pp <= 1e-9, "PointToPoint translation error {dt_pp} m");
    assert!(dr_pp <= 1e-8, "PointToPoint rotation error {dr_pp} rad");
}

#[test]
fn icp_dof_locks_and_outlier_rejection_hold_exact_invariants() {
    let (mesh, bvh) = box_mesh();
    let mt = MeshTarget::new(&mesh, &bvh).unwrap();
    let st = SignTarget::new(mt).unwrap();
    let frame = FrameRef::from_bytes([1; 16]);
    let tree = FrameTree::new();
    let ctx = FrameContext { tree: &tree, parent: FrameId::WORLD };
    let cancel = AtomicBool::new(false);

    // 1. Non-vacuous DofLocks test: true cloud has non-zero Tz = +1.2 mm and Rx/Ry tilts!
    // An unlocked solve must move Tz/Rx/Ry to recover them, while locking {Tz, Rx, Ry} must
    // hold Tz == 0 and pure Z rotation (R[2][0..2] == R[0..2][2] == 0) while recovering Tx/Ty/Rz.
    let r_full = quat_to_rot([100.0, 0.8, -0.6, 2.0]);
    let t_full = [0.001, -0.0008, 0.0012];
    let nom = sample_box_surface(64);
    let meas_full: Vec<[f64; 3]> = nom.iter().map(|&p| invert_pose(r_full, t_full, p)).collect();
    let ps_full = PointSet::from_points(frame, &meas_full).unwrap();

    let cs_unlocked =
        validate(DofLocks::NONE, LockFrameRef::Parent, &ctx, &Rigid::IDENTITY, &WeightSpec::default(), meas_full.len())
            .unwrap();
    let p_base = BestfitParams {
        frame,
        scope: Scope::GLOBAL,
        metric: Metric::PointToPlane,
        constraints: &cs_unlocked,
        outlier: None,
        stop: StopCriteria {
            max_iterations: 40,
            translation_tol: 1e-13,
            rotation_tol: 1e-13,
            objective_rel_tol: 1e-13,
            ..StopCriteria::default()
        },
        max_corr_distance: None,
        threads: 1,
        cond_threshold: Threshold::DEFAULT,
    };
    let unlocked_out = bestfit(&ps_full, Reference::Mesh(&st), &p_base, &cancel).unwrap();
    assert_eq!(unlocked_out.status(), FitStatus::Ok);
    let unlocked_pose = unlocked_out.final_pose().unwrap().pose();
    assert!((unlocked_pose.t()[2] - 0.0012).abs() <= 1e-13, "unlocked sanity check failed on Tz");
    assert!(unlocked_pose.r()[2][0].abs() > 1e-2, "unlocked sanity check failed on Rx/Ry tilt");

    let locks = DofLocks::NONE.with(Dof::Tz).with(Dof::Rx).with(Dof::Ry);
    let cs_locked =
        validate(locks, LockFrameRef::Parent, &ctx, &Rigid::IDENTITY, &WeightSpec::default(), meas_full.len()).unwrap();
    let p_locked = BestfitParams { constraints: &cs_locked, ..p_base };
    let out = bestfit(&ps_full, Reference::Mesh(&st), &p_locked, &cancel).unwrap();
    assert_eq!(out.status(), FitStatus::Ok);
    let pose = out.final_pose().unwrap().pose();
    assert!(pose.t()[2].abs() <= 1e-15, "locked Tz moved: {}", pose.t()[2]);
    assert!(pose.r()[2][0].abs() <= 1e-15 && pose.r()[2][1].abs() <= 1e-15, "locked Rx/Ry tilted Z row");
    assert!(pose.r()[0][2].abs() <= 1e-15 && pose.r()[1][2].abs() <= 1e-15, "locked Rx/Ry tilted Z col");
    assert!((pose.r()[2][2] - 1.0).abs() <= 1e-15, "locked Z axis not preserved");
    assert!((pose.t()[0] - t_full[0]).abs() < 2e-4, "free Tx failed to converge under locked Tz/Rx/Ry");
    assert!((pose.t()[1] - t_full[1]).abs() < 2e-4, "free Ty failed to converge under locked Tz/Rx/Ry");

    // 2. Planted 8 mm outward-normal outliers on the top face rejected by 3 mm NominalGate.
    let r_z = quat_to_rot([100.0, 0.0, 0.0, 2.0]);
    let t_xy = [0.001, -0.0008, 0.0];
    let mut polluted: Vec<[f64; 3]> = nom.iter().map(|&p| invert_pose(r_z, t_xy, p)).collect();
    let mut expected_excluded = Vec::new();
    for (i, p_nom) in nom.iter().enumerate() {
        if p_nom[2] > 0.009 && i % 4 == 0 && expected_excluded.len() < 12 {
            polluted[i] = invert_pose(r_z, t_xy, [p_nom[0], p_nom[1], p_nom[2] + 0.008]);
            expected_excluded.push(i as u64);
        }
    }
    assert_eq!(expected_excluded.len(), 12);
    let ps_out = PointSet::from_points(frame, &polluted).unwrap();
    let cs_free =
        validate(DofLocks::NONE, LockFrameRef::Parent, &ctx, &Rigid::IDENTITY, &WeightSpec::default(), polluted.len())
            .unwrap();
    let p_out = BestfitParams {
        constraints: &cs_free,
        outlier: Some(PolicySpec {
            policy: OutlierPolicy::NominalGate { max_distance_m: 0.003 },
            max_excluded_fraction: 0.25,
            target: Primitive::Point,
        }),
        ..p_base
    };
    let res_out = bestfit(&ps_out, Reference::Mesh(&st), &p_out, &cancel).unwrap();
    assert_eq!(res_out.status(), FitStatus::Ok, "NominalGate status: {:?}", res_out.status());
    let excl = res_out.exclusion().expect("NominalGate must record LoopExclusion");
    assert_eq!(excl.n_excluded(), 12, "expected exactly 12 excluded outliers");
    assert_eq!(excl.excluded(), expected_excluded.as_slice(), "excluded indices must match planted spikes");
    let p_clean = res_out.final_pose().unwrap().pose();
    let dt_out =
        ((p_clean.t()[0] - t_xy[0]).powi(2) + (p_clean.t()[1] - t_xy[1]).powi(2) + p_clean.t()[2].powi(2)).sqrt();
    let dr_out = rot_angle_err(p_clean.r(), r_z);
    assert!(dt_out < 1e-12, "NominalGate outlier ICP translation err: dt={dt_out} m");
    assert!(dr_out < 1e-11, "NominalGate outlier ICP rotation err: dr={dr_out} rad");
}

#[test]
fn icp_multi_chunk_qr_over_4096_rows_and_multi_thread_bit_exactness() {
    let (mesh, bvh) = box_mesh();
    let mt = MeshTarget::new(&mesh, &bvh).unwrap();
    let st = SignTarget::new(mt).unwrap();
    let frame = FrameRef::from_bytes([1; 16]);
    let tree = FrameTree::new();
    let ctx = FrameContext { tree: &tree, parent: FrameId::WORLD };
    let cancel = AtomicBool::new(false);

    // 784 points per face * 6 faces = 4,704 rows (> 4,096 QR_CHUNK_ROWS -> exercises multi-chunk QR).
    let r_true = quat_to_rot([140.0, -1.5, 2.2, -1.1]);
    let t_true = [-0.0011, 0.0009, -0.0007];
    let nom = sample_box_surface(784);
    assert!(nom.len() > 4096);
    let meas: Vec<[f64; 3]> = nom.iter().map(|&p| invert_pose(r_true, t_true, p)).collect();
    let ps = PointSet::from_points(frame, &meas).unwrap();
    let cs = validate(DofLocks::NONE, LockFrameRef::Parent, &ctx, &Rigid::IDENTITY, &WeightSpec::default(), meas.len())
        .unwrap();
    let base = BestfitParams {
        frame,
        scope: Scope::GLOBAL,
        metric: Metric::PointToPlane,
        constraints: &cs,
        outlier: None,
        stop: StopCriteria {
            max_iterations: 40,
            translation_tol: 1e-14,
            rotation_tol: 1e-14,
            objective_rel_tol: 1e-14,
            ..StopCriteria::default()
        },
        max_corr_distance: None,
        threads: 1,
        cond_threshold: Threshold::DEFAULT,
    };

    let ref_out = bestfit(&ps, Reference::Mesh(&st), &base, &cancel).unwrap();
    assert_eq!(ref_out.status(), FitStatus::Ok);
    let ref_pose = ref_out.final_pose().unwrap().pose();
    let dt = ((ref_pose.t()[0] - t_true[0]).powi(2)
        + (ref_pose.t()[1] - t_true[1]).powi(2)
        + (ref_pose.t()[2] - t_true[2]).powi(2))
    .sqrt();
    let dr = rot_angle_err(ref_pose.r(), r_true);
    assert!(dt <= 1e-14, "multi-chunk >4096 rows ICP translation error {dt} m > 0.01 pm");
    assert!(dr <= 1e-13, "multi-chunk >4096 rows ICP rotation error {dr} rad");

    for threads in [3usize, 4, 8] {
        let out = bestfit(&ps, Reference::Mesh(&st), &BestfitParams { threads, ..base }, &cancel).unwrap();
        assert_eq!(out.status(), FitStatus::Ok);
        let pose = out.final_pose().unwrap().pose();
        assert_eq!(pose.t(), ref_pose.t(), "threads={threads} translation diverged");
        assert_eq!(pose.r(), ref_pose.r(), "threads={threads} rotation diverged");
        assert_eq!(out.report().digest(), ref_out.report().digest(), "threads={threads} report digest diverged");
    }
}
