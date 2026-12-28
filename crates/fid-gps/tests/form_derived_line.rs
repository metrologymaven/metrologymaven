//! Kernel acceptance tests for `GDT.FORM.STRAIGHT.DERIVED` (`fid_gps::form::straightness::derived`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

use fid_canon::{digest, parse, CValue};
use fid_fit::contract::FittedFeature;
use fid_gps::dmt::{AlgId, Operator, OperatorChain, OperatorKind, Param};
use fid_gps::form::straightness::derived::{
    evaluate_derived_line, DerivedLineError, DerivedLinePayload, Material, Tolerance,
};
use fid_gps::form::{FitOutcome, FitProvider, FormAssociation, FormElement, FormError, KrnFitProvider};
use fid_gps::loc::derive::{
    Axis, Certificate, DerivationReason, DeriveCall, DeriveRegistry, DeriveRequest, DerivedElement, FeatureKind,
    ImplError, MedianLine, Optimality, Produced,
};
use fid_gps::zone::matl::{self, ActualSize, MaterialCondition};

const BOWED: &str = include_str!("../../../fixtures/gdt/form/median_line_bowed.json");
const MEANS: &str = "syn.reduce.means_of_four@1.0.0";
const LOCAL: &str = "syn.reduce.means_of_four_local@1.0.0";
const ENDS: &str = "syn.reduce.ends@1.0.0";
const AXIS: &str = "syn.reduce.axis@1.0.0";
const RFS: Tolerance = Tolerance { stated_m: 1e-5, material: None };

type Point = [f64; 3];

fn bowed() -> (Vec<Point>, f64) {
    let doc = parse(BOWED.as_bytes()).unwrap();
    let CValue::Obj(o) = &doc else { panic!("expected object") };
    let num = |v: &CValue| if let CValue::Num(n) = v { *n } else { panic!("expected number") };
    let arr = |v: &CValue| if let CValue::Arr(a) = v { a.clone() } else { panic!("expected array") };
    let point = |v: &CValue| <[f64; 3]>::try_from(arr(v).iter().map(num).collect::<Vec<_>>()).unwrap();
    (arr(&o["points"]).iter().map(point).collect(), num(&o["diameter_m"]))
}

/// Four surface points around each point of a median line, 5 mm from it.
fn surface(line: &[Point]) -> Vec<Point> {
    let (a, b) = ([0.003, 0.0, 0.004], [0.0, 0.005, 0.0]);
    let around = |p: &Point| [a, b, a.map(|x| -x), b.map(|x| -x)].map(|o| [p[0] + o[0], p[1] + o[1], p[2] + o[2]]);
    line.iter().flat_map(around).collect()
}

/// A stub derivation: the means of every four points.
fn means(call: &DeriveCall<'_>) -> Result<Produced, ImplError> {
    let mean = |q: &[Point; 4]| [0, 1, 2].map(|c| (q[0][c] + q[1][c] + q[2][c] + q[3][c]) / 4.0);
    let line: Vec<Point> = call.request.points.as_chunks::<4>().0.iter().map(mean).collect();
    if line.len() < 3 {
        return Err(ImplError::Failed(DerivationReason::TooFewSections));
    }
    let line = MedianLine::new(line).map_err(|_| ImplError::Failed(DerivationReason::FitFailed))?;
    Ok(Produced::new(DerivedElement::MedianLine(line), Optimality::Certified { cert: Certificate::ClosedForm }))
}

fn means_local(call: &DeriveCall<'_>) -> Result<Produced, ImplError> {
    Ok(Produced::new(means(call)?.element().clone(), Optimality::LocalOnly))
}

/// Only the first two points of [`means`].
fn ends(call: &DeriveCall<'_>) -> Result<Produced, ImplError> {
    let DerivedElement::MedianLine(line) = means(call)?.element().clone() else { unreachable!() };
    let line = MedianLine::new(line.points()[..2].to_vec()).unwrap();
    Ok(Produced::new(DerivedElement::MedianLine(line), Optimality::LocalOnly))
}

fn axis(_: &DeriveCall<'_>) -> Result<Produced, ImplError> {
    let axis = Axis::new([0.0; 3], [0.0, 0.0, 1.0], 1.0).unwrap();
    Ok(Produced::new(DerivedElement::Axis(axis), Optimality::LocalOnly))
}

fn registry() -> DeriveRegistry {
    let mut r = DeriveRegistry::new();
    r.register(AlgId::parse(MEANS).unwrap(), means).unwrap();
    r.register(AlgId::parse(LOCAL).unwrap(), means_local).unwrap();
    r.register(AlgId::parse(ENDS).unwrap(), ends).unwrap();
    r.register(AlgId::parse(AXIS).unwrap(), axis).unwrap();
    r
}

fn step(kind: OperatorKind, alg: &str, params: &[(&str, Param)]) -> Operator {
    let params = params.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect();
    Operator::new(kind, AlgId::parse(alg).unwrap(), params).unwrap()
}

fn reduce(alg: &str) -> Operator {
    step(OperatorKind::Reduction, alg, &[])
}

fn assoc(alg: &str) -> Operator {
    step(OperatorKind::Association, alg, &[])
}

fn mz() -> Operator {
    assoc("syn.assoc.min_zone@0.1.0")
}

fn eval(points: &[Point], steps: Vec<Operator>, tolerance: &Tolerance) -> Result<DerivedLinePayload, DerivedLineError> {
    with(points, steps, tolerance, &KrnFitProvider)
}

fn with(
    points: &[Point],
    steps: Vec<Operator>,
    tolerance: &Tolerance,
    krn: &dyn FitProvider,
) -> Result<DerivedLinePayload, DerivedLineError> {
    let request = DeriveRequest { points, feature_kind: FeatureKind::Cylinder, nominal_direction: None };
    evaluate_derived_line(&request, &OperatorChain::new("default", steps).unwrap(), &registry(), krn, tolerance)
}

/// The chain of a tolerance with a material condition.
fn at_material(params: &[(&str, &str)]) -> Vec<Operator> {
    let params: Vec<_> = params.iter().map(|(k, v)| (*k, Param::Token((*v).to_owned()))).collect();
    vec![step(OperatorKind::Extraction, "syn.extract.all_points@0.1.0", &params), reduce(MEANS), mz()]
}

/// A pin of 10 mm at maximum material and 9.9 mm at least, of the given actual size.
fn pin(actual_m: f64) -> Tolerance {
    let material = Material {
        condition: MaterialCondition::Mmc,
        kind: matl::FeatureKind::External,
        mmc_size_m: 0.010,
        lmc_size_m: 0.0099,
        actual: ActualSize::new(actual_m),
    };
    Tolerance { stated_m: 1e-5, material: Some(material) }
}

#[test]
fn ac1_the_bow_has_its_planted_diameter() {
    let (line, diameter) = bowed();
    let r = eval(&surface(&line), vec![reduce(MEANS), mz()], &RFS).unwrap();
    assert!((r.value_si() - diameter).abs() <= 1e-12, "{:e}", r.value_si());
    assert!([0, 8, 19].contains(&r.form.peak_index), "{}", r.form.peak_index);
    assert_eq!((r.form.element, r.form.association), (FormElement::Line3d, FormAssociation::MinimumZone));
    assert_eq!((r.form.algorithm_id.as_str(), r.reduction.as_str()), ("fit.line3.mz@1.0.0", MEANS));
    assert_eq!((r.median_line.len(), r.stated_m, r.bonus.is_none()), (20, 1e-5, true));
    assert!(r.flags().is_empty());
    let FittedFeature::Line3 { d, .. } = r.form.reference else { panic!("{:?}", r.form.reference) };
    assert!((d[0] * 2.0 + d[1] - d[2] * 2.0).abs() / 3.0 > 1.0 - 1e-12, "{d:?}");
}

/// A straight median line has no width, whatever its direction.
#[test]
fn a_straight_line_has_no_width() {
    for d in [[0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.6, 0.0, 0.8]] {
        let line: Vec<Point> = (0..20).map(|i| d.map(|x| 0.025 + 0.01 * f64::from(i) * x)).collect();
        for fit in ["fit.line3.mz@1.0.0", "fit.line3.ls@1.0.0"] {
            let r = eval(&surface(&line), vec![reduce(MEANS), assoc(fit)], &RFS).unwrap();
            assert!((0.0..=1e-15).contains(&r.value_si()), "{d:?} {fit}: {:e}", r.value_si());
        }
    }
}

struct LsOnly;

impl FitProvider for LsOnly {
    fn mz_available(&self, _: FormElement) -> bool {
        false
    }
    fn fit_minimum_zone(&self, _: FormElement, _: &[Point]) -> Result<FitOutcome, FormError> {
        unreachable!()
    }
    fn fit_least_squares(&self, element: FormElement, points: &[Point]) -> Result<FitOutcome, FormError> {
        KrnFitProvider.fit_least_squares(element, points)
    }
}

/// AC-2: the value about the least-squares line is twice the largest distance from it.
#[test]
fn ac2_without_a_minimum_zone_the_value_is_an_upper_bound() {
    let (line, diameter) = bowed();
    let points = surface(&line);
    let r = with(&points, vec![reduce(MEANS), mz()], &RFS, &LsOnly).unwrap();
    assert_eq!(r.flags().into_iter().collect::<Vec<_>>(), ["conservative_upper_bound"]);
    let FittedFeature::Line3 { p, d } = r.form.reference else { panic!("{:?}", r.form.reference) };
    let distance = |q: &Point| {
        let w = [q[0] - p[0], q[1] - p[1], q[2] - p[2]];
        let along = w[0] * d[0] + w[1] * d[1] + w[2] * d[2];
        [0, 1, 2].map(|c| w[c] - along * d[c]).iter().map(|x| x * x).sum::<f64>().sqrt()
    };
    let all: Vec<f64> = r.median_line.iter().map(distance).collect();
    let most = all.iter().copied().fold(0.0, f64::max);
    assert!((r.value_si() - 2.0 * most).abs() <= 1e-16 && r.value_si() > diameter, "{:e}", r.value_si());
    assert!((all[r.form.peak_index] - most).abs() <= 1e-16);
    // Asked for, the least-squares line is the answer and not a fallback.
    let asked = eval(&points, vec![reduce(MEANS), assoc("fit.line3.ls@1.0.0")], &RFS).unwrap();
    assert_eq!((asked.value_si(), asked.flags().len()), (r.value_si(), 0));
}

/// AC-3: a pin 0.004 mm below its maximum material size.
#[test]
fn ac3_the_bonus_is_separate_from_the_stated_tolerance() {
    let points = surface(&bowed().0);
    let by_envelope = at_material(&[("actual_size_def", "envelope")]);
    let r = eval(&points, by_envelope.clone(), &pin(0.009996)).unwrap();
    let (_, b) = r.bonus.as_ref().unwrap();
    assert!((b.bonus_m - 4e-6).abs() <= 1e-17 && (b.total_m - 1.4e-5).abs() <= 1e-17, "{b:?}");
    assert_eq!((r.stated_m, b.stated_m, b.actual_def.as_str()), (1e-5, 1e-5, "envelope"));
    assert!(r.flags().is_empty());
    // The value is the same, and the bonus's flags are the result's.
    assert_eq!(r.value_si(), eval(&points, vec![reduce(MEANS), mz()], &RFS).unwrap().value_si());
    let over = eval(&points, by_envelope.clone(), &pin(0.0101)).unwrap();
    assert_eq!(over.flags().into_iter().collect::<Vec<_>>(), ["actual_beyond_material_limit"]);
    let capped = at_material(&[("actual_size_def", "envelope"), ("bonus_cap", "opposite_limit")]);
    let capped = eval(&points, capped, &pin(0.0098)).unwrap();
    assert!(
        (capped.bonus.as_ref().unwrap().1.bonus_m - 1e-4).abs() <= 1e-17 && capped.flags().contains("bonus_capped")
    );

    assert_eq!(eval(&points, vec![reduce(MEANS), mz()], &pin(0.009996)).unwrap_err().code(), "actual_size_undefined");
    assert_eq!(eval(&points, by_envelope.clone(), &pin(f64::NAN)).unwrap_err().code(), "bad_material_input");
    // Without a material condition nothing reads these parameters.
    assert_eq!(eval(&points, by_envelope.clone(), &RFS).unwrap_err().code(), "unsupported_step");
    let reducing = step(OperatorKind::Reduction, MEANS, &[("actual_size_def", Param::Token("envelope".to_owned()))]);
    assert_eq!(eval(&points, vec![reducing, mz()], &RFS).unwrap_err().code(), "unsupported_step");
    for material in [None, pin(0.009996).material] {
        let steps = if material.is_some() { by_envelope.clone() } else { vec![reduce(MEANS), mz()] };
        let zero = eval(&points, steps, &Tolerance { stated_m: -0.0, material }).unwrap();
        assert!(zero.stated_m.is_sign_positive());
    }
    for stated_m in [-1e-6, f64::NAN, f64::INFINITY] {
        let e = eval(&points, vec![reduce(MEANS), mz()], &Tolerance { stated_m, material: None }).unwrap_err();
        assert_eq!(e.code(), "bad_material_input", "{stated_m}");
    }
}

/// Pins and holes at both conditions, 0.03 mm away from them.
#[test]
fn the_bonus_is_that_of_the_feature_and_its_condition() {
    use MaterialCondition::{Lmc, Mmc};
    let points = surface(&bowed().0);
    let hole = matl::FeatureKind::Internal;
    let pin = matl::FeatureKind::External;
    for (kind, condition, mmc_size_m, lmc_size_m, actual, shown) in [
        (pin, Mmc, 0.010, 0.0099, 0.00997, ["external", "mmc"]),
        (pin, Lmc, 0.010, 0.0099, 0.00993, ["external", "lmc"]),
        (hole, Mmc, 0.0099, 0.010, 0.00993, ["internal", "mmc"]),
        (hole, Lmc, 0.0099, 0.010, 0.00997, ["internal", "lmc"]),
    ] {
        let material = Material { condition, kind, mmc_size_m, lmc_size_m, actual: ActualSize::new(actual) };
        let tolerance = Tolerance { stated_m: 1e-5, material: Some(material) };
        // The other name of the same parameter.
        let r = eval(&points, at_material(&[("actual_size", "local_two_point")]), &tolerance).unwrap();
        let (given, b) = r.bonus.as_ref().unwrap();
        assert!((b.bonus_m - 3e-5).abs() <= 1e-17 && b.flags.is_empty(), "{shown:?} {b:?}");
        assert_eq!((given, b.actual_def.as_str()), (&material, "local_two_point"));
        let CValue::Obj(o) = r.to_cvalue().unwrap() else { panic!() };
        let CValue::Obj(b) = &o["bonus"] else { panic!() };
        assert_eq!([&b["feature_kind"], &b["condition"]], shown.map(|s| CValue::Str(s.to_owned())).each_ref());
    }
}

/// The bonus reads each of its parameters once in a chain, whatever the step.
#[test]
fn a_parameter_of_the_bonus_is_given_once() {
    let points = surface(&bowed().0);
    let token = |s: &str| Param::Token(s.to_owned());
    let chain = |on_reduction: &[(&str, Param)], on_association: &[(&str, Param)]| {
        vec![
            step(OperatorKind::Reduction, MEANS, on_reduction),
            step(OperatorKind::Association, "syn.assoc.min_zone@0.1.0", on_association),
        ]
    };
    let code = |steps| eval(&points, steps, &pin(0.0098)).map_err(|e| e.to_string());
    let (size, cap, no_cap) = (token("envelope"), token("opposite_limit"), token("none"));
    let r = code(chain(&[("actual_size_def", size.clone())], &[("bonus_cap", cap.clone())])).unwrap();
    assert!(r.flags().contains("bonus_capped"));
    for (a, b) in [
        (vec![("actual_size_def", size.clone()), ("bonus_cap", cap)], vec![("bonus_cap", no_cap)]),
        (vec![("actual_size_def", size.clone())], vec![("actual_size_def", token("local_two_point"))]),
        (vec![("actual_size_def", size.clone())], vec![("actual_size", size.clone())]),
        (vec![("actual_size_def", size.clone()), ("actual_size", token("local_two_point"))], vec![]),
        // Nothing reads this one.
        (vec![("actual_size_def", size)], vec![("sections", Param::Int(20))]),
    ] {
        // The step with the second one, or with the unknown one.
        let step = if b.is_empty() { MEANS } else { "syn.assoc.min_zone@0.1.0" };
        assert_eq!(code(chain(&a, &b)).unwrap_err(), format!("unsupported_step{{{step}}}"), "{a:?} {b:?}");
    }
}

/// AC-4, REQ-004: what the derivation refuses, and what it derives beside a median line.
#[test]
fn ac4_a_failed_derivation_gives_no_value() {
    let points = surface(&bowed().0);
    let chain = || vec![reduce(MEANS), mz()];
    let refusal = |points: &[Point], steps| eval(points, steps, &RFS).unwrap_err().to_string();
    assert_eq!(refusal(&points[..8], chain()), "derivation_failed{too_few_sections}");
    assert_eq!(refusal(&points, vec![reduce("gps.derive.axis@1.0.0"), mz()]), "UNSUPPORTED{gps.derive.axis@1.0.0}");
    assert_eq!(refusal(&points, vec![mz()]), "no_reduction_in_chain");
    assert_eq!(refusal(&points, vec![reduce(AXIS), mz()]), "not_a_median_line{axis}");
    let mut bad = points.clone();
    bad[7][1] = f64::NAN;
    assert_eq!(refusal(&bad, chain()), "non_finite_input{points[7]}");
    let request = DeriveRequest { points: &points, feature_kind: FeatureKind::Width, nominal_direction: None };
    let chain = OperatorChain::new("default", chain()).unwrap();
    let e = evaluate_derived_line(&request, &chain, &registry(), &KrnFitProvider, &RFS).unwrap_err();
    assert_eq!(e.to_string(), "not_a_cylinder{width}");
}

/// A median line that rests on a local optimum gives a value that does.
#[test]
fn the_flag_of_the_derivation_is_kept() {
    let points = surface(&bowed().0);
    let r = eval(&points, vec![reduce(LOCAL), mz()], &RFS).unwrap();
    assert!(r.form.flags.is_empty());
    assert_eq!(r.flags().into_iter().collect::<Vec<_>>(), ["local_optimum_only"]);
}

/// So does one that is not proven the least: six points, about as long as they are wide.
#[test]
fn an_unproven_diameter_is_flagged() {
    let line = [[4., -2., -4.], [-3., 4., 2.], [-3., 1., -3.], [3., -3., 3.], [-3., 3., -6.], [0., -2., 4.]];
    let points = surface(&line.map(|p| p.map(|x| x / 128.0)));
    let r = eval(&points, vec![reduce(MEANS), mz()], &RFS).unwrap();
    assert!(r.form.flags.iter().any(|f| f.as_str() == "local_optimum_only"));
    assert!(r.flags().contains("local_optimum_only"));
}

/// A fit of another version than the one listed.
struct Newer;

impl FitProvider for Newer {
    fn mz_available(&self, element: FormElement) -> bool {
        KrnFitProvider.mz_available(element)
    }
    fn fit_minimum_zone(&self, element: FormElement, points: &[Point]) -> Result<FitOutcome, FormError> {
        let fit = KrnFitProvider.fit_minimum_zone(element, points)?;
        Ok(FitOutcome { algorithm_id: "fit.line3.mz@2.0.0".to_owned(), ..fit })
    }
    fn fit_least_squares(&self, _: FormElement, _: &[Point]) -> Result<FitOutcome, FormError> {
        unreachable!()
    }
}

/// A chain that names a fit gets that one or none.
#[test]
fn another_fit_than_the_named_one_is_refused() {
    let points = surface(&bowed().0);
    let e = with(&points, vec![reduce(MEANS), assoc("fit.line3.mz@1.0.0")], &RFS, &Newer).unwrap_err();
    assert_eq!(e.code(), "unsupported_step");
    assert!(with(&points, vec![reduce(MEANS), mz()], &RFS, &Newer).is_ok());
}

/// Every step carried out is accepted in its place, and no other.
#[test]
fn only_the_steps_carried_out_are_accepted() {
    let points = surface(&bowed().0);
    let part = || step(OperatorKind::Partition, "syn.partition.whole_feature@0.1.0", &[]);
    let all = |n| step(OperatorKind::Extraction, "syn.extract.all_points@0.1.0", &[("min_points", Param::Int(n))]);
    let last = || step(OperatorKind::Evaluation, "syn.eval.zone_diameter@0.1.0", &[]);
    let whole = eval(&points, vec![part(), all(80), reduce(MEANS), mz(), last()], &RFS).unwrap();
    assert_eq!(whole, eval(&points, vec![reduce(MEANS), assoc("fit.line3.mz@1.0.0")], &RFS).unwrap());
    assert!(eval(&points, vec![reduce(MEANS), assoc("syn.assoc.least_squares@0.1.0")], &RFS).is_ok());
    // The derivation checks its own parameters.
    for own in [
        ("sections", Param::Int(20)),
        ("criterion", Param::Token("least_squares".to_owned())),
        ("constrained", Param::Bool(true)),
        ("scale", Param::F64Bits(2.0_f64.to_bits())),
    ] {
        let reduction = step(OperatorKind::Reduction, MEANS, &[own]);
        assert!(eval(&points, vec![reduction, mz()], &RFS).is_ok());
    }
    // The fit has the criterion that its step states, whichever of the two steps it is.
    let fits = [("syn.assoc.min_zone@0.1.0", "minimum_zone"), ("syn.assoc.least_squares@0.1.0", "least_squares")];
    for (alg, criterion) in
        fits.into_iter().chain([("fit.line3.mz@1.0.0", "minimum_zone"), ("fit.line3.ls@1.0.0", "least_squares")])
    {
        for stated in ["minimum_zone", "least_squares"] {
            let fit = step(OperatorKind::Association, alg, &[("criterion", Param::Token(stated.to_owned()))]);
            let r = eval(&points, vec![reduce(MEANS), fit], &RFS);
            assert_eq!(
                r.map(|r| r.form.association.as_str()).map_err(|e| e.code()),
                if stated == criterion { Ok(criterion) } else { Err("unsupported_step") }
            );
        }
    }

    let code = |steps| eval(&points, steps, &RFS).unwrap_err().code();
    let filter = step(OperatorKind::Filtration, "syn.filter.gauss@0.1.0", &[]);
    assert_eq!(code(vec![filter, reduce(MEANS), mz()]), "unsupported_step");
    assert_eq!(code(vec![mz(), reduce(MEANS)]), "unsupported_step");
    assert_eq!(code(vec![reduce(MEANS), assoc("fit.line2.mz@1.0.0")]), "unsupported_step");
    assert_eq!(code(vec![reduce(MEANS), assoc("fit.line3.mz@1.1.0")]), "unsupported_step");
    assert_eq!(code(vec![reduce(MEANS)]), "association_unknown");
    assert_eq!(code(vec![all(81), reduce(MEANS), mz()]), "too_few_points");
    let least = |n| step(OperatorKind::Association, "syn.assoc.min_zone@0.1.0", &[("min_points", Param::Int(n))]);
    assert!(eval(&points, vec![reduce(MEANS), least(20)], &RFS).is_ok());
    assert_eq!(code(vec![reduce(MEANS), least(21)]), "too_few_points");
}

/// The canonical payload is pinned; CI runs this on every platform.
#[test]
fn the_payload_is_the_same_everywhere() {
    let digest = |r: &DerivedLinePayload| digest(&r.to_cvalue().unwrap()).unwrap().to_string();
    let points = surface(&bowed().0);
    let r = eval(&points, at_material(&[("actual_size_def", "envelope")]), &pin(0.009996)).unwrap();
    assert_eq!(digest(&r), "sha256:c9bab17de3fd1f46f148803d8c2a4359c4ca028273fdbdc3c3b8598bc055d763");

    // With flags of the derivation and of the bonus, which is capped and so is not the departure.
    let mut tolerance = pin(0.0097);
    let material = tolerance.material.as_mut().unwrap();
    material.actual = material.actual.with_local_optimum_only(true);
    let mut steps = at_material(&[("actual_size_def", "envelope"), ("bonus_cap", "opposite_limit")]);
    steps[1] = reduce(LOCAL);
    let r = eval(&points, steps, &tolerance).unwrap();
    let (_, bonus) = r.bonus.as_ref().unwrap();
    assert!(bonus.bonus_m < bonus.departure_m && bonus.flags.len() == 2, "{bonus:?}");
    assert_eq!(digest(&r), "sha256:ae8b69386a1ea3bfc86e9ac78122df8fdea15fe6f9cd77ca4330abce25c87f05");
}

/// Two points are always straight, so they are refused also where the chain is content with them.
#[test]
fn a_median_line_of_two_points_is_refused() {
    let points = surface(&bowed().0);
    for fit in ["syn.assoc.min_zone@0.1.0", "fit.line3.ls@1.0.0"] {
        let fit = step(OperatorKind::Association, fit, &[("min_points", Param::Int(2))]);
        let e = eval(&points, vec![reduce(ENDS), fit], &RFS).unwrap_err();
        assert_eq!(e, DerivedLineError::Form(FormError::TooFewPoints { required: 3, given: 2 }));
    }
}
