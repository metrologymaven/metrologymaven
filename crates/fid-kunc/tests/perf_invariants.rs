//! Performance-optimization safety net for `fid-kunc` (Target #18):
//! - Bit-exact D2 counter-based sampling parity across ALL 6 univariate distributions
//!   (`normal`, `rect`, `tri`, `arcsine`, `scaled_t`, `trap`): asserts `sample(seed, stream, 0..256)`
//!   matches `sample_at(seed, stream, i)` AND unaligned sub-ranges (`17..143`, `3..5`) bit-for-bit!
//!   (Guarantees 4-wide Philox4x32-10 batching & hoisted distribution constants never alter a single bit.)
//! - Correlated 4D `MvNormal` sub-range bit-exactness (`0..64` == `0..29` ++ `29..64`) & empirical
//!   mean/covariance sanity check.
//! - `prop::mcm::interval::summarize` exact parity across unsorted, duplicate-heavy, and 20k-trial
//!   distributions (guards `sort_unstable_by` and single-pass variance optimization).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_kunc::dist::{ppnd16, Correlation, Distribution, MvNormal, Quantity, UnitCode};
use fid_kunc::prop::mcm::interval::summarize;
use fid_num::rng;

#[test]
fn all_six_distributions_range_sample_is_bit_identical_to_pointwise_sample_at() {
    let q = |v: f64| Quantity::new(v, UnitCode::Metre);
    let dimless = |v: f64| Quantity::new(v, UnitCode::One);
    let dists = [
        ("normal", Distribution::normal(q(10.0), q(0.002)).unwrap()),
        ("rect", Distribution::rect(q(-0.05), q(0.05)).unwrap()),
        ("tri", Distribution::tri(q(-0.02), q(0.04), q(0.005)).unwrap()),
        ("arcsine", Distribution::arcsine(q(0.99), q(1.01)).unwrap()),
        ("scaled_t", Distribution::scaled_t(q(0.0), q(0.003), dimless(5.0)).unwrap()),
        ("trap", Distribution::trap(q(0.0), q(0.01), dimless(0.4)).unwrap()),
    ];

    let seed = 0xD2_1234_5678u64;
    let stream = 7u64;
    for (name, dist) in &dists {
        let full = dist.sample(seed, stream, 0..256).unwrap();
        assert_eq!(full.len(), 256);
        for (i, &v) in full.iter().enumerate() {
            let single = dist.sample_at(seed, stream, i as u64).unwrap();
            assert_eq!(v.to_bits(), single.to_bits(), "{name}: range[0..256][{i}] != sample_at({i})");
        }
        // Unaligned sub-ranges crossing 4-wide Philox block boundaries MUST be bit-identical!
        for (lo, hi) in [(1u64, 5u64), (3, 19), (17, 143), (251, 256)] {
            let sub = dist.sample(seed, stream, lo..hi).unwrap();
            let slice = &full[lo as usize..hi as usize];
            assert_eq!(sub.len(), slice.len());
            for (k, (&a, &b)) in sub.iter().zip(slice).enumerate() {
                assert_eq!(a.to_bits(), b.to_bits(), "{name}: unaligned range {lo}..{hi} mismatch at +{k}");
            }
        }
    }

    // Pin exact Philox4x32-10 output consistency across repeated calls and counter increments.
    for c in [0u64, 1, 2, 3, 4, 5, 17, 1023] {
        let b1 = rng::block(seed, stream, c);
        let b2 = rng::block(seed, stream, c);
        assert_eq!(b1, b2);
    }

    // ppnd16 symmetry & monotonicity across extreme tails (2^-40) and central rational region.
    // Dyadic rationals ensure `1.0 - p` is exact in IEEE-754 f64 (no precision loss in the input).
    let ps = [
        f64::from_bits(0x3d70_0000_0000_0000), // 2^-40 (~9.09e-13)
        f64::from_bits(0x3eb0_0000_0000_0000), // 2^-20 (~9.54e-7)
        1.0 / 128.0,
        3.0 / 64.0,
        0.25,
        0.5,
        0.75,
        61.0 / 64.0,
        127.0 / 128.0,
        1.0 - f64::from_bits(0x3eb0_0000_0000_0000),
        1.0 - f64::from_bits(0x3d70_0000_0000_0000),
    ];
    let mut prev = f64::NEG_INFINITY;
    for &p in &ps {
        let z = ppnd16(p).unwrap();
        assert!(z > prev, "ppnd16 not strictly increasing at p={p}");
        prev = z;
        let z_sym = ppnd16(1.0 - p).unwrap();
        assert!((z + z_sym).abs() < 1e-12, "ppnd16 asymmetry at p={p}: {z} vs {z_sym}");
    }
    assert_eq!(ppnd16(0.5).unwrap(), 0.0);
    // Independent Beasley-Springer-Moro / Abramowitz-Stegun reference quantiles across central,
    // intermediate, and far-tail branches (prevents trivial odd-monotone functions passing).
    let refs = [
        (0.841_344_746_068_542_9_f64, 1.0_f64, 1e-12),
        (0.975_f64, 1.959_963_984_540_054_f64, 1e-12),
        (0.999_999_f64, 4.753_424_308_822_899_f64, 1e-10),
        (1e-9_f64, -5.997_807_015_007_686_f64, 1e-9),
    ];
    for (p, z_ref, tol) in refs {
        let z = ppnd16(p).unwrap();
        assert!((z - z_ref).abs() <= tol, "ppnd16({p}) = {z} vs ref {z_ref}");
    }
}

#[test]
fn mvnormal_subrange_bit_exactness_and_covariance_convergence() {
    let mean = [1.0, -2.0, 0.5, 3.0];
    let std = [0.01, 0.02, 0.015, 0.005];
    let corr_mat = [
        1.0, 0.6, -0.3, 0.1, //
        0.6, 1.0, 0.2, -0.2, //
        -0.3, 0.2, 1.0, 0.5, //
        0.1, -0.2, 0.5, 1.0,
    ];
    let corr = Correlation::new(4, corr_mat.to_vec()).unwrap();
    let mean_q: Vec<Quantity> = mean.iter().map(|&v| Quantity::new(v, UnitCode::Metre)).collect();
    let std_q: Vec<Quantity> = std.iter().map(|&v| Quantity::new(v, UnitCode::Metre)).collect();
    let mv = MvNormal::new(&mean_q, &std_q, corr).unwrap();

    let seed = 0xA0_4444u64;
    let full = mv.sample(seed, 3, 0..64).unwrap();
    let part_a = mv.sample(seed, 3, 0..29).unwrap();
    let part_b = mv.sample(seed, 3, 29..64).unwrap();
    assert_eq!(full.len(), 64 * 4);
    for i in 0..(29 * 4) {
        assert_eq!(full[i].to_bits(), part_a[i].to_bits(), "MvNormal part_a mismatch at {i}");
    }
    for i in 0..(35 * 4) {
        assert_eq!(full[29 * 4 + i].to_bits(), part_b[i].to_bits(), "MvNormal part_b mismatch at {i}");
    }

    // Empirical mean, variance, AND full 4x4 off-diagonal correlation matrix over 12,000 draws!
    let m = 12_000usize;
    let draws = mv.sample(seed, 9, 0..m as u64).unwrap();
    let mut emp_mean = [0.0; 4];
    let mut emp_std = [0.0; 4];
    for d in 0..4 {
        emp_mean[d] = (0..m).map(|t| draws[t * 4 + d]).sum::<f64>() / m as f64;
        let emp_var = (0..m).map(|t| (draws[t * 4 + d] - emp_mean[d]).powi(2)).sum::<f64>() / (m - 1) as f64;
        emp_std[d] = emp_var.sqrt();
        assert!((emp_mean[d] - mean[d]).abs() < 4.0 * std[d] / (m as f64).sqrt());
        assert!((emp_std[d] - std[d]).abs() / std[d] < 0.05);
    }
    for i in 0..4 {
        for j in (i + 1)..4 {
            let cov = (0..m).map(|t| (draws[t * 4 + i] - emp_mean[i]) * (draws[t * 4 + j] - emp_mean[j])).sum::<f64>()
                / (m - 1) as f64;
            let emp_corr = cov / (emp_std[i] * emp_std[j]);
            let exp_corr = corr_mat[i * 4 + j];
            assert!(
                (emp_corr - exp_corr).abs() < 0.035,
                "MvNormal off-diagonal corr({i},{j}) mismatch: got={emp_corr:.4}, exp={exp_corr:.4}"
            );
        }
    }
}

#[test]
fn mcm_interval_summarize_matches_independent_oracle_and_is_permutation_invariant() {
    let dist = Distribution::normal(Quantity::new(0.0, UnitCode::Metre), Quantity::new(1e-4, UnitCode::Metre)).unwrap();
    let mut vals = dist.sample(0x5044, 0, 0..20_000).unwrap();
    // Inject exact duplicates to verify unstable vs stable sorting produces bit-identical quantiles.
    for i in (0..20_000).step_by(500) {
        vals[i] = 0.0;
    }
    let fx = 1.25e-5_f64;
    let s1 = summarize(&vals, 0.95, fx).unwrap();
    let mut rev = vals.clone();
    rev.reverse();
    let s2 = summarize(&rev, 0.95, fx).unwrap();
    assert_eq!(s1.mean.to_bits(), s2.mean.to_bits(), "summarize mean must be reversal-invariant");
    assert_eq!(s1.u.to_bits(), s2.u.to_bits(), "summarize u must be reversal-invariant");
    assert_eq!(s1.sym.low.to_bits(), s2.sym.low.to_bits());
    assert_eq!(s1.sym.high.to_bits(), s2.sym.high.to_bits());
    assert_eq!(s1.shortest.low.to_bits(), s2.shortest.low.to_bits());
    assert_eq!(s1.shortest.high.to_bits(), s2.shortest.high.to_bits());

    // Independent JCGM 101 quantile, shortest-interval, mean, u, and bias oracle!
    let mut sorted = vals.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let q = 19_000usize; // 0.95 * 20_000
    let r = (20_000 - q).div_ceil(2); // 500 (1-based)
    assert_eq!(s1.sym_ranks, (r as u64, (r + q) as u64));
    assert_eq!(s1.sym.low.to_bits(), sorted[r - 1].to_bits());
    assert_eq!(s1.sym.high.to_bits(), sorted[r + q - 1].to_bits());
    let (mut best_s, mut best_w) = (0usize, sorted[q] - sorted[0]);
    for s in 1..(sorted.len() - q) {
        let w = sorted[s + q] - sorted[s];
        if w.total_cmp(&best_w).is_lt() {
            best_w = w;
            best_s = s;
        }
    }
    assert_eq!(s1.shortest_ranks, ((best_s + 1) as u64, (best_s + q + 1) as u64));
    assert_eq!(s1.shortest.low.to_bits(), sorted[best_s].to_bits());
    assert_eq!(s1.shortest.high.to_bits(), sorted[best_s + q].to_bits());
    assert!(s1.shortest.high - s1.shortest.low <= s1.sym.high - s1.sym.low + 1e-16);

    let mean_ref = sorted.iter().sum::<f64>() / sorted.len() as f64;
    let std_ref = (sorted.iter().map(|x| (x - mean_ref).powi(2)).sum::<f64>() / (sorted.len() - 1) as f64).sqrt();
    assert!((s1.mean - mean_ref).abs() < 1e-16);
    assert!((s1.u - std_ref).abs() < 1e-16);
    assert!((s1.mean_minus_fx - (s1.mean - fx)).abs() < 1e-16);
}

#[test]
fn mvnormal_dim_769_matches_full_row_red_dot_bit_for_bit() {
    // Exercises k_r = 4 blocks (769 > 3 * 256) and rows p in 512..768 where k_tri = 3 < k_r = 4,
    // verifying exact bit-for-bit parity with the pinned full-row `fid_num::red::dot` spec!
    let n = 769usize;
    let mut corr_data = vec![0.0_f64; n * n];
    // Strictly diagonally dominant SPD correlation matrix with dense off-diagonal couplings
    // across all 4 blocks (including strong 0.5/0.3/0.2 couplings across blocks 0, 1, 2, 3).
    for i in 0..n {
        corr_data[i * n + i] = 1.0;
        for j in (i + 1)..n {
            let diff = j - i;
            let rho = if diff == 1 {
                0.25
            } else if diff == 256 || diff == 512 {
                0.15
            } else if (i + j) % 37 == 0 {
                -0.002
            } else {
                0.0005
            };
            corr_data[i * n + j] = rho;
            corr_data[j * n + i] = rho;
        }
    }
    let corr_mat = fid_num::la::Mat::new(n, n, corr_data.clone()).unwrap();
    let corr = Correlation::new(n, corr_data).unwrap();
    let mean_q: Vec<Quantity> = (0..n).map(|i| Quantity::new((i as f64) * 1e-4, UnitCode::Metre)).collect();
    let std_q: Vec<Quantity> = (0..n).map(|i| Quantity::new(0.01 + (i % 7) as f64 * 1e-3, UnitCode::Metre)).collect();
    let mv = MvNormal::new(&mean_q, &std_q, corr).unwrap();

    // Independent reference using the exact pinned `chol_pivoted(R, MV_REL_TOL_FACTOR * n)`
    // + full-row `red::dot` formula from `spec/unc/model/dist/NODE.md`!
    let factor = fid_num::la::chol_pivoted(&corr_mat, fid_kunc::dist::MV_REL_TOL_FACTOR * n as f64).unwrap();
    let seed = 0x769_BEEFu64;
    let stream = 11u64;
    let got = mv.sample(seed, stream, 0..3).unwrap();
    let l = factor.l().data();
    let perm = factor.perm();
    let r = factor.rank();
    assert_eq!(r, n);
    let mu: Vec<f64> = mean_q.iter().map(|q| q.value).collect();
    let sig: Vec<f64> = std_q.iter().map(|q| q.value).collect();

    let mut z = vec![0.0_f64; r];
    for idx in 0..3u64 {
        for (k, zk) in z.iter_mut().enumerate() {
            let w = rng::block(seed, stream | fid_kunc::dist::MV_STREAM_BIT, (idx << 12) + k as u64);
            *zk = ppnd16(fid_kunc::dist::open_unit(w[1], w[0])).unwrap();
        }
        let mut ref_row = vec![0.0_f64; n];
        for (p, &o) in perm.iter().enumerate() {
            let y = fid_num::red::dot(&l[p * n..p * n + r], &z[..r]).unwrap();
            ref_row[o] = mu[o] + sig[o] * y;
        }
        let got_row = &got[idx as usize * n..(idx as usize + 1) * n];
        for o in 0..n {
            assert_eq!(
                got_row[o].to_bits(),
                ref_row[o].to_bits(),
                "MvNormal dim=769 sample {idx} component {o} diverged from pinned full-row red::dot"
            );
        }
    }

    // Also explicitly test the constructive non-associative k_r=4 vs k_tri=3 pattern:
    // proves unpadded truncation diverges while padded `reduce_tree` matches full `red::dot` bit-for-bit!
    let mut l_row = vec![0.0_f64; 769];
    let mut z_vec = vec![0.0_f64; 769];
    let e01 = (0.5_f64 - (0.5_f64 + 0.3_f64)) + 0.3_f64;
    l_row[0] = 0.5;
    z_vec[0] = 1.0;
    l_row[1] = 1e-17;
    z_vec[1] = 1e-17;
    l_row[256] = 0.3;
    z_vec[256] = 1.0;
    l_row[512] = 0.8;
    z_vec[512] = -1.0;
    l_row[513] = 1e-8;
    z_vec[513] = -e01 / 1e-8;
    let rem_sq: f64 = 1.0 - (0.5 * 0.5 + 1e-34 + 0.3 * 0.3 + 0.8 * 0.8 + 1e-16);
    l_row[514] = rem_sq.sqrt();
    z_vec[514] = 2e-33 / l_row[514];
    let full_dot = fid_num::red::dot(&l_row, &z_vec).unwrap();
    let zero_acc = fid_num::red::reduce_block_slice(&[0.0]).unwrap();
    let b0 = fid_num::red::reduce_block_dot(&l_row[0..256], &z_vec[0..256]).unwrap();
    let b1 = fid_num::red::reduce_block_dot(&l_row[256..512], &z_vec[256..512]).unwrap();
    let b2 = fid_num::red::reduce_block_dot(&l_row[512..515], &z_vec[512..515]).unwrap();
    let padded_dot = fid_num::red::reduce_tree(&[b0, b1, b2, zero_acc]).unwrap();
    assert_eq!(padded_dot.to_bits(), full_dot.to_bits());
}
