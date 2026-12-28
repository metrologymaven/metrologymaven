#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Analytical discrete oracles (`O-SURF-2D`, `O-SURF-1D`) and all 5 pre-rollback KNP-1
//! numerical invariant tests for `fid-surf` (`D-071`).

use core::f64::consts::PI;

use fid_num::err::NumError;
use fid_num::f::{cos, sin, sqrt, tan};
use fid_surf::{
    evaluate_areal, evaluate_profile, ArealDetrend, ArealOptions, InterpretationStatus, ProfileDetrend, ProfileOptions,
    SurfError, DIGEST_TAG, ISO_21920_2_CITATION, ISO_25178_2_CITATION, SURF_DETERMINISM, SURF_SIDE_EFFECT,
};
use fid_types::{Determinism, SideEffect};

/// Mandatory height oracle tolerance (`D-071` / `T1-D5A-05` / `T1-D5A-06`): 0.01 pm = 1e-14 m.
const HEIGHT_TOL_M: f64 = 1e-14;
/// Mandatory dimensionless skewness/kurtosis oracle tolerance (`D-071`): 1e-12.
const DIMLESS_TOL: f64 = 1e-12;

fn assert_height_close(got: f64, expected: f64, label: &str) {
    let err = (got - expected).abs();
    assert!(
        err <= HEIGHT_TOL_M,
        "{label}: got={got:.17e}, expected={expected:.17e}, abs_err={err:.3e} > {HEIGHT_TOL_M:.1e}"
    );
}

fn assert_dimless_close(got: Option<f64>, expected: f64, label: &str) {
    let g = got.unwrap_or_else(|| panic!("{label}: expected Some({expected}), got None"));
    let err = (g - expected).abs();
    assert!(
        err <= DIMLESS_TOL,
        "{label}: got={g:.17e}, expected={expected:.17e}, abs_err={err:.3e} > {DIMLESS_TOL:.1e}"
    );
}

#[test]
fn o_surf_2d_bi_sinusoid_exact_discrete_oracle() {
    let nx = 64usize;
    let ny = 64usize;
    let dx = 1e-6;
    let dy = 1e-6;
    let amp = 5e-6; // 5 um

    let mut heights = Vec::with_capacity(nx * ny);
    for iy in 0..ny {
        let cy = cos(2.0 * PI * (iy as f64) / (ny as f64)).unwrap();
        for ix in 0..nx {
            let sx = sin(2.0 * PI * (ix as f64) / (nx as f64)).unwrap();
            heights.push(Some(amp * sx * cy));
        }
    }

    // Exact discrete closed-form formulas for 64x64 bi-sinusoid (4 | nx, ny):
    let factor = 2.0 / ((nx as f64) * tan(PI / (nx as f64)).unwrap());
    let exp_sa = amp * factor * factor;
    let exp_sq = amp * 0.5;
    let exp_sp = amp;
    let exp_sv = amp;
    let exp_sz = 2.0 * amp;
    let exp_ssk = 0.0;
    let exp_sku = 2.25; // 9/4

    for detrend in [ArealDetrend::None, ArealDetrend::MeanHeight, ArealDetrend::MeanPlane] {
        let eval = evaluate_areal(nx, ny, dx, dy, &heights, &ArealOptions::strict_no_voids(detrend)).unwrap();
        assert_eq!(eval.determinism, Determinism::D0);
        assert_eq!(eval.side_effect, SideEffect::R1);
        assert_eq!(eval.interpretation, InterpretationStatus::Provisional);
        assert_eq!(eval.standard_citation, ISO_25178_2_CITATION);
        assert_eq!(eval.valid_count, nx * ny);
        assert_eq!(eval.void_count, 0);
        assert_eq!(eval.void_fraction, 0.0);

        assert_height_close(eval.sa_m, exp_sa, "bi-sine Sa");
        assert_height_close(eval.sq_m, exp_sq, "bi-sine Sq");
        assert_height_close(eval.sp_m, exp_sp, "bi-sine Sp");
        assert_height_close(eval.sv_m, exp_sv, "bi-sine Sv");
        assert_height_close(eval.sz_m, exp_sz, "bi-sine Sz");
        assert_dimless_close(eval.ssk, exp_ssk, "bi-sine Ssk");
        assert_dimless_close(eval.sku, exp_sku, "bi-sine Sku");
    }

    // Add a large superimposed tilted plane + DC offset and recover under MeanPlane.
    let mut tilted = Vec::with_capacity(nx * ny);
    for iy in 0..ny {
        for ix in 0..nx {
            let z = heights[iy * nx + ix].unwrap();
            let plane = 2.5e-2 + 1.2e-3 * (ix as f64) * dx - 8.5e-4 * (iy as f64) * dy;
            tilted.push(Some(z + plane));
        }
    }
    let eval_tilted =
        evaluate_areal(nx, ny, dx, dy, &tilted, &ArealOptions::strict_no_voids(ArealDetrend::MeanPlane)).unwrap();
    assert_height_close(eval_tilted.sa_m, exp_sa, "tilted bi-sine Sa");
    assert_height_close(eval_tilted.sq_m, exp_sq, "tilted bi-sine Sq");
    assert_height_close(eval_tilted.sp_m, exp_sp, "tilted bi-sine Sp");
    assert_height_close(eval_tilted.sv_m, exp_sv, "tilted bi-sine Sv");
    assert_height_close(eval_tilted.sz_m, exp_sz, "tilted bi-sine Sz");
    assert_dimless_close(eval_tilted.ssk, exp_ssk, "tilted bi-sine Ssk");
    assert_dimless_close(eval_tilted.sku, exp_sku, "tilted bi-sine Sku");
}

#[test]
fn o_surf_2d_palindromic_step_and_negation_symmetry() {
    // Palindromic 4x4 tiled 25%/75% step: high cells (+3H) at (ix%4 in 1..=2 && iy%4 in 1..=2),
    // low cells (-H) elsewhere -> exact zero mean AND exact zero X/Y linear slope!
    let nx = 32usize;
    let ny = 32usize;
    let dx = 2e-6;
    let dy = 3e-6;
    let h = 2e-6; // 2 um

    let mut heights = Vec::with_capacity(nx * ny);
    let mut tilted = Vec::with_capacity(nx * ny);
    let mut negated = Vec::with_capacity(nx * ny);
    for iy in 0..ny {
        for ix in 0..nx {
            let high = (ix % 4 == 1 || ix % 4 == 2) && (iy % 4 == 1 || iy % 4 == 2);
            let z = if high { 3.0 * h } else { -h };
            let plane = 0.05 + 4e-5 * (ix as f64) - 7e-5 * (iy as f64);
            heights.push(Some(z));
            tilted.push(Some(z + plane));
            negated.push(Some(-z));
        }
    }

    let sqrt3 = sqrt(3.0).unwrap();
    let exp_sa = 1.5 * h;
    let exp_sq = sqrt3 * h;
    let exp_sp = 3.0 * h;
    let exp_sv = h;
    let exp_sz = 4.0 * h;
    let exp_ssk = 2.0 / sqrt3;
    let exp_sku = 7.0 / 3.0;

    let eval_base =
        evaluate_areal(nx, ny, dx, dy, &heights, &ArealOptions::strict_no_voids(ArealDetrend::MeanPlane)).unwrap();
    let eval_tilted =
        evaluate_areal(nx, ny, dx, dy, &tilted, &ArealOptions::strict_no_voids(ArealDetrend::MeanPlane)).unwrap();
    let eval_neg =
        evaluate_areal(nx, ny, dx, dy, &negated, &ArealOptions::strict_no_voids(ArealDetrend::MeanPlane)).unwrap();

    for (label, ev) in [("base", &eval_base), ("tilted", &eval_tilted)] {
        assert_height_close(ev.sa_m, exp_sa, label);
        assert_height_close(ev.sq_m, exp_sq, label);
        assert_height_close(ev.sp_m, exp_sp, label);
        assert_height_close(ev.sv_m, exp_sv, label);
        assert_height_close(ev.sz_m, exp_sz, label);
        assert_dimless_close(ev.ssk, exp_ssk, label);
        assert_dimless_close(ev.sku, exp_sku, label);
    }

    // Bit-exact odd/even negation symmetry (z -> -z).
    assert_eq!(eval_neg.sa_m.to_bits(), eval_base.sa_m.to_bits());
    assert_eq!(eval_neg.sq_m.to_bits(), eval_base.sq_m.to_bits());
    assert_eq!(eval_neg.sp_m.to_bits(), eval_base.sv_m.to_bits());
    assert_eq!(eval_neg.sv_m.to_bits(), eval_base.sp_m.to_bits());
    assert_eq!(eval_neg.sz_m.to_bits(), eval_base.sz_m.to_bits());
    assert_eq!(eval_neg.ssk.unwrap().to_bits(), (-eval_base.ssk.unwrap()).to_bits());
    assert_eq!(eval_neg.sku.unwrap().to_bits(), eval_base.sku.unwrap().to_bits());
}

#[test]
fn o_surf_1d_sine_palindromic_cosine_and_triangle_oracles() {
    let n = 1000usize;
    let dx = 1e-6;
    let amp = 5e-6; // 5 um
    let period = 200usize;

    // 1) 1D sine wave (5 full periods over N=1000) under None & MeanLine, n=1 & iso_five_sections().
    let sine_z: Vec<Option<f64>> =
        (0..n).map(|k| Some(amp * sin(2.0 * PI * (k as f64) / (period as f64)).unwrap())).collect();
    let exp_sine_ra = amp * 2.0 / ((period as f64) * tan(PI / (period as f64)).unwrap());
    let exp_sine_rq = amp / sqrt(2.0).unwrap();

    for detrend in [ProfileDetrend::None, ProfileDetrend::MeanLine] {
        for n_sec in [1usize, 5] {
            let mut opts = if n_sec == 5 { ProfileOptions::iso_five_sections() } else { ProfileOptions::default() };
            opts.detrend = detrend;
            opts.max_void_fraction = 0.0;
            let ev = evaluate_profile(dx, &sine_z, &opts).unwrap();
            assert_eq!(ev.determinism, SURF_DETERMINISM);
            assert_eq!(ev.side_effect, SURF_SIDE_EFFECT);
            assert_eq!(ev.interpretation, InterpretationStatus::Provisional);
            assert_eq!(ev.standard_citation, ISO_21920_2_CITATION);
            assert_height_close(ev.ra_m, exp_sine_ra, "1D sine Ra");
            assert_height_close(ev.rq_m, exp_sine_rq, "1D sine Rq");
            assert_height_close(ev.rp_m, amp, "1D sine Rp");
            assert_height_close(ev.rv_m, amp, "1D sine Rv");
            assert_height_close(ev.rt_m, 2.0 * amp, "1D sine Rt");
            assert_height_close(ev.rz_m, 2.0 * amp, "1D sine Rz");
            assert_height_close(ev.rz_max_m, 2.0 * amp, "1D sine Rzx");
            assert_dimless_close(ev.rsk, 0.0, "1D sine Rsk");
            assert_dimless_close(ev.rku, 1.5, "1D sine Rku");
            assert_eq!(ev.rz_m.to_bits(), (ev.rp_m + ev.rv_m).to_bits());
            if n_sec == 1 {
                assert_eq!(ev.rz_m.to_bits(), ev.rt_m.to_bits());
                assert_eq!(ev.rz_m.to_bits(), ev.rz_max_m.to_bits());
            }
        }
    }

    // 2) Palindromic cosine + linear trend under LeastSquaresLine (exact zero LS slope on cosine).
    let cos_tilted: Vec<Option<f64>> = (0..n)
        .map(|k| {
            let wave = amp * cos(2.0 * PI * ((k as f64) + 0.5) / (period as f64)).unwrap();
            let trend = 0.03 + 2.5e-5 * (k as f64);
            Some(wave + trend)
        })
        .collect();
    let exp_cos_ra = amp * 2.0 / ((period as f64) * sin(PI / (period as f64)).unwrap());
    let exp_cos_peak = amp * cos(PI / (period as f64)).unwrap();

    for opts in
        [ProfileOptions::strict_no_voids(ProfileDetrend::LeastSquaresLine, 1), ProfileOptions::iso_five_sections()]
    {
        let ev = evaluate_profile(dx, &cos_tilted, &opts).unwrap();
        assert_height_close(ev.ra_m, exp_cos_ra, "palindromic cosine Ra");
        assert_height_close(ev.rq_m, exp_sine_rq, "palindromic cosine Rq");
        assert_height_close(ev.rp_m, exp_cos_peak, "palindromic cosine Rp");
        assert_height_close(ev.rv_m, exp_cos_peak, "palindromic cosine Rv");
        assert_height_close(ev.rt_m, 2.0 * exp_cos_peak, "palindromic cosine Rt");
        assert_height_close(ev.rz_m, 2.0 * exp_cos_peak, "palindromic cosine Rz");
        assert_height_close(ev.rz_max_m, 2.0 * exp_cos_peak, "palindromic cosine Rzx");
        assert_dimless_close(ev.rsk, 0.0, "palindromic cosine Rsk");
        assert_dimless_close(ev.rku, 1.5, "palindromic cosine Rku");
    }

    // 3) Discrete triangle wave (L = 50, P = 200, N = 1000, A = 5 um).
    let l = 50usize;
    let l_f = l as f64;
    let tri_z: Vec<Option<f64>> = (0..n)
        .map(|k| {
            let m = k % (4 * l);
            let step = if m <= l {
                m as i64
            } else if m <= 3 * l {
                (2 * l) as i64 - (m as i64)
            } else {
                (m as i64) - (4 * l) as i64
            };
            Some(amp * (step as f64) / l_f)
        })
        .collect();
    let exp_tri_ra = amp * 0.5;
    let exp_tri_rq = amp * sqrt((2.0 * l_f * l_f + 1.0) / (6.0 * l_f * l_f)).unwrap();
    let exp_tri_rku = 6.0 * (6.0 * l_f * l_f * l_f * l_f + 10.0 * l_f * l_f - 1.0)
        / (5.0 * (2.0 * l_f * l_f + 1.0) * (2.0 * l_f * l_f + 1.0));

    let ev_tri = evaluate_profile(dx, &tri_z, &ProfileOptions::strict_no_voids(ProfileDetrend::MeanLine, 5)).unwrap();
    assert_height_close(ev_tri.ra_m, exp_tri_ra, "triangle Ra");
    assert_height_close(ev_tri.rq_m, exp_tri_rq, "triangle Rq");
    assert_height_close(ev_tri.rp_m, amp, "triangle Rp");
    assert_height_close(ev_tri.rv_m, amp, "triangle Rv");
    assert_height_close(ev_tri.rt_m, 2.0 * amp, "triangle Rt");
    assert_height_close(ev_tri.rz_m, 2.0 * amp, "triangle Rz");
    assert_height_close(ev_tri.rz_max_m, 2.0 * amp, "triangle Rzx");
    assert_dimless_close(ev_tri.rsk, 0.0, "triangle Rsk");
    assert_dimless_close(ev_tri.rku, exp_tri_rku, "triangle Rku");
}

#[test]
fn o_surf_1d_multi_section_asymmetry_and_non_divisible_tail_inclusion() {
    // 5 sections with distinct peaks/valleys so Rt > Rzx > Rz strictly.
    // Section 0: +10, -1  (rz_0 = 11)
    // Section 1:  +2, -12 (rz_1 = 14) -> global peak (+10) & global valley (-12) in DIFFERENT sections => Rt = 22
    // Section 2:  +3, -3  (rz_2 = 6)
    // Section 3:  +4, -2  (rz_3 = 6)
    // Section 4:  +1, -2  (rz_4 = 3)
    // Rp = (10 + 2 + 3 + 4 + 1) / 5 = 4.0
    // Rv = (1 + 12 + 3 + 2 + 2) / 5 = 4.0
    // Rz = 8.0, Rzx = 14.0, Rt = 22.0.
    let scale = 1e-6;
    let trace = vec![
        Some(10.0 * scale),
        Some(-scale),
        Some(2.0 * scale),
        Some(-12.0 * scale),
        Some(3.0 * scale),
        Some(-3.0 * scale),
        Some(4.0 * scale),
        Some(-2.0 * scale),
        Some(1.0 * scale),
        Some(-2.0 * scale),
    ];
    let opts = ProfileOptions { detrend: ProfileDetrend::None, n_sampling_lengths: 5, max_void_fraction: 0.0 };
    let ev = evaluate_profile(1e-6, &trace, &opts).unwrap();
    assert_height_close(ev.rp_m, 4.0 * scale, "asym Rp");
    assert_height_close(ev.rv_m, 4.0 * scale, "asym Rv");
    assert_height_close(ev.rz_m, 8.0 * scale, "asym Rz");
    assert_height_close(ev.rz_max_m, 14.0 * scale, "asym Rzx");
    assert_height_close(ev.rt_m, 22.0 * scale, "asym Rt");
    assert!(ev.rt_m > ev.rz_max_m && ev.rz_max_m > ev.rz_m);

    // Non-divisible length N = 1024 with n = 5: verify tail sample index 1023 IS included!
    let mut non_div = vec![Some(0.0); 1024];
    non_div[0] = Some(1e-6);
    non_div[1023] = Some(5e-6); // sits at the very last tail sample of section 4
    let ev_tail = evaluate_profile(1e-6, &non_div, &opts).unwrap();
    assert_height_close(ev_tail.rt_m, 5e-6, "tail sample 1023 Rt");
    assert_height_close(ev_tail.rz_max_m, 5e-6, "tail sample 1023 Rzx");
    assert_height_close(ev_tail.rp_m, (1e-6 + 5e-6) / 5.0, "tail sample 1023 Rp");
    assert_height_close(ev_tail.rz_m, (1e-6 + 5e-6) / 5.0, "tail sample 1023 Rz");
}

#[test]
fn invariant_a_mgs_qr_ill_conditioned_band_thin_grid_and_anisotropic_pitch() {
    // 1) Narrow diagonal band |ix - iy| <= 1 on 64x64 with huge tilted plane + 1 nm roughness.
    let nx = 64usize;
    let ny = 64usize;
    let mut band = vec![None; nx * ny];
    let mut valid_positions = Vec::new();
    for iy in 0..ny {
        for ix in 0..nx {
            if ix.abs_diff(iy) <= 1 {
                valid_positions.push((ix, iy));
            }
        }
    }
    // Put a symmetric alternating +/- 1 nm ripple strictly orthogonal to the plane? Instead test
    // adding a 1e-1 m tilted plane onto a 1 nm (+/-1e-9) band ripple and comparing to the un-tilted band!
    let mut band_pure = vec![None; nx * ny];
    for (idx, &(ix, iy)) in valid_positions.iter().enumerate() {
        let ripple = if idx % 2 == 0 { 1e-9 } else { -1e-9 };
        let plane = 0.25 + 1.5e-2 * (ix as f64) - 2.3e-2 * (iy as f64);
        band_pure[iy * nx + ix] = Some(ripple);
        band[iy * nx + ix] = Some(ripple + plane);
    }
    let opts = ArealOptions { detrend: ArealDetrend::MeanPlane, max_void_fraction: 1.0 };
    let ev_pure = evaluate_areal(nx, ny, 1e-6, 1e-6, &band_pure, &opts).unwrap();
    let ev_plane = evaluate_areal(nx, ny, 1e-6, 1e-6, &band, &opts).unwrap();
    assert_height_close(ev_plane.sa_m, ev_pure.sa_m, "narrow band Sa recovery");
    assert_height_close(ev_plane.sq_m, ev_pure.sq_m, "narrow band Sq recovery");
    assert_height_close(ev_plane.sz_m, ev_pure.sz_m, "narrow band Sz recovery");

    // 2) Legitimate extreme-aspect-ratio orthogonal 10000 x 2 grid MUST PASS (sin(theta) = 1.0).
    let wide_nx = 10_000usize;
    let wide_ny = 2usize;
    let mut wide = Vec::with_capacity(wide_nx * wide_ny);
    for iy in 0..wide_ny {
        for ix in 0..wide_nx {
            let ripple = if (ix + iy) % 2 == 0 { 1e-6 } else { -1e-6 };
            wide.push(Some(ripple + 1e-4 * (ix as f64) + 3e-3 * (iy as f64)));
        }
    }
    let ev_wide =
        evaluate_areal(wide_nx, wide_ny, 1e-6, 1e-6, &wide, &ArealOptions::strict_no_voids(ArealDetrend::MeanPlane))
            .unwrap();
    assert_height_close(ev_wide.sa_m, 1e-6, "10000x2 orthogonal grid Sa");
    assert_height_close(ev_wide.sq_m, 1e-6, "10000x2 orthogonal grid Sq");

    // 2b) Severely ill-conditioned diagonal with a single off-diagonal point (256x256, sin(theta) ~ 3e-4):
    // MGS QR recovers the residual plane with <= 0.01 pm error where normal equations lose precision.
    let s_n = 256usize;
    let mut diag_plus_one_pure = vec![None; s_n * s_n];
    let mut diag_plus_one_tilted = vec![None; s_n * s_n];
    for i in 0..s_n {
        let r = if i % 2 == 0 { 1e-9 } else { -1e-9 };
        let plane = 0.1 + 5e-3 * (i as f64) - 3e-3 * (i as f64);
        diag_plus_one_pure[i * s_n + i] = Some(r);
        diag_plus_one_tilted[i * s_n + i] = Some(r + plane);
    }
    let off_ix = 128usize;
    let off_iy = 129usize;
    diag_plus_one_pure[off_iy * s_n + off_ix] = Some(2e-9);
    diag_plus_one_tilted[off_iy * s_n + off_ix] = Some(2e-9 + 0.1 + 5e-3 * (off_ix as f64) - 3e-3 * (off_iy as f64));
    let ev_d_pure = evaluate_areal(s_n, s_n, 1e-6, 1e-6, &diag_plus_one_pure, &opts).unwrap();
    let ev_d_tilted = evaluate_areal(s_n, s_n, 1e-6, 1e-6, &diag_plus_one_tilted, &opts).unwrap();
    assert_height_close(ev_d_tilted.sa_m, ev_d_pure.sa_m, "diag+1 Sa recovery");
    assert_height_close(ev_d_tilted.sq_m, ev_d_pure.sq_m, "diag+1 Sq recovery");
    assert_height_close(ev_d_tilted.sz_m, ev_d_pure.sz_m, "diag+1 Sz recovery");

    // 3) Anisotropic pitch invariance (dx_m = 1e-9, dy_m = 1e-2 vs dx_m = 1e-6, dy_m = 1e-6):
    // because detrending operates in dimensionless integer index space, all height parameters are BIT-IDENTICAL!
    let ev_iso = evaluate_areal(nx, ny, 1e-6, 1e-6, &band, &opts).unwrap();
    let ev_aniso = evaluate_areal(nx, ny, 1e-9, 1e-2, &band, &opts).unwrap();
    assert_eq!(ev_iso.sa_m.to_bits(), ev_aniso.sa_m.to_bits());
    assert_eq!(ev_iso.sq_m.to_bits(), ev_aniso.sq_m.to_bits());
    assert_eq!(ev_iso.sp_m.to_bits(), ev_aniso.sp_m.to_bits());
    assert_eq!(ev_iso.sv_m.to_bits(), ev_aniso.sv_m.to_bits());
    assert_eq!(ev_iso.sz_m.to_bits(), ev_aniso.sz_m.to_bits());
    assert_eq!(ev_iso.ssk.map(f64::to_bits), ev_aniso.ssk.map(f64::to_bits));
    assert_eq!(ev_iso.sku.map(f64::to_bits), ev_aniso.sku.map(f64::to_bits));
    // Digest STILL differs because dx_m and dy_m are bound into FIDSURF01.
    assert_ne!(ev_iso.canonical_digest, ev_aniso.canonical_digest);
}

#[test]
fn invariant_b_exact_i128_collinearity_rejected_even_on_flat_surfaces() {
    let opts = ArealOptions { detrend: ArealDetrend::MeanPlane, max_void_fraction: 1.0 };

    // 16 x 1 grid (both flat and non-flat) -> RankDeficient.
    for flat in [true, false] {
        let row: Vec<Option<f64>> = (0..16).map(|i| Some(if flat { 0.0 } else { i as f64 * 1e-6 })).collect();
        let err = evaluate_areal(16, 1, 1e-6, 1e-6, &row, &opts).unwrap_err();
        assert_eq!(err.code(), "surf.rank_deficient", "16x1 flat={flat}");
        let err_col = evaluate_areal(1, 16, 1e-6, 1e-6, &row, &opts).unwrap_err();
        assert_eq!(err_col.code(), "surf.rank_deficient", "1x16 flat={flat}");
    }

    // Diagonal ix == iy mask on 12x12 (both flat 0.0 and non-flat) -> RankDeficient.
    for flat in [true, false] {
        let mut diag = vec![None; 144];
        for i in 0..12 {
            diag[i * 12 + i] = Some(if flat { 0.0 } else { (i as f64) * 1e-6 });
        }
        let err = evaluate_areal(12, 12, 1e-6, 1e-6, &diag, &opts).unwrap_err();
        assert_eq!(err.code(), "surf.rank_deficient", "ix==iy flat={flat}");
    }

    // Non-unit slope collinear line 2 * ix == 3 * iy on 16x16 (both flat and tilted) -> RankDeficient.
    for flat in [true, false] {
        let mut line = vec![None; 256];
        for t in 0..5usize {
            let ix = 3 * t;
            let iy = 2 * t;
            line[iy * 16 + ix] = Some(if flat { 0.0 } else { (t as f64) * 1e-5 });
        }
        let err = evaluate_areal(16, 16, 1e-6, 1e-6, &line, &opts).unwrap_err();
        assert_eq!(err.code(), "surf.rank_deficient", "2*ix==3*iy flat={flat}");
    }

    // 1D LeastSquaresLine with only 1 valid sample -> RankDeficient (even if flat 0.0).
    let p_opts =
        ProfileOptions { detrend: ProfileDetrend::LeastSquaresLine, n_sampling_lengths: 1, max_void_fraction: 1.0 };
    let err_1d = evaluate_profile(1e-6, &[None, Some(0.0), None], &p_opts).unwrap_err();
    assert_eq!(err_1d.code(), "surf.rank_deficient");
}

#[test]
fn invariant_c_scaled_space_shifted_mean_dc_offset_subnormal_and_extreme_scales() {
    // 1) Huge DC offset (1.0 m + 1e-6 m symmetric pattern) -> exact recovery with zero cancellation.
    let pattern = [1.0, -1.0, 1.0, -1.0, 1.0, -1.0, 1.0, -1.0];
    let dc_shifted: Vec<Option<f64>> = pattern.iter().map(|&p| Some(1.0 + 1e-6 * p)).collect();
    let ev_dc =
        evaluate_areal(4, 2, 1e-6, 1e-6, &dc_shifted, &ArealOptions::with_detrend(ArealDetrend::MeanHeight)).unwrap();
    assert_height_close(ev_dc.sa_m, 1e-6, "DC offset Sa");
    assert_height_close(ev_dc.sq_m, 1e-6, "DC offset Sq");
    assert_height_close(ev_dc.sz_m, 2e-6, "DC offset Sz");
    assert_dimless_close(ev_dc.ssk, 0.0, "DC offset Ssk");
    assert_dimless_close(ev_dc.sku, 1.0, "DC offset Sku");

    // 2) Extreme small (1e-200), extreme large (1e+200), and subnormal (1e-320) scales: zero underflow/overflow!
    for &scale in &[1e-200_f64, 1e+200, 1e-320] {
        let grid: Vec<Option<f64>> = pattern.iter().map(|&p| Some(scale * p)).collect();
        let ev =
            evaluate_areal(4, 2, 1e-6, 1e-6, &grid, &ArealOptions::with_detrend(ArealDetrend::MeanHeight)).unwrap();
        assert!(ev.sa_m.is_finite() && ev.sq_m.is_finite() && ev.sz_m.is_finite());
        assert_eq!(ev.sa_m, scale, "scale={scale:e} Sa");
        assert_eq!(ev.sq_m, scale, "scale={scale:e} Sq");
        assert_eq!(ev.sp_m, scale, "scale={scale:e} Sp");
        assert_eq!(ev.sv_m, scale, "scale={scale:e} Sv");
        assert_eq!(ev.sz_m, 2.0 * scale, "scale={scale:e} Sz");
        assert_dimless_close(ev.ssk, 0.0, "extreme scale Ssk");
        assert_dimless_close(ev.sku, 1.0, "extreme scale Sku");
    }

    // 3) Extreme near-max [-1e307, +1e307]: finite results (Sz = 2e307 < f64::MAX).
    let near_max = [Some(-1e307), Some(1e307), Some(-1e307), Some(1e307)];
    let ev_big =
        evaluate_areal(2, 2, 1e-6, 1e-6, &near_max, &ArealOptions::with_detrend(ArealDetrend::MeanHeight)).unwrap();
    assert!(ev_big.sa_m.is_finite() && ev_big.sq_m.is_finite() && ev_big.sz_m.is_finite());
    assert_dimless_close(ev_big.sku, 1.0, "near-max Sku");

    // 4) Overflowing Sz = Sp + Sv on [-f64::MAX, +f64::MAX]: cleanly caught as Numeric(Infinite), never +inf.
    let over = [Some(-f64::MAX), Some(f64::MAX), Some(-f64::MAX), Some(f64::MAX)];
    let err =
        evaluate_areal(2, 2, 1e-6, 1e-6, &over, &ArealOptions::with_detrend(ArealDetrend::MeanHeight)).unwrap_err();
    assert!(matches!(err, SurfError::Numeric(NumError::Infinite { .. })), "expected Numeric(Infinite), got {err:?}");
}

#[test]
fn invariant_d_exact_zero_dof_interpolation_and_flat_surfaces() {
    // 1) M == 1 under MeanHeight & MeanLine -> exact +0.0 (to_bits() == 0) and None for skew/kurtosis.
    let ev_1 =
        evaluate_areal(1, 1, 1e-6, 1e-6, &[Some(42.123456789)], &ArealOptions::with_detrend(ArealDetrend::MeanHeight))
            .unwrap();
    assert_eq!(ev_1.sa_m.to_bits(), 0);
    assert_eq!(ev_1.sq_m.to_bits(), 0);
    assert_eq!(ev_1.sp_m.to_bits(), 0);
    assert_eq!(ev_1.sv_m.to_bits(), 0);
    assert_eq!(ev_1.sz_m.to_bits(), 0);
    assert_eq!(ev_1.ssk, None);
    assert_eq!(ev_1.sku, None);

    let ev_p1 =
        evaluate_profile(1e-6, &[Some(-9.87654321)], &ProfileOptions::with_detrend(ProfileDetrend::MeanLine)).unwrap();
    assert_eq!(ev_p1.ra_m.to_bits(), 0);
    assert_eq!(ev_p1.rq_m.to_bits(), 0);
    assert_eq!(ev_p1.rp_m.to_bits(), 0);
    assert_eq!(ev_p1.rv_m.to_bits(), 0);
    assert_eq!(ev_p1.rt_m.to_bits(), 0);
    assert_eq!(ev_p1.rz_m.to_bits(), 0);
    assert_eq!(ev_p1.rz_max_m.to_bits(), 0);
    assert_eq!(ev_p1.rsk, None);
    assert_eq!(ev_p1.rku, None);

    // 2) M == 2 under LeastSquaresLine -> exact 0-DOF line interpolation (+0.0, None).
    let ev_p2 = evaluate_profile(
        1e-6,
        &[Some(1.23456789e-3), Some(-9.87654321e-2)],
        &ProfileOptions::with_detrend(ProfileDetrend::LeastSquaresLine),
    )
    .unwrap();
    assert_eq!(ev_p2.ra_m.to_bits(), 0);
    assert_eq!(ev_p2.rq_m.to_bits(), 0);
    assert_eq!(ev_p2.rp_m.to_bits(), 0);
    assert_eq!(ev_p2.rv_m.to_bits(), 0);
    assert_eq!(ev_p2.rt_m.to_bits(), 0);
    assert_eq!(ev_p2.rz_m.to_bits(), 0);
    assert_eq!(ev_p2.rz_max_m.to_bits(), 0);
    assert_eq!(ev_p2.rsk, None);
    assert_eq!(ev_p2.rku, None);

    // 3) M == 3 non-collinear under MeanPlane -> exact 0-DOF plane interpolation (+0.0, None).
    let three_pts = [Some(1.1e-3), Some(-7.3e-4), Some(4.9e-2), None];
    let ev_3 = evaluate_areal(
        2,
        2,
        1e-6,
        1e-6,
        &three_pts,
        &ArealOptions { detrend: ArealDetrend::MeanPlane, max_void_fraction: 0.5 },
    )
    .unwrap();
    assert_eq!(ev_3.sa_m.to_bits(), 0);
    assert_eq!(ev_3.sq_m.to_bits(), 0);
    assert_eq!(ev_3.sp_m.to_bits(), 0);
    assert_eq!(ev_3.sv_m.to_bits(), 0);
    assert_eq!(ev_3.sz_m.to_bits(), 0);
    assert_eq!(ev_3.ssk, None);
    assert_eq!(ev_3.sku, None);

    // 4) Constant non-zero flat surface (M == 16) under MeanPlane -> exact +0.0, None.
    let flat = vec![Some(7.123456789012345e-3); 16];
    let ev_flat =
        evaluate_areal(4, 4, 1e-6, 1e-6, &flat, &ArealOptions::strict_no_voids(ArealDetrend::MeanPlane)).unwrap();
    assert_eq!(ev_flat.sa_m.to_bits(), 0);
    assert_eq!(ev_flat.sq_m.to_bits(), 0);
    assert_eq!(ev_flat.sz_m.to_bits(), 0);
    assert_eq!(ev_flat.ssk, None);
    assert_eq!(ev_flat.sku, None);
}

#[test]
fn invariant_e_per_sign_accumulators_clamping_asymmetry_and_empty_sections() {
    // 1) All-positive and all-negative sections under Detrend::None: clamped rp_k >= 0, rv_k >= 0.
    // Section 0: [1e-3, 2e-3]      -> rp_0 = 2e-3, rv_0 = 0
    // Section 1: [-1e-18, -2e-18]  -> rp_1 = 0,    rv_1 = 2e-18
    // Separate acc_rp & acc_rv guarantee rv_m = 1e-18 with ZERO cancellation against rp_0 = 2e-3!
    let trace = [Some(1e-3), Some(2e-3), Some(-1e-18), Some(-2e-18)];
    let opts = ProfileOptions { detrend: ProfileDetrend::None, n_sampling_lengths: 2, max_void_fraction: 0.0 };
    let ev = evaluate_profile(1e-6, &trace, &opts).unwrap();
    assert_eq!(ev.rp_m, 1e-3);
    assert_eq!(ev.rv_m, 1e-18);
    assert_eq!(ev.rz_m.to_bits(), (ev.rp_m + ev.rv_m).to_bits());
    assert_eq!(ev.rz_max_m, 2e-3);

    // Bit-exact negation symmetry on multi-section profile.
    let neg_trace: Vec<Option<f64>> = trace.iter().map(|c| c.map(|z| -z)).collect();
    let ev_neg = evaluate_profile(1e-6, &neg_trace, &opts).unwrap();
    assert_eq!(ev_neg.ra_m.to_bits(), ev.ra_m.to_bits());
    assert_eq!(ev_neg.rq_m.to_bits(), ev.rq_m.to_bits());
    assert_eq!(ev_neg.rp_m.to_bits(), ev.rv_m.to_bits());
    assert_eq!(ev_neg.rv_m.to_bits(), ev.rp_m.to_bits());
    assert_eq!(ev_neg.rt_m.to_bits(), ev.rt_m.to_bits());
    assert_eq!(ev_neg.rz_m.to_bits(), ev.rz_m.to_bits());
    assert_eq!(ev_neg.rz_max_m.to_bits(), ev.rz_max_m.to_bits());
    assert_eq!(ev_neg.rsk.unwrap().to_bits(), (-ev.rsk.unwrap()).to_bits());
    assert_eq!(ev_neg.rku.unwrap().to_bits(), ev.rku.unwrap().to_bits());

    // 2) All-positive areal grid under Detrend::None -> Sv == +0.0 (clamped), Sp == max z, Sz == Sp.
    let pos_grid = [Some(2e-6), Some(5e-6), Some(3e-6), Some(4e-6)];
    let ev_pos = evaluate_areal(2, 2, 1e-6, 1e-6, &pos_grid, &ArealOptions::with_detrend(ArealDetrend::None)).unwrap();
    assert_eq!(ev_pos.sp_m, 5e-6);
    assert_eq!(ev_pos.sv_m.to_bits(), 0);
    assert_eq!(ev_pos.sz_m, 5e-6);

    // 3) Empty sampling section MUST fail closed on BOTH non-flat AND flat profiles!
    let opts_void = ProfileOptions { detrend: ProfileDetrend::MeanLine, n_sampling_lengths: 3, max_void_fraction: 0.5 };
    let empty_sec_nonflat = [Some(1.0), Some(2.0), None, None, Some(3.0), Some(4.0)];
    assert_eq!(
        evaluate_profile(1e-6, &empty_sec_nonflat, &opts_void).unwrap_err(),
        SurfError::EmptySamplingSection { section: 1, n_sampling_lengths: 3 }
    );
    let empty_sec_flat = [Some(1.0), Some(1.0), None, None, Some(1.0), Some(1.0)];
    assert_eq!(
        evaluate_profile(1e-6, &empty_sec_flat, &opts_void).unwrap_err(),
        SurfError::EmptySamplingSection { section: 1, n_sampling_lengths: 3 }
    );
}

#[test]
fn hostile_inputs_void_caps_and_fidsurf01_digest_invariants() {
    assert_eq!(DIGEST_TAG, b"FIDSURF01");
    assert_eq!(DIGEST_TAG.len(), 9);

    // 100% void -> NoValidSamples (REQ-SURF.AREAL-002).
    assert_eq!(
        evaluate_areal(2, 2, 1e-6, 1e-6, &[None, None, None, None], &ArealOptions::default()).unwrap_err(),
        SurfError::NoValidSamples
    );
    assert_eq!(
        evaluate_profile(1e-6, &[None, None, None], &ProfileOptions::default()).unwrap_err(),
        SurfError::NoValidSamples
    );

    // Void fraction cap -> VoidFractionExceeded.
    let grid_25pct_void = [Some(1.0), Some(2.0), Some(3.0), None];
    let err = evaluate_areal(2, 2, 1e-6, 1e-6, &grid_25pct_void, &ArealOptions::default()).unwrap_err();
    assert_eq!(err.code(), "surf.void_fraction_exceeded");

    // NaN and Inf rejection with exact index.
    assert_eq!(
        evaluate_areal(2, 2, 1e-6, 1e-6, &[Some(0.0), Some(f64::NAN), Some(1.0), Some(2.0)], &ArealOptions::default())
            .unwrap_err(),
        SurfError::NonFiniteHeight { index: 1 }
    );
    assert_eq!(
        evaluate_profile(1e-6, &[Some(0.0), Some(1.0), Some(f64::NEG_INFINITY)], &ProfileOptions::default())
            .unwrap_err(),
        SurfError::NonFiniteHeight { index: 2 }
    );

    // Invalid dimensions, spacing, sampling lengths, and options.
    assert_eq!(
        evaluate_areal(0, 2, 1e-6, 1e-6, &[], &ArealOptions::default()).unwrap_err(),
        SurfError::InvalidDimensions { nx: 0, ny: 2 }
    );
    assert_eq!(
        evaluate_areal(2, 2, 1e-6, 1e-6, &[Some(0.0); 3], &ArealOptions::default()).unwrap_err(),
        SurfError::LengthMismatch { expected: 4, found: 3 }
    );
    assert_eq!(
        evaluate_areal(2, 2, 0.0, 1e-6, &[Some(0.0); 4], &ArealOptions::default()).unwrap_err(),
        SurfError::InvalidSpacing { field: "dx_m" }
    );
    assert_eq!(evaluate_profile(1e-6, &[], &ProfileOptions::default()).unwrap_err(), SurfError::EmptyProfile);
    assert_eq!(
        evaluate_profile(
            1e-6,
            &[Some(0.0); 4],
            &ProfileOptions { detrend: ProfileDetrend::None, n_sampling_lengths: 0, max_void_fraction: 0.1 }
        )
        .unwrap_err(),
        SurfError::InvalidSamplingLengths { n_sampling_lengths: 0, sample_count: 4 }
    );
    assert_eq!(
        evaluate_profile(
            1e-6,
            &[Some(0.0); 4],
            &ProfileOptions { detrend: ProfileDetrend::None, n_sampling_lengths: 5, max_void_fraction: 0.1 }
        )
        .unwrap_err(),
        SurfError::InvalidSamplingLengths { n_sampling_lengths: 5, sample_count: 4 }
    );

    // -0.0 canonical digest invariance AND areal vs profile sub-tag separation.
    let g_pos = [Some(0.0), Some(1e-6), Some(-1e-6), Some(0.0)];
    let g_neg = [Some(-0.0), Some(1e-6), Some(-1e-6), Some(-0.0)];
    let a1 = evaluate_areal(4, 1, 1e-6, 1e-6, &g_pos, &ArealOptions::with_detrend(ArealDetrend::MeanHeight)).unwrap();
    let a2 = evaluate_areal(4, 1, 1e-6, 1e-6, &g_neg, &ArealOptions::with_detrend(ArealDetrend::MeanHeight)).unwrap();
    assert_eq!(a1.canonical_digest, a2.canonical_digest);

    let p1 = evaluate_profile(1e-6, &g_pos, &ProfileOptions::with_detrend(ProfileDetrend::MeanLine)).unwrap();
    let p2 = evaluate_profile(1e-6, &g_neg, &ProfileOptions::with_detrend(ProfileDetrend::MeanLine)).unwrap();
    assert_eq!(p1.canonical_digest, p2.canonical_digest);
    // Sub-tag 0x01 vs 0x02 prevents cross-domain collision even on identical heights.
    assert_ne!(a1.canonical_digest, p1.canonical_digest);

    // Changing any option changes FIDSURF01 digest.
    let p_none = evaluate_profile(1e-6, &g_pos, &ProfileOptions::with_detrend(ProfileDetrend::None)).unwrap();
    assert_ne!(p1.canonical_digest, p_none.canonical_digest);
    let p_sec2 = evaluate_profile(
        1e-6,
        &g_pos,
        &ProfileOptions { detrend: ProfileDetrend::MeanLine, n_sampling_lengths: 2, max_void_fraction: 0.1 },
    )
    .unwrap();
    assert_ne!(p1.canonical_digest, p_sec2.canonical_digest);
}

fn norm_zero_test(x: f64) -> f64 {
    if x == 0.0 {
        0.0
    } else {
        x
    }
}

fn assert_areal_negation_symmetry(
    nx: usize,
    ny: usize,
    dx_m: f64,
    dy_m: f64,
    heights: &[Option<f64>],
    opts: &ArealOptions,
    base: &fid_surf::ArealEvaluation,
) {
    let neg: Vec<Option<f64>> = heights.iter().map(|c| c.map(|z| -z)).collect();
    let ev_neg = evaluate_areal(nx, ny, dx_m, dy_m, &neg, opts).unwrap();
    assert_eq!(ev_neg.sa_m.to_bits(), base.sa_m.to_bits());
    assert_eq!(ev_neg.sq_m.to_bits(), base.sq_m.to_bits());
    assert_eq!(ev_neg.sp_m.to_bits(), base.sv_m.to_bits());
    assert_eq!(ev_neg.sv_m.to_bits(), base.sp_m.to_bits());
    assert_eq!(ev_neg.sz_m.to_bits(), base.sz_m.to_bits());
    assert_eq!(ev_neg.ssk.map(f64::to_bits), base.ssk.map(|v| norm_zero_test(-v).to_bits()));
    assert_eq!(ev_neg.sku.map(f64::to_bits), base.sku.map(f64::to_bits));
}

fn assert_profile_negation_symmetry(
    dx_m: f64,
    heights: &[Option<f64>],
    opts: &ProfileOptions,
    base: &fid_surf::ProfileEvaluation,
) {
    let neg: Vec<Option<f64>> = heights.iter().map(|c| c.map(|z| -z)).collect();
    let ev_neg = evaluate_profile(dx_m, &neg, opts).unwrap();
    assert_eq!(ev_neg.ra_m.to_bits(), base.ra_m.to_bits());
    assert_eq!(ev_neg.rq_m.to_bits(), base.rq_m.to_bits());
    assert_eq!(ev_neg.rp_m.to_bits(), base.rv_m.to_bits());
    assert_eq!(ev_neg.rv_m.to_bits(), base.rp_m.to_bits());
    assert_eq!(ev_neg.rt_m.to_bits(), base.rt_m.to_bits());
    assert_eq!(ev_neg.rz_m.to_bits(), base.rz_m.to_bits());
    assert_eq!(ev_neg.rz_max_m.to_bits(), base.rz_max_m.to_bits());
    assert_eq!(ev_neg.rsk.map(f64::to_bits), base.rsk.map(|v| norm_zero_test(-v).to_bits()));
    assert_eq!(ev_neg.rku.map(f64::to_bits), base.rku.map(f64::to_bits));
}

#[test]
fn dd_regression_attack_1a_masked_steep_plane_and_negation_symmetry() {
    let nx = 17usize;
    let ny = 13usize;
    let dx = 1e-6;
    let dy = 1e-6;
    let voids = [(0, 0), (16, 0), (0, 12), (8, 6), (8, 7), (9, 6), (3, 11), (13, 2), (5, 4), (11, 9)];
    let opts = ArealOptions { detrend: ArealDetrend::MeanPlane, max_void_fraction: 0.10 };

    // 1) Pure-rational Attack 1A (platform-independent exact rational oracle).
    let mut rational = Vec::with_capacity(nx * ny);
    let mut trig = Vec::with_capacity(nx * ny);
    for iy in 0..ny {
        for ix in 0..nx {
            if voids.contains(&(ix, iy)) {
                rational.push(None);
                trig.push(None);
                continue;
            }
            let plane = 1e4 * ((ix as f64) * dx) - 7e3 * ((iy as f64) * dy) + 1e6;
            let r_rat = 1e-9 * (((ix * 7 + iy * 13 + ix * iy) % 19) as f64 - 8.5) * 0.125;
            rational.push(Some(plane + r_rat));

            let r_trig = 1e-9
                * (1.3 * sin(0.7 * (ix as f64) + 1.1 * (iy as f64)).unwrap()
                    + 0.6 * cos(1.9 * (ix as f64) - 0.5 * (iy as f64)).unwrap()
                    + 0.4 * (((ix * iy) % 5) as f64 - 1.7));
            trig.push(Some(plane + r_trig));
        }
    }

    let ev_rat = evaluate_areal(nx, ny, dx, dy, &rational, &opts).unwrap();
    assert_height_close(ev_rat.sa_m, 6.054_357_291_378_148e-10, "1A rational Sa");
    assert_height_close(ev_rat.sq_m, 6.815_447_820_450_476e-10, "1A rational Sq");
    assert_height_close(ev_rat.sp_m, 1.307_533_075_038_240_6e-9, "1A rational Sp");
    assert_height_close(ev_rat.sv_m, 1.155_718_685_032_901_4e-9, "1A rational Sv");
    assert_height_close(ev_rat.sz_m, 2.463_251_760_071_142e-9, "1A rational Sz");
    assert_dimless_close(ev_rat.ssk, 1.588_339_471_514_790_5e-1, "1A rational Ssk");
    assert_dimless_close(ev_rat.sku, 1.757_254_818_590_865_4, "1A rational Sku");
    assert_areal_negation_symmetry(nx, ny, dx, dy, &rational, &opts, &ev_rat);

    // 2) Challenger-1 trig Attack 1A oracle.
    let ev_trig = evaluate_areal(nx, ny, dx, dy, &trig, &opts).unwrap();
    assert_height_close(ev_trig.sa_m, 9.333_093_772_267_12e-10, "1A trig Sa");
    assert_height_close(ev_trig.sq_m, 1.138_766_207_741_942_2e-9, "1A trig Sq");
    assert_dimless_close(ev_trig.ssk, -0.11074185513345358, "1A trig Ssk");
    assert_dimless_close(ev_trig.sku, 2.384_490_979_824_047, "1A trig Sku");
    assert_areal_negation_symmetry(nx, ny, dx, dy, &trig, &opts, &ev_trig);
}

#[test]
fn dd_regression_bug2_edge4_zero_crossing_plane_and_mean_detrend() {
    let nx = 17usize;
    let ny = 13usize;
    let dx = 1e-6;
    let dy = 1e-6;
    let opts = ArealOptions::strict_no_voids(ArealDetrend::MeanPlane);

    // Zero-crossing tilted plane [-1.6, +1.6] + 1 nm rational roughness (exposes BUG-2 1-LSB shift loss).
    let mut grid = Vec::with_capacity(nx * ny);
    for iy in 0..ny {
        for ix in 0..nx {
            let plane = -1.0 + (2.0 / 16.0) * (ix as f64) - 0.1 * ((iy as f64) - 6.0);
            let r = 1e-9 * (((ix * 7 + iy * 13 + ix * iy) % 19) as f64 - 8.5) * 0.125;
            grid.push(Some(plane + r));
        }
    }
    let ev = evaluate_areal(nx, ny, dx, dy, &grid, &opts).unwrap();
    assert_height_close(ev.sa_m, 5.853_531_419_311_9e-10, "Edge4 Sa");
    assert_height_close(ev.sq_m, 6.737_233_742_882_205e-10, "Edge4 Sq");
    assert_height_close(ev.sp_m, 1.261_675_863_478_674_2e-9, "Edge4 Sp");
    assert_height_close(ev.sv_m, 1.236_223_457_922_028_6e-9, "Edge4 Sv");
    assert_height_close(ev.sz_m, 2.497_899_321_400_702_7e-9, "Edge4 Sz");
    assert_dimless_close(ev.ssk, 1.291_659_533_720_038_7e-1, "Edge4 Ssk");
    assert_dimless_close(ev.sku, 1.858_153_456_953_291_1, "Edge4 Sku");
    assert_areal_negation_symmetry(nx, ny, dx, dy, &grid, &opts, &ev);

    // Zero-crossing MeanHeight and MeanLine (opposite-sign entries where plain zs - anchor loses 1 LSB).
    let mean_opts = ArealOptions::strict_no_voids(ArealDetrend::MeanHeight);
    let ev_mh = evaluate_areal(nx, ny, dx, dy, &grid, &mean_opts).unwrap();
    assert_areal_negation_symmetry(nx, ny, dx, dy, &grid, &mean_opts, &ev_mh);

    let line_opts = ProfileOptions::strict_no_voids(ProfileDetrend::MeanLine, 1);
    let ev_ml = evaluate_profile(dx, &grid, &line_opts).unwrap();
    assert_profile_negation_symmetry(dx, &grid, &line_opts, &ev_ml);
}

#[test]
fn dd_regression_attack_1c_non_divisible_steep_profile_and_512m_span() {
    let n = 1024usize;
    let opts = ProfileOptions::iso_five_sections();

    // 1) Pure-rational Attack 1C (dx = 1e-6, slope 5e3, DC 1e5).
    let mut rat_1e6 = Vec::with_capacity(n);
    // 2) Pure-rational Attack 1C with 512 m span (dx = 1e-4, slope 5e3).
    let mut rat_512m = Vec::with_capacity(n);
    // 3) Challenger-1 trig Attack 1C (dx = 1e-6, slope 5e3, DC 1e5).
    let mut trig_1e6 = Vec::with_capacity(n);

    for k in 0..n {
        if k % 23 == 7 {
            rat_1e6.push(None);
            rat_512m.push(None);
            trig_1e6.push(None);
            continue;
        }
        let r_rat = 1e-9 * (((k * 11 + (k % 7) * 5) % 23) as f64 - 10.5) * 0.125;
        rat_1e6.push(Some(5e3 * ((k as f64) * 1e-6) + 1e5 + r_rat));
        rat_512m.push(Some(5e3 * ((k as f64) * 1e-4) + r_rat));

        let r_trig = 1e-9
            * (1.7 * sin(0.13 * (k as f64) + 0.4).unwrap()
                + 0.8 * cos(0.37 * (k as f64)).unwrap()
                + 0.3 * (((k % 7) as f64) - 2.1));
        trig_1e6.push(Some(5e3 * ((k as f64) * 1e-6) + 1e5 + r_trig));
    }

    let ev1 = evaluate_profile(1e-6, &rat_1e6, &opts).unwrap();
    assert_height_close(ev1.ra_m, 7.201_567_888_254_741e-10, "1C rational Ra");
    assert_height_close(ev1.rq_m, 8.320_337_068_718_292e-10, "1C rational Rq");
    assert_height_close(ev1.rp_m, 1.378_958_726_745_446_4e-9, "1C rational Rp");
    assert_height_close(ev1.rv_m, 1.382_549_975_204_987_7e-9, "1C rational Rv");
    assert_height_close(ev1.rt_m, 2.770_025_251_278_56e-9, "1C rational Rt");
    assert_height_close(ev1.rz_m, 2.761_508_701_950_434_3e-9, "1C rational Rz");
    assert_height_close(ev1.rz_max_m, 2.763_969_090_048_564e-9, "1C rational Rzx");
    assert_dimless_close(ev1.rsk, 1.085_560_667_796_660_8e-3, "1C rational Rsk");
    assert_dimless_close(ev1.rku, 1.775_503_440_937_506_1, "1C rational Rku");
    assert_profile_negation_symmetry(1e-6, &rat_1e6, &opts, &ev1);

    let ev2 = evaluate_profile(1e-4, &rat_512m, &opts).unwrap();
    assert_height_close(ev2.ra_m, 7.203_314_619_949_883e-10, "1C 512m Ra");
    assert_height_close(ev2.rq_m, 8.319_863_100_636_178e-10, "1C 512m Rq");
    assert_height_close(ev2.rp_m, 1.370_451_673_157_746_2e-9, "1C 512m Rp");
    assert_height_close(ev2.rv_m, 1.380_799_173_318_353_2e-9, "1C 512m Rv");
    assert_height_close(ev2.rt_m, 2.758_327_944_253_972_6e-9, "1C 512m Rt");
    assert_height_close(ev2.rz_m, 2.751_250_846_476_099e-9, "1C 512m Rz");
    assert_height_close(ev2.rz_max_m, 2.751_660_258_536_144_6e-9, "1C 512m Rzx");
    assert_dimless_close(ev2.rsk, -2.264_436_535_686_440_6e-4, "1C 512m Rsk");
    assert_dimless_close(ev2.rku, 1.772_785_056_746_787_5, "1C 512m Rku");
    assert_profile_negation_symmetry(1e-4, &rat_512m, &opts, &ev2);

    let ev3 = evaluate_profile(1e-6, &trig_1e6, &opts).unwrap();
    assert_height_close(ev3.ra_m, 1.225_545_085_371_980_3e-9, "1C trig Ra");
    assert_height_close(ev3.rq_m, 1.457_995_695_751_311_5e-9, "1C trig Rq");
    assert_dimless_close(ev3.rsk, -0.010794547798631716, "1C trig Rsk");
    assert_dimless_close(ev3.rku, 2.217_143_902_936_604, "1C trig Rku");
    assert_profile_negation_symmetry(1e-6, &trig_1e6, &opts, &ev3);
}

#[test]
fn dd_regression_attack_2c_narrow_band_and_2e_diag_plus_one() {
    let opts = ArealOptions { detrend: ArealDetrend::MeanPlane, max_void_fraction: 1.0 };

    // 1) Pure-rational Attack 2C: 128x128 narrow band |ix - iy| <= 1.
    let n2c = 128usize;
    let mut band = vec![None; n2c * n2c];
    for iy in 0..n2c {
        for ix in 0..n2c {
            if ix.abs_diff(iy) <= 1 {
                let r = 1e-9 * (((ix * 7 + iy * 13 + ix * iy) % 19) as f64 - 8.5) * 0.125;
                let z = 1e4 * ((ix as f64) * 1e-6) - 7e3 * ((iy as f64) * 1e-6) + 100.0 + r;
                band[iy * n2c + ix] = Some(z);
            }
        }
    }
    let ev_2c = evaluate_areal(n2c, n2c, 1e-6, 1e-6, &band, &opts).unwrap();
    assert_height_close(ev_2c.sa_m, 6.289_223_747_590_287e-10, "2C Sa");
    assert_height_close(ev_2c.sq_m, 7.179_092_173_196_146e-10, "2C Sq");
    assert_height_close(ev_2c.sp_m, 1.100_565_369_391_963_2e-9, "2C Sp");
    assert_height_close(ev_2c.sv_m, 1.183_168_448_880_784_4e-9, "2C Sv");
    assert_height_close(ev_2c.sz_m, 2.283_733_818_272_747_6e-9, "2C Sz");
    assert_dimless_close(ev_2c.ssk, -1.314_370_251_615_425_7e-1, "2C Ssk");
    assert_dimless_close(ev_2c.sku, 1.717_031_818_148_632_4, "2C Sku");
    assert_areal_negation_symmetry(n2c, n2c, 1e-6, 1e-6, &band, &opts, &ev_2c);

    // 2) Pure-rational Attack 2E: diag+1 on 512x512 (near-collinear mask).
    let n2e = 512usize;
    let mut diag_p1 = vec![None; n2e * n2e];
    for i in 0..n2e {
        let r = 1e-9 * (((i * 7 + i * 3 + i * 5) % 19) as f64 - 8.5) * 0.125;
        let z = 1e4 * ((i as f64) * 1e-6) - 7e3 * ((i as f64) * 1e-6) + 10.0 + r;
        diag_p1[i * n2e + i] = Some(z);
    }
    let (off_k, off_ix, off_iy) = (n2e, 256usize, 257usize);
    let r_off = 1e-9 * (((off_k * 7 + off_ix * 3 + off_iy * 5) % 19) as f64 - 8.5) * 0.125;
    let z_off = 1e4 * ((off_ix as f64) * 1e-6) - 7e3 * ((off_iy as f64) * 1e-6) + 10.0 + r_off;
    diag_p1[off_iy * n2e + off_ix] = Some(z_off);

    let ev_2e = evaluate_areal(n2e, n2e, 1e-6, 1e-6, &diag_p1, &opts).unwrap();
    assert_height_close(ev_2e.sa_m, 5.909_628_590_453_963e-10, "2E Sa");
    assert_height_close(ev_2e.sq_m, 6.840_946_236_748_881e-10, "2E Sq");
    assert_height_close(ev_2e.sp_m, 1.125_934_029_321_517e-9, "2E Sp");
    assert_height_close(ev_2e.sv_m, 1.128_271_814_095_439_7e-9, "2E Sv");
    assert_height_close(ev_2e.sz_m, 2.254_205_843_416_956_4e-9, "2E Sz");
    assert_dimless_close(ev_2e.ssk, -3.830_749_384_211_800_4e-3, "2E Ssk");
    assert_dimless_close(ev_2e.sku, 1.797_823_542_378_398_6, "2E Sku");
    assert_areal_negation_symmetry(n2e, n2e, 1e-6, 1e-6, &diag_p1, &opts, &ev_2e);
}
