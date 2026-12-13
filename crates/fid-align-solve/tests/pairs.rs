//! Kernel acceptance tests for `ALN.XFM.PAIRS` (`fid-align-solve::pairs`): AC-1..AC-5, AC-7, AC-8.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_align_solve::constr::{
    validate, verify_locks, ConstraintSet, DofLocks, FrameContext, LockFrameRef, WeightSpec,
};
use fid_align_solve::pairs::{point_pairs_rigid, PairsError};
use fid_geo_frame::{FrameTree, Rigid};

const HARD: &str = include_str!("../../../fixtures/aln/xfm/pairs_hard.tsv");

fn det3(r: [[f64; 3]; 3]) -> f64 {
    ((r[0][0] * ((r[1][1] * r[2][2]) - (r[1][2] * r[2][1]))) - (r[0][1] * ((r[1][0] * r[2][2]) - (r[1][2] * r[2][0]))))
        + (r[0][2] * ((r[1][0] * r[2][1]) - (r[1][1] * r[2][0])))
}

#[test]
fn ac2_mirrored_set_gives_proper_rotation_with_nonzero_residuals() {
    // 3D asymmetric tetrahedron mirrored across Z=0 (det = -1 reflection).
    let measured = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 2.0, 0.0], [0.0, 0.0, 0.5]];
    let reference = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 2.0, 0.0], [0.0, 0.0, -0.5]];
    let sol = point_pairs_rigid(&measured, &reference, None, None).unwrap();
    let d = det3(sol.transform.r());
    assert!((d - 1.0).abs() <= 1e-12, "must be proper rotation, det={d}");
    assert!(sol.weighted_rms_m > 0.1, "mirrored 3D set must have non-zero residual, got {}", sol.weighted_rms_m);
    assert!(sol.max_len_m > 0.1);
}

#[test]
fn ac3_locked_rx_ry_keeps_locked_dofs_at_zero() {
    let rz = 0.35_f64;
    let c = rz.cos();
    let s = rz.sin();
    let r_true = [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]];
    let t_true = [0.15, -0.25, 0.08];
    let measured = [
        [0.0, 0.0, 0.0],
        [1.0, 0.2, 0.1],
        [-0.3, 1.1, 0.4],
        [0.6, -0.8, 0.9],
        [-0.9, -0.4, -0.5],
        [0.2, 0.7, -0.8],
        [1.2, 0.9, 0.2],
        [-0.5, 0.3, 1.0],
        [0.8, -0.2, -0.6],
        [-0.1, -0.9, 0.3],
    ];
    let reference: Vec<[f64; 3]> = measured
        .iter()
        .map(|p| {
            [
                r_true[0][0] * p[0] + r_true[0][1] * p[1] + r_true[0][2] * p[2] + t_true[0],
                r_true[1][0] * p[0] + r_true[1][1] * p[1] + r_true[1][2] * p[2] + t_true[1],
                r_true[2][0] * p[0] + r_true[2][1] * p[1] + r_true[2][2] * p[2] + t_true[2],
            ]
        })
        .collect();

    // Lock rx (bit 3) and ry (bit 4).
    let locks = DofLocks::from_bits((1 << 3) | (1 << 4)).unwrap();
    let tree = FrameTree::new();
    let ctx = FrameContext { tree: &tree, parent: tree.world() };
    let wspec = WeightSpec { per_point: None, per_region: Vec::new() };
    let cs = validate(locks, LockFrameRef::Parent, &ctx, &Rigid::IDENTITY, &wspec, measured.len()).unwrap();

    let sol = point_pairs_rigid(&measured, &reference, None, Some(&cs)).unwrap();
    let cert = verify_locks(&cs, &sol.transform).unwrap();
    let rel = cert.relative();
    assert_eq!(rel[3], 0.0, "rx must be exactly 0");
    assert_eq!(rel[4], 0.0, "ry must be exactly 0");
    assert!(sol.max_len_m <= 1e-10, "max_len={}", sol.max_len_m);
    for (i, &ti) in t_true.iter().enumerate() {
        assert!((sol.transform.t()[i] - ti).abs() <= 1e-10);
    }
}

#[test]
fn ac4_ac5_collinear_weights_and_errors() {
    // AC-4: 3 collinear pairs -> collinear_pairs.
    let col = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]];
    assert_eq!(point_pairs_rigid(&col, &col, None, None).unwrap_err().code(), "collinear_pairs");

    // Too few pairs / invalid weight.
    assert_eq!(point_pairs_rigid(&col[..2], &col[..2], None, None).unwrap_err(), PairsError::TooFewPairs { count: 2 });
    let m3 = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let r3 = [[0.1, 0.2, 0.3], [0.1, 1.2, 0.3], [-0.9, 0.2, 0.3]];
    assert_eq!(point_pairs_rigid(&m3, &r3, Some(&[1.0, -0.5, 1.0]), None).unwrap_err().code(), "invalid_weight");
    // A weight of -0 is 0, as in `ALN.BFIT.CONSTR`: two pairs are left.
    assert_eq!(point_pairs_rigid(&m3, &r3, Some(&[1.0, -0.0, 1.0]), None).unwrap_err().code(), "collinear_pairs");

    // AC-5: weights (1, 1, 1, 0) on 4 pairs equals unweighted 3-pair result within 1e-15 m.
    let mut m4 = m3.to_vec();
    m4.push([5.0, 5.0, 5.0]);
    let mut r4 = r3.to_vec();
    r4.push([-9.0, 7.0, 3.0]);
    let s3 = point_pairs_rigid(&m3, &r3, None, None).unwrap();
    let s4 = point_pairs_rigid(&m4, &r4, Some(&[1.0, 1.0, 1.0, 0.0]), None).unwrap();
    for i in 0..3 {
        assert!((s3.transform.t()[i] - s4.transform.t()[i]).abs() <= 1e-15);
        for j in 0..3 {
            assert!((s3.transform.r()[i][j] - s4.transform.r()[i][j]).abs() <= 1e-15);
        }
    }
}

struct Case {
    name: String,
    mask: u8,
    tol: f64,
    measured: Vec<[f64; 3]>,
    reference: Vec<[f64; 3]>,
    weights: Vec<f64>,
    r: [[f64; 3]; 3],
    t: [f64; 3],
}

fn hard_cases() -> Vec<Case> {
    let mut lines = HARD.lines().filter(|l| !l.starts_with('#'));
    let nums = |l: &str| l.split_whitespace().filter_map(|x| x.parse::<f64>().ok()).collect::<Vec<_>>();
    let mut out = Vec::new();
    while let Some(head) = lines.next() {
        let h: Vec<&str> = head.split_whitespace().collect();
        let (mut measured, mut reference, mut weights) = (Vec::new(), Vec::new(), Vec::new());
        for _ in 0..h[3].parse::<usize>().unwrap() {
            let v = nums(lines.next().unwrap());
            measured.push([v[0], v[1], v[2]]);
            reference.push([v[3], v[4], v[5]]);
            weights.push(v[6]);
        }
        let v = nums(lines.next().unwrap());
        out.push(Case {
            name: h[1].to_owned(),
            mask: h[2].parse().unwrap(),
            tol: h[4].parse().unwrap(),
            measured,
            reference,
            weights,
            r: [[v[0], v[1], v[2]], [v[3], v[4], v[5]], [v[6], v[7], v[8]]],
            t: [v[9], v[10], v[11]],
        });
    }
    out
}

fn constraints(mask: u8, n: usize, start: &Rigid) -> ConstraintSet {
    let tree = FrameTree::new();
    let ctx = FrameContext { tree: &tree, parent: tree.world() };
    let w = WeightSpec { per_point: None, per_region: Vec::new() };
    validate(DofLocks::from_bits(mask).unwrap(), LockFrameRef::Parent, &ctx, start, &w, n).unwrap()
}

fn apply(r: &[[f64; 3]; 3], t: &[f64; 3], p: &[f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|i| r[i][0] * p[0] + r[i][1] * p[1] + r[i][2] * p[2] + t[i])
}

fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// AC-7: the pose of every hard case moves the points to where the high-precision reference does.
#[test]
fn ac7_hard_cases_match_their_high_precision_references() {
    let cases = hard_cases();
    assert_eq!(cases.len(), 11 + 20 + 62 * 3);
    let mut bad = Vec::new();
    for c in &cases {
        let cs = (c.mask != 0).then(|| constraints(c.mask, c.measured.len(), &Rigid::IDENTITY));
        match point_pairs_rigid(&c.measured, &c.reference, Some(&c.weights), cs.as_ref()) {
            Err(e) => bad.push(format!("{}: {e}", c.name)),
            Ok(s) => {
                let (r, t) = (s.transform.r(), s.transform.t());
                let off = c.measured.iter().map(|p| dist(apply(&r, &t, p), apply(&c.r, &c.t, p)));
                let off = off.fold(0.0, f64::max);
                if off > c.tol {
                    bad.push(format!("{}: off by {off:e} > {:e}", c.name, c.tol));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{} of {} cases:\n{}", bad.len(), cases.len(), bad.join("\n"));
}

fn zyx(x: [f64; 3]) -> [[f64; 3]; 3] {
    let ([sa, sb, sc], [ca, cb, cc]) = (x.map(f64::sin), x.map(f64::cos));
    [
        [cc * cb, cc * sb * sa - sc * ca, cc * sb * ca + sc * sa],
        [sc * cb, sc * sb * sa + cc * ca, sc * sb * ca - cc * sa],
        [-sb, cb * sa, cb * ca],
    ]
}

/// AC-8: whatever is locked, however large the rotation and however far the part is from the
/// origin, the fit is never worse than the pose the pairs were made with.
#[test]
fn ac8_locked_fits_are_never_worse_than_the_planted_pose() {
    let mut state = 77_u64;
    let mut uniform = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        2.0 * ((state >> 11) as f64 / (1_u64 << 53) as f64) - 1.0
    };
    let pi = std::f64::consts::PI;
    for (i, at) in [0.0, 1.0, 40.0, 1000.0].into_iter().enumerate() {
        for k in 0..62_u8 {
            let mask = k + 1;
            let (mut x, mut t) = ([0.0; 3], [0.0; 3]);
            for j in 0..3 {
                let (u, v) = (uniform(), uniform());
                x[j] = if (mask >> (3 + j)) & 1 == 0 { [pi, 1.36, pi][j] * u } else { 0.0 };
                t[j] = if (mask >> j) & 1 == 0 { 2.0 * v } else { 0.0 };
            }
            let r = zyx(x);
            let c = [at * uniform(), at * uniform(), at * uniform()];
            let m: Vec<[f64; 3]> =
                (0..6).map(|_| [c[0] + uniform(), c[1] + 0.6 * uniform(), c[2] + 0.3 * uniform()]).collect();
            let noise = [0.0, 1e-3][i % 2];
            let q: Vec<[f64; 3]> = m.iter().map(|p| apply(&r, &t, p).map(|v| v + noise * uniform())).collect();
            let planted = m.iter().zip(&q).map(|(p, q)| dist(apply(&r, &t, p), *q).powi(2)).sum::<f64>() / 6.0;
            let cs = constraints(mask, 6, &Rigid::IDENTITY);
            let s = point_pairs_rigid(&m, &q, None, Some(&cs));
            let s = s.unwrap_or_else(|e| panic!("mask {mask:06b} at {at}: {e}"));
            let excess = s.weighted_rms_m - planted.sqrt();
            assert!(excess <= 1e-14 * (1.0 + at), "mask {mask:06b} at {at}: worse by {excess:e}");
            verify_locks(&cs, &s.transform).unwrap();
        }
    }
}

/// Review of #771: with a locked translation and a small part far from the origin, descents used
/// to stop part-way along a narrow valley, and a worse local minimum was returned as the answer.
#[test]
fn small_parts_far_away_reach_the_global_minimum_under_locked_translations() {
    // ty and rx locked. A pose with an RMS of 0.17 um exists.
    let m = [
        [-49.951902, -25.434228, -32.227431],
        [-49.946578, -25.432209, -32.236681],
        [-49.944255, -25.433567, -32.243723],
    ];
    let q =
        [[-55.493945, 31.76808, -15.439059], [-55.491057, 31.767531, -15.449515], [-55.492167, 31.766748, -15.456931]];
    let s = point_pairs_rigid(&m, &q, Some(&[30.0, 0.02, 1.0]), Some(&constraints(0b001010, 3, &Rigid::IDENTITY)));
    let s = s.unwrap();
    assert!(s.weighted_rms_m < 2e-7, "{:e}", s.weighted_rms_m);

    // ty locked, exact pairs.
    let m = [
        [-36.247421, 92.802557, -8.73147],
        [-36.200638, 92.801442, -8.73199],
        [-36.207696, 92.80117, -8.732657],
        [-36.225883, 92.802608, -8.731658],
        [-36.208334, 92.801402, -8.731392],
    ];
    let r = zyx([-1.62141136128417, -0.242345055694429, 0.803066882022094]);
    let q = m.map(|p| apply(&r, &[0.8342587912135553, 0.0, 1.4993584128730464], &p));
    let s = point_pairs_rigid(&m, &q, None, Some(&constraints(0b000010, 5, &Rigid::IDENTITY))).unwrap();
    assert!(s.max_len_m < 1e-12, "{:e}", s.max_len_m);

    // Exact pairs on strips 0.2 m long and 1 km away, under every lock set with a locked
    // translation and a free angle.
    let mut state = 5_u64;
    let mut uniform = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        2.0 * ((state >> 11) as f64 / (1_u64 << 53) as f64) - 1.0
    };
    let pi = std::f64::consts::PI;
    for mask in (0..4).flat_map(|_| (1..63_u8).filter(|m| m & 7 != 0 && m >> 3 != 7)) {
        let free = |bit: u8| if (mask >> bit) & 1 == 0 { 1.0 } else { 0.0 };
        let r = zyx([pi * free(3) * uniform(), 1.36 * free(4) * uniform(), pi * free(5) * uniform()]);
        let t = [2.0 * free(0) * uniform(), 2.0 * free(1) * uniform(), 2.0 * free(2) * uniform()];
        let turn = zyx([pi * uniform(), 1.5 * uniform(), pi * uniform()]);
        let at = [uniform(), uniform(), uniform()];
        let at = at.map(|x| x * 1000.0 / dist(at, [0.0; 3]));
        let m: Vec<[f64; 3]> =
            (0..6).map(|_| apply(&turn, &at, &[0.1 * uniform(), 5e-3 * uniform(), 3e-3 * uniform()])).collect();
        let q: Vec<[f64; 3]> = m.iter().map(|p| apply(&r, &t, p)).collect();
        let s = point_pairs_rigid(&m, &q, None, Some(&constraints(mask, 6, &Rigid::IDENTITY)));
        let s = s.unwrap_or_else(|e| panic!("mask {mask:06b}: {e}"));
        assert!(s.max_len_m < 2e-12, "mask {mask:06b}: {:e}", s.max_len_m);
    }
}

/// The locked components stay 0 relative to a start pose that is not the identity.
#[test]
fn locks_hold_relative_to_the_start_pose() {
    let start = Rigid::new(zyx([0.4, -0.3, 2.0]), [1.0, -2.0, 0.5]).unwrap();
    let m = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.1], [0.0, 1.0, -0.2], [0.3, 0.2, 1.0]];
    // Turn by 3 rad about z and shift by (0.1, 0, 0.2) after the start pose; ty, rx and ry locked.
    let (d, t) = (zyx([0.0, 0.0, 3.0]), [0.1, 0.0, 0.2]);
    let q: Vec<[f64; 3]> = m.iter().map(|p| apply(&d, &t, &apply(&start.r(), &start.t(), p))).collect();
    let cs = constraints(0b011010, 4, &start);
    let s = point_pairs_rigid(&m, &q, None, Some(&cs)).unwrap();
    assert!(s.max_len_m < 1e-14, "{:e}", s.max_len_m);
    let rel = verify_locks(&cs, &s.transform).unwrap().relative();
    assert!(rel[1].abs() < 1e-14 && rel[3].abs() < 1e-14 && rel[4].abs() < 1e-14, "{rel:?}");
}

/// REQ-007: pairs that fit several rotations equally well are refused, not answered.
#[test]
fn pairs_without_a_unique_rotation_are_refused() {
    let code = |m: &[[f64; 3]], q: &[[f64; 3]], mask: u8| {
        let cs = (mask != 0).then(|| constraints(mask, m.len(), &Rigid::IDENTITY));
        point_pairs_rigid(m, q, None, cs.as_ref()).map(|s| s.weighted_rms_m).map_err(|e| e.code())
    };
    let tri = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let line = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]];
    assert_eq!(code(&tri, &line, 0), Err("collinear_pairs"));
    assert_eq!(code(&tri, &[[0.2; 3]; 3], 0), Err("collinear_pairs"));
    assert_eq!(code(&tri, &[[0.2; 3]; 3], 1), Err("ambiguous_rotation"));

    let octahedron =
        [[1.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, -1.0]];
    let mirrored = |s: [f64; 3]| {
        let m: Vec<[f64; 3]> = octahedron.iter().map(|p| [p[0] * s[0], p[1] * s[1], p[2] * s[2]]).collect();
        let q: Vec<[f64; 3]> = m.iter().map(|p| p.map(|x| -x)).collect();
        (m, q)
    };
    for s in [[1.0, 1.0, 1.0], [2.0, 1.0, 1.0 + 1e-7]] {
        let (m, q) = mirrored(s);
        assert_eq!(code(&m, &q, 0), Err("ambiguous_rotation"), "{s:?}");
    }
    // Mirrored and nearly symmetric with a little noise: the noise would pick the rotation, with
    // or without a lock.
    let (m, mut q) = mirrored([2.0, 1.0, 1.0]);
    for (i, p) in q.iter_mut().enumerate() {
        p[i % 3] += 1e-6 * (i as f64 - 2.0);
        p[(i + 1) % 3] += 7e-7 * (3.0 - i as f64);
    }
    for mask in [0, 0b000001, 0b000010, 0b000111] {
        assert_eq!(code(&m, &q, mask), Err("ambiguous_rotation"), "{mask:06b}");
    }
    // A mirrored set with three clearly different widths has one best proper rotation.
    let (m, q) = mirrored([3.0, 2.0, 1.0]);
    assert!(code(&m, &q, 0).unwrap() > 0.1);
    // Mirrored in the plane of the only free turn: any angle fits equally well.
    let square = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, -1.0, 0.0]];
    let flipped = square.map(|p| [p[0], -p[1], p[2]]);
    assert_eq!(code(&square, &flipped, 0b011000), Err("ambiguous_rotation"));
}

/// Beyond 80 degrees about y the locked parameterisation refuses; it does not clamp. With the
/// other angles free, the same rotation written with a smaller y angle is found.
#[test]
fn large_turns_about_y_are_refused_or_rewritten_never_clamped() {
    let m = [[0.1, 0.0, 0.0], [1.0, 0.0, 0.1], [0.0, 1.0, -0.2], [0.3, 0.2, 1.0], [-0.5, 0.4, 0.2]];
    let fit = |deg: f64, mask: u8| {
        let r = zyx([0.0, deg.to_radians(), 0.0]);
        let q: Vec<[f64; 3]> = m.iter().map(|p| apply(&r, &[0.0; 3], p)).collect();
        let cs = constraints(mask, m.len(), &Rigid::IDENTITY);
        point_pairs_rigid(&m, &q, None, Some(&cs)).map(|s| s.max_len_m).map_err(|e| e.code())
    };
    for mask in [0b000100, 0b101000] {
        assert!(fit(79.0, mask).unwrap() < 1e-14);
        for deg in [81.0, 89.9, 90.0, 95.0] {
            assert_eq!(fit(deg, mask), Err("lock_parameterisation_singular"), "{deg} deg, mask {mask:06b}");
        }
    }
    assert!(fit(135.0, 0b000100).unwrap() < 1e-14);
    assert_eq!(fit(135.0, 0b101000), Err("lock_parameterisation_singular"));
}

const ONE_ROTATION: [u8; 3] = [0b001000, 0b010000, 0b100000];

/// Third review of #771: with only one rotation locked, the two minima of a thin part can share
/// one low point of the search grid. These two were answered 33 mm and 27 mm off.
#[test]
fn thin_parts_reach_the_global_minimum_with_one_rotation_locked() {
    let ry = (
        [[-0.37, 0.045, -0.033], [0.072, -0.022, -0.008], [0.429, -0.012, 0.007]],
        [[-0.195925, 0.318788, 0.001221], [0.040498, -0.061028, 0.019172], [0.180368, -0.389487, 0.001149]],
    );
    let rz = (
        [[0.468, -0.01, -0.022], [0.127, 0.016, 0.005], [-0.494, -0.022, 0.024], [0.309, -0.009, -0.008]],
        [
            [0.15852, -0.015995, -0.440708],
            [0.047671, 0.016763, -0.117714],
            [-0.157812, -0.014022, 0.469036],
            [0.1111, -0.010946, -0.28838],
        ],
    );
    let solve = |m: &[[f64; 3]], q: &[[f64; 3]], mask: u8| {
        point_pairs_rigid(m, q, None, Some(&constraints(mask, m.len(), &Rigid::IDENTITY)))
    };
    assert!(solve(&ry.0, &ry.1, 0b010000).unwrap().max_len_m <= 1e-6);
    assert!(solve(&rz.0, &rz.1, 0b100000).unwrap().max_len_m <= 1e-6);

    // Random thin parts of 1 m, exact up to the rounding of the reference to 1 um.
    let mut seed = 0x771_u64;
    let mut next = |scale: f64| {
        seed = seed.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
        scale * ((seed >> 33) as f64 / (1_u64 << 30) as f64 - 1.0)
    };
    for k in 0..600 {
        let mask = ONE_ROTATION[k % 3];
        let width = [0.01, 0.025, 0.05][k / 3 % 3];
        let m: Vec<[f64; 3]> = (0..4).map(|_| [next(0.5), next(width), next(width)]).collect();
        let mut x = [next(3.1), next(1.3), next(3.1)];
        x[k % 3] = 0.0;
        let q: Vec<[f64; 3]> =
            m.iter().map(|p| apply(&zyx(x), &[0.0; 3], p).map(|v| (v * 1e6).round() / 1e6)).collect();
        match solve(&m, &q, mask) {
            Ok(s) => assert!(s.max_len_m <= 2e-5, "{k}: {:e} for {x:?}", s.max_len_m),
            Err(e) => panic!("{k}: {e} for {x:?}"),
        }
    }
}

/// Two separate rotations that fit equally well are refused even though each is a proper minimum:
/// the reference is turned a quarter about the locked x axis, so no turn and half a turn are
/// equally wrong.
#[test]
fn two_separate_rotations_that_fit_equally_well_are_refused() {
    let m = [[3.0, 0.0, 0.0], [-3.0, 0.0, 0.0], [0.0, 2.0, 0.0], [0.0, -2.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, -1.0]];
    let q = m.map(|p| [p[0], -p[2], p[1]]);
    let locks = constraints(0b001000, m.len(), &Rigid::IDENTITY);
    assert_eq!(point_pairs_rigid(&m, &q, None, Some(&locks)), Err(PairsError::AmbiguousRotation));
}

/// REQ-007's limit is one rule: curvature 1e-3 of an exact fit's, with and without locks.
#[test]
fn the_ambiguity_limit_is_the_same_with_and_without_locks() {
    let locked = [0b000001, 0b000111].map(|mask| constraints(mask, 6, &Rigid::IDENTITY));
    for (gap, unique) in [(0.95e-3, false), (1.05e-3, true)] {
        // Mirrored in z. The curvature about x is (1 - c^2) / (1 + c^2) of an exact fit's.
        let c = ((1.0 - gap) / (1.0_f64 + gap)).sqrt();
        let m = [[2.0, 0.0, 0.0], [-2.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, c], [0.0, 0.0, -c]];
        let q = m.map(|p| [p[0], p[1], -p[2]]);
        for locks in [None, Some(&locked[0]), Some(&locked[1])] {
            let got = point_pairs_rigid(&m, &q, None, locks);
            match unique {
                true => assert!(got.is_ok(), "{gap}: {got:?}"),
                false => assert_eq!(got, Err(PairsError::AmbiguousRotation), "{gap}"),
            }
        }
    }
}

/// REQ-002: a 1 mm part 3 km away with a locked translation is beyond what the search resolves. It
/// is refused, never answered with a descent that did not finish.
#[test]
fn a_search_that_does_not_finish_is_refused() {
    let m = [
        [2681.342036668304, 699.5579549452838, -1149.3566978267206],
        [2681.3428675643854, 699.5579477230328, -1149.3573503495877],
        [2681.342407132997, 699.5572827446148, -1149.3579956263397],
    ];
    let q = [
        [-859.4448115158816, 965.0593903407275, 2628.2042178845268],
        [-859.4447445112453, 965.0597343571063, 2628.205214573877],
        [-859.4437108114547, 965.0597621085069, 2628.2051789361185],
    ];
    let locks = constraints(0b000001, 3, &Rigid::IDENTITY);
    assert_eq!(point_pairs_rigid(&m, &q, None, Some(&locks)), Err(PairsError::NotConverged));
}

/// A part whose mean lies on a locked axis: the valley is a fourth-order one there, and descents
/// used to creep along it until they were refused.
#[test]
fn parts_on_a_locked_axis_are_fitted() {
    let m = [
        [1.1329930779058164, -0.4471595846892487, 11.578660769920381],
        [-1.3125831885552315, 0.5163824651717621, 8.177503704627432],
        [-0.6653546098883577, 0.2644364928594928, 9.071343663970474],
    ];
    // A half turn about x and a quarter turn about z, then a shift along the free x axis.
    let q = m.map(|p| [p[1] - 48.11984043106103, p[0], -p[2]]);
    let locks = constraints(0b010110, 3, &Rigid::IDENTITY);
    let s = point_pairs_rigid(&m, &q, None, Some(&locks)).unwrap();
    assert!(s.max_len_m <= 1e-12, "{:e}", s.max_len_m);
}

/// Square bars and shafts lying on a coordinate axis, away from the origin, at their nominal place.
/// Some descents pass rotations where the fit is nearly or exactly flat in one direction.
#[test]
fn bars_and_shafts_on_an_axis_are_fitted() {
    for at in [0.0, 0.5, 1.0, 2.0] {
        for length in [0.1, 0.4] {
            let part = |square: bool| -> Vec<[f64; 3]> {
                let ring = if square {
                    [(0.005, 0.005), (-0.005, 0.005), (-0.005, -0.005), (0.005, -0.005)]
                } else {
                    [(0.01, 0.0), (0.0, 0.01), (-0.01, 0.0), (0.0, -0.01)]
                };
                (0..8).map(|i| [at + length * (i / 4) as f64, ring[i % 4].0, ring[i % 4].1]).collect()
            };
            for p in [part(true), part(false)] {
                for mask in 1..7 {
                    let locks = constraints(mask, p.len(), &Rigid::IDENTITY);
                    let s = point_pairs_rigid(&p, &p, None, Some(&locks));
                    let s = s.unwrap_or_else(|e| panic!("{e} at {at}, length {length}, locks {mask:06b}"));
                    assert!(s.max_len_m <= 1e-12, "{:e}", s.max_len_m);
                }
            }
        }
    }
}

/// Small sets with an exact fit which the search needs one of its less common steps for: the plain
/// Newton step, a descent blocked by rounding just short of a minimum, and several escapes.
#[test]
fn exact_fits_that_need_every_kind_of_step_are_found() {
    let mm = |p: &[[i32; 3]]| -> Vec<[f64; 3]> { p.iter().map(|p| p.map(|x| f64::from(x) * 1e-3)).collect() };
    let plain = mm(&[[25, -15, -10], [5, 5, 5], [-30, 15, -5]]);
    let s = point_pairs_rigid(&plain, &plain, None, Some(&constraints(0b01_0110, 3, &Rigid::IDENTITY))).unwrap();
    assert!(s.max_len_m <= 1e-12, "{:e}", s.max_len_m);
    // A quarter turn of a part 100 m away, with x and z held: the fit is 100 m off at best.
    let far = mm(&[[99_960, -5, 5], [99_990, -10, 0], [100_015, 10, 0], [99_985, 10, 5], [100_005, 0, -5]]);
    let turned: Vec<[f64; 3]> = far.iter().map(|p| [p[1], -p[0], p[2]]).collect();
    let s = point_pairs_rigid(&far, &turned, None, Some(&constraints(0b11_0101, 5, &Rigid::IDENTITY))).unwrap();
    assert!(
        (s.weighted_rms_m * s.weighted_rms_m - 9_998.000_687_1).abs() < 1e-6,
        "{:e}",
        s.weighted_rms_m * s.weighted_rms_m
    );
    // A flat part turned half round about z.
    let flat = mm(&[[475, 0, 10], [495, 0, 0], [480, 0, 0], [500, 0, 10], [525, 0, 5]]);
    let turned: Vec<[f64; 3]> = flat.iter().map(|p| [-p[0], -p[1], p[2]]).collect();
    let s = point_pairs_rigid(&flat, &turned, None, Some(&constraints(0b00_0010, 5, &Rigid::IDENTITY))).unwrap();
    assert!(s.max_len_m <= 1e-12, "{:e}", s.max_len_m);
}
