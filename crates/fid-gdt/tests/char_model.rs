//! Acceptance criteria of spec node GDT.CHAR.MODEL.TYPES (AC-2 .. AC-6). The fixtures come from the
//! independent Python reference `fixtures/gdt/model/make_fixtures.py`. The comparison with the
//! pinned QIF 3.0 schema (AC-1) is in `crates/fid-qif-gen/tests/gdt_char_model.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::error::{BusError, Detail, ValidationReason};
use fid_bus::unit::Normalised;
use fid_bus::validate::{Compiled, Hooks, RefLookup};
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_gdt::chars::model::charac::{ExtAttribute, Nominal};
use fid_gdt::chars::model::enums::QIF_ENUMS;
use fid_gdt::chars::model::fcf::{
    max_segments, CompoundDatum, CompoundMember, DatumTarget, MAX_COMPOUND_DEPTH, MAX_DATUMS,
};
use fid_gdt::chars::model::{
    json_schema, Characteristic, CharacteristicKind, DatumRefLabel, Decimal, ExtKind, Family, FeatureControlFrame,
    Length, Note, Payload, PlainDecimal, QifKind, SimultaneousGroup, Text, Wire, MAX_LIST,
};
use fid_geo_frame::units::{AuthoredQuantity, Unit};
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
        (simple("A/B", ""), "invalid_fcf: datum_label"),
        (simple("A", both), "invalid_fcf: alternatives_together"),
        (
            simple(
                "A",
                &seven
                    .replace("degrees", "iso_degrees")
                    .replace(r#"["#, r#"["Tx","#)
                    .replace(r#""X","Y","Z","U","V","W","X""#, r#""Ty","Tz","Rx","Ry","Rz","Tx""#),
            ),
            "invalid_fcf: degree_of_freedom_limit",
        ),
        (format!(r#"{{"compound":{{"members":[{a},{}]}}}}"#, simple("B", both)), "invalid_fcf: alternatives_together"),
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

    // Every datum box and every segment is checked.
    let two = format!("{},{}", boxed(&a), boxed(&simple("B", both)));
    assert_eq!(frame(&two).unwrap_err(), "invalid_fcf: alternatives_together");
    let plain = r#"{"tolerance":{"text":"1","unit":"mm"}}"#;
    for at in 0..4 {
        let mut segments = [plain; 4];
        segments[at] = r#"{"tolerance":{"text":"1","unit":"mm"},"not_convex":true}"#;
        let e = read_frame(&format!(r#"{{"symbol":"PointProfile","segments":[{}]}}"#, segments.join(",")));
        assert_eq!(e.unwrap_err(), "invalid_fcf: member_not_for_this_tolerance", "segment {at}");
    }

    // What QIF fixes: a spherical zone has three dimensions, a basic size is `BASIC`.
    let sphere = |d: &str| {
        let zone = format!(r#""zone_shape":{{"spherical":{{"dimensionality":"{d}"}}}}"#);
        let segment = format!(r#"{{"tolerance":{{"text":"1","unit":"mm"}},"material":"NONE",{zone}}}"#);
        read_frame(&format!(r#"{{"symbol":"Position","segments":[{segment}]}}"#))
    };
    assert_eq!(sphere("THREEDIMENSIONAL").err(), None);
    assert_eq!(sphere("TWODIMENSIONAL").unwrap_err(), "invalid_characteristic: unknown_value at ThreeDimensional");
    let basic = |v: &str| frame(&boxed(&simple("A", &format!(r#","simulator_size":{{"basic":"{v}"}}"#))));
    assert_eq!(basic("BASIC").err(), None);
    assert_eq!(basic("BSC").unwrap_err(), "invalid_characteristic: unknown_value at BasicSize");

    let flat = |segment: &str| read_frame(&format!(r#"{{"symbol":"Flatness","segments":[{segment}]}}"#)).unwrap_err();
    assert_eq!(flat(""), "invalid_characteristic: empty_list at segments");
    for (segment, want) in [
        ("{}", "invalid_fcf: no_tolerance"),
        (r#"{"tolerance":{"text":"1","unit":"deg"}}"#, "invalid_characteristic: not_a_length at unit"),
        (r#"{"tolerance":{"text":"1 mm","unit":"mm"}}"#, "invalid_characteristic: bad_number at quantity"),
        (r#"{"tolerance":{"text":"1","unit":"mm","v":1}}"#, "invalid_characteristic: needs_text_and_unit at quantity"),
        (r#"{"tolerance":{"text":"1e-3","unit":"mm"}}"#, "invalid_characteristic: exponent at quantity"),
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

/// Compound datums nested `depth` deep.
fn nested(depth: usize) -> CompoundDatum {
    let mut v = json(r#"{"members":[{"datum":{"component":"ACTUAL","label":"A","material":"NONE"}}]}"#);
    let leaf = match &object(&v)["members"] {
        CValue::Arr(m) => m[0].clone(),
        _ => panic!("members"),
    };
    v = with(&v, "members", CValue::Arr(vec![leaf.clone(), leaf.clone()]));
    for _ in 1..depth {
        let inner = CValue::Obj([("compound".to_owned(), v)].into());
        v = CValue::Obj([("members".to_owned(), CValue::Arr(vec![inner, leaf.clone()]))].into());
    }
    CompoundDatum::from_value(&v).unwrap()
}

/// What a constructor accepts can be read back, so it refuses what the reader would.
#[test]
fn req004_constructors_and_readers_have_the_same_limits() {
    let runout = r#"{"symbol":"TotalRunout","segments":[{"tolerance":{"text":"1","unit":"mm"},"datums":[
        {"precedence":{"known":"PRIMARY"},"datum":{"nominal_feature":"f1"}}]}]}"#;
    let with_compound = |c: CompoundDatum| {
        let mut parts = read_frame(runout).unwrap().into_parts();
        parts.segments[0].datums[0].datum = DatumTarget::Compound(c);
        FeatureControlFrame::new(parts).map_err(|e| e.to_string())
    };
    let again = |f: &FeatureControlFrame| {
        FeatureControlFrame::from_value(&parse(&to_canonical_bytes(&f.to_value()).unwrap()).unwrap()).unwrap()
    };
    let deepest = with_compound(nested(MAX_COMPOUND_DEPTH)).unwrap();
    assert_eq!(again(&deepest), deepest);
    let schema = Compiled::compile(&json_schema::<FeatureControlFrame>("f")).unwrap();
    assert!(schema.evaluate(&deepest.to_value(), &NoHooks).is_ok());
    let deep = with_compound(nested(MAX_COMPOUND_DEPTH + 1));
    assert_eq!(deep.unwrap_err(), "invalid_fcf: compound_datum_too_deep");

    let mut wide = nested(1);
    wide.members = vec![wide.members[0].clone(); MAX_LIST];
    let widest = with_compound(wide.clone()).unwrap();
    assert_eq!(again(&widest), widest);
    wide.members.push(wide.members[0].clone());
    let too_wide = CompoundDatum { members: vec![CompoundMember::Compound(wide); 2], reduced: None };
    assert_eq!(with_compound(too_wide).unwrap_err(), "invalid_characteristic: list_too_long at members");

    let mut c = read_char(r#"{"definition":{},"id":"c1","kind":{"qif":"Thread"}}"#).unwrap().into_parts();
    let attribute = ExtAttribute { name: Text::parse("a").unwrap(), value: None };
    c.ext_attrs = vec![attribute; MAX_LIST + 1];
    let e = Characteristic::new(c.clone()).unwrap_err();
    assert_eq!(e.to_string(), "invalid_characteristic: list_too_long at ext_attrs");
    c.ext_attrs.pop();
    assert!(Characteristic::new(c.clone()).is_ok());
    let reference = fid_gdt::drf::datum::RefId::parse("f").unwrap();
    c.nominal = Some(Nominal { features: vec![reference; MAX_LIST + 1], ..Nominal::default() });
    assert!(Characteristic::new(c).is_err());
}

#[test]
fn texts_and_numbers_are_checked() {
    for bad in ["", "a\nb", "a\tb", "\u{7f}", "\u{9b}", "\u{fffe}", "\u{ffff}"] {
        assert!(Text::parse(bad).is_err() && ExtKind::parse(bad).is_err(), "{bad:?}");
    }
    for bad in ["", "a\rb", "\0", "\u{1b}[0m", "\u{85}", "\u{ffff}"] {
        assert!(Note::parse(bad).is_err(), "{bad:?}");
    }
    assert!(Note::parse("a\n\tb").is_ok() && Text::parse("Ø 10 ± 0.1 \u{1F4CF}").is_ok());
    for ok in ["A", "A-B", "a1.2_", "Ä", "基準", "A:1", "\u{10000}"] {
        assert!(DatumRefLabel::parse(ok).is_ok(), "{ok:?}");
    }
    for bad in ["A/B", "(A)", "A#1", "A B", "A\u{200b}", "\u{ffff}", "×", "A,B", "\u{f0000}"] {
        assert!(DatumRefLabel::parse(bad).is_err(), "{bad:?}");
    }
    // `xs:decimal`, and with an exponent `xs:double`.
    for ok in ["0", "-0.50", "+1", ".5", "1.", "007"] {
        assert!(PlainDecimal::parse(ok).is_ok() && Decimal::parse(ok).is_ok(), "{ok}");
    }
    for ok in ["6.1e-17", "5E2", "-.5e+03"] {
        assert!(PlainDecimal::parse(ok).is_err() && Decimal::parse(ok).is_ok(), "{ok}");
    }
    for bad in ["", ".", "-", "e5", "1e", "1e1.5", "1e.", "1 ", "1,5", "nan", "INF", "0x1", "1e5e5", "--1", "٣"] {
        assert!(PlainDecimal::parse(bad).is_err() && Decimal::parse(bad).is_err(), "{bad}");
    }
    let mm = Unit::from_symbol("mm").unwrap();
    assert!(Length::new(AuthoredQuantity::parse("5E2", mm).unwrap()).is_err());
    assert!(Length::new(AuthoredQuantity::parse("500", mm).unwrap()).is_ok());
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

/// A payload comes back equal or is refused.
#[test]
fn req005_a_payload_is_canonical_json() {
    let list = |depth: usize| (0..depth).fold(CValue::Null, |v, _| CValue::Arr(vec![v]));
    for ok in [CValue::Null, CValue::Num(1.5), json(r#"{"a":[1,"b",{}]}"#), list(60)] {
        assert_eq!(Payload::new(ok.clone()).unwrap().into_inner(), ok);
    }
    for bad in [CValue::Num(f64::NAN), CValue::I64(5), list(100)] {
        assert!(Payload::new(bad.clone()).is_err(), "{bad:?}");
    }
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
    let dual_alone = format!(r#"{linear},"nominal":{{"target_dual":{{"text":"1","unit":"in"}}}}"#);
    assert_eq!(of("Width", "", &dual_alone).err(), None);
    let max_lost =
        size(r#"{"linear":{"as_limits":true,"min":{"text":"1","unit":"mm"},"max_dual":{"text":"1","unit":"in"}}}"#);
    let no_angle = size(r#"{"angular":{"as_limits":true}}"#);
    let nominal = |body: &str, members: &str| format!(r#"{body},"nominal":{{{members}}}"#);
    let x_axis = r#""coordinate_direction":{"linear":"XAXIS"}"#;
    let azimuth = r#""coordinate_direction":{"angular":"AZIMUTH"}"#;
    let plane_angle = r#""analysis_mode":{"angle":"TWODIMENSIONAL"}"#;
    let plane_distance = r#""analysis_mode":{"distance":"TWODIMENSIONAL"}"#;
    let over = r#""distance":{"text":"1","unit":"mm"}"#;
    let along = r#""vector":{"x":"1","y":"0","z":"0"}"#;
    let line = frame.replace("Flatness", "LineProfile");
    let unit =
        |limits: &str| format!(r#""user_unit":{{"as_limits":true,{limits}"value":{{"text":"1","unit":"grit"}}}}"#);
    let grit = unit(r#""max":{"text":"2","unit":"grit"},"#);
    let own = [
        ("LinearCoordinate", linear.as_str(), x_axis),
        ("AngularCoordinate", angular.as_str(), azimuth),
        ("AngleFrom", angular.as_str(), plane_angle),
        ("AngleBetween", angular.as_str(), plane_angle),
        ("DistanceFrom", linear.as_str(), plane_distance),
        ("DistanceBetween", linear.as_str(), plane_distance),
        ("ConicalTaper", linear.as_str(), over),
        ("FlatTaper", linear.as_str(), over),
        ("LineProfile", line.as_str(), along),
        ("UserDefinedUnit", r#""ext_attrs":[{"name":"a"}]"#, grit.as_str()),
    ];
    let members: BTreeSet<&str> = own.iter().map(|o| o.2).collect();
    for (kind, body, member) in own {
        assert_eq!(of(kind, "", body).err(), None, "{kind} without a nominal");
        for m in &members {
            let want = (*m != member).then(|| "invalid_characteristic: member_not_for_this_kind at nominal".to_owned());
            assert_eq!(of(kind, "", &nominal(body, m)).err(), want, "{kind} {m}");
        }
        let e = of(kind, "", &nominal(body, r#""features":["f1"]"#)).unwrap_err();
        assert_eq!(e, "invalid_characteristic: member_missing at nominal", "{kind}");
    }
    for m in &members {
        assert!(of("Diameter", "", &nominal(&linear, m)).is_err(), "{m}");
    }
    let e = of("UserDefinedUnit", "", &format!(r#""nominal":{{{}}}"#, unit(""))).unwrap_err();
    assert_eq!(e, "invalid_characteristic: no_limit at user_unit");

    let dual = format!(r#"{linear},"nominal":{{"target":{length},"target_dual":{{"text":"1","unit":"in"}}}}"#);
    assert_eq!(of("Width", "", &dual).err(), None);
    let target = format!(r#"{linear},"nominal":{{"target":{{"angle":{{"text":"1","unit":"deg"}}}}}}"#);
    let oriented = r#""orientation_plane":{"datum":"A","relation":"PARALLEL"}"#;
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
        ("Diameter", oriented, &linear, "not_for_this_kind at definition"),
        ("Diameter", "", &max_lost, "dual_without_limit at limits"),
        ("Angle", "", &no_angle, "no_limit at limits"),
        ("UserDefinedMass", "", "", "missing at what_to_measure"),
        ("Thread", "", r#""what_to_measure":"x""#, "not_for_this_kind at what_to_measure"),
        ("Flatness", "", &flat_target, "not_for_this_kind at target"),
        ("LinearCoordinate", "", &dual, "not_for_this_kind at target_dual"),
        ("Diameter", "", &controlled, "not_for_this_kind at controlled_radius"),
    ] {
        assert_eq!(of(kind, definition, more).unwrap_err(), format!("invalid_characteristic: {want}"), "{kind}");
    }
}

/// A choice has one case, and a list has an upper limit, wherever they stand.
#[test]
fn malformed_parts_are_refused() {
    let of = |kind: &str, more: &str| read_char(&format!(r#"{{"definition":{{}},"id":"c1","kind":{kind}{more}}}"#));
    assert_eq!(of(r#"{"qif":"Thread"}"#, "").err(), None);
    let extension = r#""extension":{"kind":"k","owner":"scan.cmp","payload":1,"schema_version":"1.0.0"}"#;
    assert_eq!(
        of(&format!(r#"{{{extension},"qif":"Thread"}}"#), "").unwrap_err(),
        "invalid_characteristic: unknown_case at CharacteristicKind"
    );
    assert!(of("{}", "").is_err());
    let groups = |n: usize| format!(r#","simultaneous_groups":[{}]"#, vec![r#""g""#; n].join(","));
    assert_eq!(of(r#"{"qif":"Thread"}"#, &groups(MAX_LIST)).err(), None);
    assert_eq!(
        of(r#"{"qif":"Thread"}"#, &groups(MAX_LIST + 1)).unwrap_err(),
        "invalid_characteristic: list_too_long at simultaneous_groups"
    );
    assert!(of(r#"{"qif":"Thread"}"#, r#","item":{"name":"a\nb"}"#).is_err());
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
    "sha256:ae211da48cdf47dbea5028cd3f0ee0223bfe4f8cad05007cbcc756ea6294cc81",
    "sha256:27462537380d88d44ee031f0f7164c51997387229bb39ba4276084e144345e0f",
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
    // What the reader refuses whatever the kind, the schema refuses too.
    let frame = |datums: &str| {
        let segment = format!(r#"{{"tolerance":{{"text":"1","unit":"mm"}},"datums":[{datums}]}}"#);
        format!(r#"{{"symbol":"TotalRunout","segments":[{segment}]}}"#)
    };
    let boxed = |inner: &str| format!(r#"{{"precedence":{{"known":"PRIMARY"}},"datum":{inner}}}"#);
    let label = |l: &str| format!(r#"{{"datum":{{"component":"ACTUAL","label":"{l}","material":"NONE"}}}}"#);
    let length =
        |t: &str| format!(r#"{{"symbol":"Flatness","segments":[{{"tolerance":{{"text":"{t}","unit":"mm"}}}}]}}"#);
    let toward = |x: &str| {
        let zone = format!(r#"{{"planar":{{"direction":{{"x":"{x}","y":"0","z":"0"}}}}}}"#);
        let segment = format!(r#"{{"material":"NONE","tolerance":{{"text":"1","unit":"mm"}},"zone_shape":{zone}}}"#);
        format!(r#"{{"symbol":"Angularity","segments":[{segment}]}}"#)
    };
    let a = boxed(&label("A"));
    let datum_use = |more: &str| boxed(&label("A").replace(r#""label""#, &format!(r#"{more},"label""#)));
    let seven = datum_use(r#""degrees_of_freedom":["X","X","X","X","X","X","X"]"#);
    let compiled = Compiled::compile(&schemas[0].1).unwrap();
    for (text, ok) in [
        (frame(&vec![a.as_str(); 5].join(",")), true),
        (frame(&vec![a.as_str(); 6].join(",")), false),
        (frame(&seven), false),
        (frame(&seven.replacen(r#""X","#, "", 1)), true),
        (frame(&boxed(&label("A-基\u{10000}"))), true),
        (frame(&boxed(&label("A B"))), false),
        (frame(&boxed(&label("A/B"))), false),
        (frame(&boxed(&label("A\u{200b}"))), false),
        (frame(&boxed(&format!(r#"{{"compound":{{"members":[{}]}}}}"#, label("A")))), false),
        (frame(&boxed(&format!(r#"{{"compound":{{"members":[{0},{0}]}}}}"#, label("A")))), true),
        (frame(&boxed(r#"{"compound":{}}"#)), false),
        (r#"{"symbol":"Flatness"}"#.to_owned(), false),
        (length("0.50"), true),
        (length(".5"), false),
        (length("1."), false),
        (length("1e3"), false),
        (toward("6.1e-17"), true),
        (toward(".5"), true),
        (toward("abc"), false),
        (toward("1e"), false),
    ] {
        assert_eq!(compiled.evaluate(&json(&text), &NoHooks).is_ok(), ok, "schema {text}");
        assert_eq!(read_frame(&text).is_ok(), ok, "reader {text}");
    }
    let compiled = Compiled::compile(&schemas[1].1).unwrap();
    for (name, ok) in [("A 1", true), (r"a\nb", false), (r"\u009b", false), (r"\uffff", false)] {
        let text = format!(r#"{{"definition":{{"name":"{name}"}},"id":"c1","kind":{{"qif":"Thread"}}}}"#);
        assert_eq!(compiled.evaluate(&json(&text), &NoHooks).is_ok(), ok, "schema {text}");
        assert_eq!(read_char(&text).is_ok(), ok, "reader {text}");
    }
    let digests = schemas.map(|(_, s)| fid_canon::digest(&s).unwrap().to_string());
    assert_eq!(digests, SCHEMA_DIGESTS);
}
