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

/// Without a project there is nothing to look in, and the answer says that.
#[test]
fn without_a_project_the_reason_is_that() {
    let pc = Computer::new("names-none");
    let (_, why) = pc.refused(None, &["fit", "ls-plane", "--name", "P", "--element", "Top"]);
    assert!(why.contains("this command needs a project"), "{why}");
}
