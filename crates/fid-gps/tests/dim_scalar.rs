//! Kernel unit and fixture tests for `GDT.DIM.SCALAR` (`fid-gps::dim::scalar`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_gps::dim::scalar::{
    evaluate_minmax, evaluate_scalar, MinMaxStat, QuantityKind, ScalarElement, ScalarError, ScalarUnit,
    PROPERTY_REGISTRY,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const TOL: f64 = 1e-12;

fn fix(sub: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/gdt/dim").join(sub)
}

fn obj(v: &CValue) -> &BTreeMap<String, CValue> {
    match v {
        CValue::Obj(o) => o,
        _ => panic!("expected object"),
    }
}

fn arr(v: &CValue) -> &[CValue] {
    match v {
        CValue::Arr(a) => a,
        _ => panic!("expected array"),
    }
}

fn num(v: &CValue) -> f64 {
    match v {
        CValue::Num(n) => *n,
        _ => panic!("expected number"),
    }
}

#[test]
fn property_registry_is_strictly_sorted() {
    for w in PROPERTY_REGISTRY.windows(2) {
        let a = (w[0].element_kind, w[0].property);
        let b = (w[1].element_kind, w[1].property);
        assert!(a < b, "registry out of order: {a:?} >= {b:?}");
    }
}

fn st(v: &CValue) -> &str {
    match v {
        CValue::Str(s) => s,
        _ => panic!("expected string"),
    }
}

fn unit(s: &str) -> ScalarUnit {
    ScalarUnit::parse(s).unwrap()
}

fn elements(doc: &CValue) -> Vec<ScalarElement> {
    let e = obj(&obj(doc)["elements"]);
    let get = |kind: &str, name: &str| num(&obj(&e[kind])[name]);
    vec![
        ScalarElement::Cone { half_angle_rad: get("cone", "half_angle_rad"), length: get("cone", "length") },
        ScalarElement::Cylinder { length: get("cylinder", "length") },
        ScalarElement::Line { length: get("line", "length") },
        ScalarElement::Slot { length: get("slot", "length"), width: get("slot", "width") },
    ]
}

/// AC-1, AC-7: every registered property, in every unit it can be reported in.
#[test]
fn ac1_ac7_every_property_matches_in_every_unit() {
    let doc = fid_canon::parse(&std::fs::read(fix("scalar_props.json")).unwrap()).unwrap();
    let elements = elements(&doc);
    let mut seen = Vec::new();
    for case in arr(&obj(&doc)["cases"]) {
        let c = obj(case);
        let name = st(&c["property"]);
        let element = elements.iter().find(|e| name.starts_with(e.kind_str())).unwrap();
        let v = evaluate_scalar(element, name, unit(st(&c["unit"]))).unwrap();
        assert!((v.value_si - num(&c["value_si"])).abs() <= TOL, "{name}");
        let want = num(&c["value_authored"]);
        assert!((v.value_authored - want).abs() <= 4.0 * f64::EPSILON * want, "{name} {}", st(&c["unit"]));
        let bare = evaluate_scalar(element, name.split_once('.').unwrap().1, unit(st(&c["unit"]))).unwrap();
        assert_eq!(bare, v);
        seen.push((v.element_kind, v.property));
    }
    seen.dedup();
    let registered: Vec<_> = PROPERTY_REGISTRY.iter().map(|e| (e.element_kind, e.property)).collect();
    assert_eq!(seen, registered);
}

/// AC-2: anything outside the registry, including properties owned by other checks.
#[test]
fn ac2_unregistered_properties_are_refused() {
    let cyl = ScalarElement::Cylinder { length: 0.04 };
    for name in
        ["cylinder.colour", "cylinder.diameter", "cylinder.radius", "cone.half_angle", "", "cylinder.", ".length"]
    {
        assert_eq!(evaluate_scalar(&cyl, name, unit("mm")).unwrap_err().code(), "unknown_property", "{name}");
    }
}

/// AC-3: the unit decides the quantity kind for both checks.
#[test]
fn ac3_a_unit_of_another_kind_is_refused() {
    let cone = ScalarElement::Cone { half_angle_rad: 0.25, length: 0.03 };
    for (property, u) in [("half_angle", "mm"), ("half_angle", "1"), ("length", "deg")] {
        assert_eq!(evaluate_scalar(&cone, property, unit(u)).unwrap_err().code(), "quantity_kind_mismatch");
    }
    let e = evaluate_minmax(&[1.0], MinMaxStat::Max, QuantityKind::Length, unit("rad")).unwrap_err();
    assert_eq!(e.to_string(), "quantity_kind_mismatch{expected=length, got_unit=rad}");
    for u in ["furlong", "", "MM", "dms"] {
        assert_eq!(ScalarUnit::parse(u).unwrap_err().code(), "unknown_unit");
    }
}

/// REQ-006: values no element can have.
#[test]
fn impossible_elements_are_refused() {
    let cone = |half_angle_rad, length| ScalarElement::Cone { half_angle_rad, length };
    let half_pi = core::f64::consts::FRAC_PI_2;
    for (element, code) in [
        (cone(0.0, 1.0), "invalid_element"),
        (cone(-0.2, 1.0), "invalid_element"),
        (cone(half_pi, 1.0), "invalid_element"),
        (cone(0.2, -1.0), "invalid_element"),
        (ScalarElement::Cylinder { length: -1e-9 }, "invalid_element"),
        (ScalarElement::Line { length: 0.0 }, "invalid_element"),
        // Length and width the wrong way round.
        (ScalarElement::Slot { length: 0.006, width: 0.0254 }, "invalid_element"),
        (ScalarElement::Line { length: f64::NAN }, "nan_value"),
        (ScalarElement::Slot { length: 1.0, width: f64::INFINITY }, "non_finite"),
    ] {
        // The property asked for is valid in most of these; the element still is not.
        assert_eq!(element.validate().unwrap_err().code(), code, "{element:?}");
        assert_eq!(evaluate_scalar(&element, "length", unit("m")).unwrap_err().code(), code, "{element:?}");
    }
    assert!(ScalarElement::Slot { length: 0.01, width: 0.01 }.validate().is_ok());
    let huge = ScalarElement::Line { length: 1e307 };
    assert_eq!(evaluate_scalar(&huge, "length", unit("um")).unwrap_err().code(), "non_finite");
}

#[test]
fn ac4_minmax_set_with_ties_at_both_ends() {
    let doc = fid_canon::parse(&std::fs::read(fix("minmax_set.json")).unwrap()).unwrap();
    let o = obj(&doc);
    let vals: Vec<f64> = arr(&o["values"]).iter().map(num).collect();
    assert_eq!(vals.len(), 1000);
    assert_eq!((vals[173], vals[519]), (vals[842], vals[900]));

    for (statistic, key) in [
        (MinMaxStat::Min, "expected_min_si"),
        (MinMaxStat::Max, "expected_max_si"),
        (MinMaxStat::Range, "expected_range_si"),
    ] {
        let res = evaluate_minmax(&vals, statistic, QuantityKind::Length, unit("um")).unwrap();
        assert!((res.value_si - num(&o[key])).abs() <= TOL);
        assert!((res.value_authored - 1e6 * num(&o[key])).abs() <= 1e-9);
        assert_eq!(res.min_index, num(&o["expected_min_index"]) as u64);
        assert_eq!(res.max_index, num(&o["expected_max_index"]) as u64);
    }
}

/// Zeros of either sign tie, so the lowest index wins whatever the signs (REQ-003).
#[test]
fn signed_zeros_tie() {
    for set in [[0.0, -0.0], [-0.0, 0.0]] {
        let r = evaluate_minmax(&set, MinMaxStat::Range, QuantityKind::Dimensionless, unit("1")).unwrap();
        assert_eq!((r.min_index, r.max_index), (0, 0));
        assert_eq!([r.min_si, r.max_si, r.range_si, r.value_authored].map(f64::to_bits), [0; 4]);
    }
}

#[test]
fn ac5_empty_nan_and_infinite_sets() {
    let run = |set: &[f64]| evaluate_minmax(set, MinMaxStat::Min, QuantityKind::Length, unit("mm")).unwrap_err();
    assert_eq!(run(&[]), ScalarError::EmptyValueSet);
    assert_eq!(run(&[f64::NAN]), ScalarError::NanValue { index: Some(0) });
    assert_eq!(run(&[1.0, f64::NAN, 2.0]), ScalarError::NanValue { index: Some(1) });
    assert_eq!(run(&[1.0, 2.0, f64::NEG_INFINITY]), ScalarError::NonFinite { index: Some(2) });
    // A range beyond the f64 range is not a NaN in the data.
    assert_eq!(run(&[f64::MAX, f64::MIN]), ScalarError::NonFinite { index: None });
}
