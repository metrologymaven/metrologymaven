//! `AUTO.CLI.NAMES` with the real `fid` program: a name in place of the ID of an element.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
mod computer;

use common::text_at;
use computer::Computer;
use fid_surface::ErrorCode;

fn points(pc: &Computer, name: &str) -> String {
    let at = "0 0 0; 10 0 0; 0 10 0; 10 10 0.01";
    let args = ["geo", "create-point-set", "--name", name, "--unit", "mm", "--coordinates", at];
    text_at(&pc.run(&args), &["element"]).unwrap()
}

#[test]
fn a_name_stands_for_the_one_element_that_has_it() {
    let pc = Computer::with_project("names");
    let top = points(&pc, "Top");
    let fit = |name: &str, element: &str| ["fit", "ls-plane", "--name", name, "--element", element].map(String::from);
    let run = |args: &[String], more: &[&str]| {
        let args: Vec<&str> = args.iter().map(String::as_str).chain(more.iter().copied()).collect();
        pc.said_on_project(&args)
    };
    // AC-5: a dry run says the ID and writes nothing.
    let before = pc.entries();
    let (_, said) = run(&fit("P", "Top"), &["--dry-run"]);
    assert_eq!(said, format!("element: \"Top\" (element.point_set, {top})\n"));
    assert_eq!(pc.entries(), before);
    // AC-1.
    let (out, said) = run(&fit("P", "Top"), &["--json"]);
    assert!(said.contains(&top) && out.contains(r#""outcome":"committed""#), "{said}{out}");
    let kept = pc.kept(r#""name":"P""#);
    assert!(kept.contains(&format!(r#""element":"{top}""#)) && !kept.contains("Top"), "{kept}");
    // An ID is no name, and nobody is told what they typed.
    assert_eq!(run(&fit("Q", &top), &["--json"]).1, "");

    // AC-3 and AC-4, and a name that could drive the terminal (AC-7).
    let no = |element: &str| {
        let args = fit("R", element);
        let (code, why) = pc.no(&args.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(code, ErrorCode::UsageError, "{why}");
        assert!(why.contains("parameter `element`") && why.contains("nothing was run"), "{why}");
        why
    };
    let before = pc.entries();
    assert!(no("top").contains(&format!("did you mean \"Top\" (element.point_set, {top})?")));
    assert!(no("Nowhere near it").contains("fid project list-elements"));
    let plane = no("P");
    assert!(plane.contains("the kind `element`") && plane.contains("\"P\" (feature.plane, "), "{plane}");
    let bad = no("x\u{1b}[2J\ny");
    assert!(!bad.contains('\u{1b}') && !bad.contains('\n'), "{bad:?}");

    // A list, whose entries are features.
    let relate = ["construct", "relate-elements", "--name", "W", "--variant", "plane_plane_angle"];
    let (out, said) = pc.said_on_project(&[&relate[..], &["--inputs", "P", "--inputs", "Q", "--json"]].concat());
    assert_eq!(said.matches("inputs: ").count(), 2, "{said}{out}");

    // AC-2.
    let other = points(&pc, "Top");
    let why = no("Top");
    assert!(why.contains("2 elements have the name") && why.contains(&top) && why.contains(&other), "{why}");
    // One plane, one angle and one point set since then, and nothing for what was refused.
    assert_eq!(pc.entries(), before + 2);

    // AC-6: a document has IDs.
    let document = r#"{"name":"R","element":"P"}"#;
    assert!(pc.refused_with(document, &["fit", "ls-plane"]).contains("element"));
    assert_eq!(pc.entries(), before + 2);
}

/// AC-8: every command that takes an element of any kind takes its name (D-123).
#[test]
fn a_name_stands_for_an_element_of_any_kind() {
    let pc = Computer::with_project("names-any");
    let top = points(&pc, "Top");
    pc.run(&["fit", "ls-plane", "--name", "Seat face", "--element", "Top"]);
    let value = pc.run(&["project", "show-value", "--id", "Seat face"]);
    assert_eq!(text_at(&value, &["type"]).as_deref(), Some("feature.plane"));
    let commands = [
        &["project", "show-value", "--id", "Top"][..],
        &["project", "describe-element", "--id", "Top"],
        &["project", "show-dependencies", "--element", "Top"],
        &["geo", "describe-element", "--element", "Top"],
        &["geo", "query-knn", "Top", "--k", "1", "--points", "[0,0,0]"],
        &["geo", "create-selection", "Top", "--indices", "1"],
    ];
    for args in commands {
        let (out, said) = pc.said_on_project(&[args, &["--json"]].concat());
        assert!(out.contains(r#""error":null"#) || !out.contains(r#""error":{"#), "{args:?}: {out}");
        assert!(said.contains(&format!("\"Top\" (element.point_set, {top})")), "{args:?}: {said}");
    }
    // A parameter that takes an element or the points themselves.
    let (_, why) = pc.no(&["geo", "project-points", "--target", "Top", "--points", "Top"]);
    assert!(!why.contains("UUID") && !why.contains("no element"), "{why}");
    // One name in two kinds: only what fits is offered.
    let plane = pc.run(&["fit", "ls-plane", "--name", "Both", "--element", "Top"]);
    points(&pc, "Both");
    let (_, why) = pc.no(&["fit", "ls-plane", "--name", "R", "--element", "both"]);
    let plane = text_at(&plane, &["element"]).unwrap();
    assert!(why.contains("did you mean \"Both\" (element.point_set, ") && !why.contains(&plane), "{why}");
    let group = text_at(&pc.run(&["project", "create-group", "--name", "g"]), &["group"]).unwrap();
    let (out, said) = pc.said_on_project(&["project", "move-element", "--ids", "Top", "--to", &group, "--json"]);
    assert!(out.contains(r#""outcome":"committed""#) && said.contains(&top), "{out}{said}");

    // A name that nothing has and an ID that nothing has: both say how to see what there is.
    let (code, why) = pc.no(&["project", "show-value", "--id", "Nothing"]);
    assert!(code == ErrorCode::UsageError && why.contains("fid project list-elements"), "{why}");
    let nowhere = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let (code, why) = pc.no(&["project", "show-value", "--id", nowhere]);
    let all = ["\"/id\"", nowhere, "project.list_elements"].iter().all(|part| why.contains(part));
    assert!(code == ErrorCode::ValidationError && all, "{why}");
    // Another kind: which it is and which is needed.
    let (code, why) = pc.no(&["fit", "ls-plane", "--name", "R", "--element", &group]);
    let all =
        ["\"/element\"", &group, "of the kind project.group", "needs the kind element"].iter().all(|p| why.contains(p));
    assert!(code == ErrorCode::ValidationError && all, "{why}");
}

/// Without a project there is nothing to look in, and the answer says that.
#[test]
fn without_a_project_the_reason_is_that() {
    let pc = Computer::administered("names-none");
    let (_, why) = pc.refused(None, &["fit", "ls-plane", "--name", "P", "--element", "Top"]);
    assert!(why.contains("this command needs a project"), "{why}");
}

/// `CORE.DEP.DELETE.CMD` AC-8: what is deleted can be named, and the refusal says what to type next.
#[test]
fn elements_are_deleted_by_their_names() {
    let pc = Computer::with_project("names-delete");
    let top = points(&pc, "Top");
    pc.run(&["fit", "ls-plane", "--name", "P", "--element", "Top"]);
    let (_, why) = pc.no(&["project", "delete-element", "--ids", "Top"]);
    assert!(why.contains("\"P\"") && why.contains(&top), "{why}");
    let shown = pc.at_a_terminal(&["project", "show-uses", "--ids", "Top"]);
    assert!(shown.contains("2 IDs that can be deleted together") && shown.contains("P"), "{shown}");
    let done = pc.at_a_terminal(&["project", "delete-element", "--ids", "Top,P"]);
    assert!(done.contains("2 things are out of the current state") && done.contains("undo"), "{done}");
    println!("{why}\n{shown}\n{done}");
}

/// A command whose answer does not have the length that was typed says it back, so that a slip shows.
#[test]
fn a_length_that_no_answer_has_is_said_back() {
    let pc = Computer::with_project("said-back");
    let top = points(&pc, "Top");
    let near = |more: &[&str]| {
        let args = ["geo", "query-radius", "--element", &top, "--points", "[0,0,0]", "--radius", "2in"];
        pc.said_on_project(&[&args[..], more].concat()).1
    };
    assert_eq!(near(&["--json"]), "radius: 50.8 mm\n");
    assert_eq!(near(&["--json", "--si"]), "radius: 0.0508 m\n");
    let clip = [
        "view",
        "set-clip",
        "--viewport",
        "main",
        "--op",
        "add",
        "--shape",
        "plane",
        "--normal",
        "0,0,1",
        "--point",
        "0mm,1cm,2mm",
    ];
    let (_, said) = pc.said_on_project(&clip);
    assert!(said.contains("point: [0, 10, 2] mm"), "{said}");
}
