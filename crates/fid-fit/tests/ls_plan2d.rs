//! Acceptance criteria of spec nodes KRN.LSQ.PLAN2D.SLOT (AC-1 to AC-4) and KRN.LSQ.PLAN2D.RECT (AC-1
//! to AC-4) that do not need the command layer.
//!
//! The expected shapes are the least-squares ones of the same rounded points from
//! `fixtures/fit/make_plan2d_fixtures.py` (60-digit Decimal, the foot on every segment, a differenced
//! Jacobian), with the propagated noise and hand-labelled refusals. The digests of `output_bits` are
//! regression pins of this crate's output, which CI checks on x86-64, ARM64 and wasm32.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

use std::collections::BTreeMap;

use fid_fit::contract::{
    encode, Constraint, Fit, FitError, FitParams, FitResult, FittedFeature, Method, PointsView, Weights,
};
use fid_fit::ls_rect::{fit_rectangle, rectangle_command_row, Corner, RectangleFit, RectangleLs};
use fid_fit::ls_slot::{fit_slot, slot_command_row, SlotFit, SlotLs, SlotOptions};
use fid_fit::plan2d_assign::Assignment;
use fid_kci::{check, parse_card};
use fid_testkit::Sha256Hasher;
use fid_types::{Determinism, SideEffect};

const SLOTS: &str = include_str!("../../../fixtures/fit/slot-v1/cases.txt");
const RECTS: &str = include_str!("../../../fixtures/fit/rect-v1/cases.txt");
const CARDS: [&str; 2] =
    [include_str!("../cards/fit.slot.ls@1.0.0.toml"), include_str!("../cards/fit.rectangle.ls@1.0.0.toml")];
/// Largest difference from the reference, metres, and radians times the length of the shape: the two
/// minimise the same sum, and the solver stops when it no longer falls.
const TOL: f64 = 2e-13;
/// The same for a free corner radius, which few points decide: the sum hardly changes with it.
const TOL_CORNER: f64 = 5e-12;

type Case = BTreeMap<String, String>;

fn cases(text: &str) -> Vec<Case> {
    let mut out = vec![Case::new()];
    for line in text.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
        if line == "end" {
            out.push(Case::new());
            continue;
        }
        let (key, rest) = line.split_once(' ').unwrap();
        out.last_mut().unwrap().insert(key.to_string(), rest.to_string());
    }
    out.pop();
    out
}

fn hex(words: &str) -> Vec<f64> {
    words.split(' ').map(|w| f64::from_bits(u64::from_str_radix(w, 16).unwrap())).collect()
}

fn params(c: &Case) -> FitParams {
    let mut p = FitParams::new(Method::LeastSquares);
    if let Some(v) = c.get("plane").map(|v| hex(v)) {
        p.constraints.push(Constraint::ProjectionPlane { p: [v[0], v[1], v[2]], n: [v[3], v[4], v[5]] });
    }
    p
}

fn slot(c: &Case) -> Result<SlotFit, FitError> {
    let xyz = hex(&c["points"]);
    let options = SlotOptions { width: c.get("width").map(|w| hex(w)[0]), ..SlotOptions::default() };
    fit_slot(&PointsView::new(&xyz, None).unwrap(), &params(c), &options)
}

fn corner(c: &Case) -> Corner {
    match c["corner"].split_once(' ') {
        Some((_, r)) => Corner::Fixed(hex(r)[0]),
        None if c["corner"] == "free" => Corner::Free,
        None => Corner::Sharp,
    }
}

fn rectangle(c: &Case) -> Result<RectangleFit, FitError> {
    let xyz = hex(&c["points"]);
    fit_rectangle(&PointsView::new(&xyz, None).unwrap(), &params(c), corner(c))
}

/// Compares with the reference and the planted shape: centre, direction and the lengths `g`.
fn compare(c: &Case, result: &FitResult, g: &[f64], a: &Assignment) {
    let name = &c["case"];
    let (FittedFeature::Slot { c: at, d, length, .. } | FittedFeature::Rectangle { c: at, d, length, .. }) =
        result.feature
    else {
        panic!("{name}")
    };
    let gap = |to: &[f64]| (0..3).map(|k| (at[k] - to[k]) * (at[k] - to[k])).sum::<f64>().sqrt();
    let turn = |to: &[f64]| {
        let x = [d[1] * to[2] - d[2] * to[1], d[2] * to[0] - d[0] * to[2], d[0] * to[1] - d[1] * to[0]];
        x.iter().map(|x| x * x).sum::<f64>().sqrt()
    };
    let far = hex(&c["ref_c"]).iter().fold(0.0, |a: f64, b| a.max(b.abs()));
    // A place 100 m away has a rounding of its own.
    let tol = TOL + 4.0 * f64::EPSILON * far;
    assert!(gap(&hex(&c["ref_c"])) < tol, "{name}: centre {:e}", gap(&hex(&c["ref_c"])));
    assert!(turn(&hex(&c["ref_d"])) * length < tol, "{name}: direction {:e}", turn(&hex(&c["ref_d"])));
    for (k, (got, want)) in g.iter().zip(hex(&c["ref_g"])).enumerate() {
        let tol = if k == 2 { TOL_CORNER } else { tol };
        assert!((got - want).abs() < tol, "{name}: length {got} {want}");
    }
    assert!((result.stats.rms - hex(&c["ref_rms"])[0]).abs() < tol, "{name}");
    // AC-1: within three standard deviations of what was planted.
    if name != "exact" {
        let s = hex(&c["sigma"]);
        assert!(gap(&hex(&c["truth_c"])) <= 3.0 * s[0].hypot(s[1]), "{name}: centre");
        assert!(turn(&hex(&c["truth_d"])) <= 3.0 * s[2], "{name}: direction");
        for ((got, want), s) in g.iter().zip(hex(&c["truth_g"])).zip(&s[3..]) {
            assert!((got - want).abs() <= 3.0 * s, "{name}: length");
        }
    }
    // The assignment is that of the reference, and says the same as the residuals.
    let counts: Vec<String> = a.stats.iter().map(|s| s.count.to_string()).collect();
    assert_eq!(counts.join(" "), c["counts"], "{name}");
    for (a, b) in a.residuals.iter().zip(&result.residuals) {
        assert!((a - b).abs() < 1e-15, "{name}: {a} {b}");
    }
    let sum: f64 = a.stats.iter().map(|s| s.rms.unwrap().powi(2) * s.count as f64).sum();
    assert!((sum / a.residuals.len() as f64).sqrt() - result.stats.rms < 1e-15, "{name}");
}

/// `under_sampled 1`, `ill_conditioned corner_radius`: the words of the fixture.
fn says(e: &FitError, words: &str) -> bool {
    let more = match e {
        FitError::UnderSampled { segment, required, actual } => {
            assert!(actual < required);
            segment.to_string()
        }
        FitError::IllConditionedMeasure { measure, .. } => (*measure).to_string(),
        _ => String::new(),
    };
    let mut want = words.split(' ');
    want.next() == Some(e.code()) && want.all(|w| w == more)
}

#[test]
fn slots_are_those_of_the_reference() {
    let mut refused = 0;
    for c in cases(SLOTS) {
        let got = slot(&c);
        if c["expect"] != "ok" {
            assert!(says(got.as_ref().unwrap_err(), &c["expect"]), "{}: {got:?}", c["case"]);
            refused += 1;
            continue;
        }
        let m = got.unwrap_or_else(|e| panic!("{}: {e:?}", c["case"]));
        compare(&c, &m.result, &[m.length, m.width], &m.assignment);
        assert_eq!(m.overall_length, m.length + m.width);
        assert!((0.0..std::f64::consts::PI).contains(&m.angle));
        assert_eq!(c.get("width").map(|w| hex(w)[0]), c.contains_key("width").then_some(m.width));
    }
    assert_eq!(refused, 4);
}

#[test]
fn rectangles_are_those_of_the_reference() {
    let mut refused = 0;
    for c in cases(RECTS) {
        let got = rectangle(&c);
        if c["expect"] != "ok" {
            assert!(says(got.as_ref().unwrap_err(), &c["expect"]), "{}: {got:?}", c["case"]);
            refused += 1;
            continue;
        }
        let m = got.unwrap_or_else(|e| panic!("{}: {e:?}", c["case"]));
        let g = [m.length, m.width, m.corner_radius];
        compare(&c, &m.result, if corner(&c) == Corner::Free { &g } else { &g[..2] }, &m.assignment);
        assert!(m.length >= m.width && (0.0..std::f64::consts::PI).contains(&m.angle));
    }
    assert_eq!(refused, 3);
}

/// Points along a rounded box of half lengths `p`, `q` and radius `r`, with a wave of `form` across it.
fn around(n: usize, (p, q, r): (f64, f64, f64), angle: f64, form: f64) -> Vec<f64> {
    let quarter = std::f64::consts::FRAC_PI_2;
    let mut out = Vec::with_capacity(3 * n);
    // Each side with the corner after it: where it starts, its direction and its length.
    let sides = [(-p, -q, 0.0, 2.0 * p), (p, -q, 1.0, 2.0 * q), (p, q, 2.0, 2.0 * p), (-p, q, 3.0, 2.0 * q)];
    let total: f64 = 4.0 * (p + q) + 4.0 * quarter * r;
    for i in 0..n {
        let mut s = total * (i as f64 + 0.5) / n as f64;
        let e = form * (i as f64 * 2.399_963).sin();
        for (x, y, k, len) in sides {
            let a = k * quarter;
            let (d, m) = ([a.cos(), a.sin()], [a.sin(), -a.cos()]);
            let turn = quarter * r;
            let at = if s <= len {
                [x + s * d[0] + (r + e) * m[0], y + s * d[1] + (r + e) * m[1]]
            } else if s <= len + turn {
                let b = a - quarter + (s - len) / r;
                [x + len * d[0] + (r + e) * b.cos(), y + len * d[1] + (r + e) * b.sin()]
            } else {
                s -= len + turn;
                continue;
            };
            let (sn, cs) = angle.sin_cos();
            out.extend([cs * at[0] - sn * at[1], sn * at[0] + cs * at[1], 0.0]);
            break;
        }
    }
    assert_eq!(out.len(), 3 * n);
    out
}

/// RECT AC-2: a square at 45 degrees, and at every other angle, has the angle of one of its sides.
#[test]
fn a_square_has_a_direction() {
    for k in 0..24 {
        let turned = std::f64::consts::PI / 24.0 * f64::from(k);
        let q = around(200, (0.01, 0.01, 0.0), turned, 1e-6);
        let m =
            fit_rectangle(&PointsView::new(&q, None).unwrap(), &FitParams::new(Method::LeastSquares), Corner::Sharp)
                .unwrap_or_else(|e| panic!("{k}: {e:?}"));
        assert!((0.0..std::f64::consts::PI).contains(&m.angle));
        // As far from a quarter turn of the planted angle as the wave allows.
        let off = (2.0 * (m.angle - turned)).sin().abs();
        assert!(off < 1e-4 && m.length >= m.width && (m.length - 0.02).abs() < 1e-6, "{k}: {off} {}", m.length);
    }
}

/// AC-1 up to 50 000 points, at any angle and shape: the planted shape is met to the wave over the root
/// of the number of points.
#[test]
fn many_points_and_many_shapes() {
    let p = FitParams::new(Method::LeastSquares);
    for (k, n) in [100usize, 400, 3000, 50_000].into_iter().enumerate() {
        for (i, (l, w)) in [(5e-3, 2e-3), (0.2, 4e-3), (0.05, 0.04), (0.08, 0.02)].into_iter().enumerate() {
            let angle = 0.7 * k as f64 + 0.31 * i as f64;
            // The sampling must reach the short arcs of the long one.
            if n < 3000 && l == 0.2 {
                continue;
            }
            let tol = 2e-5 / (n as f64).sqrt();
            let half = 0.5 * w;
            let q = around(n, (0.5 * (l - w), 0.0, half), angle, 1e-6);
            let m = fit_slot(&PointsView::new(&q, None).unwrap(), &p, &SlotOptions::default())
                .unwrap_or_else(|e| panic!("slot {n} {l}: {e:?}"));
            assert!((m.overall_length - l).abs() < tol && (m.width - w).abs() < tol, "slot {n} {l}: {m:?}");
            let r = 0.4 * half;
            let q = around(n, (0.5 * l - r, half - r, r), angle, 1e-6);
            let m = fit_rectangle(&PointsView::new(&q, None).unwrap(), &p, Corner::Free)
                .unwrap_or_else(|e| panic!("rectangle {n} {l}: {e:?}"));
            assert!((m.length - l).abs() < tol && (m.width - w).abs() < tol, "rectangle {n} {l}: {}", m.length);
            assert!((m.corner_radius - r).abs() < 3.0 * tol, "rectangle {n} {l}: {}", m.corner_radius);
        }
    }
}

#[test]
fn faults_of_the_call() {
    let q = around(60, (0.01, 0.0, 0.004), 0.3, 0.0);
    let pts = PointsView::new(&q, None).unwrap();
    let p = FitParams::new(Method::LeastSquares);
    let field = |r: Result<FitResult, FitError>| match r {
        Err(FitError::InvalidParams { field }) => field,
        r => panic!("{r:?}"),
    };
    for x in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let options = SlotOptions { width: Some(x), ..SlotOptions::default() };
        assert_eq!(field(SlotLs { options }.fit(&pts, &p, None)), "slot.width");
        let options = SlotOptions { min_length_ratio: x, width: None };
        assert_eq!(field(SlotLs { options }.fit(&pts, &p, None)), "slot.min_length_ratio");
        assert_eq!(field(RectangleLs { corner: Corner::Fixed(x) }.fit(&pts, &p, None)), "rectangle.corner_radius");
    }
    let mut other = p.clone();
    other.constraints.push(Constraint::FixedRadius(1.0));
    assert_eq!(field(SlotLs::default().fit(&pts, &other, None)), "constraints");
    let mut other = p.clone();
    other.weights = Weights::PerPoint(vec![1.0; 60]);
    assert_eq!(field(RectangleLs::default().fit(&pts, &other, None)), "weights");
    let zone = FitParams::new(Method::MinimumZone);
    assert_eq!(field(SlotLs::default().fit(&pts, &zone, None)), "method");
    // A width that is far more than the points have.
    let options = SlotOptions { width: Some(0.1), ..SlotOptions::default() };
    assert_eq!(SlotLs { options }.fit(&pts, &p, None).unwrap_err().code(), "ill_conditioned");
}

/// AC-3 and RECT AC-4: the same bits on every machine.
#[test]
fn output_bits() {
    let mut h = [Sha256Hasher::new(), Sha256Hasher::new()];
    for c in cases(SLOTS) {
        if let Ok(m) = slot(&c) {
            h[0].update(&encode(&m.result).unwrap());
            h[0].update(&m.assignment.to_canonical_bytes().unwrap());
        }
    }
    for c in cases(RECTS) {
        if let Ok(m) = rectangle(&c) {
            h[1].update(&encode(&m.result).unwrap());
            h[1].update(&m.corner_radius.to_bits().to_le_bytes());
            h[1].update(&m.assignment.to_canonical_bytes().unwrap());
        }
    }
    assert_eq!(
        h.map(|h| h.finish()),
        [
            "sha256:e34d5f554b1f14431fa4e40f3e9485c88203c512df47b89101e4b218d26ce42d",
            "sha256:735325481496ac54729236973a641ec0e4036627b9e2beb2e56c5cf2f3bcfd68"
        ]
    );
}

/// AC-4: the cards and the rows of the commands.
#[test]
fn cards_and_rows() {
    let ids = [SlotLs::default().algorithm_id(), RectangleLs::default().algorithm_id()];
    let cards = CARDS.map(|t| parse_card(t).unwrap());
    assert!(check(&ids, &cards.clone().map(|c| c.id)).is_clean());
    let rows = [slot_command_row().unwrap(), rectangle_command_row().unwrap()];
    assert_eq!(rows.each_ref().map(|r| r.command.as_str()), ["fit.ls_slot@1", "fit.ls_rectangle@1"]);
    for r in &rows {
        r.validate().unwrap();
        assert_eq!((r.side_effect, r.dry_run, r.determinism), (SideEffect::W2, SideEffect::R1, Determinism::D0));
    }
}
