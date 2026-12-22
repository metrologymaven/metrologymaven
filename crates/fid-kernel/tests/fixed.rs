//! KRN.MAN.ASM: settings that a call cannot change.
//!
//! A registered fit can have settings that `fit-params@1` does not carry. The algorithm's version
//! fixes them, so this test fails when one changes. Then the version of the algorithms that use it
//! has to go up, or old calls would mean something else. Before the first released manifest the
//! pin itself may change.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_fit::{
    init, ls_cone, ls_cyl, ls_ell, ls_parab, ls_rect, ls_slot, ls_torus, mcc_cvx, mcc_cyl, mz_circ, mz_cone, mz_cyl,
    mz_ell, mz_flat, mz_line3, mz_plan, mz_sph,
};
use fid_fit::{mic_cirsph, mic_cyl, tan_cyl, tan_plane, tan_rock};
use fid_solv::cert::CertKind;
use fid_solv::nlls::NllsConfig;
use fid_solv::seq::SeqConfig;

/// One row for each module: the names and values of its constants.
macro_rules! constants {
    ($($module:ident: $($name:ident)+;)+) => {
        [$(concat!(stringify!($module), ":").to_owned() + &[$(format!(" {}={:?}", stringify!($name), $module::$name)),+].concat()),+]
    };
}

#[test]
fn settings_outside_the_call() {
    // `Debug` writes every field, and every float so that it reads back to the same bits.
    let mut got = vec![
        format!("{:?}", ls_cone::ConeOptions::default()),
        format!("{:?}", ls_ell::EllipseOptions::default()),
        format!("{:?}", ls_slot::SlotOptions::default()),
        format!("{:?}", ls_rect::RectangleLs::default()),
        format!("{:?}", ls_torus::TorusOptions::default()),
        format!("{:?}", ls_parab::ParabOptions::default()),
        format!("{:?}", mz_circ::MzCircle2Params::default()),
        format!("{:?}", mz_line3::MzLine3Params::default()),
        format!("{:?}", mz_cone::MzConeOptions::default()),
        format!("{:?}", mz_ell::MzEllipseOptions::default()),
        // The zone fits and the circumscribed cylinder.
        format!("{:?}", SeqConfig::new(CertKind::Zone)),
        // Inside the zone fits of circles and cylinders, whatever the call has for `nlls`.
        format!("{:?}", NllsConfig::default()),
    ];
    let envelope = SeqConfig { kind: CertKind::Zone, ..SeqConfig::new(CertKind::Envelope) };
    assert_eq!(envelope, SeqConfig::new(CertKind::Zone));
    got.extend(constants! {
        init: DEFAULT_COUNT;
        ls_cone: REPARAM_ROUNDS;
        ls_cyl: REPARAM_ROUNDS SUSPECT_RATIO CERT_MARGIN SEARCH_POINTS SEARCH_FAR SEARCH_MARGIN SEARCH_EXACT;
        ls_ell: FOOT_MAX_ITER FOOT_TOL_M;
        ls_torus: START_POINTS REPARAM_ROUNDS RIVAL;
        ls_parab: START_POINTS SCAN_POINTS DIRECTIONS BASINS REPARAM_ROUNDS FOOT_STEPS RIVAL STREAM;
        mcc_cyl: DEFAULT_COUNT STREAM AGREE_TOL DISC_RATIO INSIDE_TOL CERT_MARGIN SUSPECT_ZONE_RATIO CROSS_TOL FORM_TOL NEAR_AXIS;
        mcc_cvx: CONE_MAX OUTSIDE_REL MAX_EXCHANGES GAP_TOL INSIDE_TOL;
        mic_cirsph: DEFAULT_STARTS STREAM AGREE_TOL INSIDE_TOL CROSS_TOL WORKING_ALL WORKING_STRIDED WORKING_SEED WORKING_CAP WORKING_MARGIN MAX_ROUNDS FORM_TOL MAX_RESCUES;
        mic_cyl: STREAM AGREE_TOL MIN_ASPECT WORKING_ALL WORKING_ADD WORKING_CAP FORM_TOL MAX_ROUNDS;
        tan_cyl: DEFAULT_STARTS STREAM REACH REL_TOL COARSE_TOL PROVEN MAX_RESCUES TOUCH MAX_STEPS BOX_MIN GAIN;
        tan_plane: DEFAULT_STARTS RING_STARTS STREAM AGREE_TOL;
        tan_rock: MAX_CANDIDATES;
        mz_circ: STREAM AGREE_TOL SIDE_TOL VORONOI_AGREE_TOL;
        mz_cyl: MIN_ASPECT FORM_FLOOR GLOBAL_REL_TOL GLOBAL_ABS_TOL MAX_GAP SIDE_TOL;
        mz_cone: FORM_FLOOR;
        mz_ell: FORM_FLOOR;
        mz_plan: FORM_FLOOR STARTS MAX_GAP;
        mz_flat: SIDE_TOL GLOBAL_TOL PLANE_DIRECT_MAX LINE_DIRECT_MAX;
        mz_line3: GAP ROUNDING FINE_GAP FINE_WORK MAX_RESTARTS;
        mz_sph: DEFAULT_STARTS STREAM AGREE_TOL SIDE_TOL EXACT_REL WORKING_ALL WORKING_ADD WORKING_CAP GAP GAP_FLOOR MAX_RESCUES;
    });
    let want = [
        "ConeOptions { fixed_half_angle: None, near_zero: 0.0017453292519943296, near_ninety: 0.0017453292519943296, apex_report_limit_m: 1.0, cond_limit: 300.0, max_axis_u_rad: 0.001 }",
        "EllipseOptions { ratio_tol: 0.001 }",
        "SlotOptions { width: None, min_length_ratio: 0.05 }",
        "RectangleLs { corner: Sharp }",
        "TorusOptions { major_r: None, minor_r: None, max_axis_u_rad: 0.001 }",
        "ParabOptions { focal: None, axis: None, focal_cond_limit: 0.05, max_axis_u_rad: 0.005 }",
        "MzCircle2Params { starts: 4, seq: None }",
        "MzLine3Params { aspect_min: 2.0 }",
        "MzConeOptions { fixed_half_angle: None, starts: 7 }",
        "MzEllipseOptions { ratio_tol: 0.001, starts: 7 }",
        "SeqConfig { max_iter: 100, stable_iters: 3, step_tol_rel: 1e-12, decrease_tol_rel: 1e-9, boundary_tol_rel: 1e-6, radius_0: 1.0, radius_min: 9.094947017729282e-13, radius_max: 1024.0, thresholds: Thresholds { slack_rel: 1e-6, mult_rel: 1e-6 }, kind: Zone, cert: CertConfig { thresholds: Thresholds { slack_rel: 1e-6, mult_rel: 1e-6 }, recomp: RecompConfig { rel_tol: 8.881784197001252e-16, cond_max: 1000000000000.0, gn_steps: 8 }, kkt: KktTolerances { tol_p: 1e-9, tol_d: 1e-9, tol_s: 1e-9, tol_c: 1e-9, rank_tol: 8.881784197001252e-16 } } }",
        "NllsConfig { method: LevenbergMarquardt, max_iter: 200, tol_grad: 1e-10, tol_step: 1e-12, tol_cost: 1e-14, cond_limit: 1000000000000.0, rank_tol: 1e-12, lm_tau: 0.001 }",
        "init: DEFAULT_COUNT=8",
        "ls_cone: REPARAM_ROUNDS=8",
        "ls_cyl: REPARAM_ROUNDS=8 SUSPECT_RATIO=0.3 CERT_MARGIN=1e-9 SEARCH_POINTS=64 SEARCH_FAR=16 SEARCH_MARGIN=1e-9 SEARCH_EXACT=1e-14",
        "ls_ell: FOOT_MAX_ITER=50 FOOT_TOL_M=1e-12",
        "ls_torus: START_POINTS=256 REPARAM_ROUNDS=8 RIVAL=2.0",
        "ls_parab: START_POINTS=4096 SCAN_POINTS=256 DIRECTIONS=300 BASINS=6 REPARAM_ROUNDS=8 FOOT_STEPS=50 RIVAL=2.0 STREAM=20",
        "mcc_cyl: DEFAULT_COUNT=8 STREAM=4 AGREE_TOL=1e-9 DISC_RATIO=0.01 INSIDE_TOL=1e-12 CERT_MARGIN=1e-9 SUSPECT_ZONE_RATIO=3.0 CROSS_TOL=1e-9 FORM_TOL=0.01 NEAR_AXIS=0.1",
        "mcc_cvx: CONE_MAX=256 OUTSIDE_REL=3.552713678800501e-15 MAX_EXCHANGES=10000 GAP_TOL=1e-12 INSIDE_TOL=1e-12",
        "mic_cirsph: DEFAULT_STARTS=8 STREAM=5 AGREE_TOL=1e-9 INSIDE_TOL=1e-12 CROSS_TOL=1e-9 WORKING_ALL=2048 WORKING_STRIDED=1024 WORKING_SEED=64 WORKING_CAP=16384 WORKING_MARGIN=9.5367431640625e-7 MAX_ROUNDS=16 FORM_TOL=0.01 MAX_RESCUES=4",
        "mic_cyl: STREAM=7 AGREE_TOL=1e-9 MIN_ASPECT=0.05 WORKING_ALL=512 WORKING_ADD=64 WORKING_CAP=16384 FORM_TOL=0.01 MAX_ROUNDS=64",
        "tan_cyl: DEFAULT_STARTS=8 STREAM=7 REACH=0.5 REL_TOL=1e-6 COARSE_TOL=0.0001 PROVEN=0.0002 MAX_RESCUES=8 TOUCH=1e-7 MAX_STEPS=120 BOX_MIN=1e-10 GAIN=1e-13",
        "tan_plane: DEFAULT_STARTS=8 RING_STARTS=4 STREAM=0 AGREE_TOL=1e-9",
        "tan_rock: MAX_CANDIDATES=65536",
        "mz_circ: STREAM=5 AGREE_TOL=1e-9 SIDE_TOL=1e-11 VORONOI_AGREE_TOL=1e-9",
        "mz_cyl: MIN_ASPECT=0.01 FORM_FLOOR=1e-12 GLOBAL_REL_TOL=0.0001 GLOBAL_ABS_TOL=1e-12 MAX_GAP=0.01 SIDE_TOL=1e-11",
        "mz_cone: FORM_FLOOR=1e-12",
        "mz_ell: FORM_FLOOR=1e-12",
        "mz_plan: FORM_FLOOR=1e-12 STARTS=7 MAX_GAP=0.01",
        "mz_flat: SIDE_TOL=1e-11 GLOBAL_TOL=1e-11 PLANE_DIRECT_MAX=2048 LINE_DIRECT_MAX=2048",
        "mz_line3: GAP=0.01 ROUNDING=1e-15 FINE_GAP=1e-6 FINE_WORK=(4096, 64) MAX_RESTARTS=20",
        "mz_sph: DEFAULT_STARTS=4 STREAM=6 AGREE_TOL=1e-9 SIDE_TOL=1e-11 EXACT_REL=5.684341886080802e-14 WORKING_ALL=1024 WORKING_ADD=64 WORKING_CAP=8192 GAP=1e-6 GAP_FLOOR=5.684341886080802e-14 MAX_RESCUES=8",
    ];
    for (got, want) in got.iter().zip(want) {
        assert_eq!(got, want);
    }
    assert_eq!(got.len(), want.len());
}
