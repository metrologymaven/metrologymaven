//! Kernel acceptance tests for `GDT.FORM.FLAT` (`fid_gps::form::flat`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, CValue};
use fid_gps::dmt::{AlgId, Operator, OperatorChain, OperatorKind, Param};
use fid_gps::form::flat::evaluate_flatness;
use fid_gps::form::{FitOutcome, FitProvider, FormAssociation, FormElement, FormError, FormFlag, KrnFitProvider};
use std::collections::BTreeMap;

const FIXTURE: &str = include_str!("../../../fixtures/gdt/form/flat_known_mz.json");

struct Case {
    name: String,
    points: Vec<[f64; 3]>,
    width: f64,
    upper: Vec<usize>,
    lower: Vec<usize>,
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
    let CValue::Num(x) = v else { panic!("expected number") };
    *x
}

fn cases() -> Vec<Case> {
    let doc = parse(FIXTURE.as_bytes()).unwrap();
    let indices = |v: &CValue| arr(v).iter().map(|i| num(i) as usize).collect();
    arr(&obj(&doc)["cases"])
        .iter()
        .map(|c| {
            let o = obj(c);
            let CValue::Str(name) = &o["name"] else { panic!("expected string") };
            Case {
                name: name.clone(),
                points: arr(&o["points"]).iter().map(|p| [0, 1, 2].map(|k| num(&arr(p)[k]))).collect(),
                width: num(&o["width_m"]),
                upper: indices(&o["upper_contacts"]),
                lower: indices(&o["lower_contacts"]),
            }
        })
        .collect()
}

fn step(kind: OperatorKind, alg: &str, params: &[(&str, Param)]) -> Operator {
    let params = params.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect();
    Operator::new(kind, AlgId::parse(alg).unwrap(), params).unwrap()
}

fn chain(steps: Vec<Operator>) -> OperatorChain {
    OperatorChain::new("default", steps).unwrap()
}

fn mz() -> Operator {
    step(OperatorKind::Association, "fit.plane.mz@1.0.0", &[])
}

/// AC-1: the planted width, proven global, and extremes among the planted contacts.
#[test]
fn ac1_minimum_zone_flatness_of_planted_zones() {
    for c in cases() {
        let p = evaluate_flatness(&c.points, &chain(vec![mz()]), &KrnFitProvider).unwrap();
        assert!((p.value_si - c.width).abs() <= 1e-12, "{}: {:e} against {:e}", c.name, p.value_si, c.width);
        assert_eq!(p.association, FormAssociation::MinimumZone);
        assert_eq!(p.algorithm_id, "fit.plane.mz@1.0.0");
        assert!(p.flags.is_empty(), "{}: {:?}", c.name, p.flags);
        // The contacts on one face differ only by rounding, so any of them can be the extreme.
        assert!(c.upper.contains(&p.peak_index), "{}: peak {}", c.name, p.peak_index);
        assert!(c.lower.contains(&p.valley_index), "{}: valley {}", c.name, p.valley_index);
    }
}

/// The order of the points and a rigid motion do not change the value.
#[test]
fn flatness_does_not_depend_on_point_order_or_position() {
    let c = &cases()[0];
    let free = chain(vec![mz()]);
    let mut points = c.points.clone();
    points.reverse();
    let reversed = evaluate_flatness(&points, &free, &KrnFitProvider).unwrap();
    assert!((reversed.value_si - c.width).abs() <= 1e-12);
    let moved: Vec<[f64; 3]> = c.points.iter().map(|p| [p[1] + 3.0, -p[0], p[2] - 2.0]).collect();
    let moved = evaluate_flatness(&moved, &free, &KrnFitProvider).unwrap();
    assert!((moved.value_si - c.width).abs() <= 1e-12);
}

/// A zone that cannot be proven the narrowest is flagged: dense points on one face of a regular
/// tetrahedron and its apex, whose least-squares start is a local minimum.
#[test]
fn an_unproven_minimum_is_flagged() {
    let s3 = 3.0_f64.sqrt();
    let (b, c) = ([0.1, 0.0], [0.05, 0.05 * s3]);
    let mut points = vec![[0.05, 0.05 / s3, 0.1 * (2.0_f64 / 3.0).sqrt()]];
    for i in 0..=6 {
        for j in 0..=(6 - i) {
            let (wb, wc) = (f64::from(i) / 6.0, f64::from(j) / 6.0);
            points.push([wb * b[0] + wc * c[0], wb * b[1] + wc * c[1], 0.0]);
        }
    }
    let p = evaluate_flatness(&points, &chain(vec![mz()]), &KrnFitProvider).unwrap();
    assert_eq!(p.association, FormAssociation::MinimumZone);
    assert!(p.flags.contains(&FormFlag::LocalOptimumOnly));
}

/// A bare regular tetrahedron has no unique least-squares plane to start from and is refused.
#[test]
fn a_set_without_a_preferred_plane_is_refused() {
    let t = [[1.0, 1.0, 1.0], [1.0, -1.0, -1.0], [-1.0, 1.0, -1.0], [-1.0, -1.0, 1.0]];
    let e = evaluate_flatness(&t, &chain(vec![mz()]), &KrnFitProvider).unwrap_err();
    assert_eq!(e, FormError::FitRefused { code: "ill_conditioned" });
}

/// AC-2: too few points, whether by geometry or by the row.
#[test]
fn ac2_too_few_points() {
    let c = &cases()[0];
    assert_eq!(
        evaluate_flatness(&c.points[..3], &chain(vec![mz()]), &KrnFitProvider),
        Err(FormError::TooFewPoints { required: 4, given: 3 })
    );
    // A row cannot lower the geometric minimum.
    for alg in ["fit.plane.mz@1.0.0", "fit.plane.ls@1.0.0"] {
        let low = step(OperatorKind::Association, alg, &[("min_points", Param::Int(1))]);
        assert_eq!(
            evaluate_flatness(&c.points[..3], &chain(vec![low]), &KrnFitProvider),
            Err(FormError::TooFewPoints { required: 4, given: 3 })
        );
    }
    let high = step(OperatorKind::Association, "fit.plane.mz@1.0.0", &[("min_points", Param::Int(502))]);
    assert_eq!(
        evaluate_flatness(&c.points, &chain(vec![high]), &KrnFitProvider),
        Err(FormError::TooFewPoints { required: 502, given: 500 })
    );
    let extraction = step(OperatorKind::Extraction, "syn.extract.all_points@0.1.0", &[("min_points", Param::Int(501))]);
    assert_eq!(
        evaluate_flatness(&c.points, &chain(vec![extraction, mz()]), &KrnFitProvider),
        Err(FormError::TooFewPoints { required: 501, given: 500 })
    );
}

/// AC-4: without a minimum-zone fit the value is an upper bound and says so.
struct NoMinimumZone;

impl FitProvider for NoMinimumZone {
    fn mz_available(&self, _: FormElement) -> bool {
        false
    }

    fn fit_minimum_zone(&self, _: FormElement, _: &[[f64; 3]]) -> Result<FitOutcome, FormError> {
        Err(FormError::FitRefused { code: "mz_unavailable" })
    }

    fn fit_least_squares(&self, element: FormElement, points: &[[f64; 3]]) -> Result<FitOutcome, FormError> {
        KrnFitProvider.fit_least_squares(element, points)
    }
}

#[test]
fn ac4_fallback_is_flagged_and_not_below_the_minimum_zone() {
    for c in cases() {
        let p = evaluate_flatness(&c.points, &chain(vec![mz()]), &NoMinimumZone).unwrap();
        assert_eq!(p.association, FormAssociation::LeastSquares);
        assert!(p.flags.contains(&FormFlag::ConservativeUpperBound));
        assert!(p.value_si >= c.width - 1e-12, "{}", c.name);
    }
}

/// REQ-004: a chain is carried out as written or refused.
#[test]
fn steps_that_are_not_carried_out_are_refused() {
    let c = &cases()[0];
    let assoc = |alg, params: &[(&str, Param)]| step(OperatorKind::Association, alg, params);
    let one = Param::F64Bits(1.0_f64.to_bits());
    let whole = || step(OperatorKind::Partition, "syn.partition.whole_feature@0.1.0", &[]);
    let all_points = |params: &[(&str, Param)]| step(OperatorKind::Extraction, "syn.extract.all_points@0.1.0", params);
    let accepted = [
        vec![
            step(OperatorKind::Partition, "syn.partition.whole_feature@0.1.0", &[]),
            step(OperatorKind::Extraction, "syn.extract.all_points@0.1.0", &[("min_points", Param::Int(3))]),
            assoc("syn.assoc.min_zone@0.1.0", &[("constrained", Param::Bool(false)), ("scale", one.clone())]),
            step(OperatorKind::Evaluation, "syn.eval.peak_to_valley@0.1.0", &[]),
        ],
        vec![assoc("fit.plane.ls@1.0.0", &[("criterion", Param::Token("least_squares".to_owned()))])],
    ];
    for steps in accepted {
        evaluate_flatness(&c.points, &chain(steps), &KrnFitProvider).unwrap();
    }
    let filter = step(OperatorKind::Filtration, "filter.gaussian.linear@1.0.0", &[]);
    let resample = [("spacing", Param::F64Bits(0.001_f64.to_bits()))];
    let refused = [
        vec![filter, mz()],
        vec![step(OperatorKind::Reduction, "syn.reduce.hull@0.1.0", &[]), mz()],
        vec![step(OperatorKind::Extraction, "syn.extract.resample@0.1.0", &resample), mz()],
        vec![step(OperatorKind::Extraction, "syn.extract.all_points@0.1.0", &[("min_points", Param::Int(-1))]), mz()],
        vec![assoc("syn.assoc.min_zone@0.1.0", &[("constrained", Param::Bool(true))])],
        vec![assoc("syn.assoc.min_zone@0.1.0", &[("scale", Param::F64Bits(2.0_f64.to_bits()))])],
        vec![assoc("fit.plane.mz@2.0.0", &[])],
        vec![assoc("fit.circle2.mz@1.0.0", &[])],
        vec![assoc("syn.circle.mz@0.1.0", &[])],
        // Steps of the right kind that would give another number.
        vec![mz(), step(OperatorKind::Evaluation, "syn.eval.rms@0.1.0", &[])],
        vec![mz(), step(OperatorKind::Evaluation, "syn.eval.max_deviation@0.1.0", &[])],
        vec![step(OperatorKind::Extraction, "syn.extract.every_tenth@0.1.0", &[]), mz()],
        vec![step(OperatorKind::Partition, "syn.partition.exclude_border@0.1.0", &[]), mz()],
        vec![step(OperatorKind::Partition, "syn.partition.whole_feature@0.1.0", &[("margin", Param::Int(1))]), mz()],
        vec![mz(), step(OperatorKind::Evaluation, "syn.eval.peak_to_valley@0.1.0", &[("min_points", Param::Int(4))])],
        // Out of order, and twice.
        vec![step(OperatorKind::Evaluation, "syn.eval.peak_to_valley@0.1.0", &[]), mz()],
        vec![mz(), step(OperatorKind::Extraction, "syn.extract.all_points@0.1.0", &[])],
        vec![mz(), assoc("fit.plane.ls@1.0.0", &[])],
        vec![whole(), whole(), mz()],
        // A listed name at another version, or on a step of another kind.
        vec![mz(), step(OperatorKind::Evaluation, "syn.eval.peak_to_valley@0.1.1", &[])],
        vec![assoc("syn.assoc.min_zone@0.2.0", &[])],
        vec![mz(), step(OperatorKind::Construction, "syn.eval.peak_to_valley@0.1.0", &[])],
        // Parameters that belong to the association, and a minimum of none.
        vec![all_points(&[("constrained", Param::Bool(false))]), mz()],
        vec![all_points(&[("scale", one.clone())]), mz()],
        vec![all_points(&[("min_points", Param::Int(0))]), mz()],
        vec![assoc("fit.plane.mz@1.0.0", &[("min_points", Param::Int(0))])],
        // Parameters of the wrong type, or that contradict the step.
        vec![assoc("fit.plane.mz@1.0.0", &[("min_points", Param::F64Bits(1000.0_f64.to_bits()))])],
        vec![assoc("fit.plane.mz@1.0.0", &[("criterion", Param::Bool(true))])],
        vec![assoc("syn.assoc.least_squares@0.1.0", &[("criterion", Param::Token("mz".to_owned()))])],
        vec![assoc("syn.assoc.min_zone@0.1.0", &[("criterion", Param::Token("least_squares".to_owned()))])],
    ];
    for steps in refused {
        let names: Vec<_> = steps.iter().map(|s| s.alg().as_str().to_owned()).collect();
        let e = evaluate_flatness(&c.points, &chain(steps), &KrnFitProvider).unwrap_err();
        assert_eq!(e.code(), "unsupported_step", "{names:?}: {e}");
    }

    // The fit is the one step a chain needs.
    let all = step(OperatorKind::Extraction, "syn.extract.all_points@0.1.0", &[]);
    let e = evaluate_flatness(&c.points, &chain(vec![all]), &KrnFitProvider).unwrap_err();
    assert_eq!(e.to_string(), "association_unknown{none}");

    // The larger of two minimums holds, whichever comes first.
    let given = c.points.len();
    let min = |n: usize| [("min_points", Param::Int(i64::try_from(n).unwrap()))];
    for (a, b) in [(given + 1, 5), (5, given + 1)] {
        let steps = vec![all_points(&min(a)), assoc("fit.plane.mz@1.0.0", &min(b))];
        let e = evaluate_flatness(&c.points, &chain(steps), &KrnFitProvider).unwrap_err();
        assert_eq!(e, FormError::TooFewPoints { required: given + 1, given });
    }
}

/// A provider whose minimum zone is another version than the one the chain names.
struct OtherVersion;

impl FitProvider for OtherVersion {
    fn mz_available(&self, _: FormElement) -> bool {
        true
    }

    fn fit_minimum_zone(&self, element: FormElement, points: &[[f64; 3]]) -> Result<FitOutcome, FormError> {
        let mut out = KrnFitProvider.fit_minimum_zone(element, points)?;
        out.algorithm_id = "fit.plane.mz@1.0.1".to_owned();
        Ok(out)
    }

    fn fit_least_squares(&self, element: FormElement, points: &[[f64; 3]]) -> Result<FitOutcome, FormError> {
        KrnFitProvider.fit_least_squares(element, points)
    }
}

#[test]
fn a_fit_of_another_version_than_the_chain_names_is_refused() {
    let c = &cases()[0];
    let e = evaluate_flatness(&c.points, &chain(vec![mz()]), &OtherVersion).unwrap_err();
    assert_eq!(e.code(), "unsupported_step");
}

#[test]
fn degenerate_and_exact_sets() {
    let line: Vec<[f64; 3]> = (0..6).map(|i| [f64::from(i) * 0.01, 0.0, 0.0]).collect();
    assert_eq!(evaluate_flatness(&line, &chain(vec![mz()]), &KrnFitProvider).unwrap_err().code(), "fit_refused");
    let exact: Vec<[f64; 3]> = (0..9).map(|i| [f64::from(i % 3), f64::from(i / 3), 0.5]).collect();
    let p = evaluate_flatness(&exact, &chain(vec![mz()]), &KrnFitProvider).unwrap();
    assert_eq!((p.value_si.to_bits(), p.peak_index, p.valley_index), (0, 0, 0));
    let mut bad = exact;
    bad[4][1] = f64::NAN;
    assert_eq!(evaluate_flatness(&bad, &chain(vec![mz()]), &KrnFitProvider), Err(FormError::NanInput));
}
