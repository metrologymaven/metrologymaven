//! Projects that earlier shared versions of the program wrote (`fixtures/projects/older`) stay readable: what they measured
//! is listed, shown in a report and can be worked on (SCAN.CMP.CPT, SCAN.CMP.LABEL).
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
mod computer;
mod recorded;

use computer::{items, text, Computer};
use fid_canon::CValue as V;
use fid_journal::{Field, VerifiedEntry};
use recorded::{entries, record_after};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const PROJECT: Option<&str> = Some("root:work/older");

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().map(Result::unwrap) {
        let (from, to) = (entry.path(), to.join(entry.file_name()));
        if from.is_dir() {
            copy(&from, &to);
        } else {
            std::fs::copy(from, to).unwrap();
        }
    }
}

/// The projects, in the order of their names.
fn versions() -> Vec<(String, PathBuf)> {
    let all = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/projects/older");
    let folders = std::fs::read_dir(&all).unwrap().map(|e| e.unwrap().path()).filter(|p| p.is_dir());
    let mut versions: Vec<_> = folders.map(|p| (p.file_name().unwrap().to_str().unwrap().to_owned(), p)).collect();
    versions.sort();
    assert!(versions.len() >= 4, "{versions:?}");
    versions
}

/// A computer with a copy of the project, and where that is.
fn opened(name: &str, version: &Path) -> (Computer, PathBuf) {
    let pc = Computer::administered(name);
    let (work, asked) = (pc.base.join("work"), pc.base.join("in"));
    pc.approve(&[("work", "export", &work), ("in", "import", &asked)]);
    copy(version, &work.join("older"));
    (pc, work.join("older"))
}

/// The project of 468a48c95 with fits (`fixtures/projects/older-features`). That version gave a hole of 20 mm with six
/// points a diameter of 18.03 mm without a word, and put a circle and an ellipse that are 12 mm up into the plane through
/// the origin. The values stay as they are. Whoever shows them, aligns or compares with them or reads a report hears of
/// it, and the export has the circle where its points are.
#[test]
fn an_older_feature_is_marked() {
    let all = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/projects/older-features/468a48c95");
    let (pc, _) = opened("older-features", &all);
    let results = all_readable(&pc, "468a48c95");
    let V::Obj(list) = pc.done(PROJECT, &["project", "list-elements"]).1 else { panic!() };
    let rows = items(&V::Obj(list), "elements").to_vec();
    let id = |name: &str| {
        let named = |r: &&V| common::text_at(r, &["name", "text"]).as_deref() == Some(name);
        text(rows.iter().find(named).unwrap(), "id")
    };
    let shown = |name: &str| pc.done(PROJECT, &["project", "show-value", "--id", &id(name)]).1;
    let said = |v: &V| if let V::Obj(o) = v { o.get("warnings").map(|w| format!("{w:?}")) } else { None };
    let bore = shown("bore actual");
    let radius = common::text_at(&bore, &["value", "algorithm"]);
    assert_eq!(radius.as_deref(), Some("fit.cylinder.ls@1.0.0"));
    assert!(format!("{bore:?}").contains("Num(0.009014"), "the value is changed: {bore:?}");
    assert!(said(&bore).unwrap().contains("made with an older method, not checked"), "{bore:?}");
    for name in ["ring in its plane", "oval"] {
        assert!(said(&shown(name)).unwrap().contains("-12 mm along the normal"), "{name}");
    }
    assert_eq!(said(&shown("top actual")), None);

    let to = ["--target", "root:work/ring.step", "--unit", "mm"];
    let made = pc.done(PROJECT, &[&["export", "cad-step", "--elements", &id("ring in its plane")][..], &to].concat()).1;
    let says = format!("{made:?}");
    assert!(says.contains("is exported 12.0000 mm along the normal"), "{says}");
    assert!(says.contains("made with an older method"), "{says}");
    let step = std::fs::read_to_string(pc.base.join("work/ring.step")).unwrap();
    assert!(step.lines().any(|l| l.contains("CARTESIAN_POINT(") && l.contains(",12.)")), "{step}");

    // The comparison of that version recorded nothing of it. The report says it all the same.
    let made = ["report", "apply-template", "--template", "tmpl:deviation-summary", "--title", "Older"];
    let report = text(&pc.done(PROJECT, &made).1, "report_id");
    let to = ["--root", "root:work", "--name", "older.html"];
    pc.done(PROJECT, &[&["report", "export-html", "--resolved", &report], &to[..]].concat());
    let html = std::fs::read_to_string(pc.base.join("work/older.html")).unwrap();
    assert_eq!(html.matches("A feature that it was made from is in doubt").count(), 1, "{html}");

    // Fitted again, the points say that they do not show which hole it is, and with its direction they give 20 mm.
    let points = id("bore actual points");
    let fit = ["fit", "ls-cylinder", "--element", &points, "--name", "again"];
    assert!(pc.refused(PROJECT, &fit).1.contains("axis_ambiguous"));
    let up = ["--near", "0", "--near", "0", "--near", "1"];
    let again = pc.done(PROJECT, &[&fit[..], &up].concat()).1;
    assert!(format!("{again:?}").contains("Num(0.01000"), "{again:?}");
    assert!(!results.is_empty());
}

/// Every scan result is readable, also computed again; what they are.
fn all_readable(pc: &Computer, what: &str) -> Vec<V> {
    let list = pc.done(PROJECT, &["project", "list-elements", "--check-scan-results", "true"]).1;
    let V::Obj(list) = &list else { panic!() };
    let results = items(&list["scan_results"], "results").to_vec();
    let lost: Vec<&V> = results.iter().filter(|r| text(r, "readable") != "yes").collect();
    assert!(lost.is_empty(), "{what}: {lost:#?}");
    results
}

/// A report has the comparison with its numbers, and nothing in it cannot be read.
fn reported(pc: &Computer, what: &str) {
    let made = ["report", "apply-template", "--template", "tmpl:deviation-summary", "--title", "Older"];
    let report = text(&pc.done(PROJECT, &made).1, "report_id");
    let to = ["--root", "root:work", "--name", "older.html"];
    pc.done(PROJECT, &[&["report", "export-html", "--resolved", &report], &to[..]].concat());
    let page = pc.base.join("work/older.html");
    let html = std::fs::read_to_string(&page).unwrap();
    std::fs::remove_file(page).unwrap();
    assert!(html.contains("Points compared") && html.contains("Highest deviation"), "{what}: {html}");
    assert!(!html.contains("cannot be read") && !html.contains("Not shown"), "{what}: {html}");
}

/// The bodies of the scan events of an entry.
fn scans(entry: &VerifiedEntry) -> Vec<V> {
    let Some(V::Arr(events)) = entry.payload().values.get(&Field::Events) else { return Vec::new() };
    let body = |e: &V| if let V::Obj(e) = e { e.get("body").cloned() } else { None };
    let of_scans = |b: &V| matches!(b, V::Obj(b) if b.get("domain") == Some(&V::Str("scan@1".into())));
    events.iter().filter_map(body).filter(of_scans).collect()
}

/// Runs a recorded scan command exactly so once more.
fn run(pc: &Computer, body: &V) {
    let V::Obj(b) = body else { panic!() };
    let params = fid_canon::to_canonical_bytes(&b["params"]).unwrap();
    std::fs::write(pc.base.join("in/params.json"), params).unwrap();
    let command = text(body, "command").replace("@1", "").replace('_', "-");
    let (group, verb) = command.split_once('.').unwrap();
    pc.done(PROJECT, &[group, verb, "--params", "root:in/params.json"]);
}

/// The first recorded scan command of this name.
fn of(all: &[VerifiedEntry], command: &str) -> V {
    all.iter().flat_map(scans).find(|b| text(b, "command") == command).unwrap()
}

/// Every scan command that an older project recorded gives the same elements, with the digests that other results name
/// them by, when it is run exactly so once more, and once more again. Nothing becomes unreadable by it, nor by undoing
/// and redoing it.
#[test]
fn the_recorded_commands_are_repeated_exactly() {
    for (name, version) in versions() {
        let (pc, folder) = opened(&format!("older-twice-{name}"), &version);
        // A comparison place is another one each time that it is created.
        let mut recorded: Vec<V> = entries(&folder).iter().flat_map(scans).collect();
        recorded.retain(|b| text(b, "command") != "compare.point_create@1");
        let kinds: BTreeSet<String> = recorded.iter().map(|b| text(b, "command")).collect();
        for kind in ["compare.surface_cad@1", "compare.point_add_label@1", "compare.point_add_labels_extremes@1"] {
            assert!(kinds.contains(kind), "{name}: {kinds:?}");
        }
        let before = all_readable(&pc, &name);
        for round in ["once more", "a third time"] {
            for body in &recorded {
                let V::Obj(b) = body else { panic!() };
                run(&pc, body);
                let what = format!("{name}, {} {round}", text(body, "command"));
                let made = entries(&folder).last().map(scans).unwrap();
                let V::Obj(made) = &made[0] else { panic!() };
                assert_eq!(made["project_outputs"], b["project_outputs"], "{what}");
            }
            assert_eq!(all_readable(&pc, &format!("{name}, {round}")).len(), before.len(), "{name}, {round}");
        }
        let steps = (2 * recorded.len()).to_string();
        pc.done(PROJECT, &["journal", "undo", "--steps", &steps]);
        assert_eq!(all_readable(&pc, &name), before, "{name}, undone");
        pc.done(PROJECT, &["journal", "redo", "--steps", &steps]);
        all_readable(&pc, &format!("{name}, redone"));
        reported(&pc, &format!("{name}, redone"));
    }
}

/// An older project in which the older version itself had run every command twice.
#[test]
fn a_project_with_every_result_twice_is_read() {
    for (name, version) in versions() {
        let (pc, folder) = opened(&format!("older-pairs-{name}"), &version);
        let before = all_readable(&pc, &name);
        for entry in entries(&folder).into_iter().filter(|e| !scans(e).is_empty()) {
            let Some(V::Arr(events)) = entry.payload().values.get(&Field::Events).cloned() else { panic!() };
            let head = entries(&folder).pop().unwrap().header().hash;
            record_after(&folder, &entry, events, Some(head));
        }
        assert_eq!(all_readable(&pc, &name).len(), before.len(), "{name}");
        reported(&pc, &name);
    }
}

/// A comparison and a label that a later version recorded once more in its own form, as the program itself advised where
/// it could not read the older ones. From there on they are named by that form, and what was made from either is read.
#[test]
fn a_result_in_its_older_and_its_newer_form_is_read() {
    for (name, version) in versions() {
        // The comparison and the label where the older ones were undone.
        let (new, folder) = opened(&format!("older-new-{name}"), &version);
        let all = entries(&folder);
        let first = all.iter().position(|e| scans(e).iter().any(|b| text(b, "command") == "compare.surface_cad@1"));
        let first = first.unwrap();
        while all_readable(&new, &name).iter().any(|r| text(r, "made_by") == "compare.surface_cad@1") {
            new.done(PROJECT, &["journal", "undo"]);
        }
        let mut newer = Vec::new();
        for command in ["compare.surface_cad@1", "compare.point_add_label@1"] {
            run(&new, &of(&all, command));
            newer.push(entries(&folder).pop().unwrap());
        }
        all_readable(&new, &name);
        // Both in one project.
        let (pc, folder) = opened(&format!("older-both-{name}"), &version);
        let made =
            |e: &VerifiedEntry| if let V::Obj(b) = &scans(e)[0] { b["project_outputs"].clone() } else { panic!() };
        if made(&newer[0]) == made(&all[first]) {
            // It has the present method.
            assert!(name.as_str() > "f", "{name}: both are the same");
            continue;
        }
        for entry in &newer {
            let head = entries(&folder).pop().unwrap().header().hash;
            let Some(V::Arr(events)) = entry.payload().values.get(&Field::Events).cloned() else { panic!() };
            record_after(&folder, entry, events, Some(head));
        }
        all_readable(&pc, &name);
        reported(&pc, &name);
        run(&pc, &of(&all, "compare.surface_cad@1"));
        assert_eq!(made(&entries(&folder).pop().unwrap()), made(&newer[0]), "{name}: not the form it has now");
        all_readable(&pc, &name);
    }
}

#[test]
fn projects_of_earlier_versions_are_read_and_worked_on() {
    for (name, version) in versions() {
        let (pc, _) = opened(&format!("older-{name}"), &version);

        // Everything that was measured can be read, also computed again.
        let results = all_readable(&pc, &name);
        let of = |command: &str| {
            let made = results.iter().filter(|r| text(r, "made_by") == command).map(|r| text(r, "id"));
            made.collect::<Vec<String>>()
        };
        let field = of("compare.surface_cad@1").remove(0);
        assert!(!of("compare.point_add_label@1").is_empty(), "{name}");
        assert!(!of("compare.point_add_labels_extremes@1").is_empty(), "{name}");

        reported(&pc, &name);

        // And work goes on.
        let search = ["compare", "extreme-search", "--field", &field, "--count", "1", "--separation", "3mm"];
        let found = text(&items(&pc.done(PROJECT, &search).1, "outputs")[0], "element");
        pc.done(PROJECT, &["compare", "point-add-labels-extremes", "--extremes", &found]);
        let at = ["--at", "5mm", "--at", "5mm", "--at", "0mm"];
        pc.done(PROJECT, &[&["compare", "point-add-label", "--source", &field], &at[..]].concat());
        pc.done(PROJECT, &["journal", "undo", "--steps", "4"]);
        pc.done(PROJECT, &["journal", "redo", "--steps", "4"]);
        // The two imported meshes, compared again with another search distance.
        let V::Obj(rows) = &pc.done(PROJECT, &["project", "list-elements"]).1 else { panic!() };
        let V::Arr(rows) = &rows["elements"] else { panic!() };
        let meshes: Vec<String> =
            rows.iter().filter(|r| text(r, "type") == "geo.mesh").map(|r| text(r, "id")).collect();
        let on = ["--actual", &meshes[1], "--nominal", &meshes[0], "--alignment", "none", "--method", "normal"];
        let how = ["--max-distance", "3mm", "--max-angle", "45deg"];
        pc.done(PROJECT, &[&["compare", "surface-cad"], &on[..], &how].concat());
        all_readable(&pc, &name);
    }
}

/// The project with other digests recorded for what `differs` makes, as if this version computed something else.
fn differing(name: &str, version: &str, differs: &str) -> (Computer, Vec<VerifiedEntry>) {
    let (_, version) = versions().into_iter().find(|v| v.0 == version).unwrap();
    let (pc, folder) = opened(name, &version);
    let all = entries(&folder);
    let is = |e: &VerifiedEntry| scans(e).iter().any(|b| text(b, "command") == differs);
    let first = all.iter().position(is).unwrap();
    while all_readable(&pc, "undone").iter().any(|r| text(r, "made_by") == differs) {
        pc.done(PROJECT, &["journal", "undo"]);
    }
    for entry in all[first..].iter().filter(|e| !scans(e).is_empty()) {
        let Some(V::Arr(mut events)) = entry.payload().values.get(&Field::Events).cloned() else { panic!() };
        if is(entry) {
            let V::Obj(e) = &mut events[0] else { panic!() };
            let Some(V::Obj(body)) = e.get_mut("body") else { panic!() };
            let Some(V::Arr(rows)) = body.get_mut("project_outputs") else { panic!() };
            let V::Obj(row) = &mut rows[0] else { panic!() };
            row.insert("digest".into(), V::Str(format!("sha256:{}", "7".repeat(64))));
        }
        let head = entries(&folder).pop().unwrap().header().hash;
        record_after(&folder, entry, events, Some(head));
    }
    (pc, all)
}

/// Each result that cannot be read: its command, its ID and the sentence.
fn lost(pc: &Computer) -> Vec<[String; 3]> {
    let list = pc.done(PROJECT, &["project", "list-elements", "--check-scan-results", "true"]).1;
    let V::Obj(list) = &list else { panic!() };
    let lost = items(&list["scan_results"], "results").iter().filter(|r| text(r, "readable") != "yes");
    lost.map(|r| ["made_by", "id", "why"].map(|k| text(r, k))).collect()
}

/// A comparison of which this version computes something else, with what was made from it: every sentence says what to
/// do, and it comes out so.
#[test]
fn what_is_computed_differently_now_has_a_way_forward() {
    let (pc, all) = differing("older-differs", "f450c4d70", "compare.surface_cad@1");
    let before = lost(&pc);
    let field = &before.iter().find(|r| r[0] == "compare.surface_cad@1").unwrap()[1];
    for [command, id, why] in &before {
        assert!(why.starts_with("the results ") && why.contains(id.as_str()) && !why.contains("damaged"), "{why}");
        if command == "compare.surface_cad@1" {
            assert!(why.contains("Run that command again to replace them, and then make again what was"), "{why}");
        } else {
            assert!(why.contains("gives new results, and the old ones stay in the list"), "{why}");
        }
        let label = command == "compare.point_add_label@1";
        assert!(!label || why.contains(&format!("they were made from {field} as it was recorded")), "{why}");
    }
    // It is as the sentences say: the comparison takes its old place, and the label is a new one beside the old.
    run(&pc, &of(&all, "compare.surface_cad@1"));
    run(&pc, &of(&all, "compare.point_add_label@1"));
    let after = lost(&pc);
    assert_eq!(after.len() + 1, before.len(), "{after:?}");
    assert!(after.iter().all(|r| r[0] != "compare.surface_cad@1"), "{after:?}");
    let list = pc.done(PROJECT, &["project", "list-elements"]).1;
    let V::Obj(list) = &list else { panic!() };
    let made = items(&list["scan_results"], "results").iter().map(|r| text(r, "made_by"));
    assert_eq!(made.filter(|by| by == "compare.point_add_label@1").count(), 2);
}

/// Of places that are evaluated differently now the sentence gives the names and the command, and that helps.
#[test]
fn places_that_are_evaluated_differently_now_are_named() {
    let (pc, all) = differing("older-places", "468a48c95", "compare.point_evaluate@1");
    let before = lost(&pc);
    let places: Vec<_> = before.iter().filter(|r| r[0] == "compare.point_evaluate@1").collect();
    assert_eq!(places.len(), 2, "{before:?}");
    for [_, _, why] in places {
        assert!(
            why.starts_with("the results of compare.point_evaluate for the places P1 (") && why.contains(", P2 ("),
            "{why}"
        );
        assert!(why.contains("Run it for them again: the new results take the place"), "{why}");
    }
    // The first page names them as well.
    let made = ["report", "apply-template", "--template", "tmpl:deviation-summary", "--title", "Older"];
    let report = text(&pc.done(PROJECT, &made).1, "report_id");
    let to = ["--root", "root:work", "--name", "places.html"];
    pc.done(PROJECT, &[&["report", "export-html", "--resolved", &report], &to[..]].concat());
    let html = std::fs::read_to_string(pc.base.join("work/places.html")).unwrap();
    let mut words = String::new();
    html.split('<').filter_map(|part| part.split_once('>')).for_each(|(_, text)| words.push_str(text));
    assert!(words.contains("cannot be read and are not in this report: ") && words.contains("P1 ("), "{words}");
    run(&pc, &of(&all, "compare.point_evaluate@1"));
    assert!(lost(&pc).iter().all(|r| r[0] != "compare.point_evaluate@1"), "{:?}", lost(&pc));
}
