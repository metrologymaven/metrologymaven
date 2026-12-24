//! A number with its own unit reaches a handler in SI units (`I18N.UNITS.INPUT` REQ-004): so a schema that means
//! its plain numbers in another unit is a trap, in which 4 um become 4e-6 mm. No command of the program has one,
//! but for a short list, and a key that names a unit says the truth.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, CValue};
use fid_registry_build::{build_workspace, workspace_catalogue};
use std::collections::{BTreeMap, BTreeSet};

/// The commands whose plain numbers are not in SI units, or in no unit that the schema says, each with the reason.
/// One that is added needs a test like that of the three here, `a_length_with_a_unit_is_converted_once` of
/// `fid-align`: the same number, plain and with its unit, in two units, gives the same result.
const OWN_UNITS: [(&str, &str); 3] = [
    ("align.create_frame@1", "its plain lengths are in the `unit` beside them"),
    ("align.run_321_iterative@1", "its plain lengths are in the `unit` beside them"),
    ("align.run_rps_vector@1", "its plain lengths are in the `unit` beside them"),
];

/// The commands with a unit that is not for the numbers beside it, which are in SI units, each with what it is for.
const FOR_ANOTHER: [(&str, &str); 4] = [
    (
        "check.eval_distance@1",
        "`authored_unit` is that of a second value in the answer; the sizes name theirs by the key",
    ),
    ("export.cad_step@1", "`unit` is that of the file; margin and extents state their own"),
    ("geo.create_point_set@1", "`unit` is that of the text in `coordinates`; it is refused beside `points`"),
    ("view.get_readout@1", "`unit` is that of the lengths in the answer; `point_m` is in metres, as its name says"),
];

/// The SI unit of a kind; none for a kind that this test does not know.
fn si(kind: &str) -> Option<&'static str> {
    let all = [("length", "m"), ("angle", "rad"), ("area", "m2"), ("dimensionless", "1"), ("time", "s")];
    all.into_iter().find(|(k, _)| *k == kind).map(|(_, unit)| unit)
}

/// The unit that a key names, alone (`mm`) or at its end (`gap_mm`), as the schemas write it.
fn named(key: &str) -> Option<&'static str> {
    const UNITS: [(&str, &str); 26] = [
        ("m", "m"),
        ("metre", "m"),
        ("metres", "m"),
        ("cm", "cm"),
        ("mm", "mm"),
        ("millimetre", "mm"),
        ("millimetres", "mm"),
        ("um", "um"),
        ("micron", "um"),
        ("microns", "um"),
        ("nm", "nm"),
        ("in", "in"),
        ("inch", "in"),
        ("inches", "in"),
        ("thou", "thou"),
        ("mil", "thou"),
        ("ft", "ft"),
        ("deg", "deg"),
        ("degrees", "deg"),
        ("rad", "rad"),
        ("radians", "rad"),
        ("arcmin", "arcmin"),
        ("arcsec", "arcsec"),
        ("gon", "gon"),
        ("m2", "m2"),
        ("mm2", "mm2"),
    ];
    let last = key.rsplit('_').next()?.to_ascii_lowercase();
    // `metres_per_unit` ends in no unit, and `points_per_mm` is a ratio.
    if key.contains("_per_") {
        return None;
    }
    UNITS.into_iter().find(|(name, _)| *name == last).map(|(_, unit)| unit)
}

fn text<'v>(o: &'v BTreeMap<String, CValue>, key: &str) -> Option<&'v str> {
    if let Some(CValue::Str(s)) = o.get(key) {
        Some(s)
    } else {
        None
    }
}

fn is_number(o: &BTreeMap<String, CValue>) -> bool {
    let number = |v: &CValue| matches!(v, CValue::Str(s) if s == "number" || s == "integer");
    match o.get("type") {
        Some(CValue::Arr(all)) => all.iter().any(number),
        Some(one) => number(one),
        None => false,
    }
}

/// The one form in which a value may stand in another unit than the SI one: a closed object with exactly one member,
/// `mm`, `deg` or `number`, that is a number or a list of numbers of fixed length. Its key says the unit, so nobody can
/// take it for another. An `x-unit` has to agree with the key; an input has none, because a handler gets a number with
/// its own unit in SI, whatever the key says, and has to look at how it was entered.
fn key_is_the_unit(o: &BTreeMap<String, CValue>) -> bool {
    let is = |o: &BTreeMap<String, CValue>, key: &str, n: f64| matches!(o.get(key), Some(CValue::Num(x)) if *x == n);
    let object = match o.get("type") {
        Some(CValue::Str(t)) => t == "object",
        Some(CValue::Arr(all)) => all.iter().all(|t| matches!(t, CValue::Str(t) if t == "object" || t == "null")),
        _ => false,
    };
    let closed = matches!(o.get("additionalProperties"), Some(CValue::Bool(false)));
    let Some(CValue::Obj(members)) = o.get("properties") else { return false };
    let needed = matches!(o.get("required"), Some(CValue::Arr(names)) if names.len() == 1);
    let one = is(o, "minProperties", 1.0) && is(o, "maxProperties", 1.0) || members.len() == 1 && needed;
    let says = |(key, v): (&String, &CValue)| {
        let (kind, unit) = match key.as_str() {
            "mm" => ("length", "mm"),
            "deg" => ("angle", "deg"),
            "number" => ("dimensionless", "1"),
            _ => return false,
        };
        let CValue::Obj(v) = v else { return false };
        let number = match (text(v, "type"), v.get("items")) {
            (Some("array"), Some(CValue::Obj(items))) => {
                let fixed = matches!((v.get("minItems"), v.get("maxItems")), (Some(a), Some(b)) if a == b);
                if !fixed {
                    return false;
                }
                items
            }
            _ => v,
        };
        text(number, "type") == Some("number")
            && text(number, "x-quantity") == Some(kind)
            && text(number, "x-unit").is_none_or(|u| u == unit)
    };
    object && closed && one && !members.is_empty() && members.iter().all(says)
}

/// What is wrong with a schema, at any depth. `unit` is the one that the key above names.
fn faults(v: &CValue, at: &str, unit: Option<(&str, &'static str)>, out: &mut Vec<String>) {
    let o = match v {
        CValue::Obj(o) => o,
        CValue::Arr(all) => {
            all.iter().enumerate().for_each(|(i, x)| faults(x, &format!("{at}/{i}"), unit, out));
            return;
        }
        _ => return,
    };
    if key_is_the_unit(o) {
        return;
    }
    let kind = text(o, "x-quantity");
    if let Some(kind) = kind {
        match (si(kind), text(o, "x-unit")) {
            (None, _) => out.push(format!("{at}: this test does not know the SI unit of {kind}")),
            // A pure number needs none.
            (Some("1"), None) => {}
            (Some(si), None) => out.push(format!("{at}: a {kind} without x-unit; is it in {si}?")),
            (Some(si), Some(unit)) if si != unit => out.push(format!("{at}: a {kind} in {unit}")),
            _ => {}
        }
    }
    if let Some((key, unit)) = unit.filter(|_| kind.is_some() || is_number(o)) {
        if text(o, "x-unit") != Some(unit) {
            out.push(format!("{at}: `{key}` says {unit}, and the schema says {:?}", text(o, "x-unit")));
        }
    }
    for (key, x) in o {
        let at = format!("{at}/{key}");
        match x {
            CValue::Obj(all) if ["properties", "$defs", "patternProperties"].contains(&key.as_str()) => {
                for (name, x) in all {
                    let here = if key == "properties" { named(name).map(|u| (name.as_str(), u)) } else { None };
                    faults(x, &format!("{at}/{name}"), here, out);
                }
            }
            // Values, and no schemas.
            _ if ["const", "default", "enum", "examples", "x-ui"].contains(&key.as_str()) => {}
            _ => faults(x, &at, unit, out),
        }
    }
}

/// Whether there is a length, an area or an angle at any depth of `v`.
fn measures(v: &CValue) -> bool {
    match v {
        CValue::Obj(o) => {
            text(o, "x-quantity").is_some_and(|k| ["length", "area", "angle"].contains(&k)) || o.values().any(measures)
        }
        CValue::Arr(all) => all.iter().any(measures),
        _ => false,
    }
}

/// The parameters beside the quantities that say a unit.
fn units_beside(schema: &CValue) -> Vec<String> {
    let CValue::Obj(o) = schema else { return Vec::new() };
    let Some(CValue::Obj(all)) = o.get("properties") else { return Vec::new() };
    if !measures(schema) {
        return Vec::new();
    }
    all.keys().filter(|k| *k == "unit" || k.ends_with("_unit") || *k == "units").cloned().collect()
}

#[test]
fn every_number_with_a_unit_is_in_si_units() {
    let export = build_workspace(&workspace_catalogue().unwrap()).unwrap();
    let CValue::Obj(top) = parse(&export.bytes).unwrap() else { panic!() };
    let Some(CValue::Arr(commands)) = top.get("commands") else { panic!() };
    assert!(commands.len() > 300, "{}", commands.len());
    let (mut found, mut listed, mut quantities, mut others) = (Vec::new(), BTreeSet::new(), 0, 0);
    for command in commands {
        let CValue::Obj(c) = command else { panic!() };
        let Some(CValue::Num(major)) = c.get("major") else { panic!() };
        let id = format!("{}@{major}", text(c, "id").unwrap());
        let (params, result) = (&c["params_schema"], &c["result_schema"]);
        quantities += usize::from(measures(params)) + usize::from(measures(result));
        let mut of_params = Vec::new();
        faults(params, "params", None, &mut of_params);
        let beside = units_beside(params);
        if FOR_ANOTHER.iter().any(|(other, _)| *other == id) {
            assert!(!beside.is_empty(), "{id} has no such unit any more");
            others += 1;
        } else {
            of_params.extend(beside.iter().map(|k| format!("params: `{k}` stands beside a quantity")));
        }
        if OWN_UNITS.iter().any(|(listed, _)| *listed == id) {
            if !of_params.is_empty() {
                listed.insert(id.clone());
            }
        } else {
            found.extend(of_params.into_iter().map(|f| format!("{id} {f}")));
        }
        let mut of_result = Vec::new();
        faults(result, "result", None, &mut of_result);
        found.extend(of_result.into_iter().map(|f| format!("{id} {f}")));
    }
    assert!(quantities > 150, "{quantities}");
    assert!(found.is_empty(), "{}", found.join("\n"));
    let expected: BTreeSet<String> = OWN_UNITS.iter().map(|(id, _)| id.to_string()).collect();
    assert_eq!(others, FOR_ANOTHER.len());
    assert_eq!(listed, expected, "a command on the list has no such number any more");
}

/// The test above sees each of these faults, however deep.
#[test]
fn a_trap_is_found() {
    let number = |more: &str| format!(r#"{{"type":"number","x-quantity":"length"{more}}}"#);
    let of = |property: &str, schema: &str| {
        let text =
            format!(r#"{{"properties":{{"a":{{"items":{{"oneOf":[{{"properties":{{"{property}":{schema}}}}}]}}}}}}}}"#);
        let mut out = Vec::new();
        faults(&parse(text.as_bytes()).unwrap(), "", None, &mut out);
        out
    };
    let (mm, m) = (number(r#","x-unit":"mm""#), number(r#","x-unit":"m""#));
    assert_eq!(of("gap", &m), Vec::<String>::new());
    assert_eq!(of("gap_m", &m), Vec::<String>::new());
    assert_eq!(of("gap", &mm).len(), 1);
    // As the entry of a list, or one of several forms.
    assert_eq!(of("gap", &format!(r#"{{"items":{mm}}}"#)).len(), 1);
    assert_eq!(of("gap", &number("")).len(), 1);
    // The key says millimetres, and the number is in metres.
    for key in ["mm", "gap_mm", "gap_inch"] {
        assert_eq!(of(key, &m).len(), 1, "{key}");
        assert_eq!(of(key, r#"{"type":["number","null"]}"#).len(), 1, "{key}");
        assert_eq!(of(key, &format!(r#"{{"anyOf":[{{"type":"null"}},{{"items":{m}}}]}}"#)).len(), 1, "{key}");
    }
    assert_eq!(of("points_per_mm", r#"{"type":"number"}"#), Vec::<String>::new());
    assert_eq!(of("in", r#"{"type":"string"}"#), Vec::<String>::new());
    let beside =
        parse(format!(r#"{{"properties":{{"length_unit":{{"type":"string"}},"x":{m}}}}}"#).as_bytes()).unwrap();
    assert_eq!(units_beside(&beside), ["length_unit"]);
}

/// `{"mm": 0.05}` is allowed in exactly this form, and each thing that makes it unclear is still refused.
#[test]
fn a_key_that_is_the_unit_is_allowed_in_one_closed_form() {
    let of = |schema: &str| {
        let text = format!(r#"{{"properties":{{"a":{{"items":{schema}}}}}}}"#);
        let mut out = Vec::new();
        faults(&parse(text.as_bytes()).unwrap(), "", None, &mut out);
        out
    };
    let number = |kind: &str, more: &str| format!(r#"{{"type":"number","x-quantity":"{kind}"{more}}}"#);
    let object = |members: &str, more: &str| format!(r#"{{"type":"object","properties":{{{members}}}{more}}}"#);
    let one = r#","additionalProperties":false,"minProperties":1,"maxProperties":1"#;
    let named = r#","additionalProperties":false,"required":["mm"]"#;
    let (mm, deg) = (number("length", ""), number("angle", ""));
    let said = number("length", r#","x-unit":"mm""#);
    let list = |item: &str, more: &str| format!(r#"{{"type":"array","items":{item}{more}}}"#);
    let three = r#","minItems":3,"maxItems":3"#;
    let plain = number("dimensionless", "");
    for good in [
        object(&format!(r#""mm":{mm}"#), one),
        object(&format!(r#""mm":{said}"#), named),
        object(&format!(r#""mm":{mm},"deg":{deg},"number":{plain}"#), one),
        object(&format!(r#""mm":{}"#, list(&said, three)), named),
    ] {
        assert_eq!(of(&good), Vec::<String>::new(), "{good}");
    }
    let metres = number("length", r#","x-unit":"m""#);
    for bad in [
        // The unit is another one than the key says.
        object(&format!(r#""mm":{metres}"#), one),
        object(&format!(r#""mm":{}"#, list(&metres, three)), named),
        object(&format!(r#""mm":{deg}"#), one),
        // A number of millimetres that stands alone.
        said.clone(),
        // Two keys at once, or none.
        object(&format!(r#""mm":{mm},"deg":{deg}"#), r#","additionalProperties":false"#),
        object(&format!(r#""mm":{mm}"#), r#","additionalProperties":false"#),
        // Something else may stand beside it.
        object(&format!(r#""mm":{mm}"#), r#","minProperties":1,"maxProperties":1"#),
        object(&format!(r#""mm":{mm},"gap":{{"type":"string"}}"#), one),
        // Nobody knows how many there are.
        object(&format!(r#""mm":{}"#, list(&said, "")), named),
    ] {
        assert!(!of(&bad).is_empty(), "{bad}");
    }
}
