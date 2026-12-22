//! Bad parts, at least one for each check: the number that the check gives for them is within the
//! tolerance, and nobody may be told CONFORMS. Every number is worked out by hand in the comments.

use super::*;

/// A project with its rules, a part that stands in the world as [`world`] puts it, and the datums A,
/// B and C.
struct Bench {
    t: Track,
    plan: String,
    run: String,
}

type Params<'a> = &'a [(&'a str, CValue)];

fn numbers(v: &[f64]) -> CValue {
    CValue::Arr(v.iter().copied().map(CValue::Num).collect())
}

fn mm(v: &[f64]) -> CValue {
    obj(&[("mm", numbers(v))])
}

impl Bench {
    fn new(name: &str) -> Bench {
        let base = temp_dir(name);
        new_project(&base);
        let mut t = open(&base, true);
        let Part { plan, run, .. } = part(&mut t);
        adopt(&mut t, &plan);
        define_faces(&mut t, &plan);
        Bench { t, plan, run }
    }

    fn char(&mut self, body: &str) -> String {
        characteristic(&mut self.t, &self.plan, "c", body)
    }

    fn points(&mut self, p: &[[f64; 3]]) -> String {
        given(&mut self.t, "p", p)
    }

    /// The plane, circle or cylinder fitted to these points.
    fn fitted(&mut self, kind: &str, p: &[[f64; 3]]) -> String {
        let p = self.points(p);
        fit(&mut self.t, kind, &p)
    }

    fn decide(&mut self, char: &str, unit: &str) -> CValue {
        decision(&mut self.t, char, &self.run, unit)
    }

    /// The check of a new characteristic: its ID and the result.
    #[track_caller]
    fn check(&mut self, body: &str, command: &str, more: Params<'_>) -> (String, CValue) {
        let char = self.char(body);
        let mut own = vec![("char", s(&char)), ("run", s(&self.run))];
        // The checks that can lead to a decision take the statement about the setup.
        let decides = ["flatness", "distance", "parallelism", "perpendicularity", "angularity", "diameter"];
        let decides = [&decides[..], &["roundness", "cylindricity"]].concat();
        if decides.iter().any(|c| command.contains(c)) && !more.iter().any(|(k, _)| *k == "one_setup") {
            own.push(one_setup());
        }
        let result = ok(&mut self.t, command, &[&own[..], more].concat());
        (char, result)
    }

    /// The check of a new characteristic is refused with `code`.
    #[track_caller]
    fn refused(&mut self, body: &str, command: &str, more: Params<'_>, code: &str) {
        let char = self.char(body);
        let own = [("char", s(&char)), ("run", s(&self.run))];
        refused(&mut self.t, command, &[&own[..], more].concat(), code);
    }

    /// The check gives `value`, and the decision is NOT_DECIDABLE because of `code`, which result
    /// and decision explain in words.
    #[track_caller]
    fn undecided(&mut self, body: &str, command: &str, more: Params<'_>, value: f64, code: &str) {
        let (char, result) = self.check(body, command, more);
        let unit = if command.contains("angle@") { "deg" } else { "mm" };
        measured(&result, value, unit);
        self.not_proven(&char, &result, unit, code);
    }

    /// The check gives `value`, and the decision is `outcome`; without one, `code` is the reason.
    #[track_caller]
    fn decided(
        &mut self,
        body: &str,
        command: &str,
        more: Params<'_>,
        value: f64,
        (outcome, code): (&str, Option<&str>),
    ) {
        let (char, result) = self.check(body, command, more);
        measured(&result, value, "mm");
        let d = self.decide(&char, "mm");
        assert_eq!((id(&d, "outcome").as_str(), text_at(&d, &["reason"]).as_deref()), (outcome, code), "{d:?}");
        if code.is_none() {
            // Whoever reads the decision reads what it rests on too, and who stated it.
            let CValue::Arr(rests) = member(&d, &["judged_on"]) else { panic!("{d:?}") };
            let rests: Vec<String> =
                rests.iter().map(|r| if let CValue::Str(r) = r { r.clone() } else { panic!("{r:?}") }).collect();
            assert!(rests.iter().any(|r| r.contains("one setup") && r.contains("stated by a person")), "{rests:?}");
            if let Some((_, waves)) = more.iter().find(|(k, _)| *k == "waves_per_turn") {
                let CValue::Num(n) = waves else { panic!("{waves:?}") };
                let said = format!("up to {n} waves per turn was stated by a person");
                assert!(rests.iter().any(|r| r.contains(&said)), "{rests:?}");
            }
        }
    }

    #[track_caller]
    fn not_proven(&mut self, char: &str, result: &CValue, unit: &str, code: &str) {
        let d = self.decide(char, unit);
        assert_eq!((id(&d, "outcome").as_str(), id(&d, "reason").as_str()), ("NOT_DECIDABLE", code), "{d:?}");
        assert_eq!(member(&d, &["probability_conforming"]), CValue::Null);
        for v in [result, &d] {
            let CValue::Arr(gaps) = member(v, &["not_proven"]) else { panic!("{v:?}") };
            let gap = gaps.iter().find(|g| id(g, "code") == code).unwrap_or_else(|| panic!("no {code} in {gaps:?}"));
            // What is not known, and what to do about it.
            assert!(id(gap, "text").len() > 30 && id(gap, "next").len() > 15, "{gap:?}");
            let CValue::Arr(l) = member(v, &["limitations"]) else { panic!("{v:?}") };
            assert!(l.contains(&s("agent_draft_unreviewed")), "{l:?}");
        }
    }
}

fn form(kind: &str, tolerance: &str) -> String {
    FLATNESS.replace("Flatness", kind).replace("0.012", tolerance)
}

/// A dimension with the deviations `min` and `max` from `nominal`, in millimetres.
fn size(kind: &str, nominal: &str, min: &str, max: &str) -> String {
    let body = DIAMETER
        .replace("Diameter", kind)
        .replace(r#""text":"10""#, &format!(r#""text":"{nominal}""#))
        .replace(r#""min":{"text":"0""#, &format!(r#""min":{{"text":"{min}""#))
        .replace("0.030", max);
    if kind.starts_with("Distance") {
        body.replace(r#""nominal":{"#, r#""nominal":{"analysis_mode":{"distance":"THREEDIMENSIONAL"},"#)
    } else {
        body
    }
}

/// Eight points of a circle about (30, 20), at the radii that `r` gives: 0 to 3 are on the axes of
/// the part, and 4 to 7 between them.
fn ring(z: f64, r: impl Fn(usize) -> f64) -> Vec<[f64; 3]> {
    [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0), (0.6, 0.8), (-0.8, 0.6), (-0.6, -0.8), (0.8, -0.6)]
        .iter()
        .enumerate()
        .map(|(i, (x, y))| [30.0 + r(i) * x, 20.0 + r(i) * y, z])
        .collect()
}

/// The flatness of this surface is 0.016 mm. Its points are 0.0089 mm from the plane fitted to them,
/// and a surface that is 0.15 mm off is within 0.2 mm, though a profile tolerance of 0.2 mm allows
/// 0.1 mm to either side.
#[test]
fn a_check_does_not_judge_a_characteristic_of_another_kind() {
    let mut b = Bench::new("gdt-kinds");
    let rough = b.points(&grid(|u, v| [50.0 * u, 30.0 * v, 20.0 + 0.008 * (1.0 - 2.0 * ((u + v) % 2.0))]));
    let plane = fit(&mut b.t, "plane", &rough);
    let flat = b.points(&grid(|u, v| [50.0 * u, 30.0 * v, 20.15]));
    let nominal = b.fitted("plane", &grid(|u, v| [50.0 * u, 30.0 * v, 20.0]));
    let deviation =
        |points: &str, nominals: &str| [("points", s(points)), ("nominals", s(nominals)), ("frame", s("world"))];
    let kind = "characteristic_kind_mismatch";
    let own = deviation(&rough, &plane);
    b.refused(&form("Flatness", "0.012"), "check.eval_deviation@1", &own, kind);
    b.refused(&form("SurfaceProfile", "0.2"), "check.eval_deviation@1", &deviation(&flat, &nominal), kind);
    // A plane fitted to the very points is not their nominal.
    b.refused(&size("DistanceFrom", "0", "-0.01", "0.01"), "check.eval_deviation@1", &own, "nominal_is_measured");
    // The tolerance of a deviation is about 0, not about a distance.
    let far = deviation(&flat, &nominal);
    b.refused(&size("DistanceFrom", "0.2", "-0.1", "0.1"), "check.eval_deviation@1", &far, "nominal_not_zero");
    let of = |property: &str| [("element", s(&plane)), ("property", s(property)), ("authored_unit", s("mm"))];
    b.refused(&form("Flatness", "0.012"), "check.eval_scalar@1", &of("width"), kind);
    // One size of a slot does not stand for the other.
    b.refused(&size("Width", "10", "0", "0.03"), "check.eval_scalar@1", &of("length"), kind);
    // A size at maximum material is the diameter of the feature and nothing else.
    let depth = b.char(&size("Depth", "10", "0", "0.03"));
    let hole = b.points(&[ring(2.0, |_| 5.01), ring(18.0, |_| 5.01)].concat());
    let mmc = located("Position", "0.10", "diametrical", "ABC", Some(&depth));
    let of = [("points", s(&hole)), ("true_position", mm(&[30.0, -20.0, 0.0])), ("side", s("internal"))];
    b.refused(&mmc, "check.eval_position@1", &of, kind);
}

/// Three points always lie in a plane, also when each was probed twice, and three points of an oval
/// lie on a circle.
#[test]
fn form_needs_more_places_than_fit_the_feature_exactly() {
    let mut b = Bench::new("gdt-form-few");
    let three = [[0.0, 0.0, 20.0], [100.0, 0.0, 20.5], [0.0, 60.0, 19.0]];
    let twice = b.points(&[three, three].concat());
    let flat = form("Flatness", "0.012");
    b.refused(&flat, "check.eval_flatness@1", &[("points", s(&twice))], "too_few_points");
    let line: Vec<_> = (0..5).map(|i| f64::from(i) * 10.0).map(|x| [x, x, 20.0]).collect();
    let line = b.points(&line);
    b.refused(&flat, "check.eval_flatness@1", &[("points", s(&line))], "points_on_one_line");
    let section = ring(0.0, |i| if i == 0 { 5.2 } else { 5.0 });
    let twice = b.points(&[&section[..3], &section[..3]].concat());
    let sections = ("sections", CValue::Arr(vec![s(&twice)]));
    b.refused(&form("Circularity", "0.012"), "check.eval_roundness@1", &[sections], "too_few_points");
    let five = [&section[..3], &ring(20.0, |_| 5.0)[..2]].concat();
    let twice = b.points(&[&five[..], &five[..]].concat());
    let round = form("Cylindricity", "0.012");
    b.refused(&round, "check.eval_cylindricity@1", &[("points", s(&twice))], "too_few_points");
    // One section says nothing about the cylinder along its axis.
    let one = b.points(&section);
    b.refused(&round, "check.eval_cylindricity@1", &[("points", s(&one))], "points_in_one_plane");
}

/// Five exact points within 37 degrees of a direction, or on one half of the wall: the roundness of
/// what was probed is 0, and the rest was not probed.
#[test]
fn a_part_of_a_circle_does_not_show_roundness() {
    let mut b = Bench::new("gdt-arc");
    let arc = [(1.0, 0.0), (0.8, 0.6), (0.8, -0.6), (0.96, 0.28), (0.96, -0.28)];
    let one = b.points(&arc.map(|(x, y)| [30.0 + 5.01 * x, 20.0 + 5.01 * y, 0.0]));
    let sections = [("sections", CValue::Arr(vec![s(&one)]))];
    let round = form("Circularity", "0.012");
    b.undecided(&round, "check.eval_roundness@1", &sections, 0.0, "too_few_sections");
    let all: Vec<_> = [1.0, 10.0, 19.0]
        .map(|z| b.points(&arc.map(|(x, y)| [30.0 + 5.01 * x, 20.0 + 5.01 * y, z])))
        .iter()
        .map(|p| s(p))
        .collect();
    let sections = [("sections", CValue::Arr(all)), sizes(&[("sections", &[20.0])])];
    b.undecided(&round, "check.eval_roundness@1", &sections, 0.0, "part_of_circle_only");
    let half = |z: f64| ring(z, |_| 5.01).into_iter().filter(|p| p[0] > 29.9).collect::<Vec<_>>();
    let wall = b.points(&[half(0.0), half(10.0), half(20.0)].concat());
    let points = [("points", s(&wall)), sizes(&[("points", &[20.0])])];
    b.undecided(&form("Cylindricity", "0.012"), "check.eval_cylindricity@1", &points, 0.0, "part_of_circle_only");
}

/// An oval hole: 10.10 mm across x, 9.92 mm across y and 10.01 mm between. The least-squares circle
/// has the mean radius (2 * 5.05 + 2 * 4.96 + 4 * 5.005) / 8 = 5.005 mm, so 10.01 mm, within 10.00
/// to 10.03 mm. A pin of 9.93 mm does not go in.
#[test]
fn a_mean_size_does_not_hide_an_oval() {
    let mut b = Bench::new("gdt-oval");
    let oval = ring(0.0, |i| [5.05, 4.96, 5.05, 4.96, 5.005, 5.005, 5.005, 5.005][i]);
    let points = b.points(&oval);
    let circle = [("feature", s(&points)), ("variant", s("ls_circle3"))];
    let bore = size("Diameter", "10", "0", "0.030");
    b.undecided(&bore, "check.eval_diameter@1", &circle, 10.01, "section_only");
    b.undecided(&size("Radius", "5", "0", "0.015"), "check.eval_radius@1", &circle, 5.005, "no_proof_yet");
    // The same hole in three sections. The widest gap of 53 degrees between two points makes 0.045 mm
    // from the mean radius at the points 0.075 mm between them, when the hole has up to two waves.
    let r = |i: usize| [5.05, 4.96, 5.05, 4.96, 5.005, 5.005, 5.005, 5.005][i];
    let wall = b.points(&[ring(1.0, r), ring(10.0, r), ring(19.0, r)].concat());
    let mut wall = vec![("feature", s(&wall)), ("variant", s("ls_cylinder")), sizes(&[("feature", &[20.0])])];
    let command = "check.eval_diameter@1";
    b.decided(&bore, command, &wall, 10.01, ("NOT_DECIDABLE", Some("part_of_circle_only")));
    wall.push(("waves_per_turn", CValue::Num(2.0)));
    // So much on a radius of 5 mm turns the section as well, and eight points do not say how far.
    for limits in [("0", "0.030"), ("-0.2", "0.2")] {
        let bore = size("Diameter", "10", limits.0, limits.1);
        b.decided(&bore, command, &wall, 10.01, ("NOT_DECIDABLE", Some("shape_too_large")));
    }
    // The same oval with a point every 15 degrees is 9.92 to 10.10 mm, and the ends are 1 mm further.
    let section = |z: f64| {
        (0..24).map(move |i| {
            let a = f64::from(i) * std::f64::consts::PI / 12.0;
            let r = 5.005 + 0.045 * (2.0 * a).cos();
            [r * a.cos(), r * a.sin(), z]
        })
    };
    let close: Vec<[f64; 3]> = [1.0, 10.0, 19.0].into_iter().flat_map(section).collect();
    let close = b.points(&close);
    wall[0] = ("feature", s(&close));
    for (min, max, outcome) in [
        ("0", "0.030", ("NOT_DECIDABLE", Some("range_not_within"))),
        ("-0.1", "0.11", ("NOT_DECIDABLE", Some("range_not_within"))),
        // The oval can lie the other way in the middle, so by the ends it can be 0.13 mm of the radius.
        ("-0.3", "0.3", ("CONFORMS", None)),
    ] {
        b.decided(&size("Diameter", "10", min, max), command, &wall, 10.01, outcome);
    }
    // Three points are always on a circle, and those of a section beside the middle of a sphere are
    // on a smaller one.
    let three = b.points(&oval[..3]);
    let few = [("feature", s(&three)), ("variant", s("ls_circle3"))];
    b.refused(&bore, "check.eval_diameter@1", &few, "too_few_points");
    let sphere = size("SphericalDiameter", "10", "0", "0.030");
    b.refused(&sphere, "check.eval_diameter@1", &circle, "characteristic_kind_mismatch");
}

/// A wall at 90.4 degrees to the floor, and 90 -0.5/+0 degrees allowed. Fitted planes have no
/// inside, so the angle comes out as 89.6 degrees.
#[test]
fn an_angle_is_not_taken_for_its_supplement() {
    let mut b = Bench::new("gdt-angle");
    let (sine, cosine) = 0.4f64.to_radians().sin_cos();
    let floor = b.fitted("plane", &grid(|u, v| [10.0 * u, 10.0 * v, 0.0]));
    let wall = b.fitted("plane", &grid(|u, v| [-10.0 * v * sine, 10.0 * u, 10.0 * v * cosine]));
    let of = [("a", s(&floor)), ("b", s(&wall))];
    let below = ANGLE.replace(r#""max":{"text":"0.5""#, r#""max":{"text":"0""#);
    // Neither is decided, also not that the wall is bad: it is good for 90 -0/+0.5 degrees.
    let above = ANGLE.replace(r#""min":{"text":"-0.5""#, r#""min":{"text":"0""#);
    for body in [below.as_str(), above.as_str(), ANGLE] {
        b.undecided(body, "check.eval_angle@1", &of, 89.6, "no_proof_yet");
    }
    b.refused(ANGLE, "check.eval_angle@1", &[("a", s(&wall)), ("b", s(&wall))], "same_element");
}

/// A plate that is 20.0 mm thick in the middle, 19.9 mm at one end and 20.1 mm at the other, and
/// 20 +-0.05 mm allowed.
#[test]
fn a_distance_between_faces_holds_at_every_point_of_them() {
    let mut b = Bench::new("gdt-wedge");
    let bottom = b.fitted("plane", &grid(|u, v| [50.0 * u, 30.0 * v, 0.0]));
    let top = b.fitted("plane", &grid(|u, v| [50.0 * u, 30.0 * v, 20.0 + 0.1 * (u - 1.0)]));
    let space = ("measurand", json(r#"{"kind":"3d"}"#));
    let of = [("a", s(&bottom)), ("b", s(&top)), space.clone()];
    // From the centre of the first plane along the normal of the second, which leans by 2 mrad:
    // 20 mm times the cosine of that.
    let value = 20.0 / (1.0f64 + 0.002 * 0.002).sqrt();
    let plate = size("Thickness", "20", "-0.05", "0.05");
    b.undecided(&plate, "check.eval_distance@1", &of, value, "extent_unknown");
    // With the size of both faces, and U = 4 um that grows by a half on the way to the corners.
    let of = [&of[..], &[sizes(&[("a", &[100.0, 60.0]), ("b", &[100.0, 60.0])])]].concat();
    for (min, max, outcome) in [
        ("-0.05", "0.05", ("NONCONFORMS", None)),
        ("-0.098", "0.098", ("NOT_DECIDABLE", Some("range_not_within"))),
        ("-0.12", "0.12", ("CONFORMS", None)),
    ] {
        b.decided(&size("Thickness", "20", min, max), "check.eval_distance@1", &of, value, outcome);
    }
    let same = [("a", s(&bottom)), ("b", s(&bottom)), space.clone()];
    b.refused(&plate, "check.eval_distance@1", &same, "same_element");
    // A distance in space of 130 mm is 50 mm seen along z.
    let (p, q) = (b.points(&[[0.0; 3]]), b.points(&[[30.0, 40.0, 120.0]]));
    let seen = ("measurand", json(&format!(r#"{{"kind":"projected","plane":"{bottom}"}}"#)));
    let of = [("a", s(&p)), ("b", s(&q)), seen];
    b.refused(&size("DistanceBetween", "50", "-0.1", "0.1"), "check.eval_distance@1", &of, "measurand_mismatch");
    // The centre of a dented hole is not where the pin goes (see the position of one below).
    let hole = b.fitted("circle3", &ring(0.0, |_| 5.01));
    let of = [("a", s(&p)), ("b", s(&hole)), space];
    let apart = size("DistanceBetween", "36.056", "-0.1", "0.1");
    b.undecided(&apart, "check.eval_distance@1", &of, 1300f64.sqrt(), "least_squares_axis");
}

/// A block that is 10.0 mm wide at one end and 9.8 mm at the other, and 10 +-0.05 mm allowed. The
/// caliper says 10.0 mm, which is only the greatest width.
#[test]
fn the_greatest_width_is_not_the_least() {
    let mut b = Bench::new("gdt-caliper");
    let block = b.points(&[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.1, 40.0, 0.0], [9.9, 40.0, 0.0]]);
    let along = ("direction", numbers(&[0.6, 0.8, 0.0]));
    let width = size("Width", "10", "-0.05", "0.05");
    let of = [("points", s(&block)), along.clone()];
    b.undecided(&width, "check.eval_caliper@1", &of, 10.0, "greatest_extent_only");
    let once = b.points(&[[1.0, 2.0, 3.0], [1.0, 2.0, 3.0]]);
    b.refused(&width, "check.eval_caliper@1", &[("points", s(&once)), along], "too_few_points");
}

/// A surface 0.08 mm to one side of its nominal plane, and -0.03 to +0.1 mm allowed. The value has no
/// sign, and neither has the normal of a fitted plane. Nor does anybody know what the coordinates were
/// aligned to: after a best fit of the part on these points the deviation is smaller. So there is no
/// decision whatever the limits are.
#[test]
fn a_deviation_does_not_say_to_which_side() {
    let mut b = Bench::new("gdt-side");
    let nominal = b.fitted("plane", &grid(|u, v| [50.0 * u, 30.0 * v, 0.0]));
    for z in [0.08, -0.08] {
        let p = b.points(&grid(|u, v| [50.0 * u, 30.0 * v, z]));
        let of = [("points", s(&p)), ("nominals", s(&nominal)), ("frame", s("world"))];
        let one_side = size("DistanceFrom", "0", "-0.03", "0.1");
        let both = size("DistanceFrom", "0", "-0.1", "0.1");
        let narrow = size("DistanceFrom", "0", "-0.01", "0.01");
        for body in [one_side, both, narrow] {
            b.undecided(&body, "check.eval_deviation@1", &of, 0.08, "alignment_unknown");
        }
    }
}

/// One point, or two, or three on a line leave a direction in which the surface can lean as it
/// likes. The top here leans by 40 um over the part.
#[test]
fn a_surface_needs_three_places_that_are_not_on_a_line() {
    let mut b = Bench::new("gdt-few");
    let top = |x: f64, y: f64| [x, y, 20.0 + 0.040 * y / 60.0];
    let one = top(10.0, 10.0);
    for (points, code) in [
        (vec![one], "too_few_points"),
        (vec![one, one, one], "too_few_points"),
        (vec![one, top(90.0, 10.0)], "too_few_points"),
        (vec![one, top(50.0, 10.0), top(90.0, 10.0)], "points_on_one_line"),
    ] {
        let p = ("points", s(&b.points(&points)));
        for (kind, command) in [
            ("Parallelism", "check.eval_parallelism@1"),
            ("Perpendicularity", "check.eval_perpendicularity@1"),
            ("Angularity", "check.eval_angularity@1"),
        ] {
            let mut of = vec![p.clone()];
            if kind == "Perpendicularity" {
                of.push(("direction", numbers(&[1.0, 0.0, 0.0])));
            }
            if kind == "Angularity" {
                of.push(("direction", numbers(&[0.0, 0.5, -0.866])));
                of.push(("basic_angle", obj(&[("deg", CValue::Num(30.0))])));
            }
            b.refused(&located(kind, "0.010", "planar", "ABC", None), command, &of, code);
        }
    }
    // The face that A was made from is parallel to A whatever the other face does.
    let a = b.points(&grid(|u, v| [50.0 * u, 30.0 * v, 0.0]));
    let parallel = located("Parallelism", "0.010", "planar", "A", None);
    b.refused(&parallel, "check.eval_parallelism@1", &[("points", s(&a))], "toleranced_feature_is_datum");
}

/// A hole through a block of 20 mm whose axis leans 0.6 mrad. Over the probed 16 mm that is 9.6 um,
/// and over the block it is 12 um, more than the 10 um allowed. Neither is a verdict: the axis of the
/// largest pin can lie elsewhere.
#[test]
fn an_axis_is_judged_over_the_whole_feature() {
    let mut b = Bench::new("gdt-lean");
    let lean: f64 = 6e-4;
    let up = (1.0 - lean * lean).sqrt();
    let hole = b.points(&tube([70.0, 30.0, 2.0], [0.6 * lean, 0.8 * lean, up], 16.0 / up));
    let square = located("Perpendicularity", "0.010", "diametrical", "A", None);
    let command = "check.eval_perpendicularity@1";
    let probed = [("points", s(&hole)), ("variant", s("axis_ls_cylinder"))];
    b.undecided(&square, command, &probed, 16.0 * lean / up, "axis_ends_unknown");
    // The frame looks down, so the block reaches from -20 to 0 mm along its first axis.
    let ends = |a: f64, b: f64| [&probed[..], &[("ends", mm(&[a, b]))]].concat();
    let whole = 20.0 * lean / up;
    b.undecided(&square, command, &ends(-20.0, 0.0), whole, "least_squares_axis");
    // Ends that leave out a part of what was probed are not those of the feature.
    b.refused(&square, command, &ends(-10.0, 0.0), "ends_leave_out_points");
    let wide = located("Perpendicularity", "0.050", "diametrical", "A", None);
    b.undecided(&wide, command, &ends(-20.0, 0.0), whole, "least_squares_axis");
}

/// A hole of radius 5.01 mm with a dent to 4.91 mm on the side of -x, at two heights. The largest pin
/// that goes in lies about 0.05 mm to the other side, where it touches the dent (4.91 + 0.05) and the
/// wall (5.01 - 0.05), so the position is about 0.10 mm. The least-squares axis moves by only about
/// 2/9 of the 0.1 mm, which gives less than 0.05 mm. 0.08 mm is allowed.
#[test]
fn a_least_squares_axis_does_not_prove_a_position() {
    let mut b = Bench::new("gdt-dent");
    let dented = |z: f64| {
        let dent = [30.0 - 4.91 * 0.96, 20.0 + 4.91 * 0.28, z];
        [ring(z, |_| 5.01), vec![dent]].concat()
    };
    let hole = b.points(&[dented(0.0), dented(20.0)].concat());
    let of = [("points", s(&hole)), ("true_position", mm(&[30.0, -20.0, 0.0])), ("ends", mm(&[-20.0, 0.0]))];
    let place = located("Position", "0.08", "diametrical", "ABC", None);
    let (char, result) = b.check(&place, "check.eval_position@1", &of);
    let value = number(&result, &["measured", "mm"]);
    assert!(value > 0.02 && value < 0.06, "{value}");
    b.not_proven(&char, &result, "mm", "least_squares_axis");
    let d = b.decide(&char, "mm");
    for v in [&result, &d] {
        assert!(format!("{:?}", member(v, &["limitations"])).contains("axis_is_least_squares_not_mating"), "{v:?}");
    }
    // What the evaluator says about its result is said by the decision as well.
    let CValue::Arr(flags) = member(&result, &["flags"]) else { panic!() };
    let CValue::Arr(told) = member(&d, &["flags"]) else { panic!() };
    assert!(flags.iter().all(|f| told.contains(f)), "{flags:?} {told:?}");
}

/// A datum bore is not a shaft: the largest cylinder in it is not the smallest around it.
#[test]
fn a_cylindrical_datum_says_whether_it_is_a_hole() {
    let mut b = Bench::new("gdt-bore");
    let bore = b.points(&[ring(2.0, |_| 5.01), ring(18.0, |_| 5.01)].concat());
    let datum = [
        ("plan", s(&b.plan)),
        ("label", s("D")),
        ("feature", s(&bore)),
        ("feature_type", s("cylinder")),
        ("direction", numbers(&[0.0, 0.0, 1.0])),
    ];
    refused(&mut b.t, "gdt.define_datum@1", &datum, "side_missing");
    ok(&mut b.t, "gdt.define_datum@1", &[&datum[..], &[("side", s("internal"))]].concat());
    let char = b.char(&located("Parallelism", "0.1", "planar", "A", None));
    let of_d = [("char", s(&char)), ("datums", json(r#"["D"]"#))];
    refused(&mut b.t, "gdt.build_drf@1", &of_d, "unsupported_datum_type_p1a");
}

/// The least-squares diameter of the hole is 10.020 mm. Asked afterwards for the smallest size
/// instead (SN), the old value is no answer.
#[test]
fn a_value_does_not_answer_a_question_that_came_later() {
    let mut b = Bench::new("gdt-later");
    let hole = b.points(&[ring(2.0, |_| 5.01), ring(10.0, |_| 5.01), ring(18.0, |_| 5.01)].concat());
    let of = [
        ("feature", s(&hole)),
        ("variant", s("ls_cylinder")),
        ("waves_per_turn", CValue::Num(2.0)),
        sizes(&[("feature", &[16.0])]),
    ];
    let (char, _) = b.check(DIAMETER, "check.eval_diameter@1", &of);
    assert_eq!(id(&b.decide(&char, "mm"), "outcome"), "CONFORMS");
    // Without a word about the error of one point there is no decision.
    let mean = [
        ("char", s(&char)),
        ("run", s(&b.run)),
        ("rule", s("dr:simple-acceptance@1")),
        ("expanded_uncertainty", obj(&[("mm", CValue::Num(0.004))])),
        ("coverage_factor", CValue::Num(2.0)),
        ("basis", s("certificate of the machine")),
        ("uncertainty_of", s("this_value")),
    ];
    let d = ok(&mut b.t, "check.decide_result@1", &mean);
    assert_eq!((id(&d, "outcome").as_str(), id(&d, "reason").as_str()), ("NOT_DECIDABLE", "point_error_unknown"));
    let in_degrees = [&mean[..], &[("point_error", obj(&[("deg", CValue::Num(0.1))]))]].concat();
    refused(&mut b.t, "check.decide_result@1", &in_degrees, "point_error");
    // Other limits are a question that the same value answers.
    let edit = |path: &str, value: &str| {
        [("char", s(&char)), ("set", json(&format!(r#"[{{"path":"{path}","value":{value}}}]"#)))]
    };
    ok(&mut b.t, "gdt.edit_characteristic@1", &edit("dimension/limits/linear/max", r#"{"text":"0.010","unit":"mm"}"#));
    let d = b.decide(&char, "mm");
    assert_eq!(id(&d, "outcome"), "NONCONFORMS");
    // Before the part is rejected: where the worst point is, and to measure it again.
    let advice = id(&d, "advice");
    assert!(
        advice.contains("measure it once more")
            && advice.contains("reject the part")
            && advice.contains(" mm.")
            && advice.contains(" z "),
        "{advice}"
    );
    ok(&mut b.t, "gdt.edit_characteristic@1", &edit("dimension/modifiers", r#"{"significance":"SN"}"#));
    let params = [
        ("char", s(&char)),
        ("run", s(&b.run)),
        ("rule", s("dr:simple-acceptance@1")),
        ("expanded_uncertainty", obj(&[("mm", CValue::Num(0.004))])),
        ("coverage_factor", CValue::Num(2.0)),
        ("basis", s("certificate of the machine")),
        ("uncertainty_of", s("this_value")),
    ];
    refused(&mut b.t, "check.decide_result@1", &params, "unsupported_requirement");
}

/// The inputs of the last review that got a CONFORMS: other points on the face of the datum, one end
/// of a leaning top, two single points, a tilted oval seen from above, and an uncertainty of 1 mm.
#[test]
fn the_parts_of_the_review_get_no_pass() {
    let mut b = Bench::new("gdt-review");
    let whole: &[f64] = &[100.0, 60.0];
    let faces = sizes(&[("points", whole), ("A", whole)]);
    let parallel = located("Parallelism", "0.050", "planar", "A", None);
    // The face of datum A at other places, half a micrometre off.
    let again = b.points(&grid(|u, v| [1.0 + 48.0 * u, 1.0 + 29.0 * v, 0.0005]));
    let of = [("points", s(&again)), faces.clone()];
    let command = "check.eval_parallelism@1";
    let (char, _) = b.check(&parallel, command, &of);
    let d = b.decide(&char, "mm");
    assert_eq!(id(&d, "reason"), "same_surface_as_datum", "{d:?}");
    // A person says that it is another pad. With an uncertainty of 1 mm that is no pass either.
    let two = [&of[..], &[("separate_faces", CValue::Bool(true))]].concat();
    let (char, result) = b.check(&parallel, command, &two);
    assert!(format!("{result:?}").contains("That the feature and the datum are two faces was stated by a person"));
    assert_eq!(id(&b.decide(&char, "mm"), "outcome"), "CONFORMS");
    let mut params = vec![
        ("char", s(&char)),
        ("run", s(&b.run)),
        ("rule", s("dr:simple-acceptance@1")),
        ("expanded_uncertainty", obj(&[("mm", CValue::Num(1.0))])),
        ("coverage_factor", CValue::Num(2.0)),
        ("basis", s("a guess")),
        ("point_error", obj(&[("mm", CValue::Num(0.002))])),
        ("uncertainty_of", s("this_value")),
    ];
    let d = ok(&mut b.t, "check.decide_result@1", &params);
    assert_eq!((id(&d, "outcome").as_str(), id(&d, "reason").as_str()), ("NOT_DECIDABLE", "uncertainty_too_large"));
    // An uncertainty that is that of a point, or of nobody knows what, decides nothing.
    params[3] = ("expanded_uncertainty", obj(&[("mm", CValue::Num(0.004))]));
    // A form or a direction needs the error of one point as well.
    let without: Vec<_> = params.iter().filter(|(k, _)| *k != "point_error").cloned().collect();
    let d = ok(&mut b.t, "check.decide_result@1", &without);
    assert_eq!((id(&d, "outcome").as_str(), id(&d, "reason").as_str()), ("NOT_DECIDABLE", "point_error_unknown"));
    for of in [Some("single_point"), None] {
        params.truncate(7);
        params.extend(of.map(|of| ("uncertainty_of", s(of))));
        let d = ok(&mut b.t, "check.decide_result@1", &params);
        assert_eq!(id(&d, "reason"), "uncertainty_of_something_else", "{of:?}");
    }
    // The top leans by 40 um over the part, and 10 mm of it show 4 um.
    let patch = b.points(&grid(|u, v| [5.0 * u, 5.0 * v, 20.0 + 0.0004 * 5.0 * u]));
    let of = [("points", s(&patch)), faces];
    let (char, result) = b.check(&located("Parallelism", "0.012", "planar", "A", None), command, &of);
    b.not_proven(&char, &result, "mm", "surface_not_covered");
    // Two points of a wedge have a distance, and the wedge has no thickness.
    let (p, q) = (b.points(&[[50.0, 30.0, 0.0]]), b.points(&[[50.0, 30.0, 20.0]]));
    let of = [("a", s(&p)), ("b", s(&q)), ("measurand", json(r#"{"kind":"3d"}"#))];
    b.undecided(&size("Thickness", "20", "-0.05", "0.05"), "check.eval_distance@1", &of, 20.0, "points_are_no_faces");
    // 10.77 x 10 mm, tilted so that it is round when it is seen along Z.
    // The part stands in the world turned about Z only, so it is that there as well.
    let tilted: Vec<_> = ring(0.0, |_| 5.0).iter().map(|[x, y, _]| [*x, *y, 0.4 * (x - 30.0)]).collect();
    let oval = b.points(&tilted);
    let of = [("feature", s(&oval)), ("variant", s("ls_circle2"))];
    b.refused(DIAMETER, "check.eval_diameter@1", &of, "points_not_in_plane");
    // What a check does not know is not passed over.
    let hole = b.points(&[ring(2.0, |_| 5.01), ring(10.0, |_| 5.01), ring(18.0, |_| 5.01)].concat());
    let of = |more: (&'static str, CValue)| [("feature", s(&hole)), ("variant", s("ls_cylinder")), more];
    b.refused(DIAMETER, "check.eval_diameter@1", &of(sizes(&[("points", &[18.0])])), "no surface points");
    b.refused(DIAMETER, "check.eval_diameter@1", &of(sizes(&[("feature", whole)])), "/surfaces/0/width");
}

/// A script can state what the points do not show, and the result says that a script did.
#[test]
fn a_program_states_what_the_points_do_not_show() {
    let base = temp_dir("gdt-pads");
    new_project(&base);
    let mut t = open(&base, true);
    let Part { plan, run, revision } = part(&mut t);
    adopt(&mut t, &plan);
    define_faces(&mut t, &plan);
    drop(t);
    let mut t = open(&base, false);
    let char = characteristic(&mut t, &plan, "pad", &located("Parallelism", "0.050", "planar", "A", None));
    let pad = given(&mut t, "pad", &grid(|u, v| [1.0 + 48.0 * u, 1.0 + 29.0 * v, 0.0005]));
    let of = |k: &'static str| [("char", s(&char)), ("run", s(&run)), ("points", s(&pad)), (k, CValue::Bool(true))];
    let two = ok(&mut t, "check.eval_parallelism@1", &of("separate_faces"));
    let on = format!("{:?}", member(&two, &["judged_on"]));
    assert!(on.contains("two faces was stated by a script. The program cannot check it."), "{on}");
    // That nothing was moved is what whoever wrote the script knows, and the result says that a script
    // stated it. Without a word about it there would be no decision.
    let result = ok(&mut t, "check.eval_parallelism@1", &of("one_setup"));
    let of = [("char", s(&char)), ("run", s(&run))];
    let u = CValue::Obj([("mm".to_owned(), CValue::Num(0.001))].into());
    let more = [
        ("rule", s("dr:simple-acceptance@1")),
        ("expanded_uncertainty", u.clone()),
        ("coverage_factor", CValue::Num(2.0)),
        ("basis", s("test")),
        ("uncertainty_of", s("this_value")),
        ("point_error", u),
    ];
    let decided = ok(&mut t, "check.decide_result@1", &[&of[..], &more].concat());
    // The statement is stored with the result, and whoever opens the project later reads it there, in
    // words and as one field. The next check does not take it over.
    drop(t);
    let mut t = open(&base, false);
    let stored = ok(&mut t, "gdt.get_result@1", &of);
    for v in [&result, &decided, &stored] {
        assert_eq!(id(v, "one_setup_stated_by"), "script");
        let on = format!("{:?}", member(v, &["judged_on"]));
        assert!(on.contains("was stated by a script, not by a person"), "{on}");
        assert!(on.contains("Nothing is known about the surface between the 9 measured points"), "{on}");
    }
    let run = id(&ok(&mut t, "project.create_run@1", &[("plan", s(&plan)), ("revision", s(&revision))]), "run");
    let next = [("char", s(&char)), ("run", s(&run)), ("points", s(&pad))];
    let next = ok(&mut t, "check.eval_parallelism@1", &next);
    assert_eq!(member(&next, &["one_setup_stated_by"]), CValue::Null);
}

/// A plate whose top was measured in a second setup and best-fitted: it lies on its nominal place
/// whatever the plate is like. The points are perfect, and there is no decision in either direction
/// until somebody states that they were not moved.
#[test]
fn a_best_fit_gives_no_decision() {
    let mut b = Bench::new("gdt-bestfit");
    let bottom = b.fitted("plane", &grid(|u, v| [50.0 * u, 30.0 * v, 0.0]));
    let top = b.fitted("plane", &grid(|u, v| [50.0 * u, 30.0 * v, 20.0]));
    let whole: &[f64] = &[100.0, 60.0];
    let with = |stated: bool| {
        [
            ("a", s(&bottom)),
            ("b", s(&top)),
            ("measurand", json(r#"{"kind":"3d"}"#)),
            sizes(&[("a", whole), ("b", whole)]),
            ("one_setup", CValue::Bool(stated)),
        ]
    };
    let command = "check.eval_distance@1";
    let (good, bad) = (size("Thickness", "20", "-0.05", "0.05"), size("Thickness", "20", "0.05", "0.09"));
    for (plate, outcome) in [(&good, "CONFORMS"), (&bad, "NONCONFORMS")] {
        b.decided(plate, command, &with(true), 20.0, (outcome, None));
        let (char, result) = b.check(plate, command, &with(false));
        let d = b.decide(&char, "mm");
        assert_eq!(id(&d, "outcome"), "NOT_DECIDABLE", "{d:?}");
        assert!(format!("{result:?}{d:?}").matches("setup_unknown").count() >= 2, "{d:?}");
    }
}
