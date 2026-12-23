//! Kernel acceptance tests for `GDT.FORM.ROUND` (`fid_gps::form::round`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, CValue};
use fid_fit::contract::FittedFeature;
use fid_gps::dmt::{AlgId, Operator, OperatorChain, OperatorKind, Param};
use fid_gps::form::round::{
    evaluate_roundness, evaluate_roundness_3d, RoundError, RoundPayload, CUT_SECTIONS, MAX_SECTIONS,
};
use fid_gps::form::{FitOutcome, FitProvider, FormElement, FormError, FormFlag, KrnFitProvider};
use std::collections::BTreeMap;

const GIVEN: &str = include_str!("../../../fixtures/gdt/form/round_known_mz.json");
const CLOUD: &str = include_str!("../../../fixtures/gdt/form/round_from_cylinder_cloud.json");

type Point = [f64; 3];

struct Planted {
    position: f64,
    width: f64,
    outer: Vec<usize>,
    inner: Vec<usize>,
    points: Vec<Point>,
}

fn obj(v: &CValue) -> &BTreeMap<String, CValue> {
    let CValue::Obj(o) = v else { panic!("expected object") };
    o
}

fn arr(v: &CValue) -> &[CValue] {
    let CValue::Arr(a) = v else { panic!("expected array") };
    a
}

fn num(v: &CValue) -> f64 {
    let CValue::Num(n) = v else { panic!("expected number") };
    *n
}

fn points(v: &CValue) -> Vec<Point> {
    arr(v).iter().map(|p| [0, 1, 2].map(|k| num(&arr(p)[k]))).collect()
}

fn planted(doc: &CValue) -> Vec<Planted> {
    let index = |v: &CValue| arr(v).iter().map(|i| num(i) as usize).collect();
    arr(&obj(doc)["sections"])
        .iter()
        .map(|s| {
            let s = obj(s);
            Planted {
                position: num(&s["position"]),
                width: num(&s["width_m"]),
                outer: index(&s["outer_contacts"]),
                inner: index(&s["inner_contacts"]),
                points: s.get("points").map(points).unwrap_or_default(),
            }
        })
        .collect()
}

fn given() -> Vec<Planted> {
    planted(&parse(GIVEN.as_bytes()).unwrap())
}

fn cloud() -> (Vec<Point>, Vec<Planted>, Point) {
    let doc = parse(CLOUD.as_bytes()).unwrap();
    let axis = points(&CValue::Arr(vec![obj(&doc)["axis"].clone()]))[0];
    (points(&obj(&doc)["points"]), planted(&doc), axis)
}

fn step(kind: OperatorKind, alg: &str, params: &[(&str, Param)]) -> Operator {
    let params = params.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect();
    Operator::new(kind, AlgId::parse(alg).unwrap(), params).unwrap()
}

fn mz() -> Operator {
    step(OperatorKind::Association, "syn.assoc.min_zone@0.1.0", &[])
}

fn ls() -> Operator {
    step(OperatorKind::Association, "syn.assoc.least_squares@0.1.0", &[])
}

fn m(v: f64) -> Param {
    Param::F64Bits(v.to_bits())
}

fn token(t: &str) -> Param {
    Param::Token(t.to_owned())
}

fn cut_params() -> Vec<(&'static str, Param)> {
    vec![
        ("along", token("z")),
        ("axis_fit", token("fit.cylinder.ls")),
        ("band_half_width", m(1e-4)),
        ("count", Param::Int(3)),
        ("first", m(0.005)),
        ("spacing", m(0.005)),
    ]
}

/// The cut of the cloud fixture, with some parameters changed or (with `None`) left out.
fn cut(changes: &[(&'static str, Option<Param>)]) -> Operator {
    let mut params: BTreeMap<&str, Param> = cut_params().into_iter().collect();
    for (name, value) in changes {
        match value {
            Some(v) => params.insert(name, v.clone()),
            None => params.remove(name),
        };
    }
    let params: Vec<_> = params.into_iter().collect();
    step(OperatorKind::Extraction, CUT_SECTIONS, &params)
}

fn chain(steps: Vec<Operator>) -> OperatorChain {
    OperatorChain::new("default", steps).unwrap()
}

fn on_given(sections: &[Vec<Point>], steps: Vec<Operator>) -> Result<RoundPayload, RoundError> {
    let sections: Vec<&[Point]> = sections.iter().map(Vec::as_slice).collect();
    evaluate_roundness(&sections, &chain(steps), &KrnFitProvider)
}

fn on_cloud(points: &[Point], steps: Vec<Operator>) -> Result<RoundPayload, RoundError> {
    evaluate_roundness_3d(points, &chain(steps), &KrnFitProvider)
}

/// AC-1: three given sections with planted zones.
#[test]
fn ac1_given_sections_have_their_planted_widths() {
    let planted = given();
    let sections: Vec<Vec<Point>> = planted.iter().map(|s| s.points.clone()).collect();
    let r = on_given(&sections, vec![mz()]).unwrap();
    assert!((r.value_si - 6e-6).abs() <= 1e-12, "{:e}", r.value_si);
    assert_eq!((r.worst_section, r.sections.len(), r.axis.is_none()), (1, 3, true));
    for (s, want) in r.sections.iter().zip(&planted) {
        assert!((s.form.value_si - want.width).abs() <= 1e-12, "{:e}", s.form.value_si);
        assert_eq!((s.position, s.origin, s.points), (want.position, [0.0, 0.0, want.position], 60));
        assert!(want.outer.contains(&s.form.peak_index) && want.inner.contains(&s.form.valley_index));
        assert_eq!(s.form.algorithm_id, "fit.circle2d.mz_vor@1.0.0");
    }
    assert_eq!(r.worst().unwrap().form.value_si, r.value_si);
    assert!(r.flags().is_empty());
}

/// REQ-002: the first of equal sections is the worst one, and order does not matter otherwise.
#[test]
fn the_first_of_equal_sections_is_reported() {
    let p = given();
    let pick = |order: &[usize]| {
        let sections: Vec<Vec<Point>> = order.iter().map(|&i| p[i].points.clone()).collect();
        on_given(&sections, vec![mz()]).unwrap()
    };
    let last = pick(&[0, 2, 1]);
    assert_eq!((last.worst_section, last.value_si), (2, pick(&[1]).value_si));
    assert_eq!(pick(&[0, 1, 1]).worst_section, 1);
}

fn check_cloud(r: &RoundPayload, planted: &[Planted], tol: f64) {
    assert_eq!((r.sections.len(), r.worst_section), (3, 1));
    for (s, want) in r.sections.iter().zip(planted) {
        assert!((s.form.value_si - want.width).abs() <= tol, "{:e} {:e}", s.form.value_si, want.width);
        assert_eq!((s.position, s.points), (want.position, 80));
        // Indices into the 3D set, not into the section.
        assert!(want.outer.contains(&s.form.peak_index), "{}", s.form.peak_index);
        assert!(want.inner.contains(&s.form.valley_index), "{}", s.form.valley_index);
    }
    assert_eq!(r.value_si, r.sections[1].form.value_si);
}

/// AC-2: sections cut from a tilted cylinder cloud, with the axis, positions and band recorded.
#[test]
fn ac2_sections_cut_from_a_cloud_have_their_planted_widths() {
    let (points, planted, want_axis) = cloud();
    let r = on_cloud(&points, vec![cut(&[]), mz()]).unwrap();
    check_cloud(&r, &planted, 1e-12);
    let axis = r.axis.as_ref().unwrap();
    for (got, want) in axis.direction.iter().zip(want_axis) {
        assert!((got - want).abs() <= 1e-11, "{got} {want}");
    }
    assert_eq!((axis.spec.band_half_width, axis.algorithm_id.as_str()), (1e-4, "fit.cylinder.ls@1.0.0"));
    for s in &r.sections {
        assert_eq!(s.origin[2], s.position);
    }
    let value = r.to_cvalue().unwrap();
    let keys: Vec<&String> = obj(&value).keys().collect();
    assert_eq!(keys, ["axis", "sections", "worst_section"]);
    let recorded = obj(&obj(&value)["axis"]);
    assert_eq!(recorded["band_half_width"], CValue::Str(format!("0x{:016x}", 1e-4_f64.to_bits())));
    let CValue::Obj(summary) = r.summary() else { panic!() };
    assert_eq!(summary["axis"], obj(&value)["axis"]);
    for (s, short) in r.sections.iter().zip(arr(&summary["sections"])) {
        let hex = |v: f64| CValue::Str(format!("0x{:016x}", v.to_bits()));
        assert_eq!(arr(short), [hex(s.position), hex(s.form.value_si)]);
    }
}

/// Positions are measured along the named axis, so turning the part over, which turns the fitted
/// axis round, or naming another axis for the same part lying down, cuts the same sections.
#[test]
fn positions_do_not_depend_on_the_sense_of_the_fitted_axis() {
    type Turn = (fn(&Point) -> Point, &'static str);
    let (points, planted, _) = cloud();
    let turns: [Turn; 5] = [
        (|p| [-p[0], -p[1], p[2]], "z"),
        (|p| [p[1], -p[0], p[2]], "z"),
        (|p| [p[2], p[0], p[1]], "x"),
        (|p| [p[0], p[2], -p[1]], "y"),
        (|p| [p[0] + 3.0, p[1] - 40.0, p[2]], "z"),
    ];
    for (i, (turn, along)) in turns.iter().enumerate() {
        let turned: Vec<Point> = points.iter().map(turn).collect();
        let r = on_cloud(&turned, vec![cut(&[("along", Some(token(along)))]), mz()]).unwrap();
        check_cloud(&r, &planted, 1e-12);
        assert!(r.axis.unwrap().direction[["x", "y", "z"].iter().position(|a| a == along).unwrap()] > 0.0, "{i}");
    }
    // Upside down, the same planes are at the negative positions, in reverse order.
    let over: Vec<Point> = points.iter().map(|p| [p[0], -p[1], -p[2]]).collect();
    let r = on_cloud(&over, vec![cut(&[("first", Some(m(-0.015)))]), mz()]).unwrap();
    for (s, want) in r.sections.iter().rev().zip(&planted) {
        assert!((s.form.value_si - want.width).abs() <= 1e-12);
    }
}

/// AC-6: positions belong to the frame of the points. A part moved along the axis, or tilted, is
/// cut at other places.
#[test]
fn a_part_that_moves_along_the_axis_or_tilts_is_cut_elsewhere() {
    let (points, planted, _) = cloud();
    let same = |r: Result<RoundPayload, RoundError>| {
        r.is_ok_and(|r| r.sections.iter().zip(&planted).all(|(s, want)| (s.form.value_si - want.width).abs() <= 1e-12))
    };
    let cut_at = |points: &[Point], first: f64| on_cloud(points, vec![cut(&[("first", Some(m(first)))]), mz()]);
    assert!(same(cut_at(&points, 0.005)));
    let up: Vec<Point> = points.iter().map(|p| [p[0], p[1], p[2] + 0.002]).collect();
    assert!(!same(cut_at(&up, 0.005)));
    assert!(same(cut_at(&up, 0.007)));
    // Turned by atan(3/40) about x.
    let (sin, cos) = (3.0 / 1609f64.sqrt(), 40.0 / 1609f64.sqrt());
    let tilted: Vec<Point> = points.iter().map(|p| [p[0], p[1] * cos - p[2] * sin, p[1] * sin + p[2] * cos]).collect();
    assert!(!same(cut_at(&tilted, 0.005)));
}

/// The band decides which points count: the cloud has points 0.11 mm from each section plane that
/// are 0.5 mm out of round.
#[test]
fn the_band_takes_the_points_within_it() {
    let (points, ..) = cloud();
    let run = |band| on_cloud(&points, vec![cut(&[("band_half_width", Some(m(band)))]), mz()]).unwrap();
    assert!(run(1.2e-4).value_si > 4e-4);
    assert_eq!(run(1.2e-4).sections[0].points, 88);
    let fewer = run(5e-5);
    assert!(fewer.sections.iter().all(|s| s.points < 80), "{:?}", fewer.sections[0].points);
}

/// AC-3: the section is named, and every section is counted before any is fitted.
#[test]
fn ac3_too_few_points_names_the_section() {
    let mut sections: Vec<Vec<Point>> = given().into_iter().map(|s| s.points).collect();
    sections[1].truncate(2);
    let few =
        |section, required, given| RoundError::Section { section, source: FormError::TooFewPoints { required, given } };
    let e = on_given(&sections, vec![mz()]).unwrap_err();
    assert_eq!((e.code(), &e), ("too_few_points", &few(1, 4, 2)));
    sections.remove(1);
    let five = step(OperatorKind::Extraction, "syn.extract.all_points@0.1.0", &[("min_points", Param::Int(61))]);
    assert_eq!(on_given(&sections, vec![five, mz()]).unwrap_err(), few(0, 61, 60));

    let (points, ..) = cloud();
    let beyond = cut(&[("count", Some(Param::Int(5)))]);
    assert_eq!(on_cloud(&points, vec![beyond, mz()]).unwrap_err(), few(3, 4, 0));
    let many = cut(&[("min_points", Some(Param::Int(81)))]);
    assert_eq!(on_cloud(&points, vec![many, mz()]).unwrap_err(), few(0, 81, 80));
}

#[test]
fn the_cut_must_be_complete_and_possible() {
    let (points, ..) = cloud();
    let code = |steps| on_cloud(&points, steps).unwrap_err().to_string();
    let all = || step(OperatorKind::Extraction, "syn.extract.all_points@0.1.0", &[]);
    assert_eq!(code(vec![all(), mz()]), "section_spec_missing{extraction step}");
    assert_eq!(code(vec![mz()]), "section_spec_missing{extraction step}");
    for (name, _) in cut_params() {
        assert_eq!(code(vec![cut(&[(name, None)]), mz()]), format!("section_spec_missing{{{name}}}"));
    }
    for (name, value) in [
        ("along", token("w")),
        ("along", Param::Int(1)),
        ("axis_fit", token("cone")),
        ("band_half_width", m(0.0)),
        ("band_half_width", m(-1e-4)),
        ("count", Param::Int(0)),
        ("count", Param::Int(-1)),
        ("count", Param::Int(MAX_SECTIONS as i64 + 1)),
        ("count", m(3.0)),
        ("first", Param::Int(0)),
        ("spacing", m(0.0)),
        ("spacing", m(1.7e308)),
        ("spacing", m(1e-20)),
    ] {
        let got = code(vec![cut(&[(name, Some(value.clone()))]), mz()]);
        assert_eq!(got, format!("section_spec_invalid{{{name}}}"), "{value:?}");
    }
    let other = cut(&[("filter", Some(token("gauss")))]);
    assert_eq!(code(vec![other, mz()]), format!("unsupported_step{{{CUT_SECTIONS}}}"));

    let mut nan = points.clone();
    nan[7][1] = f64::NAN;
    assert_eq!(on_cloud(&nan, vec![cut(&[]), mz()]).unwrap_err().code(), "nan_input");
}

/// An axis that is not along the named coordinate, or that the points do not fix, is refused.
#[test]
fn an_unusable_axis_is_refused() {
    let (points, ..) = cloud();
    let e = on_cloud(&points, vec![cut(&[("along", Some(token("x")))]), mz()]).unwrap_err();
    assert_eq!(e.code(), "axis_refused");
    // 39.6 degrees is accepted above; 51 degrees is not.
    let (s, c) = (0.2_f64).sin_cos();
    let n = (8.0_f64 * 8.0 + 12.0 * 12.0).sqrt();
    let (kx, ky) = (8.0 / n, -12.0 / n);
    let tilted: Vec<Point> = points
        .iter()
        .map(|p| {
            let along = kx * p[0] + ky * p[1];
            let turned = [ky * p[2], -kx * p[2], kx * p[1] - ky * p[0]];
            [0, 1, 2].map(|j| c * p[j] + s * turned[j] + (1.0 - c) * along * [kx, ky, 0.0][j])
        })
        .collect();
    let e = on_cloud(&tilted, vec![cut(&[]), mz()]).unwrap_err();
    assert!(e.to_string().contains("45 degrees"), "{e}");
    // A ball has no axis.
    let mut ball = Vec::new();
    for i in 0..400_u32 {
        let t = f64::from(i);
        let z = 1.0 - 2.0 * (t + 0.5) / 400.0;
        let (s, c) = (2.399_963 * t).sin_cos();
        let r = (1.0 - z * z).sqrt();
        ball.push([0.01 * r * c, 0.01 * r * s, 0.01 * z]);
    }
    let e = on_cloud(&ball, vec![cut(&[]), mz()]).unwrap_err();
    assert!(matches!(e.code(), "axis_refused" | "fit_refused"), "{e}");
}

/// Given sections are checked: one common `z`, between 1 and `MAX_SECTIONS` of them.
#[test]
fn given_sections_are_checked() {
    let p = given();
    let one = p[0].points.clone();
    let mut bent = one.clone();
    bent[3][2] += 1e-12;
    let sections = vec![one.clone(), bent];
    assert_eq!(on_given(&sections, vec![mz()]).unwrap_err(), RoundError::SectionNotPlanar { section: 1 });
    let mut nan = one.clone();
    nan.iter_mut().for_each(|p| p[2] = f64::NAN);
    assert_eq!(on_given(&[nan], vec![mz()]).unwrap_err().code(), "section_not_planar");
    let mut nan = one.clone();
    nan[5][0] = f64::NAN;
    let source = FormError::NanInput;
    assert_eq!(on_given(&[one.clone(), nan], vec![mz()]).unwrap_err(), RoundError::Section { section: 1, source });
    assert_eq!(on_given(&[], vec![mz()]).unwrap_err(), RoundError::SectionCount { given: 0 });
    let many = vec![one.clone(); MAX_SECTIONS + 1];
    let e = on_given(&many, vec![ls()]).unwrap_err();
    assert_eq!(e, RoundError::SectionCount { given: MAX_SECTIONS + 1 });
    assert!(on_given(&many[..MAX_SECTIONS], vec![ls()]).is_ok());
}

/// A chain is carried out as written or refused: a cut is not asked of sections that are given,
/// and a fit of another element or version is not replaced by ours.
#[test]
fn steps_that_are_not_carried_out_are_refused() {
    let sections: Vec<Vec<Point>> = given().into_iter().map(|s| s.points).collect();
    let assoc = |alg| step(OperatorKind::Association, alg, &[]);
    let eval = |alg| step(OperatorKind::Evaluation, alg, &[]);
    let full = vec![
        step(OperatorKind::Partition, "syn.partition.whole_feature@0.1.0", &[]),
        step(OperatorKind::Extraction, "syn.extract.all_points@0.1.0", &[]),
        assoc("fit.circle2d.mz_vor@1.0.0"),
        eval("syn.eval.peak_to_valley@0.1.0"),
    ];
    let mut cut_full = full.clone();
    cut_full[1] = cut(&[]);
    let (points, ..) = cloud();
    on_given(&sections, full).unwrap();
    on_cloud(&points, cut_full).unwrap();
    assert_eq!(on_given(&sections, vec![assoc("fit.circle2.ls@1.0.0")]).unwrap().sections.len(), 3);
    for steps in [
        vec![cut(&[]), mz()],
        vec![assoc("fit.circle2.mz@1.0.0")],
        vec![assoc("fit.circle2d.mz_vor@1.0.1")],
        vec![assoc("fit.plane.mz@1.0.0")],
        vec![mz(), eval("syn.eval.rms@0.1.0")],
        vec![step(OperatorKind::Filtration, "filter.gaussian.linear@1.0.0", &[]), mz()],
    ] {
        assert_eq!(on_given(&sections, steps.clone()).unwrap_err().code(), "unsupported_step", "{steps:?}");
    }
    let before = vec![step(OperatorKind::Filtration, "filter.gaussian.linear@1.0.0", &[]), cut(&[]), mz()];
    assert_eq!(on_cloud(&points, before).unwrap_err().code(), "unsupported_step");
    // A position parameter means nothing to another step.
    let stray = step(OperatorKind::Association, "syn.assoc.min_zone@0.1.0", &[("first", m(0.0))]);
    assert_eq!(on_cloud(&points, vec![cut(&[]), stray]).unwrap_err().code(), "unsupported_step");
    // The fit is the one step a chain needs, and its absence is no fault of a section.
    let all = step(OperatorKind::Extraction, "syn.extract.all_points@0.1.0", &[]);
    assert_eq!(on_given(&sections, vec![all]).unwrap_err().to_string(), "association_unknown{none}");
    assert_eq!(on_cloud(&points, vec![cut(&[])]).unwrap_err().to_string(), "association_unknown{none}");
}

/// The section's origin and its axes `u` and `direction` x `u` place the reference circle in the
/// part: here on rings whose centres lie off the cylinder's axis by known amounts.
#[test]
fn reference_circles_are_placed_in_the_part() {
    // An orthonormal frame, 39.6 degrees from z, whose third axis is the cylinder's.
    let frame =
        [[1520.0, -192.0, 960.0], [-192.0, 1680.0, 640.0], [-960.0, -640.0, 1392.0]].map(|r| r.map(|x| x / 1808.0));
    let to_part = |x: Point| [0, 1, 2].map(|k| (frame[k][0] * x[0] + frame[k][1] * x[1]) + frame[k][2] * x[2]);
    let off = [[0.0, 0.0], [3e-4, -2e-4], [0.0, 0.0]];
    let mut points = Vec::new();
    for (k, off) in off.iter().enumerate() {
        for i in 0..72 {
            let (s, c) = (f64::from(i) * std::f64::consts::PI / 36.0).sin_cos();
            points.push(to_part([0.01 * c + off[0], 0.01 * s + off[1], 0.01 * (k as f64 + 1.0)]));
        }
    }
    let spacing = 0.01 * frame[2][2];
    let cut = cut(&[("first", Some(m(spacing))), ("spacing", Some(m(spacing)))]);
    let r = on_cloud(&points, vec![cut, mz()]).unwrap();
    let axis = r.axis.as_ref().unwrap();
    let (u, d) = (axis.u, axis.direction);
    let v = [0, 1, 2].map(|k| d[(k + 1) % 3] * u[(k + 2) % 3] - d[(k + 2) % 3] * u[(k + 1) % 3]);
    assert!([u, v, d].iter().all(|a| (a.iter().map(|x| x * x).sum::<f64>() - 1.0).abs() < 1e-14));
    for (k, (s, off)) in r.sections.iter().zip(off).enumerate() {
        let FittedFeature::Circle2 { c, .. } = s.form.reference else { panic!() };
        let want = to_part([off[0], off[1], 0.01 * (k as f64 + 1.0)]);
        // The section plane need not pass through the ring's centre, so only the miss across the
        // axis counts.
        let miss = [0, 1, 2].map(|j| s.origin[j] + c[0] * u[j] + c[1] * v[j] - want[j]);
        let depth: f64 = (0..3).map(|j| miss[j] * d[j]).sum();
        assert!(depth.abs() < 2e-4);
        for j in 0..3 {
            assert!((miss[j] - depth * d[j]).abs() < 1e-9, "section {k}: {miss:?}");
        }
    }
}

/// A flag of any section, or of the axis, is a flag of the result.
#[test]
fn flags_of_every_part_are_reported() {
    let (points, ..) = cloud();
    let mut r = on_cloud(&points, vec![cut(&[]), mz()]).unwrap();
    assert!(r.flags().is_empty());
    r.sections[2].form.flags.insert(FormFlag::LocalOptimumOnly);
    assert_eq!(r.flags(), ["local_optimum_only"]);
    r.axis.as_mut().unwrap().local_optimum_only = true;
    assert_eq!(r.flags(), ["local_optimum_only", "axis_local_optimum_only"]);
}

/// Every section is counted before any is fitted, which can be slow.
#[test]
fn sections_are_counted_before_they_are_fitted() {
    struct Never;
    impl FitProvider for Never {
        fn mz_available(&self, _: FormElement) -> bool {
            true
        }
        fn fit_minimum_zone(&self, _: FormElement, _: &[Point]) -> Result<FitOutcome, FormError> {
            panic!("fitted")
        }
        fn fit_least_squares(&self, _: FormElement, _: &[Point]) -> Result<FitOutcome, FormError> {
            panic!("fitted")
        }
    }
    let planted = given();
    let sections = [&planted[0].points[..], &planted[1].points[..2]];
    let e = evaluate_roundness(&sections, &chain(vec![mz()]), &Never).unwrap_err();
    assert_eq!(e.code(), "too_few_points");
    let (points, ..) = cloud();
    let beyond = chain(vec![cut(&[("count", Some(Param::Int(6)))]), mz()]);
    assert_eq!(evaluate_roundness_3d(&points, &beyond, &Never).unwrap_err().code(), "too_few_points");
}

struct NoMinimumZone;

impl FitProvider for NoMinimumZone {
    fn mz_available(&self, _: FormElement) -> bool {
        false
    }

    fn fit_minimum_zone(&self, _: FormElement, _: &[Point]) -> Result<FitOutcome, FormError> {
        Err(FormError::FitRefused { code: "mz_unavailable" })
    }

    fn fit_least_squares(&self, element: FormElement, points: &[Point]) -> Result<FitOutcome, FormError> {
        KrnFitProvider.fit_least_squares(element, points)
    }
}

/// A provider whose minimum zone is another version than the one the chain names.
struct OtherVersion;

impl FitProvider for OtherVersion {
    fn mz_available(&self, _: FormElement) -> bool {
        true
    }

    fn fit_minimum_zone(&self, element: FormElement, points: &[Point]) -> Result<FitOutcome, FormError> {
        let mut out = KrnFitProvider.fit_minimum_zone(element, points)?;
        out.algorithm_id = "fit.circle2d.mz_vor@1.0.1".to_owned();
        Ok(out)
    }

    fn fit_least_squares(&self, element: FormElement, points: &[Point]) -> Result<FitOutcome, FormError> {
        KrnFitProvider.fit_least_squares(element, points)
    }
}

#[test]
fn a_fit_of_another_version_than_the_chain_names_is_refused() {
    let sections: Vec<Vec<Point>> = given().into_iter().map(|s| s.points).collect();
    let sections: Vec<&[Point]> = sections.iter().map(Vec::as_slice).collect();
    let named = chain(vec![step(OperatorKind::Association, "fit.circle2d.mz_vor@1.0.0", &[])]);
    assert_eq!(evaluate_roundness(&sections, &named, &OtherVersion).unwrap_err().code(), "unsupported_step");
}

/// Without a minimum zone the least-squares range is an upper bound, and flagged as one.
#[test]
fn the_fallback_is_flagged() {
    let p = given();
    let sections: Vec<&[Point]> = p.iter().map(|s| s.points.as_slice()).collect();
    let r = evaluate_roundness(&sections, &chain(vec![mz()]), &NoMinimumZone).unwrap();
    assert_eq!(r.flags(), ["conservative_upper_bound"]);
    for (s, want) in r.sections.iter().zip(&p) {
        assert!(s.form.value_si >= want.width && s.form.value_si < 2.0 * want.width);
    }
}
