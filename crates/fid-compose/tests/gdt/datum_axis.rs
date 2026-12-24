//! An axis across the direction that was stated for it is never used, neither as a datum nor as that of a
//! toleranced feature. Two rings of three or four points lie on two cylinders: the wall of the feature, and
//! one that lies across it. Which of them fits better is decided by a few micrometres.

use super::*;

/// The radius of a feature, how high it is, and how far the points of its two rings of four are outside,
/// in mm, mm and um.
type Rings = (f64, f64, [f64; 8]);

/// The smallest cylinder around the points lies across the shaft, and it was accepted as the datum.
const DATUMS: [Rings; 2] =
    [(50.0, 2.5, [2.0, 1.0, 4.0, 2.0, 3.0, 2.0, 5.0, 6.0]), (50.0, 10.0, [5.0, 2.0, 3.0, 1.0, 4.0, 1.0, 1.0, 0.0])];

/// The least-squares cylinder lies across the hole, and its axis was judged. With each, how far the least-squares
/// axis along the hole leans over the height of the hole, in mm, by another program (scipy `least_squares`).
const HOLES: [(Rings, f64); 2] = [
    ((10.0, 10.0, [2.0, 3.0, 5.0, 0.0, 6.0, 0.0, 0.0, 3.0]), 0.005_409_238),
    ((10.0, 20.0, [2.0, 4.0, 5.0, 4.0, 1.0, 5.0, 2.0, 3.0]), 0.001_414_284),
];

/// These were reported first.
const NO_FIT: Rings = (50.0, 2.5, [0.0, 4.0, 1.0, 5.0, 2.0, 3.0, 6.0, 0.0]);

fn rings((radius, height, off): Rings) -> Vec<[f64; 3]> {
    let turn = [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)];
    let at = |i: usize, um: f64| {
        let (r, (x, y)) = (radius + um * 1e-3, turn[i % 4]);
        [r * x, r * y, if i < 4 { 0.0 } else { height }]
    };
    off.into_iter().enumerate().map(|(i, um)| at(i, um)).collect()
}

/// A point set about the origin. Where another place rounds the last digit in another way, the fit may give
/// up instead of finding the wrong cylinder.
fn there(t: &mut Track, name: &str, points: &[[f64; 3]]) -> String {
    let rows = points.iter().map(|p| CValue::Arr(p.map(|v| CValue::Num(v * 1e-3)).to_vec())).collect();
    id(&ok(t, "geo.create_point_set@1", &[("name", s(name)), ("points", CValue::Arr(rows))]), "element")
}

/// The error says that nothing was shown about the cylinder, and what the user has to do.
#[track_caller]
fn no_datum(e: &Envelope, label: &str) {
    let Some(error) = &e.error else { panic!("the axis lies across the feature, and it was used: {e:?}") };
    for part in [format!("flagged_fit{{{label}}}").as_str(), "this one is no datum", "measure more points"] {
        assert!(error.message.contains(part), "{part}: {}", error.message);
    }
}

fn datum(t: &mut Track, label: &str, feature: &str, kind: &str) {
    let mut datum = vec![
        ("label", s(label)),
        ("feature", s(feature)),
        ("feature_type", s(kind)),
        ("direction", CValue::Arr([0.0, 0.0, 1.0].map(CValue::Num).to_vec())),
    ];
    if kind == "cylinder" {
        datum.push(("side", s("external")));
    }
    ok(t, "gdt.define_datum@1", &datum);
}

/// A project with a part, and its square end face about the origin.
fn face() -> (Track, String, String, String) {
    let base = temp_dir("gdt-axis-across");
    new_project(&base);
    let mut t = open(&base, false);
    let Part { plan, run, .. } = part(&mut t);
    adopt(&mut t, &plan);
    let top = there(&mut t, "top", &grid(|u, v| [20.0 * u - 10.0, 20.0 * v - 10.0, 0.0]));
    (t, plan, run, top)
}

#[test]
fn an_axis_across_the_shaft_is_no_datum() {
    let (mut t, plan, run, top) = face();
    // The end face of the shaft is square to it.
    for (label, points) in ["A", "B", "C"].into_iter().zip([DATUMS[0], DATUMS[1], NO_FIT]) {
        let shaft = there(&mut t, "shaft", &rings(points));
        datum(&mut t, label, &shaft, "cylinder");
        let square = located("Perpendicularity", "0.05", "planar", label, None);
        let square = characteristic(&mut t, &plan, &format!("square to {label}"), &square);
        let datums = json(&format!(r#"["{label}"]"#));
        let frame = send(&mut t, "gdt.build_drf@1", obj(&[("char", s(&square)), ("datums", datums)]));
        let of = [("char", s(&square)), ("run", s(&run)), ("points", s(&top))];
        let value = send(&mut t, "check.eval_perpendicularity@1", obj(&of));
        no_datum(&frame, label);
        no_datum(&value, label);
    }

    // An oval shaft with enough points is a datum, and the face is square to it.
    let oval = (0..36).map(|i| {
        let turn = f64::from(i % 12) * std::f64::consts::TAU / 12.0;
        let r = 10.0 + 0.002 * (2.0 * turn).cos();
        [r * turn.cos(), r * turn.sin(), 10.0 * f64::from(i / 12)]
    });
    let shaft = there(&mut t, "oval", &oval.collect::<Vec<_>>());
    datum(&mut t, "E", &shaft, "cylinder");
    let square = located("Perpendicularity", "0.05", "planar", "E", None);
    let square = characteristic(&mut t, &plan, "square to E", &square);
    let frame = ok(&mut t, "gdt.build_drf@1", &[("char", s(&square)), ("datums", json(r#"["E"]"#))]);
    let frame = ok(&mut t, "gdt.get_drf@1", &[("id", s(&id(&frame, "id")))]);
    let CValue::Arr(z) = member(&frame, &["axes", "z"]) else { panic!("{frame:?}") };
    assert!((bits(&z[2]) - 1.0).abs() < 1e-9, "{z:?}");
    let of = [("char", s(&square)), ("run", s(&run)), ("points", s(&top))];
    let value = ok(&mut t, "check.eval_perpendicularity@1", &of);
    assert!(number(&value, &["measured", "mm"]) < 1e-4, "{value:?}");
}

/// The axis along the hole is judged instead. It is not proven to be the best one, so nothing is decided by it.
#[test]
fn an_axis_across_the_hole_is_not_judged() {
    let (mut t, plan, run, top) = face();
    datum(&mut t, "D", &top, "plane");
    let ends = |h: f64| ("ends", obj(&[("mm", CValue::Arr(vec![CValue::Num(0.0), CValue::Num(h)]))]));
    for (n, (points, lean)) in HOLES.into_iter().enumerate() {
        let hole = there(&mut t, "hole", &rings(points));
        let square = located("Perpendicularity", "0.05", "diametrical", "D", None);
        let square = characteristic(&mut t, &plan, &format!("hole {n}"), &square);
        let of = [
            ("char", s(&square)),
            ("run", s(&run)),
            ("points", s(&hole)),
            ("variant", s("axis_ls_cylinder")),
            ends(points.1),
        ];
        // With and without the ends of the hole.
        for of in [&of[..4], &of[..]] {
            let value = ok(&mut t, "check.eval_perpendicularity@1", of);
            // The axis is judged between the outermost points along itself, which is a little more than the height.
            let mm = number(&value, &["measured", "mm"]);
            assert!((mm - lean).abs() < 2e-3 * lean, "{mm} {lean}");
            let CValue::Arr(flags) = member(&value, &["flags"]) else { panic!("{value:?}") };
            assert!(flags.contains(&s("local_optimum_only")), "{flags:?}");
            assert_eq!(outcome(&mut t, &square, &run), "NOT_DECIDABLE");
        }
    }
}
