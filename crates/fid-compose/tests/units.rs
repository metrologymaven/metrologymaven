//! A value whose file states no unit is visible as such, and a unit that the user gives is used or refused,
//! never ignored: table, workbook and DFQ file through the composed host.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "common/lab.rs"]
mod lab;

use common::*;
use fid_canon::CValue::{self, Bool, Null};
use lab::*;
use std::fs;
use std::path::Path;

fn map(unit_column: bool) -> String {
    let unit = r#",{"field":"unit","header":"unit","required":false}"#;
    format!(
        r#"{{"schema":"colmap@1","id":"test.units","version":"1.0.0","layout":"long",
"dialect":{{"delimiter":"semicolon","decimal_mark":",","header":true,"quote":"rfc4180","encoding":"utf-8"}},
"columns":[{{"field":"characteristic_id","header":"characteristic_id","required":true}},
{{"field":"actual","header":"actual","required":true}}{}]}}"#,
        if unit_column { unit } else { "" }
    )
}

const MIXED: &str = "characteristic_id;actual;unit\nA;1,0;mm\nB;2,0;\nC;3,0;in\nD;4,0; \n";

struct Import<'a> {
    lab: &'a Lab,
    command: &'static str,
    params: Vec<(&'static str, CValue)>,
}

impl Import<'_> {
    fn with(&self, unit: Option<&str>) -> Vec<(&'static str, CValue)> {
        let unit = unit.map(|u| ("unit", s(u)));
        self.params.iter().cloned().chain(unit).collect()
    }

    /// The answer, and unit, unit as the file has it and mark of each result.
    fn run(&self, unit: Option<&str>) -> (CValue, Vec<(CValue, CValue, bool)>) {
        let answer = self.lab.ok(self.command, &self.with(unit));
        self.lab.ok("stats.register_catalog@1", &[("project", s("root:work/p"))]);
        let all = self.lab.ok("stats.query_results@1", &[("sort", CValue::Arr(vec![s("characteristic")]))]);
        let of = |e: &CValue| {
            let result = at(e, &["transcription", "result"]);
            let marked = matches!(result, CValue::Obj(o) if o.get("unit_given") == Some(&Bool(true)));
            (at(result, &["value", "unit"]).clone(), at(result, &["as_reported", "unit"]).clone(), marked)
        };
        (answer, list(&all, &["entries"]).iter().map(of).collect())
    }
}

fn table<'a>(lab: &'a Lab, file: &str, text: &[u8], unit_column: bool) -> Import<'a> {
    fs::write(lab.0.join("in").join(file), text).unwrap();
    fs::write(lab.0.join("in/map.json"), map(unit_column)).unwrap();
    let mut params = vec![
        ("source", s(&format!("root:src/{file}"))),
        ("map", s("root:src/map.json")),
        ("source_software", s("G")),
        ("create_missing", Bool(true)),
    ];
    if file.ends_with("xlsx") {
        params.push(("sheet", s("Data")));
    }
    Import { lab, command: "import.results_csv@1", params }
}

fn warning(answer: &CValue) -> Vec<(String, String)> {
    let of = |w: &CValue| (text_at(w, &["code"]).unwrap(), text_at(w, &["detail", "text"]).unwrap());
    list(answer, &["warnings"]).iter().map(of).filter(|(code, _)| code == "unit_not_stated").collect()
}

fn filled(answer: &CValue) -> Option<String> {
    let CValue::Obj(all) = at(answer, &["metadata"]) else { panic!("{answer:?}") };
    all.get("units_filled").map(|m| text_at(m, &["text"]).unwrap())
}

fn same(unit: &str) -> (CValue, CValue, bool) {
    (s(unit), s(unit), false)
}

#[test]
fn rows_of_a_table_without_a_unit_are_counted_or_filled() {
    let plain = Lab::new("units-plain");
    let (answer, units) = table(&plain, "r.csv", MIXED.as_bytes(), true).run(None);
    assert_eq!(units, [same("mm"), (Null, Null, false), same("in"), (Null, Null, false)]);
    let [(_, text)] = warning(&answer).try_into().unwrap();
    assert!(text.starts_with("2 of 4 results have no unit"), "{text}");
    assert_eq!(filled(&answer), None);

    let given = Lab::new("units-given");
    let (answer, units) = table(&given, "r.csv", MIXED.as_bytes(), true).run(Some("mm"));
    assert_eq!(units, [same("mm"), (s("mm"), Null, true), same("in"), (s("mm"), Null, true)]);
    assert!(warning(&answer).is_empty());
    assert_eq!(filled(&answer).as_deref(), Some("2"));
}

/// Neither the file nor the user says anything: the values are there, and none of them counts.
#[test]
fn a_table_without_any_unit_can_be_imported_and_not_averaged() {
    let lab = Lab::new("units-none");
    let text = "characteristic_id;actual\nA;1,0\nB;2,0\n";
    let import = table(&lab, "r.csv", text.as_bytes(), false);
    let (answer, units) = import.run(None);
    assert_eq!(units.len(), 2);
    assert!(units.iter().all(|u| *u == (Null, Null, false)));
    assert!(warning(&answer)[0].1.starts_with("2 of 2 results"), "{answer:?}");
    // The last words of the advice are there.
    assert!(warning(&answer)[0].1.ends_with("undo this one first if it is stored"), "{answer:?}");
    let options = [("name", s("all")), ("order", s("part-sequence"))];
    let set = text_at(&lab.ok("stats.save_dataset@1", &options), &["id"]).unwrap();
    let summary = lab.ok("stats.compute_summary@1", &[("dataset", s(&set))]);
    assert_eq!(number(&summary, &["summaries", "0", "n"]), 0.0, "{summary:?}");
    assert_eq!(list(&summary, &["summaries", "0", "excluded"]).len(), 1, "{summary:?}");
}

#[test]
fn a_unit_that_no_row_needs_is_refused_and_angles_need_none() {
    let lab = Lab::new("units-unused");
    let inches = "characteristic_id;actual;unit\nA;1,0;in\nB;2,0;in\n";
    let why = lab.refused("import.results_csv@1", &table(&lab, "r.csv", inches.as_bytes(), true).with(Some("mm")));
    assert!(why.contains("unit_unused") && why.contains("never converted"), "{why}");
    let (answer, units) = table(&lab, "r.csv", inches.as_bytes(), true).run(Some("in"));
    assert_eq!((units, filled(&answer).as_deref()), (vec![same("in"), same("in")], Some("0")));

    let lab = Lab::new("units-angles");
    let degrees = "characteristic_id;actual;unit\nA;1,0;deg\n";
    let (answer, units) = table(&lab, "r.csv", degrees.as_bytes(), true).run(None);
    assert_eq!((units, list(&answer, &["warnings"]).len()), (vec![same("deg")], 0));
}

/// The file has a column for the unit that the map does not name. Its values are not replaced by a given unit.
#[test]
fn a_unit_column_that_the_map_forgets_is_named() {
    let book = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/res/csv/in/readings.xlsx");
    let inches = "characteristic_id;actual;Unit;operator\nA;25,0;in;X\n".as_bytes().to_vec();
    for (file, bytes, n) in [("r.xlsx", fs::read(book).unwrap(), 40), ("r.csv", inches, 1)] {
        let lab = Lab::new("units-forgotten");
        let import = table(&lab, file, &bytes, false);
        let why = lab.refused("import.results_csv@1", &import.with(Some("mm")));
        assert!(why.contains("unit_column_unread") && why.contains("add it to the map"), "{why}");
        let (answer, units) = import.run(None);
        assert_eq!(units, vec![(Null, Null, false); n]);
        let [(_, text)] = warning(&answer).try_into().unwrap();
        assert!(text.contains("the map does not read the column"), "{text}");
        let unread = |w: &&CValue| at(w, &["code"]) == &s("columns_not_read");
        let unread = list(&answer, &["warnings"]).iter().find(unread).unwrap();
        let names = text_at(unread, &["detail", "text"]).unwrap();
        assert_eq!(names, if file == "r.csv" { "Unit, operator" } else { "unit" });
    }
}

/// Many ways to head a column of units, and one that only looks like it. A column that the map reads is
/// no excuse where it is empty and another one is not.
#[test]
fn a_unit_column_is_known_by_its_header_and_its_cells() {
    let lab = Lab::new("units-headers");
    let headers =
        ["Ma\u{df}einheit", "Mess-Einheit", "unit [mm]", "Unit (length)", "unit_of_measure", "Measurement unit"];
    for header in headers {
        let text = format!("characteristic_id;actual;{header}\nA;1,0;in\nB;2,0;\n");
        let why = lab.refused("import.results_csv@1", &table(&lab, "r.csv", text.as_bytes(), false).with(Some("mm")));
        assert!(why.contains("unit_column_unread") && why.contains(header), "{header}: {why}");
    }
    let beside = "characteristic_id;actual;unit;Einheit\nA;1,0;;in\nB;2,0;mm;\n";
    let why = lab.refused("import.results_csv@1", &table(&lab, "r.csv", beside.as_bytes(), true).with(Some("mm")));
    assert!(why.contains("unit_column_unread"), "{why}");

    // One cell that is a unit is enough, whatever stands in the others.
    for (header, cells) in
        [("Ma\u{df}einheit", ["in", "-"]), ("unit name", ["x", "millimeters"]), ("UOM code", ["inch.", "?"])]
    {
        let text = format!("characteristic_id;actual;{header}\nA;1,0;{}\nB;2,0;{}\n", cells[0], cells[1]);
        let why = lab.refused("import.results_csv@1", &table(&lab, "r.csv", text.as_bytes(), false).with(Some("mm")));
        assert!(why.contains("unit_column_unread"), "{header}: {why}");
    }
    let machine = "characteristic_id;actual;Production unit;unit;;Note\nA;1,0;Line 3;\nB;2,0;Line 4;mm;stray\n";
    let (answer, units) = table(&lab, "r.csv", machine.as_bytes(), true).run(Some("mm"));
    assert_eq!((units.len(), filled(&answer).as_deref()), (2, Some("1")));
    let cells = |w: &&CValue| at(w, &["code"]) == &s("cells_without_header");
    let cells = list(&answer, &["warnings"]).iter().find(cells).unwrap_or_else(|| panic!("{answer:?}"));
    assert_eq!(text_at(cells, &["detail", "text"]).as_deref(), Some("1, the first in line 3"));
}

/// Without headers the columns are known by their place, and one that holds nothing but units is found too.
#[test]
fn a_table_without_headers_says_what_is_not_read() {
    let lab = Lab::new("units-no-header");
    let import = table(&lab, "r.csv", b"A;1,0;in;x\nB;2,0;in;\n", false);
    let by_place = map(false).replace(r#""header":true"#, r#""header":false"#);
    let by_place = by_place
        .replace(r#""header":"characteristic_id""#, r#""index":0"#)
        .replace(r#""header":"actual""#, r#""index":1"#);
    fs::write(lab.0.join("in/map.json"), by_place).unwrap();
    let why = lab.refused("import.results_csv@1", &import.with(Some("mm")));
    assert!(why.contains("unit_column_unread") && why.contains("column 3"), "{why}");
    let (answer, _) = import.run(None);
    let unread = list(&answer, &["warnings"]).iter().find(|w| at(w, &["code"]) == &s("columns_not_read")).unwrap();
    assert_eq!(text_at(unread, &["detail", "text"]).unwrap(), "column 3, column 4");
}

/// Spelling with a blank, a file without rows, and a map that asks for a unit in every row.
#[test]
fn a_given_unit_meets_odd_tables() {
    let lab = Lab::new("units-odd");
    let blank = "characteristic_id;actual;unit\nA;1,0;mm \n";
    table(&lab, "a.csv", blank.as_bytes(), true).run(Some("mm"));
    let required = map(true).replace(r#""header":"unit","required":false"#, r#""header":"unit","required":true"#);
    assert_ne!(required, map(true));
    let lab = Lab::new("units-required");
    let import = table(&lab, "b.csv", MIXED.as_bytes(), true);
    fs::write(lab.0.join("in/map.json"), required).unwrap();
    assert!(lab.refused("import.results_csv@1", &import.with(None)).contains("(line 3) unit "));
    let (answer, units) = import.run(Some("mm"));
    assert_eq!((units.len(), filled(&answer).as_deref()), (4, Some("2")));
}

/// The way that the warning names works, and the given unit stays visible afterwards.
#[test]
fn an_import_without_units_can_be_undone_and_repeated_with_one() {
    let lab = Lab::new("units-again");
    // The first entry of a journal cannot be undone; `fid project create-project` makes one.
    lab.ok("project.create_part@1", &[("label", s("Bracket"))]);
    let import = table(&lab, "r.csv", b"characteristic_id;actual\nA;1,0\n", false);
    let answer = lab.ok(import.command, &import.with(None));
    assert!(warning(&answer)[0].1.contains("repeat the import with `unit`"), "{answer:?}");
    let why = lab.refused(import.command, &import.with(Some("mm")));
    assert!(why.contains("undo that import first"), "{why}");
    lab.ok("journal.undo@1", &[]);
    lab.ok(import.command, &import.with(Some("mm")));
    let options = [("name", s("all")), ("order", s("part-sequence"))];
    let set = text_at(&lab.ok("stats.save_dataset@1", &options), &["id"]).unwrap();
    let summary = lab.ok("stats.compute_summary@1", &[("dataset", s(&set))]);
    assert_eq!(
        (number(&summary, &["summaries", "0", "n"]), number(&summary, &["summaries", "0", "units_given"])),
        (1.0, 1.0)
    );
    let export = [("stages", s("active")), ("target", s("root:work/out.dfq"))];
    let report = lab.ok("export.results_aqdef@1", &export);
    assert!(
        format!("{report:?}").contains("1 of 1 results have a unit that their source does not state"),
        "{report:?}"
    );
}

/// A control chart and the tiles of a dashboard say too that values have a unit that no source states.
#[test]
fn charts_and_tiles_count_given_units() {
    let lab = Lab::new("units-charts");
    let rows: String = (0..30).map(|i| format!("A;P{i};1,{i:02};{}\n", if i % 2 == 0 { "mm" } else { "" })).collect();
    let import = table(&lab, "r.csv", format!("characteristic_id;part;actual;unit\n{rows}").as_bytes(), true);
    let part = map(true)
        .replace(r#"{"field":"actual""#, r#"{"field":"part_id","header":"part","required":true},{"field":"actual""#);
    fs::write(lab.0.join("in/map.json"), part).unwrap();
    lab.ok(import.command, &import.with(Some("mm")));
    let options = [("name", s("all")), ("order", s("part-sequence"))];
    let set = text_at(&lab.ok("stats.save_dataset@1", &options), &["id"]).unwrap();
    let data = lab.ok("stats.compute_dataset@1", &[("dataset", s(&set))]);
    let name = at(&data, &["chars", "0", "char"]).clone();
    let chart = [
        ("dataset", s(&set)),
        ("char", name),
        ("chart", s("imr")),
        ("subgroup", s("individuals")),
        ("rule_set", s("nelson@1")),
    ];
    let chart = lab.ok("stats.build_control_chart@1", &chart);
    assert_eq!(number(&chart, &["units_given"]), 15.0);
    let tile =
        |kind: &str, more: &[(&str, CValue)]| obj(&[("kind", s(kind)), ("title", s(kind)), ("params", obj(more))]);
    let tiles = CValue::Arr(vec![tile("TREND", &[("order", s("part-sequence"))])]);
    let board = obj(&[("name", s("b")), ("dataset", s(&set)), ("tiles", tiles)]);
    let board = text_at(&lab.ok("stats.save_dashboard@1", &[("dashboard", board)]), &["id"]).unwrap();
    let shown = lab.ok("stats.open_dashboard@1", &[("dashboard", s(&board))]);
    let note = at(&shown, &["tiles", "0", "body", "notes", "0", "units_given", "display"]);
    assert_eq!(note, &s("15"));
}

#[test]
fn a_dfq_file_follows_the_same_rule() {
    let text = "K0100 2\nK1001 P\nK1900 source_software=V\nK2001/1 A\nK2142/1 mm\nK2001/2 B\nK0001/1 1\nK0001/2 2\n";
    let import = |lab: &Lab, unit: Option<&str>| {
        fs::write(lab.0.join("in/r.dfq"), text).unwrap();
        let params = vec![("source", s("root:src/r.dfq")), ("create_missing", Bool(true))];
        Import { lab, command: "import.results_aqdef@1", params }.run(unit)
    };
    let (answer, units) = import(&Lab::new("units-dfq"), None);
    assert_eq!(units, [same("mm"), (Null, Null, false)]);
    assert!(warning(&answer)[0].1.starts_with("1 of 2 results"), "{answer:?}");
    let (answer, units) = import(&Lab::new("units-dfq-given"), Some("mm"));
    assert_eq!(units, [same("mm"), (s("mm"), Null, true)]);
    assert_eq!(filled(&answer).as_deref(), Some("1"));
}

/// A file that does not fit into one entry of the journal is refused in words, and what fits goes in.
#[test]
fn a_file_with_too_many_results_is_refused_with_what_fits() {
    let lab = Lab::new("import-large");
    let rows = |n: usize| (0..n).map(|i| format!("C{i};25,01;mm\n")).collect::<String>();
    let import =
        |n: usize| table(&lab, "r.csv", format!("characteristic_id;actual;unit\n{}", rows(n)).as_bytes(), true);
    let why = lab.refused("import.results_csv@1", &import(6000).with(None));
    assert!(why.contains("the file has 6000 results") && why.contains("split it"), "{why}");
    let fit: usize = why.split("about ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
    assert!((1000..6000).contains(&fit), "{why}");
    lab.ok("import.results_csv@1", &import(fit).with(None));
}

/// What the file states about a characteristic counts wherever it stands, and two statements that differ are
/// refused.
#[test]
fn a_dfq_unit_after_its_value_counts() {
    let text = "K0100 1\nK1001 P\nK1900 source_software=V\nK2001/1 A\nK0001/1 1\nK2142/1 in\nK2110/1 0,5\n";
    let import = |lab: &Lab, text: &str| {
        fs::write(lab.0.join("in/r.dfq"), text).unwrap();
        vec![("source", s("root:src/r.dfq")), ("create_missing", Bool(true))]
    };
    let lab = Lab::new("units-late");
    let params = import(&lab, text);
    let given = [params.clone(), vec![("unit", s("mm"))]].concat();
    assert!(lab.refused("import.results_aqdef@1", &given).contains("unit_unused"));
    let (_, units) = Import { lab: &lab, command: "import.results_aqdef@1", params }.run(None);
    assert_eq!(units, [same("in")]);
    let lab = Lab::new("units-twice");
    let twice = import(&lab, &format!("{text}K2142/1 mm\n"));
    assert!(lab.refused("import.results_aqdef@1", &twice).contains("line 8"));
}

/// A QIF document states its unit by a name. One that is not `mm` letter for letter is no missing one.
#[test]
fn a_qif_document_keeps_the_unit_that_it_states() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/qif/json/cmd/ok.json");
    let document = fs::read_to_string(path).unwrap();
    let import = |name: &str, unit: Option<&str>| {
        let lab = Lab::new("units-qif");
        let text = document.replace(r#""UnitName":"mm""#, &format!(r#""UnitName":"{name}""#));
        fs::write(lab.0.join("in/d.json"), text).unwrap();
        let unit = unit.map(|u| ("unit", s(u)));
        let params: Vec<_> = [("source", s("root:src/d.json"))].into_iter().chain(unit).collect();
        lab.call("import.qif_json@1", &params).error.map(|e| e.message)
    };
    for (name, unit) in [("mm", None), ("millimeter", None), ("Inch", None), ("inch", Some("in"))] {
        assert_eq!(import(name, unit), None, "{name}");
    }
    for name in ["inch", "in", "INCHES"] {
        assert!(import(name, Some("mm")).unwrap().contains("unit_conflict"), "{name}");
    }
    for unit in [None, Some("mm")] {
        let why = import("cubit", unit).unwrap();
        assert!(why.contains("qif_unit_unknown") && why.contains("cubit"), "{why}");
    }
}
