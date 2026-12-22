//! `I18N.UNITS.INVAR` and `I18N.UNITS.INPUT` with the real `fid` program: the units that a user reads
//! change no value, no decision and nothing of what they type.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;
mod computer;

use common::text_at;
use computer::Computer;
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_surface::ErrorCode;

const MAP: &str = r#"{"schema":"colmap@1","id":"example.results","version":"1.0.0","layout":"long",
"dialect":{"delimiter":"semicolon","decimal_mark":",","header":true,"quote":"rfc4180","encoding":"utf-8","line_ending":"lf"},
"columns":[{"field":"characteristic_id","header":"characteristic_id","required":true},
{"field":"actual","header":"actual","required":true},{"field":"unit","header":"unit","required":true},
{"field":"lower_limit","header":"lsl","required":false},{"field":"upper_limit","header":"usl","required":false},
{"field":"status","header":"status","required":false}]}"#;
/// One inside, one a hair over the limit in inches, one on the limit.
const CSV: &str = "characteristic_id;actual;unit;lsl;usl;status\nC01;10,004;mm;9,99;10,01;OK\n\
                   C02;0,394095;in;0,3933;0,394094;OK\nC03;10,01;mm;9,99;10,01;OK\n";
const RULE: &str = "dr:simple-acceptance@1";

/// A computer with a project, for a user who reads these units; `None` chooses nothing.
fn of_user(name: &str, units: Option<(&str, &str)>) -> Computer {
    let pc = Computer::with_project(name);
    if let Some((length, angle)) = units {
        for (key, value) in [("units.length", length), ("units.angle", angle)] {
            let value = format!("\"{value}\"");
            pc.done(None, &["settings", "set-value", "--key", key, "--scope", "user", "--value", &value]);
        }
    }
    pc
}

fn json(v: &CValue) -> String {
    String::from_utf8(to_canonical_bytes(v).unwrap()).unwrap()
}

/// The digests of a fitted plane, a typed point and an angle, and the decisions on three results.
fn worked(units: Option<(&str, &str)>) -> Vec<String> {
    let pc = of_user(&format!("units-invar-{}", units.map_or("none".into(), |(l, a)| format!("{l}-{a}"))), units);
    let points = |name: &str, at: &str| {
        let args = ["geo", "create-point-set", "--name", name, "--unit", "mm", "--coordinates", at];
        text_at(&pc.run(&args), &["element"]).unwrap()
    };
    let fit = |name: &str, element: &str| {
        text_at(&pc.run(&["fit", "ls-plane", "--name", name, "--element", element]), &["element"]).unwrap()
    };
    let floor = fit("A", &points("Floor", "0 0 0; 25.4 0 0; 0 50.8 0; 25.4 50.8 0.001"));
    let wall = fit("B", &points("Wall", "0 0 0; 0 10 0; 0 0 10; 0.02 10 10"));
    let point = pc.run(&[
        "construct",
        "build-point",
        "--variant",
        "coords",
        "--name",
        "P",
        "--x",
        "1in",
        "--y",
        "0",
        "--z",
        "0.3 mm",
    ]);
    let two = ["--inputs", &floor, "--inputs", &wall];
    let start = ["construct", "relate-elements", "--name", "W", "--variant", "plane_plane_angle"];
    let angle = pc.run(&[&start[..], &two].concat());

    std::fs::write(pc.base.join("in/map.json"), MAP).unwrap();
    std::fs::write(pc.base.join("in/results.csv"), CSV).unwrap();
    let from = [
        "--source",
        "root:in/results.csv",
        "--map",
        "root:in/map.json",
        "--create-missing",
        "--source-software",
        "Other",
        "--source-version",
        "1",
    ];
    pc.run(&[&["import", "results-csv"][..], &from].concat());
    let decide = |id: &str| {
        // A script may declare it; the decision then waits for a person before a release.
        let known = ["--U", "0.0001", "--unit", "mm", "--source", "certificate"];
        pc.run(&[&["unc", "declare-uncertainty", "--char", id][..], &known].concat());
        let made = pc.run(&["decide", "evaluate-rule", "--result", id, "--rule", RULE]);
        ["value", "lower_limit", "upper_limit", "outcome"].map(|k| text_at(&made, &[k]).unwrap()).join(" ")
    };
    // The number of a plane or an angle, without the IDs, which are new in each project.
    let value = |id: &str| {
        let CValue::Obj(shown) = pc.run(&["project", "show-value", "--id", id]) else { panic!() };
        let CValue::Obj(value) = &shown["value"] else { panic!() };
        json(&CValue::Arr(["feature", "value", "angle"].iter().filter_map(|k| value.get(*k).cloned()).collect()))
    };
    let made = |v: &CValue| text_at(v, &["element"]).unwrap();
    let all = vec![
        value(&floor),
        value(&wall),
        value(&made(&point)),
        json(&CValue::Arr(
            ["angle", "value"]
                .iter()
                .filter_map(|k| if let CValue::Obj(o) = &angle { o.get(*k).cloned() } else { None })
                .collect(),
        )),
        decide("C01"),
        decide("C02"),
        decide("C03"),
    ];
    pc.run(&["journal", "verify-chain"]);
    all
}

/// `I18N.UNITS.INVAR` AC-1 and AC-2.
#[test]
fn no_unit_changes_a_value_or_a_decision() {
    // Who chooses nothing reads mm and deg. All four at once: each call is a process.
    let others = [("in", "deg"), ("mm", "rad"), ("in", "rad")];
    let running = others.map(|units| std::thread::spawn(move || worked(Some(units))));
    let plain = worked(None);
    assert_eq!(plain.iter().filter(|v| v.len() < 4).count(), 0, "{plain:?}");
    let outcome = |i: usize| plain[i].rsplit(' ').next().unwrap();
    assert_eq!([outcome(4), outcome(5), outcome(6)], ["CONFORMS", "NONCONFORMS", "CONFORMS"], "{plain:?}");
    for (units, one) in others.iter().zip(running) {
        assert_eq!(one.join().unwrap(), plain, "{units:?}");
    }
}

/// The parameters of the one call in the project whose text has `part`, as the journal keeps them.
fn kept(pc: &Computer, part: &str) -> String {
    fn walk(dir: &std::path::Path, found: &mut Vec<String>, part: &str) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, found, part);
            } else {
                let text = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
                found.extend(Some(text).filter(|t| t.contains(part)));
            }
        }
    }
    let mut found = vec![];
    walk(&pc.base.join("work/p/blobs"), &mut found, part);
    assert_eq!(found.len(), 1, "{found:?}");
    // Without the IDs and salts, which are new in each project.
    let CValue::Obj(mut call) = parse(found.remove(0).as_bytes()).unwrap() else { panic!() };
    json(&call.remove("args").unwrap())
}

/// `I18N.UNITS.INPUT` AC-1 to AC-3.
#[test]
fn what_is_typed_stays_as_it_was_typed() {
    let entry = |units: (&str, &str)| {
        let pc = of_user(&format!("units-typed-{}", units.0), Some(units));
        let point = ["construct", "build-point", "--variant", "coords", "--name", "P"];
        pc.run(&[&point[..], &["--x", "1.000in", "--y", "0", "--z", "0.300 mm"]].concat());
        // Whatever the user reads, a number alone has no unit, and nothing is written.
        let before = pc.entries();
        let (code, why) = pc.no(&[&point[..], &["--x", "1", "--y", "0", "--z", "0"]].concat());
        assert!(code == ErrorCode::UsageError && why.contains("Say the unit: 1mm or 1in"), "{why}");
        assert_eq!(pc.entries(), before);
        kept(&pc, "1.000")
    };
    let typed = entry(("in", "rad"));
    assert!(typed.contains(r#"{"unit":"in","value":"1.000"}"#), "{typed}");
    assert!(typed.contains(r#"{"unit":"mm","value":"0.300"}"#), "{typed}");
    assert_eq!(entry(("mm", "deg")), typed);
}
