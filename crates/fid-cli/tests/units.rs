//! REQ-AUTO.CLI.OUT-005 to -007: lengths and angles of the readable output.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_cli::units::{readable, Units};
use fid_cli::Output;
use fid_num::fmt::Unit;
use fid_surface::Envelope;

fn json(text: &str) -> CValue {
    parse(text.as_bytes()).unwrap_or_else(|e| panic!("{text}: {e:?}"))
}

fn shown(result: &str, schema: Option<&str>) -> String {
    let schema = schema.map(json);
    let out = readable(&json(result), schema.as_ref(), Units::default());
    String::from_utf8(to_canonical_bytes(&out).unwrap()).unwrap()
}

const LENGTH: &str = r#"{"type":"number","x-quantity":"length","x-unit":"m"}"#;
const ANGLE: &str = r#"{"type":"number","x-quantity":"angle","x-unit":"rad"}"#;
const RATIO: &str = r#"{"type":"number","x-quantity":"dimensionless","x-unit":"1"}"#;

#[test]
fn a_number_is_shown_by_what_the_schema_says_it_is() {
    let schema = format!(
        r#"{{"type":"object","properties":{{"r":{LENGTH},"at":{{"type":"array","items":{LENGTH}}},"half":{ANGLE},"n":{{"type":"array","items":{RATIO}}},"count":{{"type":"integer"}}}}}}"#
    );
    assert_eq!(
        shown(
            r#"{"at":[0,0.05,-0.0000025],"count":3,"half":0.7853981633974483,"n":[0,0,1],"r":0.0127}"#,
            Some(&schema)
        ),
        r#"{"at":"[0, 50, -0.0025] mm","count":3,"half":"45 deg","n":[0,0,1],"r":"12.7 mm"}"#
    );
    // Without the schema nothing is known, and a guess would be wrong for a count or a direction.
    assert_eq!(shown(r#"{"n":[0,0,1],"r":0.0127}"#, None), r#"{"n":[0,0,1],"r":0.0127}"#);
}

#[test]
fn a_reference_and_a_choice_are_followed() {
    let schema = format!(
        r##"{{"$defs":{{"len":{LENGTH},"self":{{"$ref":"#/$defs/self"}}}},"properties":{{
            "a":{{"$ref":"#/$defs/len"}},"loop":{{"$ref":"#/$defs/self"}},"gone":{{"$ref":"#/$defs/none"}},
            "b":{{"oneOf":[{LENGTH},{{"type":"null"}}]}},
            "torn":{{"anyOf":[{LENGTH},{ANGLE}]}},
            "v":{{"anyOf":[
              {{"type":"object","required":["kind"],"properties":{{"kind":{{"const":"turn"}},"x":{ANGLE}}}}},
              {{"type":"object","required":["kind"],"properties":{{"kind":{{"const":"way"}},"x":{LENGTH}}}}}]}}}}}}"##
    );
    let case = |result: &str, want: &str| assert_eq!(shown(result, Some(&schema)), want);
    case(r#"{"a":0.001,"b":null,"gone":1,"loop":1}"#, r#"{"a":"1 mm","b":null,"gone":1,"loop":1}"#);
    case(r#"{"v":{"kind":"way","x":1}}"#, r#"{"v":{"kind":"way","x":"1000 mm"}}"#);
    case(r#"{"v":{"kind":"turn","x":0}}"#, r#"{"v":{"kind":"turn","x":"0 deg"}}"#);
    // Two branches that disagree say nothing.
    case(r#"{"torn":1}"#, r#"{"torn":1}"#);
}

#[test]
fn a_result_without_a_schema_is_read_by_its_own_names() {
    for (result, want) in [
        (r#"{"rms":{"unit":"m","value":0.00002}}"#, r#"{"rms":"0.02 mm"}"#),
        // A double by its bits: 0.001 and 0.5.
        (r#"{"max_m":"0x3f50624dd2f1a9fc"}"#, r#"{"max":"1 mm"}"#),
        (r#"{"rms":{"unit":"m","value":"0x3fe0000000000000"}}"#, r#"{"rms":"500 mm"}"#),
        (r#"{"v":{"unit":"m","value":[0,1]}}"#, r#"{"v":"[0, 1000] mm"}"#),
        (r#"{"distance_m":1,"turn_rad":0}"#, r#"{"distance":"1000 mm","turn":"0 deg"}"#),
        // The short name is taken, so the long one stays.
        (r#"{"a":1,"a_m":1}"#, r#"{"a":1,"a_m":"1000 mm"}"#),
        // With a note beside it, and with a number of which nobody says what it is.
        (r#"{"unit":"m","value":1,"why":"x"}"#, r#"{"value":"1000 mm","why":"x"}"#),
        (r#"{"limit":2,"unit":"m","value":1}"#, r#"{"limit":2,"unit":"m","value":1}"#),
        // What somebody wrote, and units that are no SI, stay as they are.
        (r#"{"value":{"text":"0,0100","unit":"mm"}}"#, r#"{"value":{"text":"0,0100","unit":"mm"}}"#),
        (r#"{"unit":"m","value":"12.70"}"#, r#"{"unit":"m","value":"12.70"}"#),
        (r#"{"unit":"in","value":1}"#, r#"{"unit":"in","value":1}"#),
        (r#"{"area_m2":1,"n":[],"none_m":null}"#, r#"{"area":"1000000 mm^2","n":[],"none_m":null}"#),
        (r#"{"a":{"unit":"m2","value":0.000005}}"#, r#"{"a":"5 mm^2"}"#),
    ] {
        assert_eq!(shown(result, None), want, "{result}");
    }
    // A name from outside says nothing: here the keys of a map.
    let map = r#"{"type":"object","additionalProperties":{"type":"number"}}"#;
    assert_eq!(shown(r#"{"lot_m":7}"#, Some(map)), r#"{"lot_m":7}"#);
    assert_eq!(shown(r#"{"metadata":{"batch_m":7}}"#, None), r#"{"metadata":{"batch_m":7}}"#);
    let marked = r#"{"properties":{"note":{"type":"object","x-untrusted":true}}}"#;
    assert_eq!(shown(r#"{"note":{"batch_m":7}}"#, Some(marked)), r#"{"note":{"batch_m":7}}"#);
    // A quantity without a unit is SI, as every number of this program.
    let torn = format!(r#"{{"properties":{{"x_m":{{"anyOf":[{LENGTH},{ANGLE}]}},"n_m":{RATIO}}}}}"#);
    assert_eq!(shown(r#"{"n_m":1,"x_m":1}"#, Some(&torn)), r#"{"n_m":1,"x_m":1}"#);
    let bare = r#"{"properties":{"d":{"items":{"type":["number","null"],"x-quantity":"length"}}}}"#;
    assert_eq!(shown(r#"{"d":[0.001,null]}"#, Some(bare)), r#"{"d":["1 mm",null]}"#);
}

#[test]
fn a_frame_with_a_scale_counts() {
    let schema = format!(r#"{{"properties":{{"value":{{"properties":{{"p":{LENGTH},"t":{ANGLE}}}}}}}}}"#);
    let result = |m: &str| format!(r#"{{{m}"value":{{"p":2,"t":0}}}}"#);
    assert_eq!(
        shown(&result(r#""metres_per_unit":"0.0254","#), Some(&schema)).split(r#""value":"#).nth(1).unwrap(),
        r#"{"p":"50.8 mm","t":"0 deg"}}"#
    );
    // Nobody knows the scale: the length stays a bare number, and is not called millimetres.
    assert!(shown(&result(r#""metres_per_unit":null,"#), Some(&schema)).contains(r#""value":{"p":2,"t":"0 deg"}"#));
    for unreadable in [r#""x""#, "0", "-1", "true", r#""inf""#] {
        let text = shown(&result(&format!(r#""metres_per_unit":{unreadable},"#)), Some(&schema));
        assert!(text.contains(r#""value":{"p":2,"#), "{unreadable}: {text}");
    }
    assert_eq!(shown(&result(""), Some(&schema)), r#"{"value":{"p":"2000 mm","t":"0 deg"}}"#);
}

#[test]
fn very_small_and_very_large_numbers_are_still_right() {
    let one = |x: &str| shown(&format!(r#"{{"x_m":{x}}}"#), None);
    for (x, want) in [
        ("3.308722450212111e-24", "3.30872245021211e-21 mm"),
        ("-1e-12", "-1e-9 mm"),
        ("5e-324", "4.94065645841247e-321 mm"),
        ("1.7976931348623157e308", "1.79769313486232e311 mm"),
        ("1e-9", "0.000001 mm"),
        ("0.1", "100 mm"),
        ("-0", "0 mm"),
        ("0.000012345678901234567", "0.0123456789012346 mm"),
    ] {
        assert_eq!(one(x), format!(r#"{{"x":"{want}"}}"#), "{x}");
    }
    // Bits that are no number.
    assert_eq!(one(r#""0x7ff8000000000000""#), r#"{"x_m":"0x7ff8000000000000"}"#);
}

#[test]
fn json_stays_si_and_the_readable_text_does_not() {
    let mut env = Envelope::computed("demo.show_thing@1", json(r#"{"r":0.0127}"#));
    let schema = json(&format!(r#"{{"properties":{{"r":{LENGTH}}}}}"#));
    let print = |env: &Envelope, as_json: bool, units: bool| {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let sink = Output::new(as_json, &mut out, &mut err);
        if units { sink.in_units(Units::default(), Some(&schema)) } else { sink }.finish(env);
        String::from_utf8(out).unwrap()
    };
    assert!(print(&env, true, true).contains(r#""r":0.0127"#));
    assert!(print(&env, false, true).contains(r#"result: {"r":"12.7 mm"}"#));
    assert!(print(&env, false, false).contains(r#"result: {"r":0.0127}"#));
    // A name that turns the text round shows what was there, and the result stays the same JSON.
    env.result = Some(json("{\"name\":\"a\u{202e}b\u{2028}c\"}"));
    assert!(print(&env, false, true).contains(r"a\u202eb\u2028c"));
}

/// The numbers of an alignment that people look at most, with the schema of the program.
#[test]
fn the_deviations_of_an_alignment_are_lengths() {
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    let manifest = fid_registry_build::build_workspace(&catalogue).unwrap();
    let CValue::Obj(top) = parse(&manifest.bytes).unwrap() else { panic!() };
    let CValue::Arr(commands) = &top["commands"] else { panic!() };
    let mut seen = 0;
    for command in commands {
        let CValue::Obj(c) = command else { panic!() };
        let CValue::Str(id) = &c["id"] else { panic!() };
        if !["align.run_321_iterative", "align.run_rps_vector"].contains(&id.as_str()) {
            continue;
        }
        let result = r#"{"deviations":[0.000012,null],"rms":{"primary":"0x3f50624dd2f1a9fc"}}"#;
        let out = readable(&json(result), Some(&c["result_schema"]), Units::default());
        let out = String::from_utf8(to_canonical_bytes(&out).unwrap()).unwrap();
        assert_eq!(out, r#"{"deviations":["0.012 mm",null],"rms":{"primary":"1 mm"}}"#, "{id}");
        seen += 1;
    }
    assert_eq!(seen, 2);
}

/// An area is the square of a length: in every unit, in a frame with a scale, and in a choice that a text
/// decides.
#[test]
fn an_area_is_counted_in_squares() {
    const AREA: &str = r#"{"type":"number","x-quantity":"area","x-unit":"m2"}"#;
    let schema = format!(r#"{{"properties":{{"a":{AREA}}}}}"#);
    let schema = parse(schema.as_bytes()).unwrap();
    // One square inch is 0.00064516 square metres.
    let one = parse(br#"{"a":0.00064516}"#).unwrap();
    for (length, want) in
        [(Unit::M, "0.00064516 m^2"), (Unit::Mm, "645.16 mm^2"), (Unit::Um, "645160000 um^2"), (Unit::In, "1 in^2")]
    {
        let read = readable(&one, Some(&schema), Units { length, angle: Unit::Deg });
        let CValue::Obj(o) = &read else { panic!() };
        assert_eq!(o["a"], CValue::Str(want.to_string()));
    }
    let scaled = format!(r#"{{"properties":{{"a":{AREA}}}}}"#);
    assert!(shown(r#"{"a":1,"metres_per_unit":"0.0254"}"#, Some(&scaled)).contains(r#""a":"645.16 mm^2""#));
    let choice = format!(
        r#"{{"anyOf":[{{"properties":{{"by":{{"enum":["x","y"]}},"v":{LENGTH}}}}},{{"properties":{{"by":{{"enum":["z"]}},"v":{AREA}}}}}]}}"#
    );
    assert_eq!(shown(r#"{"by":"y","v":0.001}"#, Some(&choice)), r#"{"by":"y","v":"1 mm"}"#);
    assert_eq!(shown(r#"{"by":"z","v":0.001}"#, Some(&choice)), r#"{"by":"z","v":"1000 mm^2"}"#);
}

/// A decision: exact decimals with the SI code of their unit.
#[test]
fn a_decision_has_the_units_of_the_user() {
    let decided = |value: &str| {
        let text = format!(
            r#"{{"U":"4e-6","coverage_p":"0.95","k":"2","lower_limit":"999e-5","outcome":"X","unit":"si:m","upper_limit":"1001e-5","value":"{value}"}}"#
        );
        parse(text.as_bytes()).unwrap()
    };
    let read = |value: &str, length| {
        let shown = readable(&decided(value), None, Units { length, angle: Unit::Deg });
        let CValue::Obj(o) = shown else { panic!() };
        // Every number names its unit, and the code is gone.
        assert!(!o.contains_key("unit"));
        assert_eq!((&o["k"], &o["coverage_p"]), (&CValue::Str("2".into()), &CValue::Str("0.95".into())));
        ["value", "lower_limit", "upper_limit", "U"]
            .map(|k| if let CValue::Str(s) = &o[k] { s.clone() } else { panic!() })
    };
    assert_eq!(read("0.010004", Unit::Mm), ["10.004 mm", "9.99 mm", "10.01 mm", "0.004 mm"]);
    let inch = read("0.010004", Unit::In);
    assert_eq!(
        inch,
        ["0.393858267716535 in", "0.393307086614173 in", "0.394094488188976 in", "0.000157480314960630 in"]
            .map(|s| s.replace("630 in", "63 in"))
    );
    // On the limit it is on the limit.
    let [value, _, upper, _] = read("0.01001", Unit::In);
    assert_eq!(value, upper);
    // Just over it, by less than 15 digits show: 17 digits, or the exact numbers in SI.
    for (value, length) in [
        ("0.010010000000000002", Unit::In),
        ("0.010010000000000002", Unit::Mm),
        ("0.01001000000000000000001", Unit::In),
    ] {
        let [shown, _, upper, _] = read(value, length);
        assert_ne!(shown, upper, "{value}");
        let number = |s: &str| s.split(' ').next().unwrap().parse::<fid_num::kdec::Decimal>().unwrap();
        assert!(number(&shown) > number(&upper), "{shown} {upper}");
        assert_eq!(shown.split(' ').nth(1), upper.split(' ').nth(1));
    }
    let si = read("0.01001000000000000000001", Unit::In);
    assert_eq!(si, ["0.01001000000000000000001 m", "999e-5 m", "1001e-5 m", "4e-6 m"]);
    // A dimensionless result, and one without a number, stay as they are.
    for same in [r#"{"unit":"si:1","value":"0.5"}"#, r#"{"outcome":"NOT_DECIDABLE","unit":"si:m"}"#] {
        assert_eq!(shown(same, None), same);
    }
    // Bits, and an angle.
    assert_eq!(shown(r#"{"U":"0x3f50624dd2f1a9fc","unit":"si:m"}"#, None), r#"{"U":"1 mm"}"#);
    assert_eq!(shown(r#"{"unit":"si:rad","value":"0"}"#, None), r#"{"value":"0 deg"}"#);
}
