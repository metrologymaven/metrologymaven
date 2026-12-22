//! From a table to its numbers, with nothing but the file: headings, a dry run, the import, and each result again
//! by its name, value and line.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "common/lab.rs"]
mod lab;

use common::*;
use fid_canon::CValue::{self, Bool};
use lab::*;

const IMPORT: &str = "import.results_csv@1";

fn call(more: &[(&'static str, CValue)]) -> Vec<(&'static str, CValue)> {
    [&[("source", s("root:src/t.csv")), ("source_software", s("PC-DMIS"))], more].concat()
}

#[test]
fn a_result_is_imported_named_and_shown() {
    let lab = Lab::new("table-results");
    let table = "Merkmal;Teil;Istwert [mm];Nennmaß;Untere Grenze;Obere Grenze;Bewertung;Prüfer\n\
                 Bohrung A;7;10,01;10;9,95;10,05;iO;Ada\nBohrung A;8;10,06;10;9,95;10,05;NOK;Ada\n";
    std::fs::write(lab.0.join("in/t.csv"), table).unwrap();
    let missing = lab.refused(IMPORT, &call(&[]));
    assert!(missing.contains("\"Bohrung A\"") && missing.contains("--create-missing"), "{missing}");

    let before = lab.entries();
    let dry = lab.dry(IMPORT, &call(&[("create_missing", Bool(true))])).result.unwrap();
    assert_eq!(lab.entries(), before);
    let said = format!("{:?}", at(&dry, &["answer", "warnings"]));
    for part in
        ["\\\"Istwert [mm]\\\" as measured value", "all numbers in mm", "decimal comma", "columns_not_read", "Prüfer"]
    {
        assert!(said.contains(part), "{part}: {said}");
    }

    // The first change of a project cannot be undone.
    lab.ok("project.create_part@1", &[("label", s("Housing"))]);
    lab.ok(IMPORT, &call(&[("create_missing", Bool(true))]));
    let all = lab.ok("project.list_elements@1", &[]);
    let row = |name: &str| {
        let found = list(&all, &["elements"]).iter().find(|e| format!("{:?}", at(e, &["name"])).contains(name));
        found.unwrap_or_else(|| panic!("{name}: {all:?}")).clone()
    };
    let id = at(&row("Bohrung A, part 8"), &["id"]).clone();
    let shown = lab.ok("project.show_value@1", &[("id", id.clone())]);
    let of = |path: &[&str]| at(&shown, &[&["value"], path].concat()).clone();
    assert_eq!((of(&["value", "text"]), of(&["value", "unit"])), (s("10.06"), s("mm")));
    assert_eq!((of(&["as_reported", "lower_limit"]), of(&["as_reported", "upper_limit"])), (s("9.95"), s("10.05")));
    assert_eq!((of(&["as_reported", "status"]), of(&["source_line"])), (s("NOK"), s("3")));
    // The file itself has a value too.
    let file = at(&row("t.csv"), &["id"]).clone();
    assert_eq!(at(&lab.ok("project.show_value@1", &[("id", file)]), &["value", "source_software"]), &s("PC-DMIS"));
    lab.ok("journal.undo@1", &[]);
    assert!(lab.refused("project.show_value@1", &[("id", id)]).contains("not"));

    let without = [("source", s("root:src/t.csv")), ("create_missing", Bool(true))];
    assert!(lab.refused(IMPORT, &without).contains("--source-software PC-DMIS"));
    std::fs::write(lab.0.join("in/t.csv"), "Pos;Länge\nA;1\n").unwrap();
    let why = lab.refused(IMPORT, &call(&[]));
    assert!(why.contains("\"Länge\"") && why.contains("--map") && why.contains("Istwert"), "{why}");
}
