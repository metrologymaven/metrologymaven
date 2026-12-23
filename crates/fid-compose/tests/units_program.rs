//! `I18N.UNITS.PREF` with the real `fid` program: each user reads the units of their own settings.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;
mod computer;

use common::text_at;
use computer::Computer;
use fid_canon::CValue;
use fid_surface::ErrorCode;

fn set(pc: &Computer, key: &str, value: &str) {
    pc.done(None, &["settings", "set-value", "--key", key, "--scope", "user", "--value", &format!("\"{value}\"")]);
}

/// Points, two planes at a right angle and their angle. Gives the IDs of the points and of the first plane.
fn work(pc: &Computer) -> (String, String, String) {
    let set = |name: &str, points: &str| {
        let args = ["geo", "create-point-set", "--name", name, "--unit", "mm", "--coordinates", points];
        text_at(&pc.run(&args), &["element"]).unwrap()
    };
    let fit = |name: &str, points: &str| {
        text_at(&pc.run(&["fit", "ls-plane", "--name", name, "--element", points]), &["element"]).unwrap()
    };
    let points = set("Floor", "0 0 0; 25.4 0 0; 0 50.8 0; 25.4 50.8 0.001");
    let wall = set("Wall", "0 0 0; 0 10 0; 0 0 10; 0 10 10");
    let (one, two) = (fit("A", &points), fit("B", &wall));
    (points, one, two)
}

#[test]
fn a_user_of_inches_reads_inches() {
    let pc = Computer::with_project("units-inch");
    let (points, plane, wall) = work(&pc);
    let show = |id: &str, more: &[&str]| pc.read(&[&["project", "show-value", "--id", id], more].concat());
    let angle = [
        "construct",
        "relate-elements",
        "--name",
        "W",
        "--variant",
        "plane_plane_angle",
        "--inputs",
        &plane,
        "--inputs",
        &wall,
    ];
    let (json, si) = (show(&points, &["--json"]), show(&points, &["--si"]));
    let mm = show(&points, &[]);
    assert!(mm.contains("25.4") && mm.contains("mm"), "{mm}");
    let degrees = pc.read(&angle);
    assert!(degrees.contains(" deg"), "{degrees}");

    set(&pc, "units.length", "in");
    set(&pc, "units.angle", "rad");
    let inch = show(&points, &[]);
    assert!(inch.contains("[1, 2, 0.0000393700787401575] in"), "{inch}");
    assert!(!inch.contains("mm"), "{inch}");
    // The same digits as in millimetres: 15.
    let fitted = show(&plane, &[]);
    assert!(fitted.contains(" in") && !fitted.contains(" mm"), "{fitted}");
    let radians = pc.read(&angle);
    assert!(radians.contains(" rad") && !radians.contains(" deg"), "{radians}");
    // SI is what programs read, whoever asks.
    assert_eq!((show(&points, &["--json"]), show(&points, &["--si"])), (json, si));

    // Another user reads the same project in millimetres.
    pc.done(None, &["settings", "reset-value", "--key", "units.length", "--scope", "user"]);
    assert_eq!(show(&points, &[]), mm);
}

/// The unit changes what a person reads and no value.
#[test]
fn both_users_make_the_same_values() {
    let digests = |unit: &str| {
        let pc = Computer::with_project(&format!("units-same-{unit}"));
        set(&pc, "units.length", unit);
        let (points, plane, _) = work(&pc);
        let of = |id: &str| pc.run(&["project", "show-value", "--id", id]);
        let feature = |v: CValue| {
            let CValue::Obj(mut o) = v else { panic!() };
            let Some(CValue::Obj(mut value)) = o.remove("value") else { panic!() };
            (value.remove("feature"), value.remove("output_digest"))
        };
        (text_at(&of(&points), &["digest"]), feature(of(&plane)))
    };
    assert_eq!(digests("mm"), digests("in"));
}

#[test]
fn a_unit_that_is_none_is_said() {
    let pc = Computer::with_project("units-wrong");
    let (points, ..) = work(&pc);
    let bad = ["settings", "set-value", "--key", "units.length", "--scope", "user", "--value", "\"ft\""];
    assert_eq!(pc.refused(None, &bad).0, ErrorCode::ValidationError);
    assert!(!pc.base.join("home/.config/fiducial/catalog-settings").exists(), "nothing is journaled");
    let project = ["settings", "set-value", "--key", "units.length", "--scope", "project", "--value", "\"in\""];
    assert!(pc.no(&project).1.contains("scope_not_allowed"));

    set(&pc, "units.length", "in");
    let file = pc.base.join("home/.config/fiducial/settings.json");
    let good = std::fs::read_to_string(&file).unwrap();
    for (text, why) in [(good.replace("\"in\"", "\"ft\""), "units.length"), ("{".to_string(), "settings file")] {
        std::fs::write(&file, text).unwrap();
        let (shown, said) = pc.said_on_project(&["project", "show-value", "--id", &points]);
        assert!(shown.contains("25.4") && shown.contains("mm"), "{shown}");
        assert!(said.contains("warning") && said.contains(why) && said.contains("mm"), "{said}");
        // A program reads SI and needs no warning about units.
        let json = pc.said_on_project(&["project", "show-value", "--id", &points, "--json"]).1;
        assert_eq!(json, "");
    }
}

/// The administrator gives the computer a default, or locks the unit.
#[test]
fn an_administrator_can_give_and_lock_the_unit() {
    let pc = Computer::with_project("units-locked");
    let (points, ..) = work(&pc);
    let file = pc.base.join("etc/fiducial/settings.json");
    let text = std::fs::read_to_string(&file).unwrap();
    let text = text.replace("fid-settings/1", "fid-settings/2");
    let default = text.replace(r#""values":{"#, r#""values":{"units.length":"in","#);
    pc.administer("settings.json", &default);
    let (shown, said) = pc.said_on_project(&["project", "show-value", "--id", &points]);
    assert!(shown.contains(" in") && said.is_empty(), "{shown} {said}");
    set(&pc, "units.length", "mm");
    assert!(pc.read(&["project", "show-value", "--id", &points]).contains(" mm"));
    let locked = format!(r#"{},"locked":{{"units.length":"in"}}}}"#, text.strip_suffix('}').unwrap());
    pc.administer("settings.json", &locked);
    let shown = pc.read(&["project", "show-value", "--id", &points]);
    assert!(shown.contains(" in") && !shown.contains("mm"), "{shown}");
    let change = ["settings", "set-value", "--key", "units.length", "--scope", "user", "--value", "\"mm\""];
    assert!(pc.refused(None, &change).1.contains("locked by the administrator"));
}

/// `I18N.UNITS.EVERY.RESULT` AC-2: an exact number, given as decimal text and bits, is one number for a
/// person.
#[test]
fn exact_numbers_are_read_in_the_unit_of_the_user() {
    let pc = Computer::with_project("units-exact");
    let circle = r#"{"type":"circle","placement":{"origin":[0,0,0],"axis":[0,0,1],"ref_dir":[1,0,0]},"params":{"radius":0.0254}}"#;
    let plane = r#"{"type":"plane","placement":{"origin":[0,0,0],"axis":[0,0,1],"ref_dir":[1,0,0]}}"#;
    let on_curve = format!(r#"{{"def":{circle},"order":2,"params":[0]}}"#);
    let on_plane = format!(r#"{{"def":{plane},"order":2,"params":[[0,0.0508]]}}"#);
    let beside = |geometry: &str| format!(r#"{{"def":{geometry},"points":[[0.0508,0,0.0254]]}}"#);
    let curve = |more: &[&str]| pc.read_with(&on_curve, &[&["geo", "evaluate-curve"], more].concat());

    let exact = curve(&["--json"]);
    assert!(exact.contains(r#""dec":"2.5399999999999999e-2","hex":"0x3f9a027525460aa6""#), "{exact}");
    set(&pc, "units.length", "in");
    assert_eq!(curve(&["--json"]), exact);
    for (command, document, want) in [
        ("evaluate-curve", &on_curve, &["[1, 0, 0] in"][..]),
        ("evaluate-surface", &on_plane, &["[0, 2, 0] in"]),
        ("invert-point", &beside(circle), &["[1, 0, 0] in", "1.414213562373"]),
        ("invert-point", &beside(plane), &["[2, 0, 0] in", "1 in"]),
    ] {
        let shown = pc.read_with(document, &["geo", command]);
        assert!(want.iter().all(|w| shown.contains(w)), "{command}: {shown}");
    }
}

/// AUTO.CLI.OUT AC-22: a measured value, its nominal and its limits are compared by eye, so they have one unit.
#[test]
fn a_value_and_its_limits_have_one_unit() {
    let pc = Computer::with_project("one-unit");
    set(&pc, "units.length", "in");
    for (name, z) in [("A", "0mm"), ("B", "10mm")] {
        let to =
            ["construct", "build-point", "--name", name, "--variant", "coords", "--x", "0mm", "--y", "0mm", "--z", z];
        pc.run(&to);
    }
    let start =
        ["construct", "relate-elements", "--name", "H1", "--variant", "point_point", "--inputs", "A", "--inputs", "B"];
    let limits = ["--nominal", "10mm", "--upper-deviation", "0.1mm", "--lower-deviation", "-0.004in"];
    pc.run(&[&start[..], &limits].concat());
    let shown = pc.read(&["project", "show-value", "--id", "H1"]);
    for part in [
        r#""length":"0.393700787401575 in""#,
        r#""nominal":"0.393700787401575 in (10mm)""#,
        r#""upper_deviation":"0.00393700787401575 in (0.1mm)""#,
        r#""lower_deviation":"-0.004in""#,
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    // What is stored, and what a program reads, is the text as it was typed.
    assert!(pc.read(&["project", "show-value", "--id", "H1", "--json"]).contains(r#""nominal":"10mm""#));
}
