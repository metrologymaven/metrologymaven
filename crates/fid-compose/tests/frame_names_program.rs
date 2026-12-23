//! A coordinate system has one name, whichever command made it (`GEO.FRAME.CMD` REQ-007 to REQ-009), with the
//! real `fid` program.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
mod computer;

use common::text_at;
use computer::{items, text, Computer};
use fid_canon::CValue;

const WORLD: [&str; 2] = ["--parent", "world"];

fn geo_frame(name: &str, x: &str) -> Vec<String> {
    let place = format!("{x},0,0");
    let all = [&["geo", "create-frame", "--name", name][..], &WORLD, &["--translation", &place]].concat();
    all.into_iter().map(String::from).collect()
}

fn align_frame(name: &str, x: &str, more: &[&str]) -> Vec<String> {
    let place = format!("{x},0,0");
    let all = [&["align", "create-frame", "--name", name, "--mode", "nested", "--translate", &place][..], more];
    all.concat().into_iter().map(String::from).collect()
}

fn of(args: &[String]) -> Vec<&str> {
    args.iter().map(String::as_str).collect()
}

/// Where the origin of `from` is in the world, in metres.
fn at(pc: &Computer, from: &str) -> f64 {
    let answer = pc.run(&["geo", "resolve-transform", "--from", from, "--to", "world"]);
    let CValue::Obj(o) = answer else { panic!() };
    let Some(CValue::Arr(t)) = o.get("translation") else { panic!() };
    let CValue::Num(x) = t[0] else { panic!() };
    x
}

fn moved(pc: &Computer, x: &str) -> String {
    let matrix = format!("1,0,0,{x},0,1,0,0,0,0,1,0,0,0,0,1");
    let start = ["align", "set-matrix", "--form", "matrix4", "--order", "row_major", "--length-unit", "mm"];
    let more = ["--direction", "data_to_reference", "--matrix", &matrix];
    text_at(&pc.run(&[&start[..], &more].concat()), &["alignment"]).unwrap()
}

#[test]
fn a_name_is_given_once() {
    let pc = Computer::with_project("frame-names");
    pc.run(&of(&geo_frame("FR", "10mm")));
    let (_, why) = pc.no(&of(&align_frame("fr", "20mm", &[])));
    assert!(why.contains("frame_name_exists"), "{why}");
    pc.run(&of(&align_frame("Seat", "20mm", &[])));
    let (_, why) = pc.no(&of(&geo_frame("seat", "10mm")));
    assert!(why.contains("duplicate frame name"), "{why}");
    assert_eq!((at(&pc, "FR"), at(&pc, "Seat")), (0.01, 0.02));
    // To a person these are the same too.
    pc.run(&of(&align_frame("Ünit", "1mm", &[])));
    pc.no(&of(&geo_frame("ünit", "1mm")));
    pc.no(&of(&align_frame("ünit", "1mm", &[])));
    // An ID is no name, so it always means the frame that has it.
    let id = text_at(&pc.run(&of(&geo_frame("Own", "3mm"))), &["id"]).unwrap();
    for bad in [&id, "World", "e\u{301}"] {
        let (_, why) = pc.no(&of(&align_frame(bad, "77mm", &[])));
        assert!(why.contains("bad_frame_name"), "{bad}: {why}");
    }
    assert_eq!(at(&pc, &id), 0.003);
}

#[test]
fn the_geometry_finds_the_frames_of_the_alignments() {
    let pc = Computer::with_project("frame-found");
    let seat = text_at(&pc.run(&of(&align_frame("Seat", "20mm", &[]))), &["id"]).unwrap();
    pc.run(&of(&align_frame("Inner", "5mm", &["--parent-frame", &seat])));
    assert_eq!(at(&pc, "Inner"), 0.025);
    assert_eq!(at(&pc, &seat), 0.02);

    // An element in it, and what measures it there.
    let points = "0 0 0; 10 0 0; 0 10 0";
    let points = ["geo", "create-point-set", "--name", "P", "--unit", "mm", "--coordinates", points];
    // What is moved keeps its name, so the ID says which one.
    let point_set = text_at(&pc.run(&points), &["element"]).unwrap();
    let made = pc.run(&["geo", "apply-transform", "--element", &point_set, "--to", "Inner"]);
    let there = text_at(&made, &["id"]).unwrap();
    let near = |of: &str, x: &str| {
        let answer = pc.read(&["geo", "query-knn", of, "--k", "1", "--points", &format!(r#"["{x}",0,0]"#), "--json"]);
        let from = answer.split(r#""distance_m":"#).nth(1).unwrap();
        from.split([',', '}']).next().unwrap().parse::<f64>().unwrap()
    };
    assert!(near(&point_set, "10mm") < 1e-12);
    assert!(near(&there, "-15mm") < 1e-12);
    // The other way, out of that frame.
    let back = pc.run(&["geo", "apply-transform", "--element", &there, "--to", "world"]);
    assert!(near(&text_at(&back, &["id"]).unwrap(), "10mm") < 1e-12);

    // One that moves with an alignment.
    let on = moved(&pc, "100");
    pc.run(&of(&align_frame("Hung", "1mm", &["--parent-alignment", &on])));
    assert_eq!(at(&pc, "Hung"), 0.101);
    let (_, why) = pc.no(&["geo", "apply-transform", "--element", &point_set, "--to", "Hung"]);
    assert!(why.contains("frame_of_alignment") && why.contains(&on) && why.contains("moves with it"), "{why}");

    let told = pc.read(&["geo", "resolve-transform", "--from", "Hung", "--to", "Seat", "--json"]);
    assert!(told.contains(&format!(r#""moves_with":[{{"alignment":"{on}","frame":"#)), "{told}");
    assert!(!pc
        .read(&["geo", "resolve-transform", "--from", "Inner", "--to", "Seat", "--json"])
        .contains("moves_with"));
    // What the refusal says to do instead.
    assert!(why.contains(&format!("--mode from_alignment --source {on}")), "{why}");
    let fixed = pc.run(&["align", "create-frame", "--name", "Fixed", "--mode", "from_alignment", "--source", &on]);
    let fixed = text_at(&fixed, &["id"]).unwrap();
    pc.run(&of(&align_frame("There", "1mm", &["--parent-frame", &fixed])));
    assert_eq!(at(&pc, "There"), 0.101);
    pc.run(&["geo", "apply-transform", "--element", &point_set, "--to", "There"]);

    // What only the frames of the geometry can do.
    let inside = ["geo", "create-frame", "--name", "X", "--parent", "Seat", "--translation", "1mm,0,0"];
    let set = ["geo", "set-transform", "--frame", "Seat", "--translation", "1mm,0,0"];
    for args in [&inside[..], &set, &["geo", "delete-frame", "Seat"]] {
        let (_, why) = pc.no(args);
        assert!(why.contains("frame_of_alignment") && why.contains(&seat), "{args:?}: {why}");
    }
    let (_, why) = pc.no(&["geo", "resolve-transform", "--from", "Nowhere", "--to", "world"]);
    assert!(why.contains("unknown_frame"), "{why}");

    // The journal gives the same project again.
    let not_checked = "the entry says that it lacks an input: reads.unaudited".to_string();
    assert_eq!(replayed(&pc), ("7".to_string(), vec![("geo.apply_transform@1".to_string(), not_checked); 3]));
}

/// Replays the project: nothing differs. How many entries are the same, and which cannot be replayed, with the reason:
/// nobody has checked yet that the new commands on geometry read nothing that their entry lacks.
fn replayed(pc: &Computer) -> (String, Vec<(String, String)>) {
    let (code, envelope) = pc.fid(Some("root:work/p"), &["journal", "replay-exact"]);
    let report = envelope.result.unwrap();
    assert_eq!(text_at(&report, &["counts", "divergent"]).as_deref(), Some("0"), "{report:?}");
    // REQ-AUTO.CLI.OUT-018: not everything was checked.
    assert_eq!(code, 10, "{report:?}");
    let left = items(&report, "entries").iter().filter(|e| text(e, "outcome") != "IDENTICAL");
    let left = left.map(|e| (text(e, "command"), text(e, "reason"))).collect();
    (text_at(&report, &["counts", "identical"]).unwrap(), left)
}

fn copy(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        if entry.path().is_dir() {
            copy(&entry.path(), &to.join(entry.file_name()));
        } else {
            std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
    }
}

/// A project from the time when both commands could give one name.
#[test]
fn an_old_project_with_the_name_twice_stays_what_it_was() {
    let pc = Computer::administered("frame-twice");
    let old = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/geo/old_project/one_name_twice");
    let here = pc.base.join("work/p");
    copy(&old, &here);
    for empty in ["kernels", "tmp"] {
        std::fs::create_dir(here.join(empty)).unwrap();
    }
    pc.approve(&[("work", "export", &pc.base.join("work"))]);
    let (own, aligned) = ("01a2a1bc-5945-773c-bc0f-a83d3c3b0cd4", "01a2a1bc-4d19-7e28-abb3-2ed7710b6abe");
    // First the replay. That program did not keep the inputs of its commands, so what made the frames is not repeated.
    let (same, left) = replayed(&pc);
    let commands: Vec<&str> = left.iter().map(|(command, _)| command.as_str()).collect();
    assert_eq!(
        (same.as_str(), commands),
        ("1", vec!["align.create_frame@1", "geo.create_frame@1", "geo.apply_transform@1"])
    );
    assert!(left.iter().all(|(_, why)| why.contains("did not keep its inputs")), "{left:?}");

    for args in [
        &["geo", "resolve-transform", "--from", "fr", "--to", "world"][..],
        &["geo", "apply-transform", "--element", "01a2a1bc-65b5-7fa4-b58b-e50295a3e7d8", "--to", "FR"],
        &["geo", "delete-frame", "FR"],
    ] {
        let (_, why) = pc.no(args);
        assert!(why.contains("ambiguous_frame") && why.contains(own) && why.contains(aligned), "{args:?}: {why}");
    }
    assert_eq!((at(&pc, own), at(&pc, aligned)), (0.01, 0.02));
    // Neither command gives it a third time.
    pc.no(&of(&geo_frame("FR", "1mm")));
    pc.no(&of(&align_frame("FR", "1mm", &[])));
}

/// What becomes of the alignment is seen: a frame that goes with it, one that stays, and one that is not to be used.
#[test]
fn a_frame_is_what_its_alignment_left_of_it() {
    let pc = Computer::with_project("frame-left");
    let points = ["geo", "create-point-set", "--name", "P", "--unit", "mm", "--coordinates", "0 0 0; 10 0 0"];
    let element = text_at(&pc.run(&points), &["element"]).unwrap();
    let on = moved(&pc, "100");
    pc.run(&of(&align_frame("Hung", "1mm", &["--parent-alignment", &on])));
    let gone = ["align", "delete-alignment", "--alignment", &on, "--mode"];
    pc.run(&[&gone[..], &["cascade"]].concat());
    let (_, why) = pc.no(&["geo", "resolve-transform", "--from", "Hung", "--to", "world"]);
    assert!(why.contains("unknown_frame"), "{why}");
    pc.run(&of(&geo_frame("Hung", "7mm")));
    assert_eq!(at(&pc, "Hung"), 0.007);

    let on = moved(&pc, "100");
    pc.run(&of(&align_frame("Stays", "1mm", &["--parent-alignment", &on])));
    let gone = ["align", "delete-alignment", "--alignment", &on, "--mode", "re_parent"];
    pc.run(&gone);
    let told = pc.read(&["geo", "resolve-transform", "--from", "Stays", "--to", "world", "--json"]);
    assert!(!told.contains("moves_with"), "{told}");
    assert_eq!(at(&pc, "Stays"), 0.101);
    pc.run(&["geo", "apply-transform", "--element", &element, "--to", "Stays"]);

    // A fixed frame of an alignment that does not hold any more.
    let (above, on) = (moved(&pc, "5"), moved(&pc, "100"));
    pc.run(&["align", "set-parent", "--alignment", &on, "--parent", &above]);
    let snapshot = ["align", "create-frame", "--name", "Snap", "--mode", "from_alignment", "--source", &on];
    let made = pc.read(&[&snapshot[..], &["--json"]].concat());
    if made.contains("alignment_not_usable") {
        for args in [
            &["geo", "resolve-transform", "--from", "Snap", "--to", "world"][..],
            &["geo", "apply-transform", "--element", &element, "--to", "Snap"],
        ] {
            let (_, why) = pc.no(args);
            assert!(why.contains("alignment_not_usable"), "{args:?}: {why}");
        }
    } else {
        panic!("this test needs an alignment that does not hold: {made}");
    }
}

/// A turn by 180 degrees gives a place with a negative zero, which is no other place than zero.
#[test]
fn a_negative_zero_is_a_place_like_any_other() {
    let pc = Computer::with_project("frame-zero");
    pc.run(&of(&align_frame("Z", "-0mm", &[])));
    let start = ["align", "set-matrix", "--form", "matrix4", "--order", "row_major", "--length-unit", "mm"];
    let set = |matrix: &str| {
        let more = ["--direction", "data_to_reference", "--matrix", matrix];
        text_at(&pc.run(&[&start[..], &more].concat()), &["alignment"]).unwrap()
    };
    let turned = set("-1,0,0,0,0,-1,0,0,0,0,1,0,0,0,0,1");
    let placed = set("1,0,0,-5,0,1,0,0,0,0,1,-5,0,0,0,1");
    let from = ["--mode", "from_alignment", "--source", &placed, "--parent-alignment", &turned];
    pc.run(&[&["align", "create-frame", "--name", "S"][..], &from].concat());
    assert!((at(&pc, "S") + 0.005).abs() < 1e-15);
    assert_eq!(at(&pc, "Z"), 0.0);
    pc.run(&["project", "list-elements"]);
    // Typed in a document, where the sign gets through; whatever is made with it can be read again.
    for (name, more) in [
        ("T", r#""translate":[-0.0,0,0]"#),
        ("R", r#""rotation":[[0,-1,-0.0],[1,0,0],[0,0,1]]"#),
        ("Q", r#""translate":[{"unit":"mm","value":"-0"},0,0]"#),
    ] {
        pc.read_with(&format!(r#"{{"name":"{name}","mode":"nested",{more}}}"#), &["align", "create-frame"]);
        assert_eq!(at(&pc, name), 0.0);
    }
    pc.run(&["align", "list-frames"]);
    // A frame of the geometry cannot stand in the way of one of the alignments by its name.
    let id = text_at(&pc.run(&of(&align_frame("F", "2mm", &[]))), &["id"]).unwrap();
    pc.run(&of(&geo_frame(&format!("frame:{id}"), "5mm")));
    assert_eq!(at(&pc, "F"), 0.002);
}

/// A recording that uses a frame by its name: one that it makes itself, and one that was there before, which the
/// next part would get without a word.
#[test]
fn a_recorded_program_knows_whose_frame_it_is() {
    let pc = Computer::with_project("frame-recorded");
    let entry = |args: &[&str]| {
        let (envelope, result) = pc.done(Some("root:work/p"), args);
        (envelope.journal_entry_hash.unwrap().to_string(), result)
    };
    let points = ["geo", "create-point-set", "--name", "P", "--unit", "mm", "--coordinates", "0 0 0; 10 0 0"];
    entry(&of(&align_frame("Old", "20mm", &[])));
    let (first, made) = entry(&points);
    let element = text_at(&made, &["element"]).unwrap();
    entry(&of(&align_frame("New", "5mm", &[])));
    let (middle, _) = entry(&["geo", "apply-transform", "--element", &element, "--to", "New"]);
    let (last, _) = entry(&["geo", "apply-transform", "--element", &element, "--to", "old"]);

    let made = pc.run(&["program", "from-journal", "--from", &first, "--to", &middle]);
    let program = text_at(&made, &["program_id"]).unwrap();
    let shown = pc.read(&["program", "show", "--program", &program, "--json"]);
    assert!(shown.contains("New") && !shown.contains("foreign_element"), "{shown}");

    let (_, why) = pc.no(&["program", "from-journal", "--from", &first, "--to", &last]);
    assert!(why.contains("old"), "{why}");
    pc.run(&["program", "from-journal", "--from", &first, "--to", &last, "--shared", "old"]);
}
