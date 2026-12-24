//! From an empty project to a flatness and a position, their list and a report, with the `fid` program
//! alone. Nobody confirms that a person is there (D-072).

use super::{all_formats, new_report, text, Computer};
use fid_canon::CValue;

/// The first nine points of a grid with steps of 10 mm, in metres.
fn grid(at: impl Fn(f64, f64) -> [f64; 3]) -> Vec<[f64; 3]> {
    (0..9).map(|i| at(f64::from(i % 3) * 0.01, f64::from(i / 3) * 0.01)).collect()
}

fn id(pc: &Computer, field: &str, args: &[&str]) -> String {
    text(&pc.done(args), &[field])
}

fn points(pc: &Computer, name: &str, points: &[[f64; 3]]) -> String {
    let rows: Vec<String> = points.iter().map(|[x, y, z]| format!(r#"--points=["{x}m","{y}m","{z}m"]"#)).collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    id(pc, "element", &[&["geo", "create-point-set", "--name", name], &rows[..]].concat())
}

fn rows(listed: &CValue) -> Vec<CValue> {
    let CValue::Obj(o) = listed else { panic!("{listed:?}") };
    let CValue::Arr(rows) = &o["results"] else { panic!("{listed:?}") };
    rows.clone()
}

#[test]
fn points_become_a_flatness_a_position_and_a_report() {
    let pc = Computer::new("gdt-walk");
    let part = id(&pc, "part", &["project", "create-part", "--label", "Housing"]);
    let revision = id(&pc, "revision", &["project", "create-revision", "--part", &part, "--label", "A"]);
    let plan = id(&pc, "plan", &["project", "create-plan", "--revision", &revision]);
    let run = id(&pc, "run", &["project", "create-run", "--plan", &plan, "--revision", &revision]);

    // One command for the rules and the standard of the plan. The project says that a script accepted the rules.
    pc.done(&["gdt", "set-plan-spec", "--plan", &plan, "--accept-rules"]);
    assert_eq!(text(&pc.done(&["gdt", "show-rules"]), &["rules_accepted_by"]), "a script");

    // The bottom is off by 1 um in a chequerboard, so its flatness is 2 um.
    let bottom = grid(|u, v| [u, v, if ((u + v) * 100.0).round() % 2.0 == 0.0 { 1e-6 } else { -1e-6 }]);
    let faces = [
        ("A", points(&pc, "bottom", &bottom), ["--direction=0", "--direction=0", "--direction=-1"]),
        ("B", points(&pc, "front", &grid(|u, v| [u, 0.0, v])), ["--direction=0", "--direction=-1", "--direction=0"]),
        ("C", points(&pc, "left", &grid(|u, v| [0.0, u, v])), ["--direction=-1", "--direction=0", "--direction=0"]),
    ];
    for (label, feature, direction) in &faces {
        let datum = ["--label", label, "--feature", feature, "--feature-type", "plane"];
        pc.done(&[&["gdt", "define-datum"], &datum[..], &direction[..]].concat());
    }
    // A hole whose axis is 0.03 mm and 0.04 mm off its place: a position of 0.1 mm.
    let ring = [(0.003, 0.0), (-0.003, 0.0), (0.0, 0.003), (0.0, -0.003), (0.0018, 0.0024), (-0.0018, -0.0024)];
    let wall: Vec<[f64; 3]> =
        [0.002, 0.018].iter().flat_map(|z| ring.map(|(x, y)| [0.01003 + x, 0.01004 + y, *z])).collect();
    let hole = points(&pc, "hole", &wall);

    let make = |body: &str| {
        let made = pc.done(&["gdt", "create-characteristic", "--plan", &plan, "--characteristic", body]);
        text(&made, &["characteristic", "id"])
    };
    let flat = make(
        r#"{"definition":{"designator":"1"},"fcf":{"segments":[{"tolerance":{"text":"0.05","unit":"mm"}}],"symbol":"Flatness"},"kind":{"qif":"Flatness"}}"#,
    );
    let datum = |(label, rank): (&str, &str)| {
        format!(
            r#"{{"datum":{{"datum":{{"component":"ACTUAL","label":"{label}","material":"NONE"}}}},"precedence":{{"known":"{rank}"}}}}"#
        )
    };
    let datums = [("A", "PRIMARY"), ("B", "SECONDARY"), ("C", "TERTIARY")].map(datum).join(",");
    let position = make(&format!(
        r#"{{"definition":{{"designator":"2"}},"fcf":{{"segments":[{{"datums":[{datums}],"material":"NONE","tolerance":{{"text":"0.08","unit":"mm"}},"zone_shape":{{"diametrical":{{}}}}}}],"symbol":"Position"}},"kind":{{"qif":"Position"}}}}"#
    ));

    // Some numbers are given with a unit of their own; the report has to say the same as with plain ones.
    let size = r#"--surfaces={"of":"points","length":{"mm":{"value":"2","unit":"cm"}},"width":{"mm":20}}"#;
    let of_flat = ["--char", &flat, "--run", &run];
    let of_position = ["--char", &position, "--run", &run];
    let measured =
        pc.done(&[&["check", "eval-flatness", "--points", &faces[0].1, size, "--one-setup"], &of_flat[..]].concat());
    assert_eq!(text(&measured, &["interpretation"]), "provisional");
    let place = ["--points", &hole, "--true-position", r#"{"mm":[{"value":"1","unit":"cm"},-10,0]}"#];
    pc.done(&[&["check", "eval-position"], &of_position[..], &place[..]].concat());

    let decide = |of: &[&str]| {
        let four = r#"{"mm":{"value":"4","unit":"um"}}"#;
        let terms = ["--rule", "dr:simple-acceptance@1", "--expanded-uncertainty", four];
        let source = ["--coverage-factor", "2", "--basis", "certificate", "--uncertainty-of", "this_value"];
        let point = [
            "--point-error",
            r#"{"mm":{"value":"2","unit":"um"}}"#,
            "--point-error-basis",
            "certificate of the machine",
        ];
        pc.done(&[&["check", "record-decision"], of, &terms[..], &source[..], &point[..]].concat())
    };
    let flat_decision = decide(&of_flat);
    let position_decision = decide(&of_position);
    assert_eq!(text(&flat_decision, &["outcome"]), "CONFORMS", "{flat_decision:?}");
    // Nothing says yet how far the fitted axis can be from the axis that the standard means.
    assert_eq!(text(&position_decision, &["outcome"]), "NOT_DECIDABLE", "{position_decision:?}");

    let listed = pc.done(&["gdt", "list-results"]);
    let listed = rows(&listed);
    let shown: Vec<_> = listed
        .iter()
        .map(|r| ["label", "value", "upper", "decision", "rules_accepted_by"].map(|k| text(r, &[k])))
        .collect();
    let want = [["1", "0.002", "0.05", "CONFORMS", "a script"], ["2", "0.1", "0.08", "NOT_DECIDABLE", "a script"]];
    assert_eq!(shown, want.map(|r| r.map(str::to_owned)), "{listed:?}");
    pc.done(&["journal", "verify-chain"]);

    // The report says the same, in every format.
    let CValue::Obj(answer) = &position_decision else { panic!("{position_decision:?}") };
    let CValue::Arr(gaps) = &answer["not_proven"] else { panic!("{answer:?}") };
    let gaps: Vec<String> = gaps.iter().map(|gap| text(gap, &["text"])).collect();
    assert!(!gaps.is_empty());
    let plain = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ").replace("\"\"", "\"");
    for (format, shown) in all_formats(&pc, &new_report(&pc), "gdt") {
        println!("{format}: {shown}");
        let shown = plain(&shown);
        let holds = "CONFORMS, if the surface between the points only leans, bows and twists, and what was stated with it is right";
        let first = "1 of 2 checks conforms: 1 (Flatness). What has to be true for that is in the table.";
        let one = ["1 (Flatness)", "0.002 mm", "0.004 mm (k = 2)", "at most 0.05 mm", holds];
        // These two have the tables alone.
        assert!(["CSV", "XLSX"].contains(&format) || shown.contains(first), "{format}: {shown}");
        let other = ["2 (Position)", "0.1 mm", "at most 0.08 mm", "NOT_DECIDABLE (not decided)"];
        let rests =
            ["Decided by a script with the rule dr:simple-acceptance@1.", "provisional", "certificate of the machine"];
        // A table for a spreadsheet has the unit above the numbers, so that they are numbers there.
        let (mut one, mut other) = (one.map(str::to_owned), other.map(str::to_owned));
        let sep = if format == "CSV" { "," } else { " " };
        if ["CSV", "XLSX"].contains(&format) {
            assert!(shown.contains("Value [mm]"), "{format}: {shown}");
            one[1] = ["1 (Flatness)", "0.002", "0.004 mm (k = 2)", "at most 0.05 mm"].join(sep);
            other[1] = ["2 (Position)", "0.1", "0.004 mm (k = 2)", "at most 0.08 mm"].join(sep);
        }
        for part in one.iter().chain(&other).map(String::as_str).chain(rests).chain(gaps.iter().map(String::as_str)) {
            assert!(shown.contains(&plain(part)), "{format} without {part:?}: {shown}");
        }
        for wrong in ["This project has no results", "Nothing was decided", "Uncertainty was not evaluated"] {
            assert!(!shown.contains(wrong), "{format} has {wrong:?}");
        }
    }
}

/// Two pieces of one run, the first of them bad. Its verdict is the first thing that the report says, and a
/// later check that turns a bad verdict into a good one is named too.
#[test]
fn a_bad_piece_is_the_first_thing_in_the_report() {
    let pc = Computer::new("gdt-pieces");
    let part = id(&pc, "part", &["project", "create-part", "--label", "Housing"]);
    let revision = id(&pc, "revision", &["project", "create-revision", "--part", &part, "--label", "A"]);
    let plan = id(&pc, "plan", &["project", "create-plan", "--revision", &revision]);
    let run = id(&pc, "run", &["project", "create-run", "--plan", &plan, "--revision", &revision]);
    let shown = pc.done(&["gdt", "show-rules"]);
    pc.done(&["gdt", "adopt-rules", "--table-digest", &text(&shown, &["table_digest"])]);
    let profile = text(&shown, &["defaults_profile"]);
    let standard = ["--standards", "std:asme:y14.5:2018", "--dialect", "ASME", "--defaults-profile", &profile];
    pc.done(&[&["gdt", "set-plan-spec", "--plan", &plan], &standard[..]].concat());
    let body = r#"{"definition":{"designator":"1"},"fcf":{"segments":[{"tolerance":{"text":"0.04","unit":"mm"}}],"symbol":"Flatness"},"kind":{"qif":"Flatness"}}"#;
    let made = pc.done(&["gdt", "create-characteristic", "--plan", &plan, "--characteristic", body]);
    let char = text(&made, &["characteristic", "id"]);
    let of = ["--char", &char, "--run", &run];
    // Faces of 20 x 20 mm that are twisted by `high` metres.
    let check = |high: f64| {
        let face = points(&pc, "top", &grid(|u, v| [u, v, high / 2.0 * (u * 100.0 - 1.0) * (v * 100.0 - 1.0)]));
        let size = r#"--surfaces={"of":"points","length":{"mm":20},"width":{"mm":20}}"#;
        pc.done(&[&["check", "eval-flatness", "--points", &face, size, "--one-setup"], &of[..]].concat());
        let terms = ["--rule", "dr:simple-acceptance@1", "--expanded-uncertainty", r#"{"mm":0.004}"#];
        let source = ["--coverage-factor", "2", "--basis", "certificate", "--uncertainty-of", "this_value"];
        let point = ["--point-error", r#"{"mm":0.002}"#, "--point-error-basis", "certificate of the machine"];
        text(
            &pc.done(&[&["check", "record-decision"], &of[..], &terms[..], &source[..], &point[..]].concat()),
            &["outcome"],
        )
    };
    let stage = |label: &str| {
        let stage = id(&pc, "stage", &["project", "add-stage", "--run", &run, "--label", label]);
        pc.done(&["project", "set-active-stage", "--stage", &stage]);
    };
    stage("Piece 1");
    assert_eq!(check(1e-4), "NONCONFORMS");
    stage("Piece 2");
    assert_eq!(check(2e-6), "CONFORMS");
    let said = |name: &str| {
        let [(_, pdf), (_, html), (_, csv), _] = all_formats(&pc, &new_report(&pc), name);
        let plain = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(csv.contains("Piece 1") && csv.contains("Piece 2"), "{csv}");
        [plain(&pdf), plain(&html)]
    };
    let (bad, good) = (
        "1 of 2 checks on 2 pieces does not conform: 1 (Flatness) of Piece 1.",
        "1 of 2 checks on 2 pieces conforms: 1 (Flatness) of Piece 2.",
    );
    for text in said("two") {
        let at = |what: &str| text.find(what).unwrap_or_else(|| panic!("no {what:?}: {text}"));
        assert!(at(bad) < at(good), "{text}");
        at("Error of a point, as stated: 0.002 mm, from certificate of the machine.");
        assert!(!text.contains("replaced by a later check"), "{text}");
    }
    // The bad piece is worked on and measured again in a stage of its own name.
    let listed = rows(&pc.done(&["gdt", "list-results"]));
    pc.done(&["project", "set-active-stage", "--stage", &text(&listed[0], &["stage"])]);
    assert_eq!(check(3e-6), "CONFORMS");
    for text in said("again") {
        for what in [
            "Look at this: an earlier decision on 1 (Flatness) of Piece 1 was NONCONFORMS, and a later one replaced it.",
            "2 of 2 checks on 2 pieces conform:",
            "1 value that was replaced by a later check of the same piece is not shown.",
        ] {
            assert!(text.contains(what), "no {what:?}: {text}");
        }
    }
}
