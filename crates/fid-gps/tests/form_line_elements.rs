//! Kernel acceptance tests for `GDT.FORM.STRAIGHT.LINEEL`
//! (`fid_gps::form::straightness::line_elements`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{digest, parse, CValue};
use fid_fit::contract::FittedFeature;
use fid_gps::dmt::{AlgId, Operator, OperatorChain, OperatorKind, Param};
use fid_gps::form::straightness::line_elements::{
    evaluate_line_elements, LineElementError, LineElementPayload, LineElementSpec, LineElements, SkippedElement,
    CUT_LINE_ELEMENTS, MAX_LINE_ELEMENTS,
};
use fid_gps::form::{FitOutcome, FitProvider, FormElement, FormError, KrnFitProvider};
use std::cell::Cell;
use std::collections::BTreeMap;

const PLATE: &str = include_str!("../../../fixtures/gdt/form/straight_lines_planted.json");

type Point = [f64; 3];

struct Planted {
    index: i64,
    width: f64,
    contacts: Vec<usize>,
    points: Vec<usize>,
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

fn vec3(v: &CValue) -> Point {
    [0, 1, 2].map(|k| num(&arr(v)[k]))
}

fn plate() -> (Vec<Point>, Vec<Planted>) {
    let doc = parse(PLATE.as_bytes()).unwrap();
    let index = |v: &CValue| arr(v).iter().map(|i| num(i) as usize).collect();
    let elements = arr(&obj(&doc)["elements"]).iter().map(obj).map(|e| Planted {
        index: num(&e["index"]) as i64,
        width: num(&e["width_m"]),
        contacts: index(&e["contacts"]),
        points: index(&e["points"]),
    });
    (arr(&obj(&doc)["points"]).iter().map(vec3).collect(), elements.collect())
}

fn step(kind: OperatorKind, alg: &str, params: &[(&str, Param)]) -> Operator {
    let params = params.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect();
    Operator::new(kind, AlgId::parse(alg).unwrap(), params).unwrap()
}

fn mz() -> Operator {
    step(OperatorKind::Association, "syn.assoc.min_zone@0.1.0", &[])
}

fn m(v: f64) -> Param {
    Param::F64Bits(v.to_bits())
}

/// The cut of the fixture, with some parameters changed or (with `None`) left out.
fn cut(changes: &[(&'static str, Option<Param>)]) -> Operator {
    let third = 1.0 / 3.0;
    let mut params = BTreeMap::from([
        ("band_half_width", m(2.5e-4)),
        ("line_direction_x", m(2.0 * third)),
        ("line_direction_y", m(third)),
        ("line_direction_z", m(-2.0 * third)),
        ("origin_x", m(0.3)),
        ("origin_y", m(-0.2)),
        ("origin_z", m(0.15)),
        ("plane_normal_x", m(third)),
        ("plane_normal_y", m(2.0 * third)),
        ("plane_normal_z", m(2.0 * third)),
        ("range_end", Param::Int(5)),
        ("range_start", Param::Int(1)),
        ("spacing", m(0.002)),
    ]);
    for (name, value) in changes {
        match value {
            Some(v) => params.insert(name, v.clone()),
            None => params.remove(name),
        };
    }
    let params: Vec<_> = params.into_iter().collect();
    step(OperatorKind::Extraction, CUT_LINE_ELEMENTS, &params)
}

fn chain(steps: Vec<Operator>) -> OperatorChain {
    OperatorChain::new("default", steps).unwrap()
}

fn on(points: &[Point], steps: Vec<Operator>) -> Result<LineElementPayload, LineElementError> {
    evaluate_line_elements(points, &chain(steps), &KrnFitProvider)
}

fn refusal(changes: &[(&'static str, Option<Param>)]) -> String {
    on(&plate().0, vec![cut(changes), mz()]).unwrap_err().to_string()
}

#[test]
fn ac1_elements_have_their_planted_widths() {
    let (points, planted) = plate();
    let r = on(&points, vec![cut(&[]), mz()]).unwrap();
    assert!((r.value_si - 6e-6).abs() <= 1e-12, "{:e}", r.value_si);
    assert_eq!((r.attaining_element, r.elements.len(), r.skipped_elements.len()), (3, 5, 0));
    for (e, want) in r.elements.iter().zip(&planted) {
        assert!((e.form.value_si - want.width).abs() <= 1e-12, "{}: {:e}", e.index, e.form.value_si);
        assert_eq!((e.index, e.points), (want.index, want.points.len()));
        assert!(want.contacts.contains(&e.form.peak_index) && want.contacts.contains(&e.form.valley_index));
        assert_eq!(e.form.algorithm_id, "fit.line2.mz@1.0.0");
    }
    assert_eq!(r.worst().unwrap().form.value_si, r.value_si);
    assert!(r.flags().is_empty());
}

/// REQ-001: the points of each element, and where they are in its plane.
#[test]
fn points_are_assigned_by_distance_and_keep_their_place() {
    let (points, planted) = plate();
    let spec = LineElementSpec::from_chain(&chain(vec![cut(&[]), mz()])).unwrap();
    let (u, v) = spec.axes().unwrap();
    let elements = LineElements::new(&points, spec).unwrap();
    assert_eq!(elements.indices(), 1..=5);
    for (index, want) in elements.indices().zip(&planted) {
        let element = elements.cut(index);
        assert_eq!(element.point_indices, want.points);
        for (p, &i) in element.points.iter().zip(&element.point_indices) {
            // Back in space, the point differs only along the normal, by at most the band.
            let back = [0, 1, 2].map(|c| spec.origin[c] + p[0] * u[c] + p[1] * v[c]);
            let off = [0, 1, 2].map(|c| points[i][c] - back[c]);
            let along = (0..3).map(|c| off[c] * spec.plane_normal[c]).sum::<f64>();
            assert!((along - 0.002 * index as f64).abs() <= 2.5e-4);
            assert!((0..3).all(|c| (off[c] - along * spec.plane_normal[c]).abs() <= 1e-15));
            assert_eq!(p[2], 0.0);
        }
    }
}

/// A point at exactly the band half-width belongs to the element; one just outside does not.
#[test]
fn the_band_includes_its_edge() {
    let unit = |x: &'static str, v: f64| (x, Some(m(v)));
    let spec = |band: f64| {
        let changes = [
            unit("plane_normal_x", 0.0),
            unit("plane_normal_y", 1.0),
            unit("plane_normal_z", 0.0),
            unit("line_direction_x", 1.0),
            unit("line_direction_y", 0.0),
            unit("line_direction_z", 0.0),
            unit("origin_x", 0.0),
            unit("origin_y", 0.0),
            unit("origin_z", 0.0),
            unit("spacing", 1.0),
            unit("band_half_width", band),
        ];
        LineElementSpec::from_chain(&chain(vec![cut(&changes), mz()])).unwrap()
    };
    let points = [[0.0, 1.0, 0.0], [1.0, 1.25, 0.0], [2.0, 0.75, 0.0], [3.0, 1.250_000_1, 0.0], [4.0, 2.0, 0.0]];
    let elements = LineElements::new(&points, spec(0.25)).unwrap();
    assert_eq!(elements.cut(1).point_indices, [0, 1, 2]);
    assert_eq!(elements.cut(2).point_indices, [4]);
    // Overlapping bands: a point can belong to two elements.
    let elements = LineElements::new(&points, spec(0.75)).unwrap();
    assert_eq!(elements.cut(1).point_indices, [0, 1, 2, 3]);
    assert_eq!(elements.cut(2).point_indices, [1, 3, 4]);
}

/// AC-2, REQ-003: element 5 keeps one point in a narrow band.
#[test]
fn ac2_an_element_with_too_few_points_is_skipped_and_flagged() {
    let (points, _) = plate();
    let r = on(&points, vec![cut(&[("band_half_width", Some(m(5e-5)))]), mz()]).unwrap();
    assert_eq!(r.skipped_elements, [SkippedElement { index: 5, required: 3, given: 1 }]);
    assert_eq!(r.elements.iter().map(|e| e.index).collect::<Vec<_>>(), [1, 2, 3, 4]);
    assert_eq!((r.attaining_element, r.flags()), (3, vec!["elements_skipped"]));

    // The chain may ask for more points than a line needs.
    let many = cut(&[("min_points", Some(Param::Int(31)))]);
    assert_eq!(on(&points, vec![many, mz()]).unwrap_err(), LineElementError::NoLineElements);
    let enough = cut(&[("min_points", Some(Param::Int(30)))]);
    assert!(on(&points, vec![enough, mz()]).unwrap().skipped_elements.is_empty());
    // Elements beside the plate have no points at all.
    let beside = cut(&[("range_start", Some(Param::Int(6))), ("range_end", Some(Param::Int(9)))]);
    assert_eq!(on(&points, vec![beside, mz()]).unwrap_err().to_string(), "no_line_elements");
}

/// AC-3, REQ-004: every parameter is required, and nothing else is accepted.
#[test]
fn ac3_a_missing_or_impossible_parameter_is_named() {
    for param in ["spacing", "band_half_width", "range_start", "range_end"] {
        assert_eq!(refusal(&[(param, None)]), format!("extraction_params_missing{{param: {param}}}"));
    }
    for vector in ["plane_normal", "origin", "line_direction"] {
        for axis in ["x", "y", "z"] {
            let name: &'static str = format!("{vector}_{axis}").leak();
            assert_eq!(refusal(&[(name, None)]), format!("extraction_params_missing{{param: {name}}}"));
        }
    }
    let count = |n| ("count", Some(Param::Int(n)));
    let (no_start, no_end) = (("range_start", None), ("range_end", None));
    assert_eq!(refusal(&[no_start.clone(), no_end.clone()]), "extraction_params_missing{param: count_or_range}");
    let invalid = |param: &str| format!("extraction_param_invalid{{param: {param}}}");
    assert_eq!(refusal(&[count(5)]), invalid("count_or_range"));
    for n in [0, -1, MAX_LINE_ELEMENTS + 1] {
        assert_eq!(refusal(&[count(n), no_start.clone(), no_end.clone()]), invalid("count_or_range"), "{n}");
    }
    assert_eq!(refusal(&[("range_end", Some(Param::Int(0)))]), invalid("count_or_range"));
    for n in [i64::MIN, i64::MAX] {
        assert_eq!(refusal(&[("range_start", Some(Param::Int(n)))]), invalid("range_start"));
    }
    for (param, value) in [("spacing", 0.0), ("spacing", -0.002), ("spacing", 1e308), ("band_half_width", 0.0)] {
        assert_eq!(refusal(&[(param, Some(m(value)))]), invalid(param), "{value}");
    }
    assert_eq!(refusal(&[("spacing", Some(Param::Token("fine".to_owned())))]), invalid("spacing"));

    assert_eq!(refusal(&[("plane_normal_x", Some(m(0.3)))]), "non_unit_direction{param: plane_normal}");
    assert_eq!(refusal(&[("line_direction_x", Some(m(0.7)))]), "non_unit_direction{param: line_direction}");
    let along_normal = [("line_direction_x", 1.0), ("line_direction_y", 2.0), ("line_direction_z", 2.0)];
    assert_eq!(refusal(&along_normal.map(|(n, v)| (n, Some(m(v / 3.0))))), invalid("line_direction"));

    // The limits themselves are accepted.
    let near = [("line_direction_x", 1.0), ("line_direction_y", 2.0), ("line_direction_z", 2.0)];
    let leaning = |sine: f64| {
        let toward = [2.0, 1.0, -2.0];
        let d = [0, 1, 2].map(|c| ((1.0 - sine * sine).sqrt() * near[c].1 + sine * toward[c]) / 3.0);
        cut(&[0, 1, 2].map(|c| (near[c].0, Some(m(d[c])))))
    };
    let read = |cut: Operator| LineElementSpec::from_chain(&chain(vec![cut, mz()]));
    assert!(read(leaning(1.01e-3)).is_ok() && read(leaning(0.99e-3)).is_err());
    let ranged = |first, last| cut(&[("range_start", Some(Param::Int(first))), ("range_end", Some(Param::Int(last)))]);
    assert_eq!(read(ranged(-1_000_000, -999_745)).unwrap().range, (-1_000_000, -999_745));
    assert!(read(ranged(999_745, 1_000_000)).is_ok());
    assert!(read(ranged(999_746, 1_000_001)).is_err() && read(ranged(-1_000_001, -999_900)).is_err());
    let long = |e: f64| {
        cut(&[
            ("plane_normal_x", Some(m(1.0 / 3.0 * (1.0 + e)))),
            ("plane_normal_y", Some(m(2.0 / 3.0 * (1.0 + e)))),
            ("plane_normal_z", Some(m(2.0 / 3.0 * (1.0 + e)))),
        ])
    };
    let n = read(long(0.9e-9)).unwrap().plane_normal;
    assert!((n.iter().map(|x| x * x).sum::<f64>() - 1.0).abs() <= 1e-15);
    assert_eq!(read(long(1.1e-9)).unwrap_err().code(), "non_unit_direction");

    // No cut at all, no fit, and steps this leaf does not carry out.
    let points = plate().0;
    assert_eq!(on(&points, vec![mz()]).unwrap_err().code(), "extraction_params_missing");
    assert_eq!(on(&points, vec![cut(&[])]).unwrap_err().to_string(), "association_unknown{none}");
    let spaced = step(OperatorKind::Association, "syn.assoc.min_zone@0.1.0", &[("spacing", m(0.002))]);
    assert_eq!(on(&points, vec![cut(&[]), spaced]).unwrap_err().code(), "unsupported_step");
    let filter = step(OperatorKind::Filtration, "syn.filter.gauss@0.1.0", &[]);
    assert_eq!(on(&points, vec![cut(&[]), filter, mz()]).unwrap_err().code(), "unsupported_step");
    assert_eq!(refusal(&[("extra", Some(Param::Int(1)))]), format!("unsupported_step{{{CUT_LINE_ELEMENTS}}}"));
}

/// Every step this leaf carries out is accepted, each in its place.
#[test]
fn the_steps_carried_out_are_accepted() {
    let (points, _) = plate();
    let part = || step(OperatorKind::Partition, "syn.partition.whole_feature@0.1.0", &[]);
    let ls = || step(OperatorKind::Association, "syn.assoc.least_squares@0.1.0", &[]);
    let eval = || step(OperatorKind::Evaluation, "syn.eval.peak_to_valley@0.1.0", &[]);
    let whole = on(&points, vec![part(), cut(&[]), mz(), eval()]).unwrap();
    assert_eq!(whole, on(&points, vec![cut(&[]), mz()]).unwrap());
    let by_ls = on(&points, vec![part(), cut(&[]), ls(), eval()]).unwrap();
    assert_eq!(by_ls.elements[0].form.algorithm_id, "fit.line2.ls@1.0.0");
    assert!(by_ls.value_si > whole.value_si);
    for steps in [vec![cut(&[]), part(), mz()], vec![cut(&[]), eval(), mz()], vec![mz(), cut(&[])]] {
        assert_eq!(on(&points, steps).unwrap_err().code(), "unsupported_step");
    }
}

/// A flat plate at any height has perfectly straight elements, as many as the limit allows.
#[test]
fn perfectly_straight_elements_have_no_width() {
    let length = |n: &'static str, v: f64| (n, Some(m(v)));
    let along_x = |count: i64| {
        cut(&[
            length("plane_normal_x", 0.0),
            length("plane_normal_y", 1.0),
            length("plane_normal_z", 0.0),
            length("line_direction_x", 1.0),
            length("line_direction_y", 0.0),
            length("line_direction_z", 0.0),
            length("origin_x", 0.0),
            length("origin_y", 0.0),
            length("origin_z", 0.0),
            ("count", Some(Param::Int(count))),
            ("range_start", None),
            ("range_end", None),
        ])
    };
    for height in [0.0, 0.025, 0.05, 0.1, 0.2, 1.0 / 3.0] {
        let points: Vec<Point> =
            (0..MAX_LINE_ELEMENTS * 6).map(|i| [(i % 6) as f64 * 0.01, (i / 6) as f64 * 0.002, height]).collect();
        let r = on(&points, vec![along_x(MAX_LINE_ELEMENTS), mz()]).unwrap();
        assert_eq!((r.value_si, r.elements.len(), r.skipped_elements.len()), (0.0, MAX_LINE_ELEMENTS as usize, 0));
        assert!(r.flags().is_empty());
    }
}

/// Element 0 is at the origin, and `count` starts there.
#[test]
fn a_count_numbers_the_elements_from_zero() {
    let (points, _) = plate();
    let counted = cut(&[("count", Some(Param::Int(6))), ("range_start", None), ("range_end", None)]);
    let r = on(&points, vec![counted, mz()]).unwrap();
    assert_eq!(r.skipped_elements, [SkippedElement { index: 0, required: 3, given: 0 }]);
    assert_eq!((r.attaining_element, r.elements.len()), (3, 5));
    // From the other side the same planes have negative indices.
    let flip = |n: &'static str, v: f64| (n, Some(m(v / 3.0)));
    let back = cut(&[
        flip("plane_normal_x", -1.0),
        flip("plane_normal_y", -2.0),
        flip("plane_normal_z", -2.0),
        ("range_start", Some(Param::Int(-5))),
        ("range_end", Some(Param::Int(-1))),
    ]);
    let r = on(&points, vec![back, mz()]).unwrap();
    assert_eq!((r.attaining_element, r.elements.len(), r.elements[0].index), (-3, 5, -5));
}

/// `line_direction` sets the coordinates only.
#[test]
fn values_do_not_depend_on_the_line_direction() {
    let (points, _) = plate();
    let straight = on(&points, vec![cut(&[]), mz()]).unwrap();
    // Turned by 30 degrees in the plane, and leaning out of it.
    let (d, h, n) = ([2.0, 1.0, -2.0], [2.0, -2.0, 1.0], [1.0, 2.0, 2.0]);
    let turned = [0, 1, 2].map(|c| (0.75_f64.sqrt() * d[c] + 0.5 * h[c]) / 3.0);
    let leaning = [0, 1, 2].map(|c| (0.8 * turned[c]) + 0.6 * n[c] / 3.0);
    for direction in [turned, leaning] {
        let set = |c: usize, name: &'static str| (name, Some(m(direction[c])));
        let turned = cut(&[set(0, "line_direction_x"), set(1, "line_direction_y"), set(2, "line_direction_z")]);
        let r = on(&points, vec![turned, mz()]).unwrap();
        for (a, b) in r.elements.iter().zip(&straight.elements) {
            assert!((a.form.value_si - b.form.value_si).abs() <= 1e-15, "{}", a.index);
            assert_eq!(a.points, b.points);
        }
    }
}

/// REQ-002: the first of equal elements attains the value. The flag of one element (here the second)
/// is one of the whole, and a fit of another version than the chain names is refused.
#[test]
fn the_first_of_equal_elements_is_reported() {
    struct Same(Cell<u32>, &'static str);
    impl FitProvider for Same {
        fn mz_available(&self, _: FormElement) -> bool {
            true
        }
        fn fit_minimum_zone(&self, element: FormElement, points: &[Point]) -> Result<FitOutcome, FormError> {
            assert_eq!(element, FormElement::Line2d);
            self.0.set(self.0.get() + 1);
            Ok(FitOutcome {
                reference: FittedFeature::Line2 { p: [0.0, 0.0], d: [1.0, 0.0] },
                signed_residuals: vec![0.0; points.len()],
                active_zone_width: Some(1e-6),
                algorithm_id: self.1.to_owned(),
                local_optimum_only: self.0.get() == 2,
            })
        }
        fn fit_least_squares(&self, _: FormElement, _: &[Point]) -> Result<FitOutcome, FormError> {
            unreachable!()
        }
    }
    let (points, _) = plate();
    let r = evaluate_line_elements(&points, &chain(vec![cut(&[]), mz()]), &Same(Cell::new(0), "fit.line2.mz@1.0.0"))
        .unwrap();
    assert_eq!((r.value_si, r.attaining_element), (1e-6, 1));
    assert_eq!(r.flags(), ["local_optimum_only"]);
    let named = chain(vec![cut(&[]), step(OperatorKind::Association, "fit.line2.mz@1.0.0", &[])]);
    let e = evaluate_line_elements(&points, &named, &Same(Cell::new(0), "fit.line2.mz@1.1.0")).unwrap_err();
    assert_eq!(e.code(), "unsupported_step");
}

/// AC-4: without a minimum zone every element is a flagged least-squares value, never smaller.
#[test]
fn ac4_a_fallback_is_flagged_on_every_element() {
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
    let (points, planted) = plate();
    let r = evaluate_line_elements(&points, &chain(vec![cut(&[]), mz()]), &LsOnly).unwrap();
    for (e, want) in r.elements.iter().zip(&planted) {
        let flags: Vec<_> = e.form.flags.iter().map(|f| f.as_str()).collect();
        assert_eq!(flags, ["conservative_upper_bound"]);
        assert!(e.form.value_si >= want.width - 1e-15, "{}: {:e}", e.index, e.form.value_si);
    }
    assert_eq!(r.flags(), ["conservative_upper_bound"]);
    // Asked for by name, the least-squares fit is the answer and not a fallback.
    let ls = step(OperatorKind::Association, "fit.line2.ls@1.0.0", &[]);
    assert!(on(&points, vec![cut(&[]), ls]).unwrap().flags().is_empty());
}

#[test]
fn a_fault_in_an_element_names_it() {
    let (mut points, planted) = plate();
    let first = points[planted[1].points[0]];
    for &i in &planted[1].points {
        points[i] = first;
    }
    let e = on(&points, vec![cut(&[]), mz()]).unwrap_err();
    assert!(matches!(e, LineElementError::Element { element: 2, .. }), "{e}");
    assert_eq!((e.code(), e.to_string().starts_with("line element 2: ")), ("fit_refused", true));
    points[0][1] = f64::NAN;
    assert_eq!(on(&points, vec![cut(&[]), mz()]).unwrap_err().code(), "nan_input");
}

/// AC-5: the canonical payload is pinned; CI runs this on every platform.
#[test]
fn ac5_the_payload_is_the_same_everywhere() {
    const OUTPUT_PIN: &str = "sha256:cc23146257ac5bf828f76279a772270254007ca0b090a4afda7873240dcfd96c";
    let (points, _) = plate();
    let r = on(&points, vec![cut(&[("band_half_width", Some(m(5e-5)))]), mz()]).unwrap();
    let all = CValue::Arr(vec![r.to_cvalue().unwrap(), r.summary()]);
    assert_eq!(digest(&all).unwrap().to_string(), OUTPUT_PIN);
}
