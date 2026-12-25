//! Spec node GEO.TYPES.GIVEN: the command on an element tree alone.
#![cfg(not(target_family = "wasm"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use fid_bus::error::BusError;
use fid_canon::{to_canonical_bytes, CValue};
use fid_geo_cmd::given::{
    command_defs, create_point_set, parse_coordinates, point_set_value, points_of, register_types, value_of,
    GivenError, MAX_COORDINATES_BYTES, MAX_GIVEN_POINTS, POINT_SET_TYPE,
};
use fid_geo_frame::units::LengthUnit;
use fid_project::{
    value_digest, Bits, ElementState, ElementTypeRegistry, Observation, ReplaySource, Tree, TreeError, TreeEvent, Uuid,
    GROUP_CREATED, V7_RANDOM_BITS,
};
use fid_project_cmd::tree::TreeState;
use fid_project_cmd::BusView;

const NS: &str = "0190a3b2-0000-7000-8000-00000000000f";
const ID: &str = "0190a3b2-0000-7000-8000-000000000001";
const GROUP: &str = "0190a3b2-0000-7000-8000-000000000002";

fn s(text: &str) -> CValue {
    CValue::Str(text.to_string())
}

fn obj(pairs: &[(&str, CValue)]) -> CValue {
    CValue::Obj(pairs.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect())
}

fn rows(points: &[[f64; 3]]) -> CValue {
    CValue::Arr(points.iter().map(|p| CValue::Arr(p.iter().map(|c| CValue::Num(*c)).collect())).collect())
}

fn ns() -> Uuid {
    Uuid::parse(NS).unwrap()
}

fn tree() -> Tree {
    let mut types = ElementTypeRegistry::new();
    register_types(&mut types).unwrap();
    Tree::new(ns(), Arc::new(types)).unwrap()
}

fn create(tree: &Tree, params: &[(&str, CValue)]) -> Result<TreeEvent, GivenError> {
    let zeros = fid_canon::Digest([0; 32]);
    let state = TreeState::new(tree.clone(), zeros).unwrap();
    let mut source = ReplaySource::new(vec![
        Observation::NowMs(1_760_000_000_000),
        Observation::RandomBits(Bits::new(V7_RANDOM_BITS, 7).unwrap()),
    ]);
    create_point_set(&BusView(&state), &obj(params), ns(), &mut source)
}

fn with_text(text: &str, unit: &str) -> [(&'static str, CValue); 3] {
    [("name", s("contacts")), ("coordinates", s(text)), ("unit", s(unit))]
}

/// The bus code, the reason and the text of a refusal.
fn refusal(params: &[(&str, CValue)]) -> (String, String) {
    let e = create(&tree(), params).unwrap_err();
    let text = e.to_string();
    (BusError::from(e).reason().to_string(), text)
}

/// AC-1, AC-2: both forms give the same value, and each decimal is rounded once. 2.1 mm and 4.2 mm
/// come out one step off when the decimal is read first and then divided by 1000 or multiplied by
/// 0.001.
#[test]
fn ac1_ac2_both_forms_give_the_nearest_numbers() {
    assert_ne!(2.1 / 1000.0, 0.0021);
    let points = [[0.0021, 0.0, -0.0005], [0.0, 0.0254, 0.0042]];
    let text = create(&tree(), &with_text("2.1 -0 -0.5\n\n 0, 25.4,\t4.2 ;", "mm")).unwrap();
    let array = create(&tree(), &[("name", s("contacts")), ("points", rows(&points))]).unwrap();
    assert_eq!(text.body, array.body);

    let (digest, value) = value_of(&text.body).unwrap();
    assert_eq!(*value, point_set_value(&points));
    let bits = |p: Vec<[f64; 3]>| p.into_iter().flatten().map(f64::to_bits).collect::<Vec<_>>();
    assert_eq!(bits(points_of(value).unwrap()), bits(points.to_vec()));
    assert_eq!(digest, value_digest(&to_canonical_bytes(value).unwrap()));
    let canonical = String::from_utf8(to_canonical_bytes(value).unwrap()).unwrap();
    assert_eq!(
        canonical,
        "{\"frame\":\"00000000-0000-0000-0000-000000000000\",\"kind\":\"point_set\",\
         \"points\":[[0.0021,0,-0.0005],[0,0.0254,0.0042]]}"
    );

    // There is one zero: -0 is 0 to whoever reads the points.
    for zeros in ["-0 0 -0.0", "0e5 -0.0E-3 0e-400"] {
        assert_eq!(bits(parse_coordinates(zeros, LengthUnit::Mm).unwrap()), [0; 3], "{zeros}");
    }
    let mut minus = value.clone();
    if let CValue::Obj(o) = &mut minus {
        o.insert("points".to_string(), rows(&[[-0.0; 3]]));
    }
    assert_eq!(bits(points_of(&minus).unwrap()), [0; 3]);

    let inch = parse_coordinates("1 10 1e-1", LengthUnit::In).unwrap();
    assert_eq!(inch, [[0.0254, 0.254, 0.00254]]);
    // The call takes the unit that it names.
    for (unit, x) in [("in", 0.0254), ("ft", 0.3048), ("mm", 0.001), ("m", 1.0)] {
        let made = create(&tree(), &with_text("1 0 0\r\n", unit)).unwrap();
        assert_eq!(points_of(value_of(&made.body).unwrap().1).unwrap(), [[x, 0.0, 0.0]], "{unit}");
    }
}

/// REQ-001, REQ-002: the element in its group, with the slot of the active stage.
#[test]
fn the_event_makes_an_element_with_a_current_slot() {
    let mut tree = tree();
    let root = tree.root();
    let group = obj(&[("id", s(GROUP)), ("name", s("probe")), ("parent", s(&root.to_string()))]);
    tree.apply_commit(&[TreeEvent::new(GROUP_CREATED, group)]).unwrap();

    let mut params = with_text("1 2 3", "mm").to_vec();
    let made = create(&tree, &params).unwrap();
    let CValue::Obj(body) = &made.body else { panic!() };
    assert_eq!(body["parent"], s(&root.to_string()));
    assert_ne!(body["id"], s(ID));

    params.extend([("id", s(ID)), ("parent", s(GROUP))]);
    let made = create(&tree, &params).unwrap();
    let digest = value_of(&made.body).unwrap().0;
    tree.apply_commit(std::slice::from_ref(&made)).unwrap();
    let element = tree.element(&Uuid::parse(ID).unwrap()).unwrap();
    assert_eq!((element.type_id(), element.parent().to_string()), (POINT_SET_TYPE, GROUP.to_string()));
    assert_eq!((element.name().as_untrusted_str(), element.visible()), ("contacts", true));
    let slot = element.slots()[&tree.active_stage()];
    assert_eq!((slot.state, slot.digest), (ElementState::Current, Some(digest)));

    // The same ID again, and a parent that is no group.
    assert!(matches!(create(&tree, &params), Err(GivenError::Tree(TreeError::IdCollision(_)))));
    params.truncate(3);
    params.push(("parent", s(ID)));
    assert!(matches!(create(&tree, &params), Err(GivenError::Tree(TreeError::BadReference(_)))));
}

/// AC-3: the refusals and what they say.
#[test]
fn ac3_refusals_name_the_point() {
    for (text, reason, says) in [
        ("0 0 0; 1,5 2 3", "literal_syntax", "x of point 2: not_decimal"),
        ("1 2 3,", "literal_syntax", "z of point 1: not_decimal"),
        ("1 nan 3", "literal_syntax", "y of point 1: non_finite"),
        ("1 2 1e999", "literal_syntax", "z of point 1: overflow"),
        ("1 2", "schema", "point 1 has 2 values"),
        ("0 0 0\n1 2 3 4", "schema", "point 2 has 4 values"),
        ("1,2,3", "schema", "point 1 has 1 values"),
        ("1,, 2,, 3", "literal_syntax", "x of point 1: not_decimal"),
        // Not zero, but nearer to zero than to any other number.
        ("0 0 0; 1 2 1e-400", "literal_syntax", "z of point 2: rounds_to_zero"),
        ("-2.4e-321 0 0", "literal_syntax", "x of point 1: rounds_to_zero"),
        // Spaces that stand inside of numbers, and other ends of lines.
        ("1\u{a0}000 2 3", "literal_syntax", "x of point 1: not_decimal"),
        ("1\u{202f}000.5 2", "schema", "point 1 has 2 values"),
        ("1\u{2009}0 2 3", "literal_syntax", "x of point 1"),
        ("1 2 3\u{2028}4 5 6", "schema", "point 1 has 5 values"),
        ("\u{a0}", "schema", "point 1 has 1 values"),
        (" ;\n", "schema", "at least one point"),
    ] {
        let (r, t) = refusal(&with_text(text, "mm"));
        assert!(r == reason && t.contains(says), "{text:?}: {r}: {t}");
    }
    assert!(refusal(&with_text("1 2 3", "deg")).1.contains("unit of length"));

    let name = ("name", s("n"));
    let points = ("points", rows(&[[1.0, 2.0, 3.0]]));
    let says = |params: &[(&str, CValue)]| refusal(params).1;
    assert!(says(std::slice::from_ref(&name)).contains("give either points"));
    assert!(says(&[name.clone(), ("coordinates", s("1 2 3"))]).contains("need a unit"));
    assert!(says(&[name.clone(), points.clone(), ("unit", s("mm"))]).contains("in metres"));
    let mut both = with_text("1 2 3", "mm").to_vec();
    both.push(points.clone());
    assert!(says(&both).contains("give either points"));
    assert!(says(&[name.clone(), points.clone(), ("colour", s("red"))]).contains("colour"));
    assert!(says(std::slice::from_ref(&points)).contains("name"));
    assert_eq!(refusal(&[("name", s("a\u{202e}b")), points]).0, "name");

    let two = CValue::Arr(vec![rows(&[[0.0; 3]]), CValue::Null]);
    for (v, at) in [
        (CValue::Arr(vec![CValue::Arr(vec![CValue::Num(1.0); 2])]), "point 1"),
        (rows(&[[0.0; 3], [0.0, f64::INFINITY, 0.0]]), "point 2"),
        (two, "point 1"),
        (CValue::Arr(Vec::new()), "at least one point"),
        (CValue::Null, "an array"),
    ] {
        let t = says(&[name.clone(), ("points", v)]);
        assert!(t.contains(at), "{t}");
    }
}

#[test]
fn ac3_the_limit_counts_both_forms() {
    let most = vec![[0.0, 0.0, 1.0]; MAX_GIVEN_POINTS];
    let more = vec![[0.0, 0.0, 1.0]; MAX_GIVEN_POINTS + 1];
    assert!(create(&tree(), &[("name", s("n")), ("points", rows(&most))]).is_ok());
    assert!(refusal(&[("name", s("n")), ("points", rows(&more))]).1.contains("at most 10000"));
    assert_eq!(parse_coordinates(&"0 0 1;".repeat(MAX_GIVEN_POINTS), LengthUnit::M).unwrap(), most);
    let e = parse_coordinates(&"0 0 1;".repeat(MAX_GIVEN_POINTS + 1), LengthUnit::M).unwrap_err();
    assert!(e.to_string().contains("more than 10000 points"), "{e}");

    // Blanks count as well.
    let wide = |n: usize| parse_coordinates(&format!("1 2 3{}", " ".repeat(n - 5)), LengthUnit::M);
    assert_eq!(wide(MAX_COORDINATES_BYTES).unwrap(), [[1.0, 2.0, 3.0]]);
    assert!(wide(MAX_COORDINATES_BYTES + 1).unwrap_err().to_string().contains("longer than 1048576 bytes"));

    // The limit is for calls. A value with more points is read.
    assert_eq!(points_of(&point_set_value(&more)).unwrap().len(), MAX_GIVEN_POINTS + 1);
}

/// AC-6: an event that does not say the truth about its value changes nothing.
#[test]
fn ac6_an_event_with_another_value_is_refused() {
    let good = create(&tree(), &with_text("1 2 3", "mm")).unwrap();
    let CValue::Obj(good) = good.body else { panic!() };
    let other = point_set_value(&[[0.001, 0.002, 0.004]]);
    let CValue::Obj(mut frame) = point_set_value(&[[0.001, 0.002, 0.003]]) else { panic!() };
    frame.insert("frame".to_string(), s(ID));
    let with = |key: &str, v: CValue| {
        let CValue::Obj(mut o) = point_set_value(&[[0.001, 0.002, 0.003]]) else { panic!() };
        o.insert(key.to_string(), v);
        CValue::Obj(o)
    };
    let no_points = point_set_value(&[]);
    for (key, value, says) in [
        ("value", other, "digest"),
        ("value", CValue::Obj(frame), "world frame"),
        ("value", no_points, "at least one point"),
        ("value", with("kind", s("mesh")), "not a point set"),
        ("value", with("more", CValue::Null), "not a point set"),
        ("value", CValue::Null, "not an object"),
        ("digest", CValue::Null, "digest"),
        ("extra", CValue::Null, "exactly the keys"),
    ] {
        let mut body = good.clone();
        // With its own digest, so that the value itself is what is wrong.
        if key == "value" && says != "digest" {
            body.insert("digest".to_string(), s(value_digest(&to_canonical_bytes(&value).unwrap()).as_str()));
        }
        body.insert(key.to_string(), value);
        let mut t = tree();
        let e = t.apply_commit(&[TreeEvent::new("PointSetCreated", CValue::Obj(body))]).unwrap_err();
        assert!(e.to_string().contains(says), "{e}");
        assert_eq!(t.elements().count(), 0);
    }
}

#[test]
fn the_definition_is_complete() {
    let defs = command_defs().unwrap();
    assert_eq!(defs.len(), 1);
    assert_eq!(defs[0].id.to_string(), "geo.create_point_set");
    assert_eq!(defs[0].side_effect, fid_types::SideEffect::W2);
}
