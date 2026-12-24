//! A length in a change to a step of a program (`AUTO.CLI.ARGS` REQ-012, AC-11), with the real `fid` program:
//! the call names the step only, and what its arguments mean is what the command of that step says.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
mod computer;

use common::text_at;
use computer::Computer;
use fid_canon::CValue;
use fid_surface::ErrorCode;

const PLANE: &str = r#"{"placement":{"axis":[0,0,1],"origin":[0,0,1]},"type":"plane"}"#;
const E: &str = "01890a5d-ac96-7b3a-8c5d-1f2e3d4c5b6a";
const FIRST: &str = "01890a5d-ac96-7b3a-8c5d-1f2e3d4c5b6b";

struct Draft {
    pc: Computer,
    program: String,
    digest: String,
}

impl Draft {
    fn new(name: &str) -> Draft {
        let pc = Computer::with_project(name);
        let text = format!(
            r#"{{"format":"fid-program","format_version":1,"main":[{{"kind":"comment","step_id":"{FIRST}","text":"c"}}],
                "meta":{{"title":"P"}},"params":[],"program_id":"{E}","subroutines":[],"variables":[]}}"#
        );
        std::fs::write(pc.base.join("in/p.json"), text).unwrap();
        let made = pc.run(&["program", "import-draft", "--source", "root:in/p.json"]);
        let (program, digest) = (E.to_string(), text_at(&made, &["draft_digest"]).unwrap());
        Draft { pc, program, digest }
    }

    /// Puts in a step of `kind` from a file, and gives its ID.
    fn step(&mut self, fields: &str) -> String {
        let text = format!(
            r#"{{"at":"main:0","expected_digest":"{}","program":"{}","steps":[{{{fields}}}]}}"#,
            self.digest, self.program
        );
        let answer = self.pc.read_with(&text, &["program", "edit-insert-steps", "--json"]);
        let answer = fid_surface::Envelope::decode(answer.trim_end().as_bytes()).unwrap().result.unwrap();
        self.digest = text_at(&answer, &["digest"]).unwrap();
        let CValue::Obj(o) = &answer else { panic!("{answer:?}") };
        let Some(CValue::Arr(new)) = o.get("new_ids") else { panic!("{answer:?}") };
        let Some(CValue::Str(id)) = new.first() else { panic!("{answer:?}") };
        id.clone()
    }

    fn invoke(&mut self, command: &str) -> String {
        self.step(&format!(r#""args":{{}},"command":"{command}","kind":"invoke","major":1"#))
    }

    fn argv<'a>(&'a self, step: &'a str, patch: &'a str) -> Vec<&'a str> {
        let to = ["--program", &self.program, "--expected-digest", &self.digest, "--step", step, "--patch", patch];
        [&["program", "edit-update-step"][..], &to].concat()
    }

    fn no(&self, step: &str, patch: &str) -> String {
        let (code, why) = self.pc.no(&self.argv(step, patch));
        assert_eq!(code, ErrorCode::UsageError, "{patch}: {why}");
        assert!(why.contains("nothing was run"), "{patch}: {why}");
        why
    }

    /// The arguments of the step after the change.
    fn done(&mut self, step: &str, patch: &str) -> String {
        let answer = self.pc.run(&self.argv(step, patch));
        self.digest = text_at(&answer, &["digest"]).unwrap();
        let shown = self.pc.run(&["program", "show", "--program", &self.program]);
        let CValue::Obj(o) = shown else { panic!() };
        let Some(CValue::Arr(rows)) = o.get("items") else { panic!() };
        let row = rows.iter().find(|r| text_at(r, &["step_id"]).as_deref() == Some(step)).unwrap();
        let CValue::Obj(row) = row else { panic!() };
        String::from_utf8(fid_canon::to_canonical_bytes(row.get("args").unwrap()).unwrap()).unwrap()
    }
}

/// A command, its parameter, what is refused, and what is taken with a part of how it is kept.
type Case = (&'static str, &'static str, &'static [&'static str], &'static [(&'static str, &'static str)]);

fn args(name: &str, literal: &str) -> String {
    format!(r#"{{"args":{{"{name}":{{"literal":{literal}}}}}}}"#)
}

#[test]
fn a_patch_follows_the_rules_of_its_step() {
    let mut d = Draft::new("patch");
    // What a flag of the command refuses, and how the command gets what it takes.
    let cases: [Case; 13] = [
        (
            "mesh.remove_noise",
            "min_area",
            &["2", "\"2\""],
            &[("\"2mm2\"", r#""literal":"2mm2""#), ("\"1e-6m2\"", r#""literal":"1e-6m2""#)],
        ),
        ("mesh.check_defects", "degenerate_area", &["\"2\""], &[("\"1cm2\"", r#""literal":"1cm2""#)]),
        (
            "export.cad_step",
            "extents",
            &[r#"{"a":[5,5]}"#],
            &[(r#"{"a":[0,"5mm"]}"#, r#"{"a":[{"unit":"m","value":"0"},{"unit":"mm","value":"5"}]}"#)],
        ),
        ("export.cad_step", "margin", &["5", "\"5\""], &[("0", r#"{"unit":"m","value":"0"}"#)]),
        ("geo.evaluate_curve", "def", &[PLANE], &[]),
        (
            "geo.query_selection",
            "query",
            &[r#"{"domain":"points","v":1,"where":{"in_box":{"max":[1,1,1],"min":[0,0,0]}}}"#],
            &[(
                r#"{"domain":"points","v":1,"where":{"in_box":{"max":["1mm",0,0],"min":[0,0,0]}}}"#,
                r#"{"text":"1","unit":"mm"}"#,
            )],
        ),
        (
            "compare.section_create",
            "definition",
            &["\"single:z=5\""],
            &[("\"single:z=5mm\"", "single:z=5mm"), ("\"single:z=7µm\"", "single:z=7um")],
        ),
        ("construct.relate_elements", "upper_deviation", &["\"0.1\"", "0.1"], &[("\"0.1mm\"", r#""0.1mm""#)]),
        ("geo.project_points", "max_distance", &["\"5\"", "5"], &[("\"5mm\"", r#""5mm""#)]),
        (
            "geo.create_frame",
            "translation",
            &["[1,0,0]"],
            &[(r#"["1mm",0,0]"#, r#"[{"text":"1","unit":"mm"},{"text":"0","unit":"mm"}"#)],
        ),
        ("geo.grow_selection", "radius", &["5", "\"5\""], &[("\"5mm\"", r#"{"text":"5","unit":"mm"}"#)]),
        ("construct.build_point", "x", &["25.4", "\"25.4\""], &[("\"25.4mm\"", r#"{"unit":"mm","value":"25.4"}"#)]),
        // The same name is a text in this command.
        ("report.move_block_layout", "x", &["\"5\"", "5"], &[("\"5mm\"", r#""literal":"5mm""#)]),
    ];
    for (command, name, bare, right) in cases {
        let step = d.invoke(command);
        for bare in bare {
            let why = d.no(&step, &args(name, bare));
            assert!(why.contains(&format!("in the step of {command}@1")), "{command} {bare}: {why}");
            assert!(why.contains("unit"), "{command} {bare}: {why}");
        }
        for (typed, wanted) in right {
            let kept = d.done(&step, &args(name, typed));
            assert!(kept.contains(wanted), "{command} {typed}: {kept}");
        }
    }
}

#[test]
fn the_unit_beside_them_and_another_command_count() {
    let mut d = Draft::new("patch-unit");
    let step = d.invoke("align.run_rps_vector");
    let point = |z: &str| format!(r#"[{{"measured":[0,0,6],"name":"a","nominal":[0,0,{z}],"normal":[0,0,1]}}]"#);
    assert!(d.no(&step, &args("points", &point("5"))).contains(r#""unit": {"literal": "mm"} beside it"#));
    let with = format!(r#"{{"args":{{"points":{{"literal":{}}},"unit":{{"literal":"mm"}}}}}}"#, point("5"));
    assert!(d.done(&step, &with).contains("[0,0,5]"));
    let own = d.done(&step, &args("points", &point("\"5mm\"").replace("[0,0,6]", r#"[0,0,"6mm"]"#)));
    assert!(own.contains(r#"[0,0,{"unit":"mm","value":"5"}]"#), "{own}");

    // The command that the patch itself names, and not the one that the step had.
    let bare = r#"{"args":{"min_area":{"literal":"2"}},"command":"mesh.remove_noise"}"#;
    assert!(d.no(&step, bare).contains("in the step of mesh.remove_noise@1"));
    // A patch without arguments, and one of a step that is not there, are for the bus.
    assert!(d.done(&step, r#"{"bind":"x"}"#).contains("points"));
    let (code, _) = d.pc.no(&d.argv(E, &args("min_area", "\"2\"")));
    assert_ne!(code, ErrorCode::UsageError);
    // From a file the numbers are in the units of the schema.
    let step = d.invoke("mesh.remove_noise");
    let document = format!(
        r#"{{"expected_digest":"{}","patch":{},"program":"{}","step":"{step}"}}"#,
        d.digest,
        args("min_area", "\"0.5\""),
        d.program
    );
    d.pc.read_with(&document, &["program", "edit-update-step"]);
}

/// An old or a newer program can have a command that this one does not know. Whether a number in it is a length
/// is not known either, so none is kept as it is.
#[test]
fn a_command_that_nobody_knows_takes_no_number() {
    let mut d = Draft::new("patch-unknown");
    for (command, major) in [("mesh.remove_dust", 1), ("mesh.remove_noise", 9)] {
        let step = d.step(&format!(r#""args":{{}},"command":"{command}","kind":"invoke","major":{major}"#));
        for number in ["2", "\"2\"", "\" 2\"", "\"0,5\"", "[0,[\"1e-3\"]]", r#"{"a":{"b":2}}"#, r#"{"value":"2"}"#] {
            let why = d.no(&step, &args("min_area", number));
            assert!(why.contains(&format!("{command}@{major}")) && why.contains("does not know"), "{number}: {why}");
            assert!(why.contains("--params"), "{number}: {why}");
        }
        assert!(d.done(&step, &args("name", "\"Dust\"")).contains("Dust"));
        assert!(d.done(&step, &args("min_area", "0")).contains("min_area"));
        assert!(d.done(&step, &args("min_area", "\"2mm2\"")).contains("2mm2"));
    }
    // Neither does a new step.
    let new = r#"{"args":{"min_area":{"literal":"2"}},"command":"mesh.remove_dust","kind":"invoke","major":1}"#;
    let to = ["--program", E, "--expected-digest", &d.digest, "--at", "main:0", "--steps", new];
    let (code, why) = d.pc.no(&[&["program", "edit-insert-steps"][..], &to].concat());
    assert!(code == ErrorCode::UsageError && why.contains("does not know mesh.remove_dust@1"), "{why}");
    // A step that is not there.
    let (_, why) = d.pc.no(&d.argv(FIRST, &args("min_area", "\"2\"")));
    assert!(!why.is_empty());
    let (code, why) = d.pc.no(&d.argv(E, &args("min_area", "\"2\"")));
    assert!(code == ErrorCode::NotFound && why.contains(E), "{code:?} {why}");
}

/// A program longer than one page of the list of steps.
#[test]
fn a_step_on_the_second_page_is_found() {
    let mut d = Draft::new("patch-page");
    let last = d.invoke("mesh.remove_noise");
    let many = vec![r#"{"kind":"comment","text":"c"}"#; 510].join(",");
    let text =
        format!(r#"{{"at":"main:0","expected_digest":"{}","program":"{}","steps":[{many}]}}"#, d.digest, d.program);
    d.pc.read_with(&text, &["program", "edit-insert-steps"]);
    d.digest = text_at(&d.pc.run(&["program", "show", "--program", &d.program]), &["program_digest"]).unwrap();
    assert!(d.no(&last, &args("min_area", "\"2\"")).contains("in the step of mesh.remove_noise@1"));
}

/// A program that gives its parameters to steps: `off` as it is, `area` through a variable. The step with the area
/// is in a branch that never runs, so that the run needs no mesh.
fn with_parameters(pc: &Computer) {
    let step = |n: u8, fields: &str| format!(r#"{{"step_id":"01890a5d-ac96-7b3a-8c5d-1f2e3d4c5b{n:02x}",{fields}}}"#);
    let noise = r#""args":{"mesh":{"expr":"area"},"min_area":{"expr":"v"}},"command":"mesh.remove_noise","kind":"invoke","major":1"#;
    let point = r#""args":{"name":{"literal":"C"},"variant":{"literal":"coords"},"x":{"expr":"off"},"y":{"literal":{"unit":"mm","value":"0"}},"z":{"literal":{"unit":"mm","value":"0"}}},"command":"construct.build_point","kind":"invoke","major":1"#;
    let main = [
        step(1, r#""expr":"area","kind":"assign","var":"v""#),
        step(
            2,
            &format!(r#""branches":[{{"body":[{}],"cond":"off < off"}}],"else_body":[],"kind":"if""#, step(3, noise)),
        ),
        step(4, point),
    ];
    let text = format!(
        r#"{{"format":"fid-program","format_version":1,"main":[{}],"meta":{{"title":"P"}},"params":[
            {{"name":"area","required":true,"type":"string"}},{{"name":"off","quantity_kind":"length","required":true,"type":"quantity"}}],
            "program_id":"{E}","subroutines":[],"variables":[{{"name":"v","type":"string"}}]}}"#,
        main.join(",")
    );
    std::fs::write(pc.base.join("in/p.json"), text).unwrap();
    pc.run(&["program", "import-draft", "--source", "root:in/p.json"]);
}

/// REQ-014, AC-13.
#[test]
fn a_binding_means_what_the_steps_do_with_it() {
    let pc = Computer::with_project("binding");
    with_parameters(&pc);
    let run = |binding: &'static str| ["program", "run", "--program", E, "--trial=true", "--binding", binding];
    for (binding, says) in [
        (r#"{"area":"2","off":"5mm"}"#, ["`area`", "2mm2 or 2m2"]),
        (r#"{"area":"2mm2","off":5}"#, ["`off`", "5mm"]),
        (r#"{"area":"2mm2","off":"5"}"#, ["`off`", "5mm"]),
    ] {
        let (code, why) = pc.no(&run(binding));
        assert_eq!(code, ErrorCode::UsageError, "{why}");
        assert!(says.iter().all(|s| why.contains(s)) && why.contains("nothing was run"), "{binding}: {why}");
    }
    // The right one gets to the bus, and anybody may try a draft (D-072).
    let ran = pc.fid(Some("root:work/p"), &run(r#"{"area":"2mm2","off":"5mm"}"#)).1.result.unwrap();
    assert_eq!(text_at(&ran, &["outcome"]).as_deref(), Some("succeeded"), "{ran:?}");
}

/// REQ-015, AC-14: a number without a unit in a document is in SI, and that is said.
#[test]
fn a_plain_number_in_a_document_is_not_taken_in_silence() {
    let pc = Computer::with_project("plain");
    let point = r#"{"name":"C","variant":"coords","x":5,"y":0,"z":{"unit":"mm","value":"3"}}"#;
    let said = |document: &str, args: &[&str]| pc.said_with(document, args);
    let (out, err) = said(point, &["construct", "build-point"]);
    assert!(err.contains("note: `x`: 5 was read as 5 m, which is 5000 mm."), "{err}");
    assert!(!err.contains("`y`") && !err.contains("`z`") && !out.contains("note"), "{out}{err}");
    // What is typed has its unit, so nothing is said of it.
    let typed =
        ["construct", "build-point", "--name", "D", "--variant", "coords", "--x", "5mm", "--y", "0", "--z", "0"];
    assert!(!pc.said_on_project(&typed).1.contains("note:"));

    // What the note says to write is taken, and says nothing more.
    let form = r#"{"value":"5","unit":"mm"}"#;
    assert!(err.contains(&format!("or {form}, it cannot be mistaken")), "{err}");
    let (_, err) = said(&point.replace("\"x\":5", &format!("\"x\":{form}")), &["construct", "build-point"]);
    assert!(!err.contains("note:"), "{err}");

    // A program that somebody wrote by hand: once when it comes in, and when it is checked.
    let args = r#"{"mesh":{"literal":"m"},"min_area":{"literal":"2"}}"#;
    let text = format!(
        r#"{{"format":"fid-program","format_version":1,"main":[{{"args":{args},"command":"mesh.remove_noise",
            "kind":"invoke","major":1,"step_id":"{FIRST}"}}],"meta":{{"title":"P"}},"params":[],
            "program_id":"{E}","subroutines":[],"variables":[]}}"#
    );
    std::fs::write(pc.base.join("in/p.json"), text).unwrap();
    let says = format!("step {FIRST} (mesh.remove_noise@1), `min_area`: 2 was read as 2 m2, which is 2000000 mm2");
    let brought = pc.read(&["program", "import-draft", "--source", "root:in/p.json"]);
    assert!(brought.contains(&format!("note: {says}")), "{brought}");
    assert!(pc.read(&["program", "check", "--program-id", E]).contains(&says));
}
