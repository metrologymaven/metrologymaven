//! Acceptance criteria of spec node KRN.LSQ.AXIS.CYL that do not need the RDL (AC-3, AC-4)
//! and the requirements they exercise (REQ-001, -002, -004 partly, -005), plus the wrong-axis
//! check of `ls_cyl` rule 8.
//!
//! Expected values come from `fixtures/fit/make_axis_cyl_fixtures.py`: the least-squares
//! cylinder of each rounded point set computed by Gauss-Newton in 60-digit Decimal (no libm,
//! independent of this crate), and hand-labelled flags. `OUTPUT_PIN` is a regression pin of this
//! crate's own output (not an oracle); CI checks it on x86-64 Linux and Windows, ARM64 macOS and
//! wasm32.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

use fid_fit::contract::{Constraint, Fit, FitError, FitParams, FittedFeature, Method, PointsView};
use fid_fit::init::{AxialStart, AxisFrame, AGREEMENT_TOL};
use fid_fit::ls_cyl::{
    cylinder_command_row, fit_any_cylinder, fit_cylinder, fit_cylinder_from, CylinderFit, CylinderLs,
};
use fid_kci::{check, parse_card, InputArity};
use fid_solv::mstart::{StartSpec, StartSummary};
use fid_testkit::Sha256Hasher;
use fid_types::{Determinism, SideEffect};
use std::f64::consts::{FRAC_PI_2, FRAC_PI_6, PI, TAU};
use std::sync::OnceLock;

const FIXTURE: &str = include_str!("../../../fixtures/fit/axis-cyl-v1/cases.txt");
const CARD: &str = include_str!("../cards/fit.cylinder.ls@1.0.0.toml");
const SEED: u64 = 20_261_121;

/// Tolerances against the Decimal reference (the same minimum computed two ways), about 10 times the
/// worst difference on the fixture without `wrong-start`, which `matches_reference` prints.
/// Axis angle, radians (worst 3.3e-14).
const TOL_AXIS: f64 = 3e-13;
/// Distance of the reference foot point from the fitted axis and radius difference, relative
/// to the reference radius (worst 3.7e-12 and 1.1e-12).
const TOL_LEN_REL: f64 = 4e-11;
/// The same for `wrong-start`, whose wrong local minimum is less well conditioned (worst 1.2e-8 rad
/// and 6.3e-9): only 1.7 times for the axis, and 300 times for the lengths.
const TOL_WRONG_START: [f64; 2] = [2e-8, 2e-6];
/// Residual RMS, relative (worst 6.7e-13); the plane RMS uses the same.
const TOL_RMS_REL: f64 = 1e-11;

fn hexes(s: &str) -> Vec<f64> {
    s.split_whitespace().map(|t| f64::from_bits(u64::from_str_radix(t, 16).unwrap())).collect()
}

#[derive(Debug)]
struct Case {
    name: String,
    fields: Vec<(String, String)>,
}

impl Case {
    fn get(&self, k: &str) -> Option<Vec<f64>> {
        self.fields.iter().find(|(key, _)| key == k).map(|(_, v)| hexes(v))
    }
    fn v3(&self, k: &str) -> [f64; 3] {
        let v = self.get(k).unwrap();
        [v[0], v[1], v[2]]
    }
    fn one(&self, k: &str) -> f64 {
        self.get(k).unwrap()[0]
    }
    fn text(&self, k: &str) -> Option<&str> {
        self.fields.iter().find(|(key, _)| key == k).map(|(_, v)| v.as_str())
    }
}

fn parse() -> Vec<Case> {
    let mut out = Vec::new();
    let mut cur: Option<Case> = None;
    for l in FIXTURE.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
        if let Some(rest) = l.strip_prefix("case ") {
            cur = Some(Case { name: rest.split_whitespace().next().unwrap().to_string(), fields: Vec::new() });
        } else if l == "end" {
            out.push(cur.take().unwrap());
        } else {
            let (k, v) = l.split_once(' ').unwrap_or((l, ""));
            cur.as_mut().unwrap().fields.push((k.to_string(), v.to_string()));
        }
    }
    out
}

fn params(c: &Case) -> FitParams {
    let mut p = FitParams::new(Method::LeastSquares);
    if let Some(r) = c.get("fixed_r") {
        p.constraints.push(Constraint::FixedRadius(r[0]));
    }
    if c.get("fixed_dir").is_some() {
        p.constraints.push(Constraint::FixedAxisDirection(c.v3("fixed_dir")));
    }
    p
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn norm(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
}

/// Angle between two lines, radians (test-side std math).
fn angle(a: [f64; 3], b: [f64; 3]) -> f64 {
    norm(cross(a, b)).atan2(dot(a, b).abs())
}

/// Distance from `q` to the line through `p` with unit direction `d`.
fn line_dist(p: [f64; 3], d: [f64; 3], q: [f64; 3]) -> f64 {
    norm(cross(sub(q, p), d))
}

fn cyl(f: &CylinderFit) -> ([f64; 3], [f64; 3], f64) {
    match f.result.feature {
        FittedFeature::Cylinder { p, d, r } => (p, d, r),
        ref other => panic!("{other:?}"),
    }
}

/// The one-start override of `wrong-start`: the oracle's start axis, point and radius, an
/// orthonormal frame (test-side std math) and a spec with one start.
fn override_start(c: &Case) -> AxialStart {
    let axis = c.v3("start_axis");
    let k = if axis[0].abs() <= axis[1].abs() && axis[0].abs() <= axis[2].abs() {
        [1.0, 0.0, 0.0]
    } else if axis[1].abs() <= axis[2].abs() {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    let e1 = cross(axis, k);
    let n1 = norm(e1);
    let e1 = [e1[0] / n1, e1[1] / n1, e1[2] / n1];
    let e2 = cross(axis, e1);
    let r = c.one("start_r");
    let rms = r;
    AxialStart {
        primitive: fid_fit::contract::Primitive::Cylinder,
        frame: AxisFrame { point: c.v3("start_point"), axis, e1, e2 },
        spec: StartSpec {
            primary: vec![0.0, 0.0, 0.0, 0.0, r],
            half_widths: vec![0.0; 5],
            count: 1,
            seed: SEED,
            stream: 1,
            tolerances: vec![
                AGREEMENT_TOL,
                AGREEMENT_TOL,
                AGREEMENT_TOL * rms,
                AGREEMENT_TOL * rms,
                AGREEMENT_TOL * rms,
            ],
        },
        candidates: Vec::new(),
        selected: 0,
        rms_radius: rms,
        apex: None,
    }
}

fn run(c: &Case) -> Result<CylinderFit, FitError> {
    let pts_v = c.get("points").unwrap();
    let pts = PointsView::new(&pts_v, None).unwrap();
    if c.get("start_axis").is_some() {
        fit_cylinder_from(&pts, &params(c), &override_start(c))
    } else {
        fit_cylinder(&pts, &params(c), Some(SEED))
    }
}

fn outcomes() -> &'static [(Case, Result<CylinderFit, FitError>)] {
    static ALL: OnceLock<Vec<(Case, Result<CylinderFit, FitError>)>> = OnceLock::new();
    ALL.get_or_init(|| {
        parse()
            .into_iter()
            .map(|c| {
                let r = run(&c);
                (c, r)
            })
            .collect()
    })
}

fn flag(c: &Case) -> Option<&str> {
    c.text("flag")
}

/// REQ-001, REQ-004 (constraints) and AC-3's partial arcs: every fit with a reference matches
/// the Decimal least-squares cylinder; no unflagged case is flagged.
#[test]
fn matches_reference() {
    let mut worst = [0.0f64; 4];
    let mut n = 0;
    for (c, r) in
        outcomes().iter().filter(|(c, _)| c.get("ref_axis").is_some() && flag(c) != Some("never_confidently_wrong"))
    {
        let f = r.as_ref().unwrap_or_else(|e| panic!("{}: {e:?}", c.name));
        let (p, d, rad) = cyl(f);
        let ref_r = c.one("ref_r");
        let errs = [
            angle(d, c.v3("ref_axis")),
            line_dist(p, d, c.v3("ref_point")) / ref_r,
            (rad - ref_r).abs() / ref_r,
            (f.result.stats.rms - c.one("ref_rms")).abs() / c.one("ref_rms"),
        ];
        // The wrong local minimum of `wrong-start` is less well conditioned than the others.
        let [axis, len] = if c.name == "wrong-start" { TOL_WRONG_START } else { [TOL_AXIS, TOL_LEN_REL] };
        let tols = [axis, len, len, TOL_RMS_REL];
        for (k, ((&e, &t), w)) in errs.iter().zip(&tols).zip(worst.iter_mut()).enumerate() {
            assert!(e <= t, "{}: error {k} = {e:e} above {t:e}", c.name);
            if e > *w && c.name != "wrong-start" {
                *w = e;
            }
        }
        let pr = c.one("plane_rms");
        assert!((f.plane_rms - pr).abs() <= TOL_RMS_REL * pr, "{}: plane_rms {} vs {pr}", c.name, f.plane_rms);
        if flag(c).is_none() {
            assert!(!f.local_optimum_only, "{}: local_optimum_only", c.name);
            assert!(!f.suspect_axis, "{}: suspect_axis (ratio {:e})", c.name, f.rms_ratio);
        }
        n += 1;
    }
    eprintln!(
        "worst axis {:e} rad, point {:e}, radius {:e}, rms {:e} (relative)",
        worst[0], worst[1], worst[2], worst[3]
    );
    assert_eq!(n, 28);
}

/// REQ-004: a fixed radius is not a parameter (the radius is the constraint bit for bit), a
/// fixed axis direction keeps the direction (normalised) and leaves `u, v, r`.
#[test]
fn constraints_hold() {
    let mut n_dir = 0;
    for (c, r) in outcomes() {
        let f = match r {
            Ok(f) => f,
            Err(_) => continue,
        };
        let (_, d, rad) = cyl(f);
        if let Some(fr) = c.get("fixed_r") {
            assert_eq!(rad.to_bits(), fr[0].to_bits(), "{}", c.name);
            assert_eq!(f.param_names, ["a", "b", "u", "v"]);
            assert_eq!(f.result.diagnostics.rank, 4);
            // No plane limit with a fixed radius: no certificate.
            assert_eq!(f.bound_rms, None, "{}", c.name);
        } else if c.get("fixed_dir").is_some() {
            let fd = c.v3("fixed_dir");
            assert!(angle(d, fd) <= 1e-15, "{}", c.name);
            assert_eq!(f.param_names, ["u", "v", "r"]);
            assert_eq!(f.starts.len(), 1);
            assert_eq!(f.result.diagnostics.rank, 3);
            // The certificate's bound is the best plane containing the fixed direction.
            let b = f.bound_rms.unwrap();
            let want = c.one("bound_rms");
            assert!((b - want).abs() <= TOL_RMS_REL * want, "{}: bound {b} vs {want}", c.name);
            assert!(f.result.stats.rms < b, "{}", c.name);
            n_dir += 1;
        } else {
            assert_eq!(f.bound_rms, Some(f.plane_rms), "{}", c.name);
        }
    }
    assert_eq!(n_dir, 2);
}

/// Rule 9 (fail closed): through the `Fit` trait a flagged fit is never returned. Every case
/// whose `fit_cylinder` result carries `local_optimum_only` or `suspect_axis` is
/// `FlaggedFit` with the same flags through `CylinderLs::fit`; every clean result is returned
/// unchanged; every error is the same error.
#[test]
fn trait_refuses_flagged_fits() {
    let mut flagged = 0;
    for (c, r) in outcomes().iter().filter(|(c, _)| c.get("start_axis").is_none()) {
        let pts_v = c.get("points").unwrap();
        let pts = PointsView::new(&pts_v, None).unwrap();
        let t = CylinderLs.fit(&pts, &params(c), Some(SEED));
        match r {
            Ok(f) if f.local_optimum_only || f.suspect_axis => {
                let want = FitError::FlaggedFit {
                    local_optimum_only: f.local_optimum_only,
                    suspect_axis: f.suspect_axis,
                    rms_ratio: f.rms_ratio,
                };
                assert_eq!(t, Err(want), "{}", c.name);
                assert_eq!(t.unwrap_err().code(), "flagged_fit");
                flagged += 1;
            }
            // The trait takes no doubt about the radius either.
            Ok(CylinderFit { doubt: Some(range), result, .. }) => {
                assert!(range[0] < c.one("ref_r") && c.one("ref_r") < range[1], "{}", c.name);
                let flagged = CylinderLs.fit_flagged(&pts, &params(c), Some(SEED)).unwrap();
                assert_eq!(flagged, (result.clone(), true), "{}", c.name);
                assert!(matches!(t, Err(FitError::AxisAmbiguous { radii, .. }) if radii == *range), "{}", c.name);
            }
            Ok(f) => assert_eq!(t.as_ref(), Ok(&f.result), "{}", c.name),
            Err(e) => assert_eq!(t.as_ref(), Err(e), "{}", c.name),
        }
    }
    assert!(flagged >= 1);
}

/// AC-3 and rule 8 on short, noisy 30-degree arcs (0.2 radii long, 40 to 100 micrometres of
/// noise), where INIT's start can be nearly perpendicular to the true axis and the starts can
/// land on different minima: no fit is confidently wrong. Each case either matches the Decimal
/// reference, or sets `local_optimum_only` or `suspect_axis`, or is refused with
/// `implausible_fit`. Which of these each case ends in is this crate's behaviour, pinned by
/// `ac3_output_bits_pinned`; AC-3 needs at least one case with two plausible axes (distinct
/// converged minima) flagged `local_optimum_only`.
#[test]
fn ac3_short_arcs_never_confidently_wrong() {
    let mut counts = [0usize; 4];
    // False positives of `suspect_axis`: fits whose axis matches the reference (within 1e-6
    // rad) but are flagged suspect, out of all fits that match the reference.
    let (mut matching, mut suspect_matching) = (0, 0);
    for (c, r) in outcomes().iter().filter(|(c, _)| flag(c) == Some("never_confidently_wrong")) {
        if let Ok(f) = r {
            let ok = angle(cyl(f).1, c.v3("ref_axis")) <= 1e-6;
            eprintln!(
                "{}: ratio {:.3} local_optimum_only {} suspect {} matches reference {ok}",
                c.name, f.rms_ratio, f.local_optimum_only, f.suspect_axis
            );
            if ok {
                matching += 1;
                suspect_matching += usize::from(f.suspect_axis);
            }
        }
        match r {
            Err(FitError::ImplausibleFit { rms, bound }) => {
                assert!(rms >= bound);
                counts[3] += 1;
            }
            // Every start ran out of iterations along the flat valley: a typed refusal too.
            Err(FitError::MultiStartFailed { starts: 8, .. }) => counts[3] += 1,
            // The points allow other cylinders, and the right one is in the range that the refusal names.
            Err(FitError::AxisAmbiguous { radii, .. }) => {
                assert!(radii[0] < c.one("ref_r") && c.one("ref_r") < radii[1], "{}", c.name);
                counts[3] += 1;
            }
            Err(e) => panic!("{}: {e:?}", c.name),
            Ok(f) if f.local_optimum_only => {
                let distinct = f
                    .per_start
                    .iter()
                    .filter_map(|o| match o {
                        StartSummary::Converged { objective, .. } => Some(objective.to_bits()),
                        StartSummary::Failed(_) => None,
                    })
                    .collect::<std::collections::BTreeSet<_>>()
                    .len();
                if distinct > 1 {
                    counts[0] += 1;
                }
            }
            Ok(f) if f.suspect_axis => counts[1] += 1,
            Ok(f) => {
                let (_, d, rad) = cyl(f);
                let a = angle(d, c.v3("ref_axis"));
                assert!(a <= 1e-6, "{}: unflagged fit {a:e} rad from the reference", c.name);
                assert!((rad - c.one("ref_r")).abs() <= 1e-6 * c.one("ref_r"), "{}", c.name);
                counts[2] += 1;
            }
        }
        // The reference least-squares cylinder itself is better than the plane.
        assert!(c.one("ref_rms") < c.one("plane_rms"), "{}", c.name);
    }
    eprintln!(
        "short arcs: flagged with distinct minima {}, suspect {}, matching {}, refused {}",
        counts[0], counts[1], counts[2], counts[3]
    );
    eprintln!("suspect_axis false positives: {suspect_matching} of {matching} fits that match the reference");
    assert!(counts[0] >= 1, "AC-3: no short arc flagged local_optimum_only with distinct minima");
}

/// Rule 8: a fit that converged to a wrong axis (one start on the half cylinder's bisector,
/// perpendicular to the true axis) matches the Decimal local minimum from that start, and is
/// flagged `suspect_axis` though its single start trivially "agrees".
#[test]
fn wrong_axis_is_flagged() {
    let (c, r) = outcomes().iter().find(|(c, _)| c.name == "wrong-start").unwrap();
    let f = r.as_ref().unwrap();
    let (_, d, _) = cyl(f);
    assert!(angle(d, c.v3("truth_axis")) > 1.0, "converged near the true axis");
    assert!(!f.local_optimum_only);
    assert!(f.suspect_axis, "ratio {:e}", f.rms_ratio);
    assert!(f.rms_ratio > fid_fit::ls_cyl::SUSPECT_RATIO && f.rms_ratio < 1.0, "ratio {:e}", f.rms_ratio);
    // The free fit of the same data finds the true axis and is not flagged.
    let pts_v = c.get("points").unwrap();
    let g = fit_cylinder(&PointsView::new(&pts_v, None).unwrap(), &params(c), Some(SEED)).unwrap();
    assert!(angle(cyl(&g).1, c.v3("truth_axis")) < 1e-3);
    assert!(!g.suspect_axis && g.rms_ratio < 0.01, "ratio {:e}", g.rms_ratio);
}

fn encode_err(e: &FitError) -> String {
    match e {
        FitError::TooFewPoints { n, need } => format!("too_few_points n={n} need={need}"),
        FitError::Coplanar { n, rank, .. } => format!("coplanar n={n} rank={rank}"),
        e => format!("{e:?}"),
    }
}

/// AC-4: 4 points are `TooFewPoints { n: 4, need: 5 }`; points on a circle are `Coplanar`
/// with a condition number (the contract's typed degeneracy, see the leaf's Open questions).
#[test]
fn ac4_error_paths() {
    let mut n = 0;
    for (c, r) in outcomes().iter().filter(|(c, _)| c.text("expect") != Some("start")) {
        let e = r.as_ref().map(|_| ()).unwrap_err();
        assert_eq!(encode_err(e), c.text("expect").unwrap(), "{}", c.name);
        if let FitError::Coplanar { cond, .. } = e {
            assert!(*cond > 1e9);
        }
        n += 1;
    }
    assert_eq!(n, 2);
}

/// REQ-002 and REQ-005: every free fit runs INIT's 8 starts, reports one outcome per start,
/// the selection, the diagnostics and the seed; the `Fit` trait returns the same result.
#[test]
fn multistart_record_and_diagnostics() {
    let (c, r) = outcomes().iter().find(|(c, _)| c.name == "arc-90-1").unwrap();
    let f = r.as_ref().unwrap();
    assert_eq!(f.starts.len(), 8);
    assert_eq!(f.per_start.len(), 8);
    assert!(f.per_start.iter().all(|s| matches!(s, StartSummary::Converged { .. })));
    assert_eq!(f.param_names, ["a", "b", "u", "v", "r"]);
    let d = &f.result.diagnostics;
    assert_eq!(d.rank, 5);
    assert!(d.iterations > 0 && d.cond >= 1.0 && d.grad_norm.is_finite());
    assert_eq!(f.result.algorithm.to_string(), "fit.cylinder.ls@1.0.0");
    let pts_v = c.get("points").unwrap();
    let pts = PointsView::new(&pts_v, None).unwrap();
    // Same seed: bit-identical; another seed changes the random starts only.
    assert_eq!(&fit_cylinder(&pts, &params(c), Some(SEED)).unwrap(), f);
    let other = fit_cylinder(&pts, &params(c), Some(7)).unwrap();
    assert_ne!(other.starts, f.starts);
    assert!(angle(cyl(&other).1, cyl(f).1) < 1e-9);
}

/// Spec card (REQ-KRN.LSQ-009, KRN.MAN.CARD) and the command data row (W2, dry run R1, D0).
#[test]
fn card_and_command_row() {
    let card = parse_card(CARD).unwrap();
    assert_eq!(card.id.to_string(), "fit.cylinder.ls@1.0.0");
    assert_eq!(card.determinism, "D0");
    assert_eq!(card.input_arity, InputArity::exactly(1));
    let report = check(&[CylinderLs.algorithm_id()], std::slice::from_ref(&card.id));
    assert!(report.is_clean(), "{report:?}");
    let row = cylinder_command_row().unwrap();
    row.validate().unwrap();
    assert_eq!(row.command.as_str(), "fit.ls_cylinder@1");
    assert_eq!((row.side_effect, row.dry_run, row.determinism), (SideEffect::W2, SideEffect::R1, Determinism::D0));
    assert!(row.result.iter().any(|f| f.name == "multistart.local_optimum_only"));
}

fn put(h: &mut Sha256Hasher, xs: &[f64]) {
    for x in xs {
        h.update(&x.to_bits().to_le_bytes());
    }
}

fn uniform(state: &mut u64) -> f64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
}

/// `n` points at random within `noise` of a cylinder of 20 mm radius, and its direction.
fn scattered(s: &mut u64, n: usize, on_rings: bool, turn: f64, length: f64, noise: f64) -> (Vec<f64>, AxisFrame) {
    let unit = |v: [f64; 3]| v.map(|c| c / norm(v));
    let axis = unit([uniform(s) - 0.5, uniform(s) - 0.5, uniform(s) - 0.5]);
    let e1 = unit(cross(axis, if axis[0].abs() < 0.6 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] }));
    let e2 = cross(axis, e1);
    let mut xyz = Vec::new();
    for i in 0..n {
        let (a, t) = (uniform(s) * turn, if on_rings { (i % 2) as f64 } else { uniform(s) } * length);
        let r = 0.02 + (uniform(s) - 0.5) * noise;
        xyz.extend([0, 1, 2].map(|k| 0.05 + r * (a.cos() * e1[k] + a.sin() * e2[k]) + t * axis[k]));
    }
    (xyz, AxisFrame { point: [0.05; 3], axis, e1, e2 })
}

/// Checks that the fit of `xyz` is not worse than the one started at the cylinder `frame` that the points
/// were made from, also with the radius fixed. Both have an RMS of at most `most`.
fn not_worse_than_from_truth(xyz: &[f64], frame: AxisFrame, most: f64, what: &str) {
    let pts = PointsView::new(xyz, None).unwrap();
    let start = AxialStart {
        primitive: fid_fit::contract::Primitive::Cylinder,
        frame,
        spec: StartSpec {
            primary: vec![0.0, 0.0, 0.0, 0.0, 0.02],
            half_widths: vec![0.0; 5],
            count: 1,
            seed: 0,
            stream: 1,
            tolerances: vec![AGREEMENT_TOL; 5],
        },
        candidates: Vec::new(),
        selected: 0,
        rms_radius: 0.02,
        apex: None,
    };
    let mut params = FitParams::new(Method::LeastSquares);
    for fixed in [None, Some(0.02)] {
        params.constraints = fixed.map(Constraint::FixedRadius).into_iter().collect();
        // With few points on a short arc a plane can be better than every cylinder.
        let Ok(from_truth) = fit_cylinder_from(&pts, &params, &start) else { continue };
        let from_truth = from_truth.result.stats.rms;
        // Some of these points lie on two cylinders. What is tested is that the lowest one is found.
        let fit = fit_any_cylinder(&pts, &params, Some(SEED)).unwrap();
        let rms = fit.result.stats.rms;
        assert!(rms <= from_truth * (1.0 + 1e-6) && rms < most, "{what} {fixed:?}: {rms:e} {from_truth:e}");
        assert_eq!(fit.starts.len(), 8);
        assert!(fixed.is_none_or(|r| cyl(&fit).2 == r));
    }
}

/// Rule 9: with few scattered points the fit is never worse than the one started at the cylinder that
/// the points were made from, also with a fixed radius. Without the search, 9 of the first
/// 300 were, and 8 with the fixed radius.
#[test]
fn few_points_do_not_lose_the_cylinder() {
    // Full circles of few points, then noisy 30-degree arcs of more than the search solves with.
    for k in 0..400_u64 {
        let arc = k >= 300;
        let n = if arc { 80 } else { 6 + (k % 3) as usize };
        let (turn, length, noise) = if arc { (FRAC_PI_6, 0.01, 4e-5) } else { (TAU, 0.06, 4e-6) };
        let (xyz, frame) = scattered(&mut (1000 * k), n, false, turn, length, noise);
        not_worse_than_from_truth(&xyz, frame, noise / 2.0, &k.to_string());
    }
}

/// Rule 3: before a start counts as converged it has tried undamped steps. An arc of 5.7 degrees with 6
/// points and a radius of 0.32 m, 40 radii from the origin. Without those steps single starts stopped
/// where rounding hid the rest of the way, and the fit was refused because the starts did not agree.
/// Whether that happens hangs on the last bits, so this counts over copies whose coordinates differ by
/// up to two units in the last place: without the steps about three of four copies are refused.
#[test]
fn starts_on_short_arcs_agree() {
    #[rustfmt::skip]
    let bits: [u64; 18] = [
        0xc0196749cb3177bc, 0xc027f36686335771, 0xbfe657c0dcc3f61e,
        0xc0197141e04e8b31, 0xc027f9c754b00525, 0xbfe57c334d052d31,
        0xc0196e113234c639, 0xc027f76d88a1b933, 0xbfe5fc8ad76f1cbe,
        0xc019670b9a834c91, 0xc027f33b71bb88fb, 0xbfe64f2288b8a6bc,
        0xc01958c3ec688b32, 0xc027e9def9f153d4, 0xbfe5a22ef93d56a9,
        0xc0194b9963da4bd4, 0xc027e1792469aa92, 0xbfe555eb902dcc05,
    ];
    let (copies, mut refused, mut state) = (100, 0, 7_u64);
    for _ in 0..copies {
        let xyz: Vec<f64> = bits
            .iter()
            .map(|b| {
                state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                f64::from_bits(b + (state >> 33) % 5 - 2)
            })
            .collect();
        let pts = PointsView::new(&xyz, None).unwrap();
        // [`fit_cylinder`] refuses so short an arc for the other cylinders through it.
        assert_eq!(
            fit_cylinder(&pts, &FitParams::new(Method::LeastSquares), Some(1)).unwrap_err().code(),
            "axis_ambiguous"
        );
        let fit = fit_any_cylinder(&pts, &FitParams::new(Method::LeastSquares), Some(1)).unwrap();
        refused += usize::from(fit.local_optimum_only || fit.suspect_axis);
    }
    assert!(refused <= copies / 4, "{refused} of {copies} refused");
}

/// Rule 9: points on two rings, as a cylinder is often measured. Without the search, 503 of 1 999 random
/// sets of 6 to 9 points and 57 of 600 of 200 to 999 ended at a wrong cylinder without a flag.
#[test]
fn two_rings_do_not_lose_the_cylinder() {
    for turn in [TAU, PI, FRAC_PI_2] {
        for n in [6, 7, 8, 9, 12, 24, 63, 64, 65, 66, 100, 128, 200, 1_000] {
            for k in 0..if n < 100 { 25_u64 } else { 10 } {
                let s = &mut (1_000_000 * n as u64 + 1000 * k);
                let length = 0.01 * [1.0, 2.0, 4.0, 8.0][(k % 4) as usize];
                let (xyz, frame) = scattered(s, n, true, turn, length, 4e-6);
                not_worse_than_from_truth(&xyz, frame, 2e-6, &format!("{turn} {n} {k}"));
            }
        }
    }
}

/// Rule 9: part of a ring and one to five points far from it. With the 64 mixed points alone, 17 of these
/// 200 sets ended at a wrong cylinder.
#[test]
fn a_ring_and_a_few_far_points_keep_the_cylinder() {
    for k in 0..200_u64 {
        let s = &mut (77_000 + 1000 * k);
        let n = 65 + (uniform(s) * 400.0) as usize;
        let length = 0.01 * [1.0, 2.0, 4.0, 8.0][(k % 4) as usize];
        let turn = [PI, FRAC_PI_2, FRAC_PI_6][(k % 3) as usize];
        let (mut xyz, frame) = scattered(s, n, false, turn, 0.0, 4e-6);
        for p in xyz.chunks_exact_mut(3).take(1 + (k % 5) as usize) {
            p.iter_mut().zip(frame.axis).for_each(|(c, a)| *c += a * length);
        }
        not_worse_than_from_truth(&xyz, frame, 2e-6, &k.to_string());
    }
}

/// Rule 9: nine points on two rings (review of the search). With 16 directions the fit ended 1.7 mm off.
#[test]
fn nine_points_on_two_rings() {
    let xyz = [
        [0.06408020720500214, 0.06099273913254701, 0.04100213815095141],
        [0.10657563662763697, 0.06863990717276745, 0.1173641276132899],
        [0.03272820505296159, 0.05102741579730891, 0.060030985468765244],
        [0.10495357289913759, 0.039204555568520205, 0.1203542898970304],
        [0.03720244239323926, 0.06391635855712244, 0.05652013004638718],
        [0.10914140822581503, 0.06462024963037317, 0.11614218676057157],
        [0.057117677156964045, 0.06789362330400732, 0.04459591375705972],
        [0.10150894465950908, 0.03687448498265898, 0.12253064292619695],
        [0.05150066085314189, 0.030061704568931074, 0.05050504046773976],
    ]
    .concat();
    let pts = PointsView::new(&xyz, None).unwrap();
    let fit = fit_cylinder(&pts, &FitParams::new(Method::LeastSquares), Some(SEED)).unwrap();
    assert!(fit.result.stats.rms < 2e-6 && !fit.suspect_axis, "{:e}", fit.result.stats.rms);
    assert!((cyl(&fit).2 - 0.02).abs() < 1e-5);
}

/// Rule 9: six points of a 30-degree arc whose best axis no lattice direction leads to. The best of 200
/// evenly spread directions has an RMS of 6.0978 um, and the best of `KRN.LSQ.INIT`'s lattice 9.2763 um.
#[test]
fn six_points_of_a_short_arc() {
    #[rustfmt::skip]
    let bits: [u64; 18] = [
        4587015868790174045, 4585697008616770758, 4584834943369630233,
        4587467558460727323, 4586614719544121093, 4584495724961553581,
        4587183791753469330, 4586920949264359355, 4584344580639943504,
        4586882459354839496, 4586480877472037588, 4584444569648280157,
        4587543678746513565, 4586438720401786734, 4584600570156318807,
        4587573808618726206, 4585991095756312650, 4584815124244745561,
    ];
    let xyz = bits.map(f64::from_bits);
    let pts = PointsView::new(&xyz, None).unwrap();
    let fit = fit_any_cylinder(&pts, &FitParams::new(Method::LeastSquares), Some(SEED)).unwrap();
    assert!((fit.result.stats.rms - 6.097_787_72e-6).abs() < 1e-13, "{:e}", fit.result.stats.rms);
}

/// Rule 9: a fit that the search cannot improve stays the one from INIT's start, also where only rounding
/// is left to improve.
#[test]
fn the_search_leaves_a_good_fit_alone() {
    for k in 0..40_u64 {
        let (noise, s) = (if k < 30 { 0.0 } else { 1e-6 }, &mut k.clone());
        let mut xyz = Vec::new();
        for i in 0..40 {
            let (a, t, r) =
                (f64::from(i) * 0.7, f64::from(i % 5) * 0.01, 0.02 + 1e-4 * k as f64 + (uniform(s) - 0.5) * noise);
            xyz.extend([1.0 + r * a.cos(), 2.0 + r * a.sin(), 3.0 + t]);
        }
        let pts = PointsView::new(&xyz, None).unwrap();
        let fit = fit_cylinder(&pts, &FitParams::new(Method::LeastSquares), Some(SEED)).unwrap();
        let start = fid_fit::init::cylinder_start(&pts, SEED).unwrap();
        assert_eq!((fit.frame, &fit.starts[0]), (start.frame, &start.spec.primary), "{k}");
        assert!(!fit.local_optimum_only && !fit.suspect_axis);
    }
}

/// AC-3: output-bit pin of every case (feature, residuals, statistics, diagnostics, starts,
/// per-start outcomes, flags and every error code), recorded from a local x86-64 run and
/// checked by CI on x86-64 Linux and Windows, ARM64 macOS and wasm32 under wasmtime.
///
/// Re-recorded for the review of #362 (first value
/// `sha256:698a2056078c1fea0d8eff000d7fccea3c4ac07135f6081d2706494b20487422`): `SUSPECT_RATIO`
/// went from 0.1 to 0.3 (the pinned flag), a failing later re-anchoring round now keeps the
/// converged earlier round instead of failing the start, and the fixture gained the
/// fixed-direction `bound_rms` lines.
///
/// Re-recorded for `perf/fit-cylinder-2k` (previous value
/// `sha256:b66aa0f23702e86130852175435674054e55760b66da1fedfcec1485da6fffc2`): well-conditioned
/// starts (`cond_ub <= 1e5`) now run the per-step tangent-reanchored `5x5` Cholesky LM solver
/// with exact per-step normal equations over SoA coordinates (failing closed to full Householder
/// QR `solve_rounds` otherwise); all 60-digit Decimal oracle tolerances and short-arc safety
/// flags remain unchanged and pass.
///
/// Re-recorded for the search of rule 9 (previous value
/// `sha256:41bbdb7b6bdb40b3cf9ab19f9f374908a93c01095036b76d2ba2a0f0efcbcba7`): of the 42 cases only
/// `shortarc-3` has another result. It was flagged with an RMS of 295 micrometres. Now it has no flag and
/// matches the Decimal reference with 69.
///
/// Re-recorded for the polishing step above a condition of 100 (previous value
/// `sha256:7f0eda1d4c0fc4e5ead7e4592c4779ec37b10b656ce885aaa20ed80ba08cf54f`): of the 42 cases
/// `arc-30-km` and `shortarc-1`, `-3`, `-6`, `-7`, `-9` and `-10` have other results. The radius was up to
/// 1.2e-10 of itself from the Decimal reference, in `arc-30-km`, and is now within 7e-12. An undamped
/// step before a start counts as converged (`starts_on_short_arcs_agree`) is in this value too.
///
/// Re-recorded for the search of `ls_cyl::rivals` (previous value
/// `sha256:6cfb457901e6cf4160e764675229e1e3e3d9f4999e490e1b40f11f0019fd795d`): short arcs that also lie on other
/// cylinders are refused, and `local_optimum_only` is no longer set where that search finds no other one.
const OUTPUT_PIN: &str = "sha256:ad30585ea6ca6ba424d45a2b2965f927b7ca02351681b0935e3a19e8be87c61b";

#[test]
fn ac3_output_bits_pinned() {
    let mut h = Sha256Hasher::new();
    for (c, r) in outcomes() {
        h.update(c.name.as_bytes());
        match r {
            Ok(f) => {
                let (p, d, rad) = cyl(f);
                put(&mut h, &p);
                put(&mut h, &d);
                put(&mut h, &[rad]);
                put(&mut h, &f.result.residuals);
                let s = &f.result.stats;
                put(&mut h, &[s.rms, s.max, s.min, s.mean, s.std_dev]);
                let g = &f.result.diagnostics;
                put(&mut h, &[g.grad_norm, g.cond]);
                h.update(&(g.rank as u64).to_le_bytes());
                h.update(&(g.iterations as u64).to_le_bytes());
                h.update(g.stop.as_str().as_bytes());
                for st in &f.starts {
                    put(&mut h, st);
                }
                for o in &f.per_start {
                    match o {
                        StartSummary::Converged { objective, params } => {
                            put(&mut h, &[*objective]);
                            put(&mut h, params);
                        }
                        StartSummary::Failed(e) => h.update(format!("{e:?}").as_bytes()),
                    }
                }
                h.update(&f.best_index.to_le_bytes());
                h.update(&[u8::from(f.local_optimum_only), u8::from(f.suspect_axis)]);
                put(&mut h, &[f.plane_rms, f.rms_ratio]);
            }
            Err(e) => h.update(encode_err(e).as_bytes()),
        }
    }
    assert_eq!(h.finish(), OUTPUT_PIN, "output bits changed on {}", std::env::consts::ARCH);
}
