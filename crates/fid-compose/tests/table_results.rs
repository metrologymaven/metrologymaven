//! From a table to its numbers, with nothing but the file: headings, a dry run, the import, and each result again
//! by its name, value and line.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "common/lab.rs"]
mod lab;
#[path = "common/program.rs"]
mod program;

use fid_canon::CValue::{self, Bool};
use lab::*;

const IMPORT: &str = "import.results_csv@1";

fn call(more: &[(&'static str, CValue)]) -> Vec<(&'static str, CValue)> {
    [&[("source", s("root:src/t.csv")), ("source_software", s("PC-DMIS"))], more].concat()
}

#[test]
fn a_result_is_imported_named_and_shown() {
    let lab = Lab::new("table-results");
    let table = "Merkmal;Teil;Istwert [mm];Nennmaß [mm];Untere Grenze [mm];Obere Grenze [mm];Bewertung;Prüfer\n\
                 Bohrung A;7;10,01;10;9,95;10,05;iO;Ada\nBohrung A;8;10,06;10;9,95;10,05;NOK;Ada\n";
    std::fs::write(lab.0.join("in/t.csv"), table).unwrap();
    let missing = lab.refused(IMPORT, &call(&[]));
    assert!(missing.contains("\"Bohrung A\"") && missing.contains("--create-missing"), "{missing}");

    let before = lab.entries();
    let dry = lab.dry(IMPORT, &call(&[("create_missing", Bool(true))])).result.unwrap();
    assert_eq!(lab.entries(), before);
    let said = format!("{:?}", at(&dry, &["answer", "warnings"]));
    for part in
        ["\\\"Istwert [mm]\\\" as measured value", "the unit mm from", "decimal comma", "columns_not_read", "Prüfer"]
    {
        assert!(said.contains(part), "{part}: {said}");
    }

    // The first change of a project cannot be undone.
    lab.ok("project.create_part@1", &[("label", s("Housing"))]);
    lab.store(IMPORT, &call(&[("create_missing", Bool(true))]));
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

/// AC-7 to AC-9 of IO.RES.CSV.IN with the program: a script never stores a guess, a person is asked once.
#[test]
fn a_table_is_stored_only_as_it_was_shown() {
    let pc = program::Computer::new("table-question");
    pc.create_project();
    let entries = || common::journal_headers(&pc.base.join("work/p")).len();
    let table = "Merkmal;Teil;Istwert [mm];Untere Grenze;Obere Grenze\nBohrung;7;10,01;9,95;10,05\n";
    pc.write("t.csv", table);
    let line = "import results-csv --source root:src/t.csv --source-software PC-DMIS --create-missing";
    // The unit of the values is not that of the limits. One word says it, and it stays in the command that stores.
    let (code, asked) = pc.try_fid(&line.split(' ').collect::<Vec<_>>());
    let asked = format!("{:?}", asked.error);
    assert!(code != 0 && asked.contains("Untere Grenze") && asked.contains("--limit-unit mm"), "{asked}");
    for part in [
        "If that is right: fid import results-csv --source root:src/t.csv",
        "--limit-unit mm --source-software PC-DMIS --project root:work/p",
        "\"limit_unit\\\": \\\"mm",
    ] {
        assert!(asked.contains(part), "{part}: {asked}");
    }
    let line = &format!("{line} --limit-unit mm");
    let args: Vec<&str> = line.split(' ').collect();

    // In a script nothing is stored, and the answer has the command that does.
    let before = entries();
    let seen = pc.fid(&args);
    assert_eq!((entries(), at(&seen, &["dry_run"])), (before, &Bool(true)));
    let next = common::text_at(&seen, &["next"]).unwrap();
    for part in [
        "fid import results-csv --source root:src/t.csv",
        "--project root:work/p",
        "actual=3",
        "all=mm",
        "--limit-unit mm",
    ] {
        assert!(next.contains(part), "{next}");
    }
    let shown = format!("{:?}", at(&seen, &["warnings"]));
    assert!(shown.contains("line 2: Bohrung, part 7: measured 10.01 mm, limits 9.95 to 10.05"), "{shown}");

    // At a terminal only yes stores.
    for keys in ["n\n", "\n", "\u{4}"] {
        let (code, screen) = pc.at_a_terminal(line, keys);
        assert_eq!((code, entries()), (0, before), "{screen}");
        assert!(screen.contains("Store them like this? [y/N]") && screen.contains("Nothing was stored"), "{screen}");
    }
    // A yes that was typed before the question does not count, whole or as the start of a line.
    let stored = before;
    for before in ["y\n", "y"] {
        let (code, screen) = pc.typing(line, before, "\n");
        assert_eq!((code, entries()), (0, stored), "{screen}");
        assert!(screen.contains("Nothing was stored"), "{screen}");
    }
    let (code, screen) = pc.at_a_terminal(line, "y\n");
    assert_eq!((code, entries()), (0, before + 1), "{screen}");
    assert!(screen.contains("committed"), "{screen}");
    pc.fid(&["journal", "undo"]);

    // The printed command stores exactly that, and only for this file.
    let reading = next.split("--reading \"").nth(1).unwrap().trim_end_matches('"').to_owned();
    pc.write("t.csv", &table.replace("10,01", "10,02"));
    let (code, refused) = pc.try_fid(&[&args[..], &["--reading", &reading]].concat());
    assert!(code != 0 && refused.error.unwrap().message.contains("reading_of_another_file"));
    pc.write("t.csv", table);
    // A person reads the lower limit as no limit, and the next table with these headings is offered so.
    let own = reading.replace("lower=4,", "");
    pc.fid(&[&args[..], &["--reading", &own]].concat());
    pc.write("t.csv", &table.replace("Bohrung;7", "Bohrung;8"));
    let seen = pc.fid(&args);
    assert_eq!(at(&seen, &["warnings", "0", "code"]), &s("read_as_before"));
    let offered = common::text_at(&seen, &["metadata", "reading", "text"]).unwrap();
    assert!(!offered.contains("lower=") && offered.contains("upper=5"), "{offered}");
}

/// Who is asked sees the rows that would be left out, before the answer.
#[test]
fn rows_that_are_left_out_stand_above_the_question() {
    let pc = program::Computer::new("table-left-out");
    pc.create_project();
    pc.write("t.csv", "Feature;Part;Actual [mm]\nBore;1;10.01\nPin;1;broken\n");
    let line = "import results-csv --source root:src/t.csv --source-software V --create-missing --skip-bad-rows";
    let (code, screen) = pc.at_a_terminal(line, "n\n");
    let left_out = screen.find("1 rows cannot be read and are left out:").expect(&screen);
    assert!(code == 0 && left_out < screen.find("Store ").unwrap(), "{screen}");
    assert!(screen.contains("broken") || screen.contains("line 3"), "{screen}");
}

/// Each value states its own unit, so the first row does not speak for the file.
#[test]
fn a_table_can_begin_with_a_value_that_is_no_length() {
    let lab = Lab::new("table-first-unit");
    for (i, first) in ["30;deg", "5.1;MM", "7;N", "5.1;Hundertstel", "5.1;"].into_iter().enumerate() {
        let table = format!("Characteristic;Part;Actual;Unit\nFirst;{i};{first}\nBore;{i};10.01;mm\n");
        std::fs::write(lab.0.join("in/t.csv"), table).unwrap();
        lab.store(IMPORT, &call(&[("create_missing", Bool(true))]));
    }
    let all = lab.ok("project.list_elements@1", &[]);
    let of = |name: &str| {
        list(&all, &["elements"]).iter().filter(|e| format!("{:?}", at(e, &["name"])).contains(name)).count()
    };
    assert_eq!((of("First, part"), of("Bore, part")), (5, 5), "{all:?}");
}

/// The same report of the same machine goes in next week without the word that it needed the first time.
#[test]
fn the_unit_of_the_limits_is_said_once() {
    let lab = Lab::new("table-limits-once");
    let map = r#"{"schema":"colmap@1","id":"m.t","version":"1.0.0","layout":"long","dialect":{"delimiter":"semicolon","decimal_mark":".","header":true,"quote":"rfc4180","encoding":"utf-8"},"columns":[{"field":"characteristic_name","index":0,"required":true},{"field":"part_id","index":1,"required":true},{"field":"actual","index":2,"required":true},{"field":"lower_limit","index":3,"required":false},{"field":"upper_limit","index":4,"required":false}]}"#;
    std::fs::write(lab.0.join("in/map.json"), map).unwrap();
    let write = |head: &str, part: &str, value: &str| {
        let text = format!("Feature;Part;Actual [mm];{head}\nBore;{part};{value};9.95;10.05\n");
        std::fs::write(lab.0.join("in/t.csv"), text).unwrap();
    };
    let make = ("create_missing", Bool(true));
    let mapped = [make.clone(), ("map", s("root:src/map.json"))];
    let word = ("limit_unit", s("mm"));
    write("Low;High", "1", "10.01");
    let why = lab.refused(IMPORT, &call(&mapped));
    assert!(why.contains("only unit in this file is mm") && why.contains("--limit-unit mm --map"), "{why}");
    lab.ok(IMPORT, &call(&[&mapped[..], std::slice::from_ref(&word)].concat()));
    write("Low;High", "2", "10.02");
    let done = lab.ok(IMPORT, &call(&mapped));
    assert!(format!("{done:?}").contains("limits_as_before"), "{done:?}");
    write("Low (max);High", "3", "10.03");
    assert!(lab.refused(IMPORT, &call(&mapped)).contains("limit_unit_unknown"));

    // Without a map the reading keeps it.
    write("LSL;USL", "4", "10.04");
    assert!(lab.refused(IMPORT, &call(std::slice::from_ref(&make))).contains("--limit-unit mm"));
    lab.store(IMPORT, &call(&[make.clone(), word]));
    write("LSL;USL", "5", "10.03");
    lab.store(IMPORT, &call(&[make]));
}
