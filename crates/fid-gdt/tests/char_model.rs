//! Acceptance criteria of spec node GDT.CHAR.MODEL.TYPES (AC-2 .. AC-6). The fixtures come from the
//! independent Python reference `fixtures/gdt/model/make_fixtures.py`. The comparison with the
//! pinned QIF 3.0 schema (AC-1) is in `crates/fid-qif-gen/tests/gdt_char_model.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::error::{BusError, Detail, ValidationReason};
use fid_bus::unit::Normalised;
use fid_bus::validate::{Compiled, Hooks, RefLookup};
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_gdt::chars::model::enums::QIF_ENUMS;
use fid_gdt::chars::model::fcf::{max_segments, MAX_DATUMS};
use fid_gdt::chars::model::{
    json_schema, Characteristic, CharacteristicKind, Family, FeatureControlFrame, QifKind, SimultaneousGroup, Wire,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

type Set = BTreeSet<String>;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/gdt/model").join(name)).unwrap()
}

fn items(name: &str) -> Vec<CValue> {
    match parse(&fixture(name)).unwrap() {
        CValue::Arr(items) => items,
        _ => panic!("{name} is a list"),
    }
}

fn object(v: &CValue) -> &BTreeMap<String, CValue> {
    match v {
        CValue::Obj(m) => m,
        _ => panic!("not an object: {v:?}"),
    }
}

fn json(text: &str) -> CValue {
    parse(text.as_bytes()).unwrap()
}

fn with(v: &CValue, key: &str, value: CValue) -> CValue {
    let mut m = object(v).clone();
    m.insert(key.to_owned(), value);
    CValue::Obj(m)
}

fn geometric() -> impl Iterator<Item = QifKind> {
    QifKind::ALL.iter().copied().filter(|k| k.family() == Family::Geometric)
}

fn read_frame(text: &str) -> Result<FeatureControlFrame, String> {
    FeatureControlFrame::from_value(&json(text)).map_err(|e| e.to_string())
}

fn read_char(text: &str) -> Result<Characteristic, String> {
    Characteristic::from_value(&json(text)).map_err(|e| e.to_string())
}

// ------------------------------------------------------------------ AC-2

fn round_trip<T: Wire>(name: &str) -> Vec<T> {
    let read = |v: &CValue| T::from_value(v).unwrap_or_else(|e| panic!("{e}: {v:?}"));
    let values: Vec<T> = items(name).iter().map(read).collect();
    let again = CValue::Arr(values.iter().map(Wire::to_value).collect());
    assert_eq!(to_canonical_bytes(&again).unwrap(), fixture(name), "{name}");
    values
}

fn strings(v: &CValue, out: &mut Set) {
    match v {
        CValue::Str(t) => {
            out.insert(t.clone());
        }
        CValue::Arr(a) => a.iter().for_each(|v| strings(v, out)),
        CValue::Obj(m) => m.values().for_each(|v| strings(v, out)),
        _ => {}
    }
}

#[test]
fn ac2_fixtures_round_trip_byte_for_byte() {
    let frames: Vec<FeatureControlFrame> = round_trip("fcf_all_modifiers.json");
    for kind in geometric() {
        let of_kind = frames.iter().map(FeatureControlFrame::parts).filter(|f| f.symbol == kind);
        assert_eq!(of_kind.map(|f| f.segments.len()).max(), Some(max_segments(kind)), "{kind:?}");
    }
    let chars: Vec<Characteristic> = round_trip("characteristics.json");
    for kind in QifKind::ALL {
        assert!(chars.iter().any(|c| c.parts().kind == CharacteristicKind::Qif(*kind)), "{kind:?}");
    }
    round_trip::<SimultaneousGroup>("simultaneous_groups.json");

    let mut found = Set::new();
    for name in ["fcf_all_modifiers.json", "characteristics.json", "simultaneous_groups.json"] {
        items(name).iter().for_each(|v| strings(v, &mut found));
    }
    for (name, values) in QIF_ENUMS {
        assert!(values().iter().all(|v| found.contains(*v)), "a value of {name} is in no fixture");
    }
}

// ------------------------------------------------------------------ AC-3, REQ-004

#[test]
fn ac3_one_segment_too_many_is_refused() {
    let frames = items("fcf_all_modifiers.json");
    for kind in geometric() {
        let read = |v: &CValue| FeatureControlFrame::from_value(v).unwrap().into_parts();
        let of_kind = frames.iter().map(read).filter(|f| f.symbol == kind);
        let mut parts = of_kind.max_by_key(|f| f.segments.len()).unwrap();
        assert_eq!(parts.segments.len(), max_segments(kind), "{kind:?}");
        parts.segments.push(parts.segments.last().unwrap().clone());
        let e = FeatureControlFrame::new(parts).unwrap_err();
        assert_eq!((e.code(), e.to_string().as_str()), ("invalid_fcf", "invalid_fcf: composite_segment_limit"));
    }
}

#[test]
fn req004_structures_the_schema_forbids_are_refused() {
    let boxed = |inner: &str| format!(r#"{{"precedence":{{"known":"PRIMARY"}},"datum":{inner}}}"#);
    let frame = |datums: &str| {
        read_frame(&format!(
            r#"{{"symbol":"Symmetry","segments":[{{"tolerance":{{"text":"1","unit":"mm"}},"datums":[{datums}]}}]}}"#
        ))
    };
    let simple = |label: &str, more: &str| {
        format!(r#"{{"datum":{{"label":"{label}","material":"NONE","component":"ACTUAL"{more}}}}}"#)
    };
    let a = simple("A", "");
    let five = vec![boxed(&a); MAX_DATUMS].join(",");
    assert!(frame(&five).is_ok());
    assert_eq!(frame(&format!("{five},{}", boxed(&a))).unwrap_err(), "invalid_fcf: datum_limit");

    let both = r#","degrees_of_freedom":["X"],"iso_degrees_of_freedom":["Tx"]"#;
    let seven = r#","degrees_of_freedom":["X","Y","Z","U","V","W","X"]"#;
    let one = format!(r#"{{"compound":{{"members":[{a}]}}}}"#);
    for (inner, want) in [
        (simple("", ""), "invalid_fcf: datum_label"),
        (simple("A B", ""), "invalid_fcf: datum_label"),
        (simple(&"A".repeat(65), ""), "field_too_long: datum_label"),
        (simple("A", both), "invalid_fcf: alternatives_together"),
        (simple("A", seven), "invalid_fcf: degree_of_freedom_limit"),
        (one.clone(), "invalid_fcf: compound_datum_needs_two"),
        (format!(r#"{{"compound":{{"members":[{a},{one}]}}}}"#), "invalid_fcf: compound_datum_needs_two"),
        (
            format!(r#"{{"compound":{{"members":[{a},{{"nominal_feature":"f1"}}]}}}}"#),
            "invalid_characteristic: unknown_case at CompoundMember",
        ),
        (simple("A", r#","boundary":"MAXIMUM""#), "invalid_characteristic: unknown_member at DatumUse"),
        (simple("A", r#","degrees_of_freedom":[]"#), "invalid_characteristic: empty_list at degrees_of_freedom"),
    ] {
        assert_eq!(frame(&boxed(&inner)).unwrap_err(), want, "{inner}");
    }

    let flat = |segment: &str| read_frame(&format!(r#"{{"symbol":"Flatness","segments":[{segment}]}}"#)).unwrap_err();
    assert_eq!(flat(""), "invalid_characteristic: empty_list at segments");
    for (segment, want) in [
        ("{}", "invalid_fcf: no_tolerance"),
        (r#"{"tolerance":{"text":"1","unit":"deg"}}"#, "invalid_characteristic: not_a_length at unit"),
        (r#"{"tolerance":{"text":"1 mm","unit":"mm"}}"#, "invalid_characteristic: bad_number at quantity"),
        (r#"{"tolerance":{"text":"1","unit":"mm","v":1}}"#, "invalid_characteristic: needs_text_and_unit at quantity"),
        (r#"{"tolerance":1}"#, "invalid_characteristic: not_an_object at quantity"),
    ] {
        assert_eq!(flat(segment), want, "{segment}");
    }
    assert_eq!(read_frame(r#"{"symbol":"Flatness"}"#).unwrap_err(), "invalid_fcf: no_segment");
    assert_eq!(
        read_frame(r#"{"symbol":"Diameter","segments":[{}]}"#).unwrap_err(),
        "invalid_fcf: not_a_geometric_tolerance"
    );
}

// ------------------------------------------------------------------ AC-4

fn has_number(v: &CValue) -> bool {
    match v {
        CValue::Num(_) => true,
        CValue::Arr(a) => a.iter().any(has_number),
        CValue::Obj(m) => m.values().any(has_number),
        _ => false,
    }
}

#[test]
fn ac4_authored_numbers_stay_text() {
    let frame = read_frame(r#"{"symbol":"Flatness","segments":[{"tolerance":{"text":"0.050","unit":"mm"}}]}"#).unwrap();
    let tolerance = frame.parts().segments[0].tolerance.clone().unwrap();
    assert_eq!((tolerance.quantity().text(), tolerance.quantity().unit().symbol()), ("0.050", "mm"));
    for v in items("fcf_all_modifiers.json") {
        assert!(!has_number(&FeatureControlFrame::from_value(&v).unwrap().to_value()), "{v:?}");
    }
    // Only a payload, which belongs to another domain, may hold numbers.
    for v in items("characteristics.json") {
        let c = Characteristic::from_value(&v).unwrap();
        let foreign = matches!(c.parts().kind, CharacteristicKind::Extension(_));
        assert_eq!(has_number(&c.to_value()), foreign, "{v:?}");
    }
}

// ------------------------------------------------------------------ AC-5 and the characteristic's own rules

#[test]
fn ac5_an_extension_keeps_its_payload_and_needs_a_known_owner() {
    let payload = r#"[1.5,{"x":null},"t",true]"#;
    let ext = |owner: &str, kind: &str, version: &str| {
        let e = format!(r#""kind":"{kind}","owner":"{owner}","payload":{payload},"schema_version":"{version}""#);
        format!(r#"{{"definition":{{}},"id":"e1","kind":{{"extension":{{{e}}}}}}}"#)
    };
    let good = ext("scan.cmp", &"k".repeat(64), "1.2.3");
    let c = read_char(&good).unwrap();
    assert_eq!(to_canonical_bytes(&c.to_value()).unwrap(), good.as_bytes());
    let CharacteristicKind::Extension(e) = c.into_parts().kind else { panic!("extension") };
    assert_eq!(e.payload.into_inner(), json(payload));
    assert_eq!(read_char(&ext("scan.other", "k", "1.2.3")).unwrap_err(), "unknown_extension_owner");
    assert_eq!(read_char(&ext("scan.cmp", &"k".repeat(65), "1.2.3")).unwrap_err(), "field_too_long: extension_kind");
    assert!(read_char(&ext("scan.cmp", "", "1.2.3")).is_err());
    assert!(read_char(&ext("scan.cmp", "k", "1.2")).is_err());
}

#[test]
fn a_characteristic_agrees_with_its_kind() {
    let of = |kind: &str, definition: &str, more: &str| {
        let comma = if more.is_empty() { "" } else { "," };
        read_char(&format!(r#"{{"definition":{{{definition}}},"id":"c1","kind":{{"qif":"{kind}"}}{comma}{more}}}"#))
    };
    let frame = r#""fcf":{"segments":[{"tolerance":{"text":"1","unit":"mm"}}],"symbol":"Flatness"}"#;
    let size = |limits: &str| format!(r#""dimension":{{"limits":{limits}}}"#);
    let linear = size(r#"{"linear":{"as_limits":true,"max":{"text":"1","unit":"mm"}}}"#);
    let angular = size(r#"{"angular":{"as_limits":true,"min":{"text":"1","unit":"deg"}}}"#);
    for (kind, more) in [("Flatness", frame), ("Diameter", &linear), ("Angle", &angular), ("Thread", "")] {
        assert_eq!(of(kind, "", more).err(), None, "{kind}");
    }
    let empty = size(r#"{"linear":{"as_limits":true}}"#);
    let lost =
        size(r#"{"linear":{"as_limits":true,"max":{"text":"1","unit":"mm"},"min_dual":{"text":"1","unit":"in"}}}"#);
    let fit = size(r#"{"fit":{"form":"H","grade":"7","zone":"HOLE"}}"#);
    let controlled = linear.replacen("{", r#"{"controlled_radius":true,"#, 1);
    assert_eq!(of("Radius", "", &controlled).err(), None);
    let length = r#"{"length":{"text":"1","unit":"mm"}}"#;
    let flat_target = format!(r#"{frame},"nominal":{{"target":{length}}}"#);
    let dual = format!(r#"{linear},"nominal":{{"target":{length},"target_dual":{{"text":"1","unit":"in"}}}}"#);
    assert_eq!(of("Width", "", &dual).err(), None);
    let target = format!(r#"{linear},"nominal":{{"target":{{"angle":{{"text":"1","unit":"deg"}}}}}}"#);
    let twice = r#""ext_attrs":[{"name":"a","value":"1"},{"name":"a","value":"2"}]"#;
    let association = r#""toleranced_association":"C""#;
    let alternatives = format!(r#"{association},"reference_element":{{"association":"C","parameter":"P"}}"#);
    for (kind, definition, more, want) in [
        ("Flatness", "", "", "missing at fcf"),
        ("Parallelism", "", frame, "other_symbol at fcf"),
        ("Diameter", "", frame, "not_for_this_kind at fcf"),
        ("Diameter", "", "", "missing at dimension"),
        ("Thread", "", &linear, "not_for_this_kind at dimension"),
        ("Diameter", "", &angular, "other_quantity at limits"),
        ("Angle", "", &linear, "other_quantity at limits"),
        ("Diameter", "", &empty, "no_limit at limits"),
        ("Diameter", "", &lost, "dual_without_limit at limits"),
        ("Length", "", &fit, "fit_only_for_diameter at limits"),
        ("Diameter", "", &target, "not_for_this_kind at target"),
        ("Diameter", association, &linear, "not_for_this_kind at definition"),
        ("Flatness", &alternatives, frame, "alternatives at definition"),
        ("Thread", "", twice, "name_twice at ext_attrs"),
        ("UserDefinedMass", "", "", "missing at what_to_measure"),
        ("Thread", "", r#""what_to_measure":"x""#, "not_for_this_kind at what_to_measure"),
        ("Flatness", "", &flat_target, "not_for_this_kind at target"),
        ("LinearCoordinate", "", &dual, "not_for_this_kind at target_dual"),
        ("Diameter", "", &controlled, "not_for_this_kind at controlled_radius"),
    ] {
        assert_eq!(of(kind, definition, more).unwrap_err(), format!("invalid_characteristic: {want}"), "{kind}");
    }
}

// ------------------------------------------------------------------ AC-6

struct NoHooks;

impl Hooks for NoHooks {
    fn literal(&self, _: &str, _: &CValue) -> Result<Normalised, BusError> {
        Err(BusError::Validation(ValidationReason::UnitMismatch, Detail::new("no quantities")))
    }
    fn entity(&self, _: &str) -> RefLookup {
        RefLookup::Missing
    }
}

/// SHA-256 of each schema's canonical bytes, the same on every platform. A change of the wire
/// form changes these on purpose.
const SCHEMA_DIGESTS: [&str; 3] = [
    "sha256:5227ead5a932458737ef047c0361ff0d0b158d27bfe2a411c0c92f1fd8be1c5a",
    "sha256:00b7035c79122177644862d537d2c00c86239c7306e0749a15a2912da8d8e8f6",
    "sha256:d472cfa424a344570ceb64db2ad1e8d50d187da16d7c2d583cf499d15313a405",
];

#[test]
fn ac6_the_schemas_accept_the_fixtures_and_keep_their_bytes() {
    let schemas = [
        ("fcf_all_modifiers.json", json_schema::<FeatureControlFrame>("FeatureControlFrame")),
        ("characteristics.json", json_schema::<Characteristic>("Characteristic")),
        ("simultaneous_groups.json", json_schema::<SimultaneousGroup>("SimultaneousGroup")),
    ];
    for (name, schema) in &schemas {
        let compiled = Compiled::compile(schema).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        for v in items(name) {
            compiled.evaluate(&v, &NoHooks).unwrap_or_else(|f| panic!("{name}: {f:?} {v:?}"));
            assert!(compiled.evaluate(&with(&v, "extra", CValue::Null), &NoHooks).is_err(), "{name}");
        }
        assert!(compiled.evaluate(&CValue::Obj(BTreeMap::new()), &NoHooks).is_err(), "{name}");
    }
    let digests = schemas.map(|(_, s)| fid_canon::digest(&s).unwrap().to_string());
    assert_eq!(digests, SCHEMA_DIGESTS);
}
