//! Drawings and balloons through the composed host and the `fid` program: a PDF drawing gets
//! characteristics and numbered balloons, and leaves as a ballooned PDF with its table.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "common/lab.rs"]
mod lab;

use common::*;
use fid_canon::CValue::{self, Null, Str};
use lab::*;
use std::fs;
use std::path::Path;

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rpt/balloon").join(name)
}

fn parse(t: &str) -> CValue {
    fid_canon::parse(t.as_bytes()).unwrap()
}

/// Diameter 12.000 +0.018/0 mm.
fn bore() -> CValue {
    parse(
        r#"{"definition":{},"dimension":{"limits":{"linear":{"as_limits":false,"max":{"text":"+0.018","unit":"mm"},
"min":{"text":"0","unit":"mm"}}}},"kind":{"qif":"Diameter"},"nominal":{"target":{"length":{"text":"12.000","unit":"mm"}}}}"#,
    )
}

fn point(x: i64, y: i64) -> CValue {
    obj(&[("x", Str(x.to_string())), ("y", Str(y.to_string()))])
}

/// A project with a part revision and its plan.
struct Part {
    lab: Lab,
    revision: String,
    plan: String,
}

impl Part {
    fn new(name: &str) -> Part {
        let lab = Lab::new(name);
        let make = |command: &str, args: &[(&str, CValue)], id: &str| text_at(&lab.ok(command, args), &[id]).unwrap();
        let part = make("project.create_part@1", &[("label", s("Bracket"))], "part");
        let revision = make("project.create_revision@1", &[("part", s(&part)), ("label", s("A"))], "revision");
        let plan = make("project.create_plan@1", &[("revision", s(&revision))], "plan");
        Part { lab, revision, plan }
    }

    /// The parameters that import the fixture `name` as revision `label` of the drawing.
    fn drawing(&self, name: &str, label: &str) -> Vec<(&'static str, CValue)> {
        let file = if name.ends_with(".tif") { "drawing.tif" } else { "drawing.pdf" };
        fs::copy(fixture(name), self.lab.0.join("in").join(file)).unwrap();
        vec![
            ("part_rev", s(&self.revision)),
            ("file", s(&format!("root:src/{file}"))),
            ("drawing_number", s("D-100")),
            ("revision_label", s(label)),
        ]
    }

    /// The drawing revision and its sheets.
    fn import(&self, name: &str, label: &str) -> (String, Vec<String>) {
        let made = self.lab.ok("report.add_drawing_balloon@1", &self.drawing(name, label));
        // Nothing of the project may depend on the file.
        fs::remove_dir_all(self.lab.0.join("in")).unwrap();
        fs::create_dir(self.lab.0.join("in")).unwrap();
        let sheets = list(&made, &["sheets"]).iter().map(|sheet| text_at(sheet, &["id"]).unwrap()).collect();
        (text_at(&made, &["drawing_rev", "id"]).unwrap(), sheets)
    }

    fn callout(&self, rev: &str, sheet: &str, x: i64) -> Vec<(&'static str, CValue)> {
        vec![
            ("plan", s(&self.plan)),
            ("dialect", s("ISO")),
            ("characteristic", bore()),
            ("drawing_rev", s(rev)),
            ("sheet", s(sheet)),
            ("anchor", point(x, 2000)),
            ("label", point(x + 500, 2500)),
        ]
    }

    fn numbers(&self, rev: &str) -> Vec<String> {
        let all = self.lab.ok("report.list_balloon@1", &[("drawing_rev", s(rev))]);
        list(&all, &["balloons"]).iter().map(|b| text_at(b, &["number"]).unwrap()).collect()
    }
}

#[test]
fn balloons_are_added_moved_renumbered_and_removed() {
    let p = Part::new("balloons-edit");
    let lab = &p.lab;
    let entries = lab.entries();
    let (rev, sheets) = p.import("carry_two_revs/rev_b.pdf", "B");
    assert_eq!(lab.entries(), entries + 1);
    let mut ids = Vec::new();
    let mut chars = Vec::new();
    for x in [1000, 3000, 5000] {
        let made = lab.ok("report.add_char_balloon@1", &p.callout(&rev, &sheets[0], x));
        ids.push(text_at(&made, &["balloon", "id"]).unwrap());
        chars.push(text_at(&made, &["characteristic", "id"]).unwrap());
    }
    assert_eq!(p.numbers(&rev), ["1", "2", "3"]);
    let moved = lab.ok("report.move_balloon@1", &[("balloon", s(&ids[1])), ("label", point(3100, 3000))]);
    assert_eq!(at(&moved, &["label"]), &point(3100, 3000));
    // A place off the sheet, and a second balloon for one characteristic, are refused.
    let why = lab.refused("report.move_balloon@1", &[("balloon", s(&ids[1])), ("anchor", point(9_000_000, 0))]);
    assert!(why.contains("report.balloon_off_sheet"), "{why}");
    let again = [
        ("drawing_rev", s(&rev)),
        ("sheet", s(&sheets[0])),
        ("characteristic", s(&chars[0])),
        ("anchor", point(100, 100)),
        ("label", point(200, 200)),
    ];
    let why = lab.refused("report.add_balloon@1", &again);
    assert!(why.contains("report.char_already_ballooned"), "{why}");
    lab.ok("report.remove_balloon@1", &[("balloon", s(&ids[0]))]);
    assert_eq!(p.numbers(&rev), ["2", "3"]);
    lab.ok("report.renumber_balloon@1", &[("drawing_rev", s(&rev)), ("mode", s("compact"))]);
    assert_eq!(p.numbers(&rev), ["1", "2"]);
    // Its characteristic is still there and can get a balloon again.
    lab.ok("report.add_balloon@1", &again);
    lab.ok("report.remove_balloon@1", &[("balloon", s(&ids[1]))]);
    lab.ok("report.relink_balloon@1", &[("balloon", s(&ids[2])), ("characteristic", s(&chars[1]))]);
    assert_eq!(p.numbers(&rev), ["2", "3"]);
    let unknown = [("balloon", s(&ids[2])), ("characteristic", s("nothing"))];
    assert!(lab.refused("report.relink_balloon@1", &unknown).contains("report.not_found"));
    lab.ok("journal.undo@1", &[]);
    lab.ok("journal.undo@1", &[]);
    assert_eq!(p.numbers(&rev), ["1", "2", "3"]);
}

#[test]
fn a_drawing_needs_its_part_and_a_plan_and_leaves_nothing_when_refused() {
    let p = Part::new("balloons-refuse");
    let lab = &p.lab;
    let mut params = p.drawing("carry_two_revs/rev_b.pdf", "B");
    params[0].1 = s(&p.plan);
    assert!(lab.refused("report.add_drawing_balloon@1", &params).contains("part revision"));
    fs::write(lab.0.join("in/drawing.pdf"), b"%PDF-1.7 no drawing").unwrap();
    params[0].1 = s(&p.revision);
    lab.refused("report.add_drawing_balloon@1", &params);
    params[1].1 = s("/etc/passwd");
    lab.refused("report.add_drawing_balloon@1", &params);
    let (rev, sheets) = p.import("carry_two_revs/rev_b.pdf", "B");
    let again = p.drawing("carry_two_revs/rev_b.pdf", "B");
    assert!(lab.refused("report.add_drawing_balloon@1", &again).contains("report.drawing_revision_exists"));
    let mut callout = p.callout(&rev, &sheets[0], 1000);
    callout[0].1 = s(&p.revision);
    lab.refused("report.add_char_balloon@1", &callout);
    let no_dialect: Vec<_> = p.callout(&rev, &sheets[0], 1000).into_iter().filter(|(k, _)| *k != "dialect").collect();
    assert!(lab.refused("report.add_char_balloon@1", &no_dialect).contains("report.dialect_missing"));
    assert!(p.numbers(&rev).is_empty());
}

/// A new revision of the drawing takes the balloons over, with their numbers.
#[test]
fn balloons_are_carried_to_the_next_revision() {
    let p = Part::new("balloons-carry");
    let (b, sheets) = p.import("carry_two_revs/rev_b.pdf", "B");
    for x in [1000, 3000] {
        p.lab.ok("report.add_char_balloon@1", &p.callout(&b, &sheets[0], x));
    }
    let (c, _) = p.import("carry_two_revs/rev_c.pdf", "C");
    let done = p.lab.ok("report.carry_drawing_balloon@1", &[("from", s(&b)), ("to", s(&c))]);
    // There is no text at these places, so nobody can say that the new drawing asks for the same.
    let notes: Vec<String> = list(&done, &["not_compared"]).iter().map(|n| text_at(n, &["note"]).unwrap()).collect();
    assert!(notes.len() == 2 && notes[0].contains("no text can be read at the balloon there"), "{done:?}");
    assert!(list(&done, &["changed"]).is_empty());
    assert_eq!(p.numbers(&c), ["1", "2"]);
    assert_eq!(p.numbers(&b), ["1", "2"]);
    p.lab.refused("report.carry_drawing_balloon@1", &[("from", s(&b)), ("to", s(&c))]);
    let all = p.lab.ok("report.list_drawing_balloon@1", &[("part_rev", s(&p.revision))]);
    assert_eq!(list(&all, &["revisions"]).len(), 2);
}

/// A carried balloon has the characteristic of the earlier revision. Where the new drawing says something else, no
/// table states the old requirement as that of the new one.
#[test]
fn a_changed_callout_does_not_keep_its_old_requirement() {
    let p = Part::new("balloons-changed");
    let lab = &p.lab;
    let propose = |rev: &str| {
        let how = [("drawing_rev", s(rev)), ("dialect", s("ISO")), ("default_unit", s("mm"))];
        list(&lab.ok("report.propose_balloons@1", &how), &["proposals"]).to_vec()
    };
    let read = |proposal: &CValue| text_at(proposal, &["callout", "raw_text", "text"]).unwrap();
    let of =
        |text: &str, all: &[CValue]| all.iter().find(|p| read(p) == text).unwrap_or_else(|| panic!("{all:?}")).clone();
    let add = |rev: &str, proposal: &CValue| {
        let at = |key: &str| at(proposal, &[key]).clone();
        let given = [
            ("plan", s(&p.plan)),
            ("dialect", s("ISO")),
            ("characteristic", at("characteristic")),
            ("drawing_rev", s(rev)),
            ("sheet", at("sheet")),
            ("anchor", at("anchor")),
            ("label", at("label")),
        ];
        text_at(&lab.ok("report.add_char_balloon@1", &given), &["balloon", "characteristic"]).unwrap()
    };
    let (a, _) = p.import("auto/vector_bracket.pdf", "A");
    let first = propose(&a);
    let texts = ["60.00 \u{b1}0.05", "18.50 \u{b1}0.05", "2X \u{d8}6.50 H7"];
    for text in texts {
        add(&a, &of(text, &first));
    }
    let export = |rev: &str, base: &str| [("drawing_rev", s(rev)), ("out_dir", s("root:work")), ("base", s(base))];
    let table = |base: &str| fs::read_to_string(lab.0.join(format!("{base}-form3-starter.csv"))).unwrap();
    lab.ok("report.export_balloon_pack@1", &export(&a, "a"));
    // Two bores are two, also if the proposal was added by hand.
    assert!(table("a").contains("number of features: 2"), "{}", table("a"));
    assert!(!table("a").contains("taken from"), "{}", table("a"));

    let b = p.import("auto/vector_bracket_b.pdf", "B").0;
    let done = lab.ok("report.carry_drawing_balloon@1", &[("from", s(&a)), ("to", s(&b))]);
    let [changed] = list(&done, &["changed"]) else { panic!("{done:?}") };
    let note = text_at(changed, &["note"]).unwrap();
    assert!(note.contains("60.00 \u{b1}0.05") && note.contains("60.30 \u{b1}0.02"), "{note}");
    assert!(list(&done, &["not_compared"]).is_empty(), "{done:?}");
    for base in ["b", "again"] {
        let why = lab.refused("report.export_balloon_pack@1", &export(&b, base));
        assert!(why.contains("report.callout_changed") && why.contains("60.30 \u{b1}0.02"), "{why}");
    }
    let now = propose(&b);
    let new = of("60.30 \u{b1}0.02", &now);
    let remarks = format!("{:?}", at(&new, &["remarks"]));
    assert!(remarks.contains("callout_changed") && remarks.contains("balloon_at_same_place"), "{remarks}");
    assert!(!now.iter().any(|p| read(p) == texts[1]), "{now:?}");

    // The balloon gets the characteristic of the new callout, and keeps its number.
    let made = add(&b, &new);
    let all = lab.ok("report.list_balloon@1", &[("drawing_rev", s(&b))]);
    let id = |n: &str| {
        let of = |x: &&CValue| text_at(x, &["number"]).unwrap() == n;
        text_at(list(&all, &["balloons"]).iter().find(of).unwrap(), &["id"]).unwrap()
    };
    lab.ok("report.remove_balloon@1", &[("balloon", s(&id("4")))]);
    lab.ok("report.relink_balloon@1", &[("balloon", s(&id("1"))), ("characteristic", s(&made))]);
    lab.ok("report.export_balloon_pack@1", &export(&b, "b"));
    let text = table("b");
    let row = |n: &str| text.lines().find(|l| l.starts_with(&format!("{n},"))).unwrap().to_owned();
    assert!(row("1").contains("60.30") && !row("1").contains("taken from"), "{text}");
    let same = "taken from drawing revision A, where the callout reads the same";
    assert!(row("2").contains(same) && row("3").contains(same), "{text}");

    // Over two revisions the text is still that of the first one, or of the one where it was linked.
    let c = p.import("auto/vector_bracket_c.pdf", "C").0;
    let done = lab.ok("report.carry_drawing_balloon@1", &[("from", s(&b)), ("to", s(&c))]);
    let notes: Vec<String> = list(&done, &["changed"]).iter().map(|c| text_at(c, &["note"]).unwrap()).collect();
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert!(notes[0].contains("revision B, where the callout is 60.30"), "{notes:?}");
    assert!(notes[1].contains("revision A, where the callout is 18.50"), "{notes:?}");
}

/// What happens to the balloons of the earlier drawing later says nothing about the characteristic.
#[test]
fn a_change_on_the_old_drawing_does_not_lift_the_refusal() {
    let p = Part::new("balloons-old-drawing");
    let lab = &p.lab;
    let (a, _) = p.import("auto/vector_bracket.pdf", "A");
    let how = [("drawing_rev", s(&a)), ("dialect", s("ISO")), ("default_unit", s("mm"))];
    let all = lab.ok("report.propose_balloons@1", &how);
    let is = |x: &&CValue| text_at(x, &["callout", "raw_text", "text"]).unwrap() == "60.00 \u{b1}0.05";
    let proposal = list(&all, &["proposals"]).iter().find(is).unwrap();
    let at = |key: &str| at(proposal, &[key]).clone();
    let given = [
        ("plan", s(&p.plan)),
        ("dialect", s("ISO")),
        ("characteristic", at("characteristic")),
        ("drawing_rev", s(&a)),
        ("sheet", at("sheet")),
        ("anchor", at("anchor")),
        ("label", at("label")),
    ];
    let first = text_at(&lab.ok("report.add_char_balloon@1", &given), &["balloon", "id"]).unwrap();
    let carry = |from: &str, to: &str| lab.ok("report.carry_drawing_balloon@1", &[("from", s(from)), ("to", s(to))]);
    let refused = |rev: &str| {
        let out = [("drawing_rev", s(rev)), ("out_dir", s("root:work"))];
        let why = lab.refused("report.export_balloon_pack@1", &out);
        assert!(
            why.contains("report.callout_changed") && why.contains("revision A, where the callout is 60.00"),
            "{why}"
        );
    };
    let b = p.import("auto/vector_bracket_b.pdf", "B").0;
    let second = text_at(lab::at(&carry(&a, &b), &["carried", "0"]), &["to"]).unwrap();
    refused(&b);
    lab.ok("report.move_balloon@1", &[("balloon", s(&first)), ("anchor", point(1000, 1000))]);
    refused(&b);
    let c = p.import("auto/vector_bracket_b.pdf", "C").0;
    carry(&b, &c);
    lab.ok("report.remove_balloon@1", &[("balloon", s(&second))]);
    lab.ok("report.remove_balloon@1", &[("balloon", s(&first))]);
    refused(&c);
}

/// The preview of a carry writes nothing, and the carry can follow.
#[test]
fn the_preview_of_a_carry_leaves_no_entry() {
    let p = Part::new("balloons-preview");
    let (b, sheets) = p.import("carry_two_revs/rev_b.pdf", "B");
    p.lab.ok("report.add_char_balloon@1", &p.callout(&b, &sheets[0], 1000));
    let (c, _) = p.import("carry_two_revs/rev_c.pdf", "C");
    let entries = p.lab.entries();
    let carry = [("from", s(&b)), ("to", s(&c))];
    let preview = p.lab.dry("report.carry_drawing_balloon@1", &carry);
    assert_eq!(preview.outcome, fid_surface::Outcome::DryRun, "{preview:?}");
    assert!(preview.journal_entry_hash.is_none());
    assert_eq!((p.lab.entries(), p.numbers(&c).len()), (entries, 0));
    p.lab.ok("report.carry_drawing_balloon@1", &carry);
    assert_eq!((p.lab.entries(), p.numbers(&c)), (entries + 1, vec!["1".to_owned()]));
}

/// A renumbering is one step: undo gives every balloon its old number, redo the new one.
#[test]
fn a_renumbering_can_be_undone_and_done_again() {
    let p = Part::new("balloons-undo");
    let (rev, sheets) = p.import("carry_two_revs/rev_b.pdf", "B");
    let add = |x| text_at(&p.lab.ok("report.add_char_balloon@1", &p.callout(&rev, &sheets[0], x)), &["balloon", "id"]);
    let ids = [1000, 3000, 5000].map(|x| add(x).unwrap());
    let by_id = || {
        let all = p.lab.ok("report.list_balloon@1", &[("drawing_rev", s(&rev))]);
        let number = |id: &String| {
            let of = |b: &&CValue| text_at(b, &["id"]).as_ref() == Some(id);
            text_at(list(&all, &["balloons"]).iter().find(of).unwrap(), &["number"]).unwrap()
        };
        ids.each_ref().map(number)
    };
    let before = by_id();
    assert_eq!(before, ["1", "2", "3"]);
    let insert = [("drawing_rev", s(&rev)), ("mode", s("insert")), ("balloon", s(&ids[2])), ("number", s("1"))];
    p.lab.ok("report.renumber_balloon@1", &insert);
    let after = by_id();
    assert_eq!(after, ["2", "3", "1"]);
    p.lab.ok("journal.undo@1", &[]);
    assert_eq!(by_id(), before);
    p.lab.ok("journal.redo@1", &[]);
    assert_eq!(by_id(), after);
}

/// A scan without a resolution has no size until somebody states it.
#[test]
fn a_scan_gets_its_size() {
    let p = Part::new("balloons-scan");
    let (rev, sheets) = p.import("carry_two_revs/scan_nodpi.tif", "S");
    let why = p.lab.refused("report.add_char_balloon@1", &p.callout(&rev, &sheets[0], 10));
    assert!(why.contains("report.sheet_not_ready"), "{why}");
    let sized = p.lab.ok(
        "report.set_size_drawing_balloon@1",
        &[("sheet", s(&sheets[0])), ("size", parse(r#"{"kind":"width","cmm":"21000"}"#))],
    );
    assert_eq!(at(&sized, &["status"]), &s("ready"));
}

/// A balloon that was removed before its sheet got another size was still valid when it was made.
#[test]
fn a_sheet_can_get_another_size_when_its_balloons_are_gone() {
    let p = Part::new("balloons-resize");
    let (rev, sheets) = p.import("carry_two_revs/scan_nodpi.tif", "S");
    let size = |width: &str| {
        let size = parse(&format!(r#"{{"kind":"width","cmm":"{width}"}}"#));
        p.lab.ok("report.set_size_drawing_balloon@1", &[("sheet", s(&sheets[0])), ("size", size)])
    };
    size("42000");
    let mut far = p.callout(&rev, &sheets[0], 40000);
    far.retain(|(k, _)| !matches!(*k, "anchor" | "label"));
    far.extend([("anchor", point(40000, 100)), ("label", point(40100, 200))]);
    let made = p.lab.ok("report.add_char_balloon@1", &far);
    // It is in the working project, whoever asked for it.
    assert_eq!(at(&made, &["branch"]), &s("working"));
    p.lab.ok("report.remove_balloon@1", &[("balloon", s(&text_at(&made, &["balloon", "id"]).unwrap()))]);
    size("21000");
    assert!(p.numbers(&rev).is_empty());
    let why = p.lab.refused("report.add_char_balloon@1", &far);
    assert!(why.contains("report.balloon_off_sheet"), "{why}");
    p.lab.ok("report.add_char_balloon@1", &p.callout(&rev, &sheets[0], 10));
    assert_eq!(p.numbers(&rev), ["1"]);
}

/// `.5000` on an inch drawing is 0.5000, and a folder that cannot be written to is explained.
#[test]
fn an_inch_value_without_a_zero_and_a_wrong_folder() {
    let p = Part::new("balloons-inch");
    let (rev, sheets) = p.import("carry_two_revs/rev_b.pdf", "B");
    let mut callout = p.callout(&rev, &sheets[0], 1000);
    let size = |text: &str| {
        parse(&format!(
            r#"{{"definition":{{}},"dimension":{{"limits":{{"linear":{{"as_limits":false,"max":{{"text":"+.0010","unit":"in"}},
"min":{{"text":"-.0005","unit":"in"}}}}}}}},"kind":{{"qif":"Diameter"}},"nominal":{{"target":{{"length":{{"text":"{text}","unit":"in"}}}}}}}}"#
        ))
    };
    let place = callout.iter().position(|(k, _)| *k == "characteristic").unwrap();
    callout[place].1 = size(".");
    p.lab.refused("report.add_char_balloon@1", &callout);
    callout[place].1 = size(".5000");
    p.lab.ok("report.add_char_balloon@1", &callout);
    let out = |folder: &str| [("drawing_rev", s(&rev)), ("out_dir", s(folder))];
    for wrong in ["root:nowhere", "root:work/below", "root:src"] {
        let why = p.lab.refused("report.export_balloon_pack@1", &out(wrong));
        assert!(why.contains("for example root:work"), "{wrong}: {why}");
    }
    p.lab.ok("report.export_balloon_pack@1", &out("root:work"));
    let table = fs::read_to_string(p.lab.0.join("form3-starter.csv")).unwrap();
    assert!(table.contains("0.5000") && table.contains("-0.0005"), "{table}");
}

/// A drawing that cannot be kept is refused before it is read.
#[test]
fn a_drawing_that_is_too_large_is_refused_at_once() {
    let p = Part::new("balloons-large");
    let params = p.drawing("carry_two_revs/rev_b.pdf", "B");
    fs::write(p.lab.0.join("in/drawing.pdf"), vec![b' '; 6_000_001]).unwrap();
    let why = p.lab.refused("report.add_drawing_balloon@1", &params);
    assert!(why.contains("this drawing has 6.0 MB") && why.contains("lower resolution"), "{why}");
}

/// The proposals for a drawing can be taken as they are, and the drawing leaves with its balloons.
#[test]
fn proposals_become_balloons_and_a_pack() {
    let p = Part::new("balloons-pack");
    let lab = &p.lab;
    let (rev, _) = p.import("auto/vector_bracket.pdf", "A");
    let found = lab
        .ok("report.propose_balloons@1", &[("drawing_rev", s(&rev)), ("dialect", s("ISO")), ("default_unit", s("mm"))]);
    let ready: Vec<_> =
        list(&found, &["proposals"]).iter().filter(|r| at(r, &["characteristic"]) != &Null).take(3).collect();
    assert_eq!(ready.len(), 3, "{found:?}");
    for proposal in &ready {
        lab.ok(
            "report.add_char_balloon@1",
            &[
                ("plan", s(&p.plan)),
                ("dialect", s("ISO")),
                ("characteristic", at(proposal, &["characteristic"]).clone()),
                ("drawing_rev", s(&rev)),
                ("sheet", at(proposal, &["sheet"]).clone()),
                ("anchor", at(proposal, &["anchor"]).clone()),
                ("label", at(proposal, &["label"]).clone()),
            ],
        );
    }
    let out = [("drawing_rev", s(&rev)), ("out_dir", s("root://work")), ("base", s("bracket"))];
    let made = lab.ok("report.export_balloon_pack@1", &out);
    assert_eq!((at(&made, &["balloon_count"]), at(&made, &["row_count"])), (&s("3"), &s("3")));
    let pdf = fs::read(lab.0.join("bracket-ballooned.pdf")).unwrap();
    assert_eq!(text_at(&made, &["pdf_digest"]).unwrap(), fid_canon::digest_bytes(&pdf).to_string());
    let table = fs::read_to_string(lab.0.join("bracket-form3-starter.csv")).unwrap();
    assert_eq!(table.lines().count(), 4);
    // Nothing has been measured, and the table says so.
    assert_eq!(table.matches("not_evaluated").count(), 3);
    assert!(lab.refused("report.export_balloon_pack@1", &out).contains("report.export_exists"));
    let outside = [("drawing_rev", s(&rev)), ("out_dir", s("/tmp"))];
    lab.refused("report.export_balloon_pack@1", &outside);
}

#[cfg(target_os = "linux")]
#[path = "common/program.rs"]
mod program;

#[cfg(target_os = "linux")]
#[test]
fn the_program_balloons_a_drawing() {
    let pc = program::Computer::new("balloons-program");
    pc.create_project();
    fs::copy(fixture("carry_two_revs/rev_b.pdf"), pc.base.join("in/b.pdf")).unwrap();
    let id = |v: CValue, key: &str| text_at(&v, &[key]).unwrap();
    let part = id(pc.fid(&["project", "create-part", "--label", "Bracket"]), "part");
    let rev = id(pc.fid(&["project", "create-revision", "--part", &part, "--label", "A"]), "revision");
    let plan = id(pc.fid(&["project", "create-plan", "--revision", &rev]), "plan");
    let add = [
        "report",
        "add-drawing-balloon",
        "--part-rev",
        &rev,
        "--file",
        "root:src/b.pdf",
        "--drawing-number",
        "D-1",
        "--revision-label",
        "B",
    ];
    let dry = pc.fid(&[&add[..], &["--dry-run"]].concat());
    assert_eq!(list(&dry, &["events"]).len(), 1);
    let none = pc.fid(&["report", "list-drawing-balloon", "--part-rev", &rev]);
    assert!(list(&none, &["revisions"]).is_empty(), "{none:?}");
    let drawing = pc.fid(&add);
    let sheet = text_at(at(&drawing, &["sheets", "0"]), &["id"]).unwrap();
    let drawing = text_at(&drawing, &["drawing_rev", "id"]).unwrap();
    let bore = String::from_utf8(fid_canon::to_canonical_bytes(&bore()).unwrap()).unwrap();
    pc.fid(&[
        "report",
        "add-char-balloon",
        "--plan",
        &plan,
        "--dialect",
        "ASME",
        "--characteristic",
        &bore,
        "--drawing-rev",
        &drawing,
        "--sheet",
        &sheet,
        "--anchor",
        r#"{"x":"1000","y":"2000"}"#,
        "--label",
        r#"{"x":"1500","y":"2500"}"#,
    ]);
    let all = pc.fid(&["report", "list-balloon", "--drawing-rev", &drawing]);
    assert_eq!(list(&all, &["balloons"]).len(), 1);
    pc.fid(&["report", "export-balloon-pack", "--drawing-rev", &drawing, "--out-dir", "root:work"]);
    assert!(pc.base.join("work/ballooned.pdf").is_file());
    let table = fs::read_to_string(pc.base.join("work/form3-starter.csv")).unwrap();
    assert!(table.contains("ASME (edition not stated)"), "{table}");
}
