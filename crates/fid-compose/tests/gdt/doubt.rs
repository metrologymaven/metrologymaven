//! What a check cannot be sure of or cannot do, and that it says so in words a person can act on.

use super::one_state::{array, case, Case};
use super::*;

/// A point set where the numbers say, in metres: turned, shifted or scaled, the last digits decide which of
/// several equal planes is found, or that none is.
fn there(t: &mut Track, name: &str, points: &[[f64; 3]]) -> String {
    let rows = points.iter().map(|p| CValue::Arr(p.map(CValue::Num).to_vec())).collect();
    id(&ok(t, "geo.create_point_set@1", &[("name", s(name)), ("points", CValue::Arr(rows))]), "element")
}

fn datum(t: &mut Track, c: &Case, kind: &str, feature: &str, more: &[(&str, CValue)]) {
    let down = CValue::Arr([0.0, 0.0, -1.0].map(CValue::Num).to_vec());
    let mut of = vec![("plan", s(&c.plan)), ("label", s("A")), ("feature", s(feature)), ("feature_type", s(kind))];
    of.push(("direction", down));
    of.extend(more.iter().cloned());
    ok(t, "gdt.define_datum@1", &of);
}

fn parallel(t: &mut Track, c: &Case) -> (String, String) {
    let top = there(t, "top", &grid(|u, v| [0.05 * u, 0.03 * v, 0.02]));
    (characteristic(t, &c.plan, "top", &located("Parallelism", "0.020", "planar", "A", None)), top)
}

/// Several planes touch this face with the same smallest gap. A flat top is 0.0050 to 0.0258 mm out of
/// parallel to them (a linear program over all pairs of points gives the ends of their slopes). One of them
/// is taken for the value, and the reader is told about the others.
#[test]
fn a_datum_with_several_planes_says_what_the_others_give() {
    let c = case("gdt-equal-planes");
    let mut t = open(&c.base, true);
    let um = [[16.3, 2.7, -12.3], [-9.6, 16.0, 2.0], [-17.3, -0.8, -11.6]];
    let mut points = Vec::new();
    for (row, y) in um.iter().zip([0.0, 0.03, 0.06]) {
        points.extend(row.iter().zip([0.0, 0.05, 0.1]).map(|(h, x)| [x, y, h * 1e-6]));
    }
    let face = there(&mut t, "bottom", &points);
    datum(&mut t, &c, "plane", &face, &[]);
    let (char, top) = parallel(&mut t, &c);
    let size = sizes(&[("points", &[100.0, 60.0]), ("A", &[100.0, 60.0])]);
    let of = [("char", s(&char)), ("run", s(&c.run)), ("points", s(&top)), size, one_setup()];
    let result = ok(&mut t, "check.eval_parallelism@1", &of);
    let said = format!("{:?}", array(&result, "judged_on"));
    let range = "With them the value is from 0.0050 to 0.0258 mm, and a decision counts on the worst.";
    assert!(said.contains(range), "{said}");
    // The limit of 0.020 mm lies between them: whichever was taken, there is no CONFORMS.
    assert_ne!(outcome(&mut t, &char, &c.run), "CONFORMS");
}

/// A short oval shaft is a datum along the stated direction, though a cylinder that leans by 17 degrees is smaller. The
/// end face is square to it, and nothing is decided by it.
#[test]
fn a_short_oval_shaft_is_a_datum_along_the_stated_direction() {
    let c = case("gdt-oval-shaft");
    let mut t = open(&c.base, true);
    let oval = |z: f64| {
        (0..12).map(move |i| {
            let a = f64::from(i) * std::f64::consts::PI / 6.0;
            let r = 20.0 + 0.010 * (2.0 * a).cos();
            [r * a.cos(), r * a.sin(), z]
        })
    };
    let shaft: Vec<[f64; 3]> = [0.0, 1.5, 3.0].into_iter().flat_map(oval).collect();
    let shaft = given(&mut t, "shaft", &shaft);
    datum(&mut t, &c, "cylinder", &shaft, &[("side", s("external"))]);
    let char = characteristic(&mut t, &c.plan, "end", &located("Perpendicularity", "0.050", "planar", "A", None));
    let end = given(&mut t, "end", &grid(|u, v| [10.0 * u - 10.0, 10.0 * v - 10.0, 3.0]));
    let of = [("char", s(&char)), ("run", s(&c.run)), ("points", s(&end)), one_setup()];
    let value = ok(&mut t, "check.eval_perpendicularity@1", &of);
    let CValue::Arr(z) = member(&value, &["datum_mobility", "transform_used", "z"]) else { panic!("{value:?}") };
    assert!((bits(&z[2]) + 1.0).abs() < 1e-12 && bits(&z[0]).abs().max(bits(&z[1]).abs()) < 1e-9, "{z:?}");
    assert!(number(&value, &["measured", "mm"]) < 1e-6, "{value:?}");
    assert_eq!(outcome(&mut t, &char, &c.run), "NOT_DECIDABLE");
}

/// The rules have no row for straightness, and the refusal says that and not only a code.
#[test]
fn a_characteristic_without_a_rule_says_so() {
    let c = case("gdt-no-rule");
    let mut t = open(&c.base, true);
    let body = r#"{"definition":{},"fcf":{"segments":[{"material":"NONE","tolerance":{"text":"0.040","unit":"mm"},
        "zone_shape":{"non_diametrical":{}}}],"symbol":"Straightness"},"kind":{"qif":"Straightness"}}"#;
    let char = characteristic(&mut t, &c.plan, "line", body);
    let of = [("char", s(&char)), ("run", s(&c.run)), ("points", s(&c.top))];
    let e = send(&mut t, "check.eval_straightness@1", obj(&of)).error.unwrap();
    for part in ["chain_not_resolved{UNRESOLVED}", "it gets no value", "none for straightness yet"] {
        assert!(e.message.contains(part), "{part}: {}", e.message);
    }
}
