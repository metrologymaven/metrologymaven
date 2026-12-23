//! The statistics commands on imported result files, through the composed host and the `fid`
//! program. The reference values are worked by hand in `fixtures/rpt/stats/spc_xbar_r_25x5`; what it
//! does not have was computed with 60 decimal digits from the definitions, not with this code.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "common/lab.rs"]
mod lab;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue::{self, Arr, Num};
use fid_compose::ProjectRef;
use fid_store::OpenMode;
use fid_surface::Outcome;
use lab::*;
use std::fs;

const MAP: &str = r#"{"schema":"colmap@1","id":"test.results","version":"1.0.0","layout":"long",
"dialect":{"delimiter":"semicolon","decimal_mark":".","header":true,"quote":"rfc4180","encoding":"utf-8","line_ending":"lf"},
"columns":[{"field":"part_id","header":"part","required":true},{"field":"characteristic_id","header":"char","required":true},
{"field":"actual","header":"value","required":true},{"field":"unit","header":"unit","required":false},
{"field":"lower_limit","header":"lower","required":false},{"field":"upper_limit","header":"upper","required":false},
{"field":"status","header":"status","required":false},{"field":"nominal","header":"nominal","required":false},
{"field":"timestamp_text","header":"time","required":false}]}"#;

/// The 125 readings of the worked example, one part each, with the limits 90 and 111.
fn worked() -> String {
    let values = include_str!("../../../fixtures/rpt/stats/spc_xbar_r_25x5/values.csv");
    let row = |(i, v): (usize, &str)| format!("P{};Bore;{v};mm;90;111;", i + 1);
    table(values.lines().flat_map(|l| l.split(',')).enumerate().map(row))
}

fn table(rows: impl IntoIterator<Item = String>) -> String {
    let mut text = "part;char;value;unit;lower;upper;status\n".to_owned();
    for row in rows {
        text.push_str(&row);
        text.push('\n');
    }
    text
}

/// Within a few units in the last place of the value computed with more digits.
fn close(found: f64, expected: f64) {
    assert!((found - expected).abs() <= 8.0 * f64::EPSILON * expected.abs(), "{found} is not {expected}");
}

/// What the statistics tests do with a project.
trait Stats {
    fn import(&self, name: &str, text: &str);
    fn save(&self, source: &[(&str, CValue)]) -> String;
    fn everything(&self) -> String;
    fn record(&self, dataset: &str, part: &str) -> String;
}

impl Stats for Lab {
    fn import(&self, name: &str, text: &str) {
        fs::write(self.0.join("in/map.json"), MAP).unwrap();
        fs::write(self.0.join("in").join(name), text).unwrap();
        self.ok(
            "import.results_csv@1",
            &[
                ("source", s(&format!("root:src/{name}"))),
                ("map", s("root:src/map.json")),
                ("source_software", s("Gauge")),
                ("create_missing", CValue::Bool(true)),
            ],
        );
    }

    fn save(&self, source: &[(&str, CValue)]) -> String {
        let def = obj(&[("name", s("all")), ("source", obj(source)), ("order", s("part-sequence"))]);
        text_at(&self.ok("stats.save_dataset@1", &[("def", def)]), &["id"]).unwrap()
    }

    fn everything(&self) -> String {
        self.save(&[("runs", s("all"))])
    }

    /// The record of one part's value of the first characteristic.
    fn record(&self, dataset: &str, part: &str) -> String {
        let data = self.ok("stats.compute_dataset@1", &[("dataset", s(dataset))]);
        let entries = list(&data, &["chars", "0", "entries"]);
        let of = |e: &&CValue| text_at(e, &["piece"]).unwrap().ends_with(&format!(":{part}"));
        text_at(entries.iter().find(of).unwrap(), &["record"]).unwrap()
    }
}

/// From an imported file to indices and a control chart, in the order of the rows of the file.
#[test]
fn a_result_file_gives_indices_limits_and_a_chart() {
    let lab = Lab::new("stats-worked");
    lab.import("r.csv", &worked());
    let set = lab.everything();
    let summary = lab.ok("stats.compute_summary@1", &[("dataset", s(&set))]);
    let row = at(&summary, &["summaries", "0"]);
    assert_eq!((number(row, &["n"]), number(row, &["mean"])), (125.0, 100.0));
    close(number(row, &["std_dev"]), 2.618174690443214);

    let plain = lab.ok("stats.compute_capability@1", &[("dataset", s(&set))]);
    let row = at(&plain, &["indices", "0"]);
    close(number(row, &["pp"]), 1.3368091948851233);
    close(number(row, &["ppk"]), 1.273151614176308);
    assert_eq!(at(row, &["cpk"]), &s("NOT_REQUESTED"));
    assert_eq!((number(row, &["n"]), number(row, &["limits_stated"])), (125.0, 125.0));
    assert_eq!(at(row, &["uncertainty"]), &s("NOT_EVALUATED"));

    let grouped = [("dataset", s(&set)), ("subgroup", s("fixed:5")), ("estimator", s("rbar_d2@1"))];
    let row = lab.ok("stats.compute_capability@1", &grouped);
    let row = at(&row, &["indices", "0"]);
    close(number(row, &["cp"]), 2.03525);
    close(number(row, &["cpk"]), 1.9383333333333332);
    assert_eq!(at(row, &["stability", "status"]), &s("NO_SIGNAL"));
    assert_eq!((at(row, &["stability", "chart"]), number(row, &["stability", "points"])), (&s("XBAR_R"), 25.0));

    let chart = [("dataset", s(&set)), ("char", s("Bore")), ("chart", s("xbar-r")), ("subgroup", s("fixed:5"))];
    let limits = lab.ok("stats.compute_limits@1", &chart);
    close(number(&limits, &["values", "location", "lcl"]), 97.692);
    close(number(&limits, &["values", "location", "ucl"]), 102.308);
    let series = lab.ok("stats.build_control_chart@1", &chart);
    assert_eq!(at(&series, &["order"]), &s("in the order of the rows; the file states no times"));
    assert_eq!(list(&series, &["location", "points"]).len(), 25);
    assert_eq!(list(&series, &["location", "ref_lines"]).len(), 3);
    let trend = lab.ok("stats.build_chart@1", &[("dataset", s(&set)), ("char", s("Bore")), ("kind", s("trend"))]);
    assert_eq!(list(&trend, &["points"]).len(), 125);
    assert_eq!(at(&trend, &["points", "0", "x_label"]), &s("1"));
}

/// D-097. The excluded reading takes its subgroup with it, and no other subgroup changes. The answer
/// says who left it out and why.
#[test]
fn an_excluded_reading_is_named_and_moves_no_other_subgroup() {
    let lab = Lab::new("stats-exclude");
    lab.import("r.csv", &worked());
    let set = lab.everything();
    let first = lab.ok("stats.list_dataset@1", &[]);
    let seventh = lab.record(&set, "P7");
    let why =
        lab.refused("stats.exclude_dataset@1", &[("dataset", s(&set)), ("record", s(&seventh)), ("reason", s("  "))]);
    assert!(why.contains("stats.exclusion_reason_required"), "{why}");
    lab.ok("stats.exclude_dataset@1", &[("dataset", s(&set)), ("record", s(&seventh)), ("reason", s("fixture moved"))]);
    let grouped = [("dataset", s(&set)), ("subgroup", s("fixed:5")), ("estimator", s("rbar_d2@1"))];
    let row = lab.ok("stats.compute_capability@1", &grouped);
    let row = at(&row, &["indices", "0"]);
    close(number(row, &["ppk"]), 1.2689758556464659);
    close(number(row, &["cp"]), 2.03525);
    assert_eq!((number(row, &["n"]), number(row, &["within_n"])), (124.0, 120.0));
    let [left_out] = list(row, &["excluded"]) else { panic!("{row:?}") };
    assert_eq!(text_at(left_out, &["record"]).unwrap(), seventh);
    assert_eq!((at(left_out, &["reason"]), at(left_out, &["note"])), (&s("USER"), &s("fixture moved")));
    assert!(text_at(left_out, &["by"]).unwrap().starts_with("script:"));
    // The four others of its subgroup are in the overall population only.
    assert_eq!(list(row, &["within_excluded"]).len(), 5);
    lab.ok("stats.reinclude_dataset@1", &[("dataset", s(&set)), ("record", s(&seventh))]);
    assert_eq!(lab.ok("stats.list_dataset@1", &[]), first);
    let why = lab.refused("stats.reinclude_dataset@1", &[("dataset", s(&set)), ("record", s(&seventh))]);
    assert!(why.contains("stats.not_excluded"), "{why}");
}

/// A row that the import leaves out keeps its place too: the subgroups behind it have the same members as before.
#[test]
fn a_row_left_out_at_the_import_moves_no_subgroup() {
    let yes = CValue::Bool(true);
    let grouped = |set: &str| [("dataset", s(set)), ("subgroup", s("fixed:5")), ("estimator", s("rbar_d2@1"))];
    let lab = Lab::new("stats-rows-left-out");
    fs::write(lab.0.join("in/map.json"), MAP).unwrap();
    let import = |name: &str, text: &str| {
        fs::write(lab.0.join("in").join(name), text).unwrap();
        let files = [("source", s(&format!("root:src/{name}"))), ("map", s("root:src/map.json"))];
        let how = [("source_software", s("G")), ("create_missing", yes.clone()), ("skip_bad_rows", yes.clone())];
        lab.ok("import.results_csv@1", &[&files[..], &how[..]].concat())
    };
    let whole = worked();
    let lines: Vec<&str> = whole.lines().collect();
    let with = |at: usize, row: &str| {
        let mut lines = lines.clone();
        lines[at] = row;
        lines.join("\n") + "\n"
    };
    // Without a number, without a value, without a name, and with another characteristic of its own beside it.
    for (i, bad) in ["P7;Bore;n/a;mm;90;111;", "P7;Bore;;mm;90;111;", "P7;;99;mm;90;111;"].into_iter().enumerate() {
        let text = with(7, bad).replace(";Bore;", &format!(";Bore{i};")) + "P1;Other;;mm;;;\n;;;;;;\n";
        import(&format!("r{i}.csv"), &text);
    }
    let set = lab.everything();
    let row = |name: &str| capability(&lab, &set, name);
    for i in 0..3 {
        let row = row(&format!("Bore{i}"));
        assert_eq!(number(&row, &["n"]), 124.0, "{i}");
        close(number(&row, &["ppk"]), 1.2689758556464659);
        assert_eq!(number(&row, &["source", "rows_left_out"]), 1.0);
    }
    let all = lab.ok("stats.compute_capability@1", &grouped(&set));
    for row in list(&all, &["indices"]) {
        assert_eq!(number(row, &["within_n"]), 120.0);
        close(number(row, &["cp"]), 2.03525);
    }
    // No moving range spans the place.
    let chart = [("dataset", s(&set)), ("char", s("Bore0")), ("chart", s("imr"))];
    let chart = lab.ok("stats.build_control_chart@1", &chart);
    assert_eq!((number(&chart, &["rows_left_out"]), list(&chart, &["dispersion", "points"]).len()), (1.0, 122));
    // In the order of time nobody knows the place, and the answer counts it.
    let mut timed = "part;char;value;unit;lower;upper;status;time\n".to_owned();
    for i in 10..40 {
        let value = if i == 20 { "bad".to_owned() } else { format!("10.0{}", i % 7) };
        timed.push_str(&format!("P{i};Timed;{value};mm;9;11;;2026-03-01T08:{i}:00Z\n"));
    }
    import("timed.csv", &timed);
    let def = obj(&[("name", s("times")), ("source", obj(&[("runs", s("all"))])), ("order", s("run-time"))]);
    let times = text_at(&lab.ok("stats.save_dataset@1", &[("def", def)]), &["id"]).unwrap();
    let row = capability(&lab, &times, "Timed");
    let count = |key: &str| number(&row, &["source", key]);
    assert_eq!((count("without_place"), count("rows_left_out")), (1.0, 1.0), "{row:?}");
}

/// One file for each part: where the only row of a characteristic is left out, no result of the file can say so.
#[test]
fn a_file_without_a_row_of_a_characteristic_keeps_its_place() {
    let lab = Lab::new("stats-one-file-each");
    fs::write(lab.0.join("in/map.json"), MAP).unwrap();
    let yes = CValue::Bool(true);
    for i in 1..=15 {
        let bore = if i == 3 { "x".to_owned() } else { format!("{i}") };
        let name = format!("p{i}.csv");
        // With a line about the operator, which is no reading.
        let text =
            table([format!("P{i};Pin;{i};mm;;;"), format!("P{i};Bore;{bore};mm;;;"), "Operator: X;;;;;;".into()]);
        fs::write(lab.0.join("in").join(&name), text).unwrap();
        let files = [("source", s(&format!("root:src/{name}"))), ("map", s("root:src/map.json"))];
        let how = [("source_software", s("G")), ("create_missing", yes.clone()), ("skip_bad_rows", yes.clone())];
        lab.ok("import.results_csv@1", &[&files[..], &how[..]].concat());
    }
    let means = |set: &str, name: &str| {
        let how = [("dataset", s(set)), ("char", s(name)), ("chart", s("xbar-r")), ("subgroup", s("fixed:5"))];
        let chart = lab.ok("stats.build_control_chart@1", &how);
        // The bits of the number.
        let y = |p: &CValue| u64::from_str_radix(text_at(p, &["y"]).unwrap().trim_start_matches("0x"), 16).unwrap();
        let points = list(&chart, &["location", "points"]).iter().map(|p| f64::from_bits(y(p))).collect::<Vec<_>>();
        (points, number(&chart, &["rows_left_out"]))
    };
    let set = lab.everything();
    assert_eq!(means(&set, "Pin"), (vec![3.0, 8.0, 13.0], 0.0));
    assert_eq!(means(&set, "Bore"), (vec![8.0, 13.0], 1.0));
}

/// Nobody knows how large a value in an unknown unit is, so it goes into no index and no mean.
#[test]
fn a_value_in_an_unknown_unit_is_not_used() {
    let lab = Lab::new("stats-unknown-unit");
    let row = |i: u32| format!("P{i};Odd;5.{};Hundertstel;1;10;PASS", i % 9);
    let known = |i: u32| format!("P{i};Torque;5.{};N\u{b7}m;1;10;PASS", i % 9);
    lab.import("r.csv", &table((0..30).map(row).chain((0..30).map(known))));
    let set = lab.everything();
    let odd = capability(&lab, &set, "Odd");
    assert_eq!((at(&odd, &["ppk"]), number(&odd, &["n"])), (&s("UNITS_DIFFER"), 0.0));
    let torque = capability(&lab, &set, "Torque");
    assert_eq!((at(&torque, &["status"]), number(&torque, &["n"])), (&s("OK"), 30.0));
}

/// A size beside allowed deviations goes into no index until a person has left it out, and then the others count.
#[test]
fn a_value_that_cannot_be_compared_with_its_limits_is_not_used() {
    let lab = Lab::new("stats-other-kind");
    let good = |name: &'static str| (0..30).map(move |i| format!("P{i};{name};300.0{};mm;299;301;", i % 4));
    let size = |i: u32| format!("P{i};Size;300.0{};mm;-0.5;0.5;", i % 4);
    let deviation = |i: u32| format!("P{i};Form;0.0{};mm;-0.5;0.5;", i % 4);
    let odd = "P30;Mixed;0.004;mm;299;301;OK".to_owned();
    let rows = (0..30).map(size).chain((0..30).map(deviation)).chain(good("Mixed")).chain([odd]).chain(good("Good"));
    fs::write(lab.0.join("in/map.json"), MAP).unwrap();
    fs::write(lab.0.join("in/r.csv"), table(rows)).unwrap();
    let files = [("source", s("root:src/r.csv")), ("map", s("root:src/map.json"))];
    let how = [("source_software", s("G")), ("create_missing", CValue::Bool(true))];
    let said = format!("{:?}", lab.ok("import.results_csv@1", &[&files[..], &how[..]].concat()));
    assert!(said.contains("limits_not_comparable") && said.contains("31 results are not compared"), "{said}");
    let set = lab.everything();
    for (name, status, n) in [
        ("Size", "LIMITS_NOT_COMPARABLE", 0.0),
        ("Mixed", "LIMITS_NOT_COMPARABLE", 30.0),
        ("Form", "OK", 30.0),
        ("Good", "OK", 30.0),
    ] {
        let row = capability(&lab, &set, name);
        assert_eq!((at(&row, &["status"]), number(&row, &["n"])), (&s(status), n), "{name}");
        assert_eq!(matches!(at(&row, &["ppk"]), Num(_)), status == "OK", "{name}");
    }
    for (command, more) in
        [("stats.compute_limits@1", ("chart", s("imr"))), ("stats.build_chart@1", ("kind", s("histogram")))]
    {
        let why = lab.refused(command, &[("dataset", s(&set)), ("char", s("Mixed")), more]);
        assert!(why.contains("stats.limits_not_comparable") && why.contains("lower_deviation"), "{why}");
    }
    let row = capability(&lab, &set, "Mixed");
    let record = text_at(&list(&row, &["excluded"])[0], &["record"]).unwrap();
    assert_eq!(at(&list(&row, &["excluded"])[0], &["reason"]), &s("LIMITS_NOT_COMPARABLE"));
    let note = [("dataset", s(&set)), ("record", s(&record)), ("reason", s("written as a deviation"))];
    lab.ok("stats.exclude_dataset@1", &note);
    let row = capability(&lab, &set, "Mixed");
    assert_eq!((at(&row, &["status"]), number(&row, &["n"])), (&s("OK"), 30.0));
}

/// The last row of a file keeps its place before the first one of the next file.
#[test]
fn a_row_left_out_at_the_end_of_a_file_keeps_its_place() {
    let lab = Lab::new("stats-row-at-the-end");
    fs::write(lab.0.join("in/map.json"), MAP).unwrap();
    let whole = worked();
    let lines: Vec<&str> = whole.lines().collect();
    let parts = [[&lines[..10], &["P10;Bore;bad;mm;90;111;"]].concat(), [&lines[..1], &lines[11..]].concat()];
    for (i, part) in parts.iter().enumerate() {
        let name = format!("part{i}.csv");
        fs::write(lab.0.join("in").join(&name), part.join("\n") + "\n").unwrap();
        let yes = CValue::Bool(true);
        let how = [
            ("source", s(&format!("root:src/{name}"))),
            ("map", s("root:src/map.json")),
            ("source_software", s("G")),
            ("create_missing", yes.clone()),
            ("skip_bad_rows", yes),
        ];
        lab.ok("import.results_csv@1", &how);
    }
    let set = lab.everything();
    let grouped = [("dataset", s(&set)), ("subgroup", s("fixed:5")), ("estimator", s("rbar_d2@1"))];
    let row = lab.ok("stats.compute_capability@1", &grouped);
    let row = at(&row, &["indices", "0"]);
    assert_eq!(number(row, &["source", "rows_left_out"]), 1.0);
    let split = number(row, &["cp"]);
    // As if the row had been there, and a person had left it out.
    let whole = Lab::new("stats-row-in-the-middle");
    whole.import("r.csv", &worked());
    let set = whole.everything();
    let tenth = [("dataset", s(&set)), ("record", s(&whole.record(&set, "P10"))), ("reason", s("bad"))];
    whole.ok("stats.exclude_dataset@1", &tenth);
    let grouped = [("dataset", s(&set)), ("subgroup", s("fixed:5")), ("estimator", s("rbar_d2@1"))];
    let row = whole.ok("stats.compute_capability@1", &grouped);
    close(split, number(at(&row, &["indices", "0"]), &["cp"]));
}

/// What the rows cannot support has no number. What a source states is never left out in silence:
/// a value beyond its own limits stays and is named, and one in another unit stops the index.
#[test]
fn no_index_without_enough_values_or_one_tolerance() {
    let lab = Lab::new("stats-honest");
    let mut rows = Vec::new();
    // A table with such limits is refused; a DFQ file is taken as it is.
    let mut swapped = "K0100 1\nK1001 P\nK1900 source_software=V\nK2001/1 Swapped\nK2142/1 mm\n".to_owned();
    swapped.push_str("K2110/1 25.020\nK2111/1 24.980\n");
    fs::create_dir(lab.0.join("in/swapped")).unwrap();
    for i in 1..=30 {
        let value = 25.0 + f64::from(i % 5 - 2) / 100.0;
        if i <= 24 {
            rows.push(format!("P{i};Few;{value:.3};mm;24.980;25.020;"));
        }
        let upper = if i == 30 { "25.030" } else { "25.020" };
        rows.push(format!("P{i};Moved;{value:.3};mm;24.980;{upper};"));
        rows.push(format!("P{i};Open;{value:.3};mm;;;"));
        fs::write(
            lab.0.join(format!("in/swapped/s{i}.dfq")),
            format!("{swapped}K0001/1 {value:.3}\n").replace("K1001 P", &format!("K1001 P{i}")),
        )
        .unwrap();
        // The source passes one value beyond its limit, and writes one limit in two ways.
        let (value, upper) = if i == 3 { (25.021, "25.02") } else { (value, "25.020") };
        rows.push(format!("P{i};Judged;{value:.3};mm;24.980;{upper};CONFORMS"));
        rows.push(format!("P{i};Mixed;{value:.3};{};;25.030;", if i == 4 { "in" } else { "mm" }));
        rows.push(format!("P{i};Same;25.020;mm;24.980;25.020;"));
    }
    // One limit without a nominal is one of a size only if somebody says so.
    let map = MAP.replacen(r#""layout""#, r#""limits_are":"sizes","layout""#, 1);
    fs::write(lab.0.join("in/map.json"), map).unwrap();
    fs::write(lab.0.join("in/r.csv"), table(rows)).unwrap();
    let files = [("source", s("root:src/r.csv")), ("map", s("root:src/map.json"))];
    let how = [("source_software", s("G")), ("create_missing", CValue::Bool(true))];
    lab.ok("import.results_csv@1", &[&files[..], &how[..]].concat());
    lab.ok("stats.import_history@1", &[("folder", s("root:src/swapped"))]);
    let set = lab.everything();
    let all = lab.ok("stats.compute_capability@1", &[("dataset", s(&set))]);
    let row = |all: &CValue, name: &str| {
        let of = |r: &&CValue| text_at(r, &["char"]).unwrap().ends_with(&format!("/{name}"));
        list(all, &["indices"]).iter().find(of).unwrap().clone()
    };
    let few = row(&all, "Few");
    assert_eq!((at(&few, &["ppk"]), number(&few, &["n"])), (&s("INSUFFICIENT_DATA"), 24.0));
    let none = [
        ("Moved", "LIMITS_DIFFER"),
        ("Open", "NO_TOLERANCE"),
        ("Swapped", "LIMITS_INVALID"),
        ("Mixed", "UNITS_DIFFER"),
    ];
    for (name, status) in none {
        for index in ["pp", "ppk", "cp", "cpk", "status"] {
            assert_eq!(at(&row(&all, name), &[index]), &s(status), "{name} {index}");
        }
    }
    let judged = row(&all, "Judged");
    // Computed with 60 digits from the thirty values, the one of 25.021 among them.
    // The spread is small beside the values, so the last digits of the values show in the index.
    let ppk = number(&judged, &["ppk"]) - 0.44272196862948043;
    assert!(ppk.abs() < 1e-11, "{ppk}");
    assert_eq!((number(&judged, &["n"]), number(&judged, &["usl"]).to_string()), (30.0, "25.02".to_owned()));
    let source = at(&judged, &["source"]);
    assert_eq!(at(source, &["values"]), &s("values as stated by the source, not checked by this program"));
    assert_eq!(at(source, &["order"]), &s("in the order of the rows; the file states no times"));
    assert_eq!(number(source, &["without_status"]), 0.0);
    let [beyond] = list(source, &["contradicted"]) else { panic!("{source:?}") };
    assert!(text_at(beyond, &["piece"]).unwrap().ends_with(":P3"));
    assert_eq!(number(&few, &["source", "without_status"]), 24.0);
    // Values exactly on their limit, all equal: inside, and without a spread.
    let same = row(&all, "Same");
    assert_eq!(at(&same, &["ppk"]), &s("UNDEFINED_ZERO_SPREAD"));
    assert_eq!(at(&same, &["stability", "reason"]), &s("ZERO_SPREAD"));

    let chart = |name: &str| [("dataset", s(&set)), ("char", s(name)), ("kind", s("histogram"))];
    let why = lab.refused("stats.build_chart@1", &chart("Moved"));
    assert!(why.contains("stats.limits_differ"), "{why}");
    let control = [("dataset", s(&set)), ("char", s("Mixed")), ("chart", s("imr"))];
    for command in ["stats.compute_limits@1", "stats.freeze_limits@1", "stats.build_control_chart@1"] {
        let why = lab.refused(command, &control);
        assert!(why.contains("stats.units_differ"), "{command}: {why}");
    }
    // The user leaves the one in inches out, and says why.
    let [inches] = list(&row(&all, "Mixed"), &["excluded"]).to_vec().try_into().unwrap();
    assert_eq!(at(&inches, &["reason"]), &s("UNIT_MISMATCH"));
    let record = text_at(&inches, &["record"]).unwrap();
    lab.ok(
        "stats.exclude_dataset@1",
        &[("dataset", s(&set)), ("record", s(&record)), ("reason", s("typed in inches"))],
    );
    let all = lab.ok("stats.compute_capability@1", &[("dataset", s(&set))]);
    assert_eq!((number(&row(&all, "Mixed"), &["n"]), at(&row(&all, "Mixed"), &["pp"])), (29.0, &s("NOT_APPLICABLE")));
    // An import has no time of measurement. No order is made up for it.
    let def = obj(&[("name", s("t")), ("source", obj(&[("runs", s("all"))])), ("order", s("run-time"))]);
    let data = lab.ok("stats.compute_dataset@1", &[("def", def)]);
    assert!(list(&data, &["chars", "0", "entries"]).is_empty());
    assert_eq!(at(&data, &["chars", "0", "excluded", "0", "reason"]), &s("MISSING_ORDER_KEY"));
}

/// A DFQ series does not say whether its values are of several pieces or of one. The answer differs,
/// so the user has to say it.
#[test]
fn a_series_is_not_guessed_to_be_pieces_or_repeats() {
    let lab = Lab::new("stats-series");
    let mut text =
        "K0100 1\nK1900 source_software=Gauge\nK2001/1 Bore\nK2002/1 Bore\nK2142/1 mm\nK2110/1 24.90\nK2111/1 25.10\n"
            .to_owned();
    for i in 1..=30 {
        text.push_str(&format!("K0001/1/{i} {:.3}\n", 25.0 + f64::from(i % 5 - 2) / 100.0));
    }
    fs::write(lab.0.join("in/series.dfq"), text).unwrap();
    lab.ok("import.results_aqdef@1", &[("source", s("root:src/series.dfq")), ("create_missing", CValue::Bool(true))]);
    let set = lab.everything();
    let why = lab.refused("stats.compute_capability@1", &[("dataset", s(&set))]);
    assert!(why.contains("stats.rows_unclear") && why.contains("repeats"), "{why}");
    let answer = |rows: &str| {
        let def = obj(&[
            ("id", s(&set)),
            ("name", s("all")),
            ("source", obj(&[("runs", s("all"))])),
            ("order", s("part-sequence")),
            ("rows_are", s(rows)),
        ]);
        lab.ok("stats.save_dataset@1", &[("def", def)]);
        let all = lab.ok("stats.compute_capability@1", &[("dataset", s(&set))]);
        at(&all, &["indices", "0"]).clone()
    };
    let pieces = answer("pieces");
    assert_eq!((number(&pieces, &["n"]), number(&pieces, &["pieces"])), (30.0, 30.0));
    assert!(number(&pieces, &["ppk"]) > 0.0);
    let repeats = answer("repeats");
    assert_eq!((number(&repeats, &["n"]), number(&repeats, &["pieces"])), (30.0, 1.0));
    assert_eq!(at(&repeats, &["ppk"]), &s("INSUFFICIENT_DATA"));
}

/// A data set from a saved query of the catalog, over two projects. When one of them is gone, its
/// values are excluded and named.
#[test]
fn a_saved_query_brings_the_results_of_two_projects() {
    let (a, b) = (Lab::new("stats-catalog-a"), Lab::new("stats-catalog-b"));
    a.import("a.csv", &table((1..=15).map(|i| format!("A{i};Bore;{}.0;mm;;;", 10 + i % 3))));
    b.import("b.csv", &table((1..=15).map(|i| format!("B{i};Bore;{}.0;mm;;;", 20 + i % 3))));
    // One folder with both, and settings that the user keeps.
    let base = temp_dir("stats-catalog");
    fs::rename(a.0.join("p"), base.join("a")).unwrap();
    fs::rename(b.0.join("p"), base.join("b")).unwrap();
    let reply = |command: &str, params: &[(&str, CValue)]| {
        let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", &base))
            .with_catalog_settings(base.join("settings"));
        h.open_project(ProjectRef::Handle("root:work/a".into()), OpenMode::Write).unwrap();
        send(&mut tracker(h.into_transport()), command, obj(params))
    };
    let ask = |command: &str, params: &[(&str, CValue)]| {
        let reply = reply(command, params);
        assert!(reply.error.is_none(), "{command}: {reply:?}");
        reply.result.unwrap()
    };
    for project in ["root://work/a", "root://work/b"] {
        ask("stats.register_catalog@1", &[("project", s(project))]);
    }
    let query = text_at(&ask("stats.save_query_catalog@1", &[("name", s("bores"))]), &["id"]).unwrap();
    let def = obj(&[("name", s("both")), ("source", obj(&[("query", s(&query))])), ("order", s("part-sequence"))]);
    let set = text_at(&ask("stats.save_dataset@1", &[("def", def)]), &["id"]).unwrap();
    let data = ask("stats.compute_dataset@1", &[("dataset", s(&set))]);
    assert_eq!((list(&data, &["sources"]).len(), list(&data, &["chars"]).len()), (2, 1));
    let summary = ask("stats.compute_summary@1", &[("dataset", s(&set))]);
    let row = at(&summary, &["summaries", "0"]);
    assert_eq!((at(row, &["char"]), number(row, &["n"]), number(row, &["mean"])), (&s("Bore"), 30.0, 16.0));
    let diff = ask("stats.compare_parts@1", &[("dataset", s(&set)), ("a", s("B1")), ("b", s("A1"))]);
    assert_eq!(number(&diff, &["rows", "0", "value"]), 10.0);
    // A catalog does not know every row that an import left out, so nothing is built on neighbours.
    let set_of = ("dataset", s(&set));
    let chart_of = |chart: &str| vec![set_of.clone(), ("char", s("Bore")), ("chart", s(chart))];
    let grouped = |all: Vec<(&'static str, CValue)>, group: &str| [all, vec![("subgroup", s(group))]].concat();
    let within = |group: &str, sigma: &str| grouped(vec![set_of.clone(), ("estimator", s(sigma))], group);
    let mut calls = vec![
        ("stats.compute_capability@1", within("fixed:5", "rbar_d2@1")),
        ("stats.compute_capability@1", within("individuals", "mrbar_d2@1")),
        ("stats.compute_capability@1", within("piece:5", "rbar_d2@1")),
    ];
    for command in ["stats.build_control_chart@1", "stats.compute_limits@1", "stats.freeze_limits@1"] {
        calls.push((command, chart_of("imr")));
        calls.push((command, grouped(chart_of("xbar-r"), "fixed:5")));
    }
    for (command, params) in calls {
        let message = reply(command, &params).error.unwrap().message;
        assert!(message.contains("stats.catalog_subgroups") && message.contains("source is the project"), "{message}");
    }
    // What needs no neighbours is there, and does not say that nothing was left out.
    let all = ask("stats.compute_capability@1", std::slice::from_ref(&set_of));
    let row = at(&all, &["indices", "0"]);
    assert_eq!(at(row, &["stability", "reason"]), &s("CATALOG"));
    for key in ["rows_left_out", "files_left_out"] {
        assert_eq!(
            (at(row, &["source", key]), at(&data, &["chars", "0", key])),
            (&CValue::Null, &CValue::Null),
            "{key}"
        );
    }
    fs::rename(base.join("b"), base.join("elsewhere")).unwrap();
    let summary = ask("stats.compute_summary@1", &[("dataset", s(&set))]);
    let row = at(&summary, &["summaries", "0"]);
    assert_eq!((number(row, &["n"]), list(row, &["excluded"]).len()), (15.0, 15));
    assert_eq!(at(row, &["excluded", "0", "reason"]), &s("UNAVAILABLE"));
    fs::remove_dir_all(base).unwrap();
}

/// The row of one characteristic in the capability of a data set.
fn capability(lab: &Lab, set: &str, name: &str) -> CValue {
    let all = lab.ok("stats.compute_capability@1", &[("dataset", s(set))]);
    let of = |r: &&CValue| text_at(r, &["char"]).unwrap().ends_with(&format!("/{name}"));
    list(&all, &["indices"]).iter().find(of).unwrap().clone()
}

/// A part that has no value for one characteristic keeps its place in the others. When it went to the end,
/// a process that jumps by 0.02 from part to part looked calm, with a Cpk of 26.9 instead of 1.12.
#[test]
fn a_part_missing_from_one_characteristic_does_not_reorder_the_others() {
    let lab = Lab::new("stats-order");
    let bore = (1..=60).step_by(2).map(|i| format!("P{i};Bore;10.0;mm;;;"));
    let flat = (1..=60).map(|i| format!("P{i};Flat;{};mm;0.95;1.07;", if i % 2 == 1 { "1.000" } else { "1.020" }));
    lab.import("r.csv", &table(bore.chain(flat)));
    let set = lab.everything();
    let data = lab.ok("stats.compute_dataset@1", &[("dataset", s(&set))]);
    let of = |c: &&CValue| text_at(c, &["char"]).unwrap().ends_with("/Flat");
    let flat = list(&data, &["chars"]).iter().find(of).unwrap();
    let parts = list(flat, &["entries"]).iter().map(|e| text_at(e, &["piece"]).unwrap());
    let parts: Vec<_> = parts.map(|p| p.rsplit(':').next().unwrap().to_owned()).collect();
    assert_eq!(parts, (1..=60).map(|i| format!("P{i}")).collect::<Vec<_>>());
    let within = [("dataset", s(&set)), ("subgroup", s("individuals")), ("estimator", s("mrbar_d2@1"))];
    let all = lab.ok("stats.compute_capability@1", &within);
    let row = list(&all, &["indices"]).iter().find(of).unwrap();
    // Every moving range is 0.02 and the mean is 1.01, so Cpk = 0.06 / (3 * 0.02 / 1.128) = 1.128.
    assert!((number(row, &["cpk"]) - 1.128).abs() < 1e-12, "{row:?}");
}

/// Ten bad parts among forty. A saved query on the passed ones would give a Ppk of 2 and say nothing.
#[test]
fn a_query_on_passed_parts_cannot_hide_the_bad_ones() {
    let made = Lab::new("stats-hidden");
    let good = (1..=30).map(|i| format!("P{i};Bore;25.00{};mm;24.98;25.02;CONFORMS", i % 5));
    let bad = (31..=40).map(|i| format!("P{i};Bore;25.05;mm;24.98;25.02;NONCONFORMS"));
    made.import("r.csv", &table(good.chain(bad)));
    let ask = |command: &str, params: &[(&str, CValue)]| {
        let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", &made.0))
            .with_catalog_settings(made.0.join("settings"));
        h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
        send(&mut tracker(h.into_transport()), command, obj(params))
    };
    ask("stats.register_catalog@1", &[("project", s("root://work/p"))]);
    let save = |filter: &[(&str, CValue)]| {
        let query = ask("stats.save_query_catalog@1", &[&[("name", s("q"))], filter].concat()).result.unwrap();
        let source = obj(&[("query", s(&text_at(&query, &["id"]).unwrap()))]);
        let def = obj(&[("name", s("q")), ("source", source), ("order", s("part-sequence"))]);
        ask("stats.save_dataset@1", &[("def", def)])
    };
    for filter in [("decision_outcome", "CONFORMS"), ("record_status", "active"), ("entry_status", "ok")] {
        let reply = save(&[(filter.0, s(filter.1))]);
        let why = reply.error.unwrap_or_else(|| panic!("{filter:?} was not refused")).message;
        assert!(why.contains("stats.query_selects_by_result"), "{filter:?}: {why}");
    }
    let set = text_at(&save(&[]).result.unwrap(), &["id"]).unwrap();
    let all = ask("stats.compute_capability@1", &[("dataset", s(&set))]).result.unwrap();
    let row = at(&all, &["indices", "0"]);
    assert_eq!(number(row, &["n"]), 40.0);
    assert!(number(row, &["ppk"]) < 0.2, "{row:?}");
}

/// A CSV file from Windows or from Linux is read by a map that says nothing about line ends. A map that insists
/// says what it found.
#[test]
fn both_line_ends_are_read_unless_the_map_insists() {
    let lab = Lab::new("stats-lines");
    let text = table((1..=3).map(|i| format!("P{i};\"Bo\nre\";25.0{i};mm;;;")));
    let open = MAP.replace(r#","line_ending":"lf""#, "");
    let windows = text.replace(";;;\n", ";;;\r\n").replace("status\n", "status\r\n");
    let import = |name: &str, map: &str, text: &str| {
        // No two files have the same parts.
        let text = text.replace("\nP", &format!("\n{name}"));
        fs::write(lab.0.join("in/m.json"), map).unwrap();
        fs::write(lab.0.join("in").join(name), text).unwrap();
        let source = s(&format!("root:src/{name}"));
        let who = ("source_software", s("Gauge"));
        lab.call(
            "import.results_csv@1",
            &[("source", source), ("map", s("root:src/m.json")), who, ("create_missing", CValue::Bool(true))],
        )
    };
    for (name, map, text) in
        [("a.csv", open.as_str(), windows.as_str()), ("b.csv", &open, &text), ("c.csv", MAP, &text)]
    {
        let reply = import(name, map, text);
        assert!(reply.error.is_none(), "{name}: {reply:?}");
    }
    let crlf = MAP.replace(r#""line_ending":"lf""#, r#""line_ending":"crlf""#);
    for (map, text, found) in [(MAP, windows.as_str(), "the file has crlf"), (&crlf, &text, "the file has lf")] {
        let why = import("d.csv", map, text).error.expect("another line end").message;
        assert!(why.contains(found) && why.contains("leave line_ending out"), "{why}");
    }
    // The map of the program goes by its name, for a file with its columns.
    let own = "characteristic_id,actual,unit,part_id\r\nBore,25.01,mm,P9\r\n";
    fs::write(lab.0.join("in/own.csv"), own).unwrap();
    let named = [("source", s("root:src/own.csv")), ("builtin_map", s("fid.results.long@1"))];
    let more = [("source_software", s("Gauge")), ("create_missing", CValue::Bool(true))];
    lab.ok("import.results_csv@1", &[&named[..], &more].concat());
    // Without a map its headings say the same, so it is the same import again.
    let own = [&named[..1], &more].concat();
    let reading = at(&lab.ok("import.results_csv@1", &own), &["metadata", "reading", "text"]).clone();
    let why = lab.refused("import.results_csv@1", &[&own[..], &[("reading", reading)]].concat());
    assert!(why.contains("this file is in this stage already"), "{why}");
}

/// A result knows its line in the file, also behind a bad row that was left out.
#[test]
fn a_result_knows_its_line_in_the_file() {
    let lab = Lab::new("stats-source-line");
    let text = table(["P1;A;1;mm;;;", "P2;A;bad;mm;;;", "P3;A;3;mm;;;"].map(str::to_owned));
    fs::write(lab.0.join("in/map.json"), MAP).unwrap();
    fs::write(lab.0.join("in/r.csv"), text).unwrap();
    let yes = CValue::Bool(true);
    let files = [("source", s("root:src/r.csv")), ("map", s("root:src/map.json")), ("source_software", s("G"))];
    let done = lab
        .ok("import.results_csv@1", &[&files[..], &[("create_missing", yes.clone()), ("skip_bad_rows", yes)]].concat());
    assert_eq!(list(&done, &["dropped"]).len(), 1, "{done:?}");
    let stored = every_file(&lab.0.join("p"));
    let lines = |n: u32| stored.contains(&format!(r#""source_line":"{n}""#));
    assert!(lines(2) && lines(4) && !lines(3));
}

/// All files of a project as text.
fn every_file(folder: &std::path::Path) -> String {
    let mut all = String::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            all.push_str(&every_file(&path));
        } else {
            all.push_str(&String::from_utf8_lossy(&fs::read(path).unwrap()));
        }
    }
    all
}

/// In the tree a result is called like its characteristic and its part, and the import like its file. A name
/// that hides something does not get there.
#[test]
fn imported_results_have_the_names_of_the_file() {
    let lab = Lab::new("stats-names");
    let row = |part: &str, char: &str| format!("{part};{char};25.0;mm;;;");
    lab.import("lot 7.csv", &table([row("P1", "C01"), row("P2", "bore\u{202e}")]));
    let dfq = "K0100 1\nK1001 P9\nK1900 source_software=V\nK2001/1 A\nK2142/1 mm\nK0001/1 1\nK0001/1 2\n";
    fs::write(lab.0.join("in/s.dfq"), dfq).unwrap();
    lab.ok("import.results_aqdef@1", &[("source", s("root:src/s.dfq")), ("create_missing", CValue::Bool(true))]);
    let all = format!("{:?}", lab.ok("project.list_elements@1", &[]));
    for name in ["lot 7.csv", "C01, part P1", "A, part P9, 2", "s.dfq"] {
        assert!(all.contains(&format!("Str({name:?})")), "{name}: {all}");
    }
    assert!(!all.contains('\u{202e}') && !all.contains("202e"), "{all}");
}

/// Times and nominals come from the file. A chart in the order of time says so, and one that is not, too.
#[test]
fn the_times_of_a_file_give_the_order() {
    let lab = Lab::new("stats-time");
    let file = |char: &str, time: &dyn Fn(i32) -> String, nominal: &dyn Fn(i32) -> String| {
        // The rows are in the reverse order of time.
        let row = |i: i32| format!("P{i};{char};25.{:03};mm;24;26;;{};{}", i, nominal(i), time(i));
        let rows: Vec<_> = (1..=30).rev().map(row).collect();
        format!("part;char;value;unit;lower;upper;status;nominal;time\n{}\n", rows.join("\n"))
    };
    let clock = |i: i32| format!("01.03.2026 08:{i:02}:00");
    lab.import("local.csv", &file("Local", &clock, &|_| "25.0".into()));
    let zoned = |i: i32| format!("2026-03-01T{:02}:{:02}:00+{:02}:00", 8 + i % 2, i, i % 2);
    lab.import("zoned.csv", &file("Zoned", &zoned, &|_| "25".into()));
    lab.import("mixed.csv", &file("Mixed", &|i| if i == 5 { zoned(i) } else { clock(i) }, &|_| String::new()));
    lab.import(
        "some.csv",
        &file("Some", &|i| if i == 5 { "3/1/2026 8:05".into() } else { clock(i) }, &|_| "25".into()),
    );
    lab.import("two.csv", &file("Two", &clock, &|i| if i == 5 { "25.1".into() } else { "25.00".into() }));
    let set = |char: &str, order: &str| {
        let source = obj(&[("runs", s("all"))]);
        let def = obj(&[("name", s(char)), ("source", source), ("order", s(order)), ("chars", Arr(vec![s(char)]))]);
        text_at(&lab.ok("stats.save_dataset@1", &[("def", def)]), &["id"]).unwrap()
    };
    let chart = |set: &str, char: &str| [("dataset", s(set)), ("char", s(char)), ("chart", s("imr"))];
    let order = |char: &str, order: &str| {
        let shown = lab.ok("stats.build_control_chart@1", &chart(&set(char, order), char));
        let first = text_at(at(&shown, &["location", "points", "0"]), &["piece"]).unwrap();
        (text_at(&shown, &["order"]).unwrap(), first.rsplit(':').next().unwrap().to_owned())
    };
    let time = "in the order of the times that the source states";
    assert_eq!(order("Zoned", "run-time"), (time.into(), "P1".into()));
    assert_eq!(order("Local", "run-time"), (format!("{time}; it does not state their time zone"), "P1".into()));
    let rows = "in the order of the rows, and not of the times that the file states";
    assert_eq!(order("Local", "part-sequence"), (rows.into(), "P30".into()));
    let trend = [("dataset", s(&set("Zoned", "run-time"))), ("char", s("Zoned")), ("kind", s("trend"))];
    let trend = lab.ok("stats.build_chart@1", &trend);
    assert_eq!(at(&trend, &["points", "0", "x_label"]), &s("2026-03-01T08:01:00Z"));
    let nominal = |l: &CValue| at(l, &["kind"]) == &s("NOMINAL");
    assert!(list(&trend, &["ref_lines"]).iter().any(nominal), "{trend:?}");

    let mixed = set("Mixed", "run-time");
    let row = capability(&lab, &mixed, "Mixed");
    assert_eq!(
        (at(&row, &["ppk"]), at(&row, &["stability", "status"])),
        (&s("TIMES_NOT_COMPARABLE"), &s("NOT_CHECKED"))
    );
    let why = lab.refused("stats.build_control_chart@1", &chart(&mixed, "Mixed"));
    assert!(why.contains("stats.times_not_comparable"), "{why}");
    // A tile in the order of time is no way around it.
    let both = |order: &str| {
        let (source, chars) = (obj(&[("runs", s("all"))]), Arr(vec![s("Mixed"), s("Zoned")]));
        let def = obj(&[("name", s("both")), ("source", source), ("order", s(order)), ("chars", chars)]);
        text_at(&lab.ok("stats.save_dataset@1", &[("def", def)]), &["id"]).unwrap()
    };
    let open = |set: &str, order: &str| {
        let tile = obj(&[("title", s("t")), ("kind", s("TREND")), ("params", obj(&[("order", s(order))]))]);
        let board = [("name", s("t")), ("dataset", s(set)), ("tiles", Arr(vec![tile]))];
        let board = text_at(&lab.ok("stats.save_dashboard@1", &[("dashboard", obj(&board))]), &["id"]).unwrap();
        lab.ok("stats.open_dashboard@1", &[("dashboard", s(&board))])
    };
    let shown = open(&both("part-sequence"), "run-time");
    let body = at(&shown, &["tiles", "0", "body"]);
    let of = |body: &CValue, name: &str| {
        let rows =
            list(body, &["not_shown"]).iter().filter(|r| text_at(r, &["characteristic"]).unwrap().ends_with(name));
        rows.map(|r| text_at(r, &["status"]).unwrap()).collect::<Vec<_>>()
    };
    // It stops its characteristic, and the clean one is shown, with a sentence of its own.
    assert_eq!(of(body, "/Mixed"), ["stats.times_not_comparable"], "{body:?}");
    assert_eq!((list(body, &["charts"]).len(), at(body, &["order"])), (1, &s(time)));
    // In the order of the rows, no time is needed, also when the data set asks for one.
    let shown = open(&both("run-time"), "part-sequence");
    let body = at(&shown, &["tiles", "0", "body"]);
    assert_eq!(list(body, &["charts"]).len(), 2, "{body:?}");
    // Times that cannot be read are not the same as none.
    lab.import("unread.csv", &file("Unread", &|i| format!("3/1/2026 08:{i:02}"), &|_| "25".into()));
    let unread = "in the order of the rows; the file states times that this program could not use";
    assert_eq!(order("Unread", "part-sequence"), (unread.into(), "P30".into()));
    assert_eq!(at(&capability(&lab, &set("Mixed", "part-sequence"), "Mixed"), &["status"]), &s("OK"));
    let some = set("Some", "run-time");
    let row = capability(&lab, &some, "Some");
    assert_eq!((at(&row, &["ppk"]), number(&row, &["n"])), (&s("TIMES_MISSING"), 29.0));
    let why = lab.refused("stats.build_control_chart@1", &chart(&some, "Some"));
    assert!(why.contains("stats.times_missing"), "{why}");
    // Without a time, nobody knows where the excluded one belongs, and the answer says so.
    let record = text_at(&list(&row, &["excluded"])[0], &["record"]).unwrap();
    let out = [("dataset", s(&some)), ("record", s(&record)), ("reason", s("time typed wrong"))];
    lab.ok("stats.exclude_dataset@1", &out);
    let shown = lab.ok("stats.build_control_chart@1", &chart(&some, "Some"));
    assert_eq!((number(&shown, &["without_place"]), list(&shown, &["dispersion", "points"]).len()), (1.0, 28));
    assert_eq!(number(&capability(&lab, &some, "Some"), &["source", "without_place"]), 1.0);
    let two = set("Two", "part-sequence");
    assert_eq!(at(&capability(&lab, &two, "Two"), &["ppk"]), &s("NOMINALS_DIFFER"));
    let why = lab.refused("stats.build_control_chart@1", &chart(&two, "Two"));
    assert!(why.contains("stats.nominals_differ"), "{why}");
}

/// Five parts measured five times are five parts, whatever file each value came with.
#[test]
fn an_index_rests_on_pieces_and_not_on_readings() {
    let lab = Lab::new("stats-pieces");
    for file in 0..5 {
        let rows = (1..=5).map(|i| format!("P{i};Bore;25.0{};mm;24.9;25.1;", (i + file) % 5));
        lab.import(&format!("r{file}.csv"), &table(rows));
    }
    let row = capability(&lab, &lab.everything(), "Bore");
    assert_eq!((number(&row, &["n"]), number(&row, &["pieces"])), (25.0, 5.0));
    assert_eq!(at(&row, &["ppk"]), &s("INSUFFICIENT_DATA"));
}

/// One wrong unit in the first row costs one value and not the characteristic. The one who leaves it
/// out is named, its place stays empty, and it can come back.
#[test]
fn the_unit_is_that_of_the_values_that_are_left() {
    let lab = Lab::new("stats-unit");
    let value = |i: i32| format!("{:.2}", 25.0 + f64::from(i % 3) / 100.0);
    let row = |i: i32| format!("P{i};Bore;{};{};24.9;25.1;", value(i), if i == 1 { "in" } else { "mm" });
    lab.import("r.csv", &table((1..=31).map(row)));
    let set = lab.everything();
    let all = capability(&lab, &set, "Bore");
    assert_eq!(at(&all, &["ppk"]), &s("UNITS_DIFFER"));
    let record = lab.record(&set, "P1");
    let which = [("dataset", s(&set)), ("record", s(&record))];
    lab.ok("stats.exclude_dataset@1", &[&which[..], &[("reason", s("typed in inches"))]].concat());
    let left = capability(&lab, &set, "Bore");
    assert_eq!((at(&left, &["unit"]), number(&left, &["n"])), (&s("mm"), 30.0));
    assert!(number(&left, &["ppk"]) > 1.0);
    let [out] = list(&left, &["excluded"]) else { panic!("{left:?}") };
    assert_eq!((at(out, &["reason"]), at(out, &["note"])), (&s("USER"), &s("typed in inches")));
    // P1 holds its place in the first block of five.
    let blocks = [("dataset", s(&set)), ("subgroup", s("fixed:5")), ("estimator", s("rbar_d2@1"))];
    let blocks = lab.ok("stats.compute_capability@1", &blocks);
    assert_eq!(number(&blocks, &["indices", "0", "within_n"]), 25.0);
    lab.ok("stats.reinclude_dataset@1", &which);
    assert_eq!(at(&capability(&lab, &set, "Bore"), &["ppk"]), &s("UNITS_DIFFER"));
}

/// A number without a unit, or one that is no number, can be the bad part. An empty cell cannot.
#[test]
fn a_value_that_cannot_be_read_stops_the_index() {
    let lab = Lab::new("stats-unreadable");
    let mut rows = Vec::new();
    for (name, last) in [("NoUnit", "30;-"), ("Endless", "1e999;mm"), ("Huge", "1e308;mm"), ("Good", "25.01;mm")] {
        rows.extend((1..=30).map(|i| format!("P{i};{name};25.0{};mm;24;26;", i % 3)));
        rows.push(format!("P31;{name};{last};24;26;"));
    }
    rows.push("P32;Huge;-1e308;mm;24;26;".to_owned());
    lab.import("r.csv", &table(rows));
    let set = lab.everything();
    for (name, status) in
        [("NoUnit", "UNITS_DIFFER"), ("Endless", "VALUES_UNREADABLE"), ("Huge", "OUT_OF_RANGE"), ("Good", "OK")]
    {
        let row = capability(&lab, &set, name);
        assert_eq!(at(&row, &["status"]), &s(status), "{name}");
        assert_eq!(matches!(at(&row, &["ppk"]), Num(_)), name == "Good", "{name}");
    }
    let summary = lab.ok("stats.compute_summary@1", &[("dataset", s(&set))]);
    let of = |name: &str| {
        let of = |r: &&CValue| text_at(r, &["char"]).unwrap().ends_with(name);
        list(&summary, &["summaries"]).iter().find(of).unwrap().clone()
    };
    assert_eq!(at(&of("/Huge"), &["std_dev"]), &s("OUT_OF_RANGE"));
    assert_eq!(number(&of("/Good"), &["n"]), 31.0);
    let why =
        lab.refused("stats.compute_limits@1", &[("dataset", s(&set)), ("char", s("Endless")), ("chart", s("imr"))]);
    assert!(why.contains("stats.values_unreadable"), "{why}");
}

/// Frozen limits stay when more is imported and when the program is started again.
#[test]
fn later_parts_are_judged_against_frozen_limits() {
    let lab = Lab::new("stats-freeze");
    lab.import("r.csv", &worked());
    let set = lab.everything();
    let chart = [("dataset", s(&set)), ("char", s("Bore")), ("chart", s("xbar-r")), ("subgroup", s("fixed:5"))];
    let mut guarded = chart.to_vec();
    guarded.push(("expect", s(&format!("sha256:{}", "0".repeat(64)))));
    let why = lab.refused("stats.freeze_limits@1", &guarded);
    assert!(why.contains("stats.limits_changed"), "{why}");
    let frozen = text_at(&lab.ok("stats.freeze_limits@1", &chart), &["id"]).unwrap();
    // Five parts far above the upper limit.
    lab.import("later.csv", &table((126..=130).map(|i| format!("P{i};Bore;104;mm;90;111;"))));
    let shown = lab.ok("stats.build_control_chart@1", &chart);
    assert_eq!(list(&shown, &["location", "points"]).len(), 26);
    assert_eq!(text_at(&shown, &["location", "provenance", "frozen_limits"]).unwrap(), frozen);
    let bits = |v: f64| s(&format!("0x{:016x}", v.to_bits()));
    let line = |chart: &CValue, kind: &str| {
        let of = |l: &&CValue| at(l, &["kind"]) == &s(kind);
        at(list(chart, &["location", "ref_lines"]).iter().find(of).unwrap(), &["value"]).clone()
    };
    assert_eq!(line(&shown, "CENTRE"), bits(100.0));
    let [signal] = list(&shown, &["violations"]) else { panic!("{shown:?}") };
    assert_eq!((number(signal, &["index"]), at(signal, &["set_id"])), (25.0, &s("beyond_limits")));
    let mut without = chart.to_vec();
    without.push(("ignore_frozen", CValue::Bool(true)));
    assert_ne!(line(&lab.ok("stats.build_control_chart@1", &without), "CENTRE"), bits(100.0));
    let other = [("dataset", s(&set)), ("char", s("Bore")), ("chart", s("xbar-r")), ("subgroup", s("fixed:4"))];
    let why = lab.refused("stats.build_control_chart@1", &other);
    assert!(why.contains("stats.frozen_subgroup_mismatch"), "{why}");
    let which = [("char", s("Bore")), ("chart", s("xbar-r"))];
    lab.ok("stats.unfreeze_limits@1", &which);
    assert_ne!(line(&lab.ok("stats.build_control_chart@1", &chart), "CENTRE"), bits(100.0));
    let why = lab.refused("stats.unfreeze_limits@1", &which);
    assert!(why.contains("stats.not_frozen"), "{why}");
}

/// Parts go by their label where one part only has it, and two values of a part are never merged.
#[test]
fn parts_are_stepped_through_and_compared() {
    let lab = Lab::new("stats-parts");
    let rows = ["P1;Bore;25.020;mm;;;", "P1;Flat;0.010;mm;;;", "P2/a;Bore;25.000;mm;;;", "P3;Bore;24.990;mm;;;"];
    lab.import("r.csv", &table(rows.map(str::to_owned)));
    let set = lab.everything();
    let step = |params: &[(&str, CValue)]| {
        let mut all = vec![("dataset", s(&set))];
        all.extend_from_slice(params);
        lab.ok("stats.step_dataset@1", &all)
    };
    let first = step(&[("move", s("first"))]);
    assert_eq!((number(&first, &["position"]), number(&first, &["count"])), (1.0, 3.0));
    assert_eq!(list(&first, &["rows"]).len(), 2);
    assert_eq!(number(&first, &["rows", "0", "value"]).to_string(), "25.02");
    assert_eq!(at(&first, &["rows", "0", "outcome"]), &s("NOT_DECIDABLE"));
    let next = step(&[("current", s("P1")), ("move", s("next"))]);
    assert!(text_at(&next, &["piece"]).unwrap().ends_with(":P2%2Fa"));
    assert_eq!(at(&step(&[("move", s("piece:P3"))]), &["position"]), &Num(3.0));
    let diff = lab.ok("stats.compare_parts@1", &[("dataset", s(&set)), ("a", s("P1")), ("b", s("P3"))]);
    close(number(&diff, &["rows", "0", "value"]), 25.02 - 24.99);
    assert_eq!(at(&diff, &["rows", "1", "status"]), &s("MISSING_IN_B"));
    let golden = [("dataset", s(&set)), ("piece", s("P3")), ("reference", s("P1"))];
    close(number(&lab.ok("stats.compare_reference@1", &golden), &["rows", "0", "value"]), 24.99 - 25.02);
    // The same label in a second file is the same part, measured again.
    lab.import("again.csv", &table(["P1;Bore;25.010;mm;;;".to_owned()]));
    let again = lab.ok("stats.compare_parts@1", &[("dataset", s(&set)), ("a", s("P1")), ("b", s("P3"))]);
    assert_eq!(at(&again, &["rows", "0", "status"]), &s("MULTIPLE_RESULTS"));
}

/// Two pieces in one run, each in its own stage: the bad one never vanishes behind the good one.
#[test]
fn two_pieces_of_one_run_are_both_there() {
    let lab = Lab::new("stats-two-pieces");
    fs::write(
        lab.0.join("in/map.json"),
        MAP.replace(r#""header":"part","required":true"#, r#""header":"part","required":false"#),
    )
    .unwrap();
    let make = |command: &str, args: &[(&str, CValue)], name: &str| text_at(&lab.ok(command, args), &[name]).unwrap();
    let part = make("project.create_part@1", &[("label", s("Bracket"))], "part");
    let rev = make("project.create_revision@1", &[("part", s(&part)), ("label", s("A"))], "revision");
    let plan = make("project.create_plan@1", &[("revision", s(&rev))], "plan");
    let run = make("project.create_run@1", &[("plan", s(&plan)), ("revision", s(&rev))], "run");
    let stages = ["Piece 1", "Piece 2"]
        .map(|label| make("project.add_stage@1", &[("run", s(&run)), ("label", s(label))], "stage"));
    // Without a part, with the same one in both files, and with exactly the same file.
    let same = ";Same;5;mm;1;10;CONFORMS";
    let files = [
        [";Bore;12;mm;1;10;NONCONFORMS", "1;Slot;12;mm;1;10;NONCONFORMS"],
        [";Bore;5;mm;1;10;CONFORMS", "1;Slot;5;mm;1;10;CONFORMS"],
    ];
    for (i, (stage, rows)) in stages.iter().zip(files).enumerate() {
        for (name, rows) in [(format!("r{i}.csv"), &rows[..]), ("same.csv".to_owned(), &[same][..])] {
            fs::write(lab.0.join("in").join(&name), table(rows.iter().map(|r| (*r).to_owned()))).unwrap();
            let how = [
                ("source", s(&format!("root:src/{name}"))),
                ("map", s("root:src/map.json")),
                ("source_software", s("G")),
                ("create_missing", CValue::Bool(true)),
                ("stage", s(stage)),
            ];
            lab.ok("import.results_csv@1", &how);
        }
    }
    let set = lab.everything();
    let data = lab.ok("stats.compute_dataset@1", &[("dataset", s(&set))]);
    let of = |name: &str| {
        let is = |c: &&CValue| text_at(c, &["char"]).unwrap().ends_with(&format!("/{name}"));
        let column = list(&data, &["chars"]).iter().find(is).unwrap();
        let entries = list(column, &["entries"]);
        let outcomes: Vec<String> = entries.iter().map(|e| text_at(e, &["outcome"]).unwrap()).collect();
        let mut pieces: Vec<String> = entries.iter().map(|e| text_at(e, &["piece"]).unwrap()).collect();
        pieces.sort();
        pieces.dedup();
        (outcomes, pieces.len())
    };
    let both = vec!["NONCONFORMS".to_owned(), "CONFORMS".to_owned()];
    assert_eq!(of("Bore"), (both.clone(), 2));
    // One label in one run is one part that was measured twice (D-104), and both values stay.
    assert_eq!(of("Slot"), (both, 1));
    assert_eq!(of("Same"), (vec!["CONFORMS".to_owned(); 2], 2));
}

/// The same characteristic of two plans is two characteristics.
#[test]
fn one_name_in_two_plans_is_never_one_population() {
    let lab = Lab::new("stats-plans");
    lab.import("a.csv", &table((1..=30).map(|i| format!("A{i};Bore;{}.0;mm;;;", 10 + i % 3))));
    let make = |command: &str, args: &[(&str, CValue)], name: &str| text_at(&lab.ok(command, args), &[name]).unwrap();
    let mut stages = Vec::new();
    for label in ["X", "Y"] {
        let part = make("project.create_part@1", &[("label", s(label))], "part");
        let rev = make("project.create_revision@1", &[("part", s(&part)), ("label", s("A"))], "revision");
        let plan = make("project.create_plan@1", &[("revision", s(&rev))], "plan");
        let run = make("project.create_run@1", &[("plan", s(&plan)), ("revision", s(&rev))], "run");
        stages.push(make("project.add_stage@1", &[("run", s(&run)), ("label", s(label))], "stage"));
    }
    lab.ok("project.set_active_stage@1", &[("stage", s(&stages[1]))]);
    lab.import("b.csv", &table((1..=30).map(|i| format!("B{i};Bore;{}.0;mm;;;", 50 + i % 3))));
    let set = lab.everything();
    let summary = lab.ok("stats.compute_summary@1", &[("dataset", s(&set))]);
    let means: Vec<_> = list(&summary, &["summaries"]).iter().map(|r| number(r, &["mean"])).collect();
    assert_eq!((means.len(), means.contains(&11.0), means.contains(&51.0)), (2, true, true));
    let ask = |char: &str| [("dataset", s(&set)), ("char", s(char)), ("kind", s("trend"))];
    let why = lab.refused("stats.build_chart@1", &ask("Bore"));
    assert!(why.contains("choose from"), "{why}");
    let whole = text_at(at(&summary, &["summaries", "0"]), &["char"]).unwrap();
    assert_eq!(list(&lab.ok("stats.build_chart@1", &ask(&whole)), &["points"]).len(), 30);
    // By the label of a stage, and stored by its ID.
    let one = lab.save(&[("runs", s("all")), ("stages", Arr(vec![s("Y")]))]);
    let summary = lab.ok("stats.compute_summary@1", &[("dataset", s(&one))]);
    let counts: Vec<_> = list(&summary, &["summaries"]).iter().map(|r| number(r, &["n"])).collect();
    assert_eq!(counts.iter().sum::<f64>(), 30.0);
}

/// A dashboard holds no numbers: it shows those of the results as they are now.
#[test]
fn a_dashboard_is_saved_listed_and_opened() {
    let lab = Lab::new("stats-dash");
    lab.import("r.csv", &worked());
    let set = lab.everything();
    let tile = |kind: &str, params: &[(&str, CValue)]| {
        obj(&[("title", s(kind)), ("kind", s(kind)), ("chars", Arr(vec![s("Bore")])), ("params", obj(params))])
    };
    let capability = [("subgroup", s("fixed:5")), ("estimator", s("rbar_d2@1")), ("min_n", Num(25.0))];
    let control = [("chart", s("xbar-r")), ("subgroup", s("fixed:5")), ("rules", s("beyond_limits@1"))];
    let tiles = vec![
        tile("SUMMARY_TABLE", &[]),
        tile("OUTCOME_COUNTS", &[]),
        tile("CAPABILITY_TABLE", &capability),
        tile("CONTROL_CHART", &control),
        tile("TREND", &[("order", s("part-sequence"))]),
    ];
    let board = |dataset: &str| obj(&[("name", s("Line 1")), ("dataset", s(dataset)), ("tiles", Arr(tiles.clone()))]);
    lab.refused("stats.save_dashboard@1", &[("dashboard", board("nothing"))]);
    let id = text_at(&lab.ok("stats.save_dashboard@1", &[("dashboard", board(&set))]), &["id"]).unwrap();
    let boards = lab.ok("stats.list_dashboard@1", &[]);
    assert_eq!(text_at(at(&boards, &["dashboards", "0"]), &["id"]).unwrap(), id);
    let open = lab.ok("stats.open_dashboard@1", &[("dashboard", s(&id))]);
    let cells = |tile: &str| at(&open, &["tiles", tile, "body", "table", "0", "cells"]);
    assert_eq!(at(cells("0"), &["mean", "display"]), &s("100.000"));
    assert_eq!(at(cells("1"), &["NOT_DECIDABLE", "display"]), &s("125"));
    assert_eq!(at(cells("1"), &["CONFORMS", "display"]), &s("0"));
    let basis = at(&open, &["tiles", "2", "body", "table", "0", "basis"]);
    assert_eq!((at(basis, &["stability"]), at(basis, &["uncertainty"])), (&s("NO_SIGNAL"), &s("NOT_EVALUATED")));
    assert_eq!(list(&open, &["tiles", "3", "body", "charts"]).len(), 2);
    lab.import("later.csv", &table(["P126;Bore;100;mm;90;111;".to_owned()]));
    let open = lab.ok("stats.open_dashboard@1", &[("dashboard", s(&id))]);
    assert_eq!(at(&open, &["tiles", "0", "body", "table", "0", "cells", "n", "display"]), &s("126"));
}

/// Undo takes a definition back, and names from a file stay data.
#[test]
fn undo_and_hostile_names() {
    let lab = Lab::new("stats-undo");
    let long = "x".repeat(4000);
    let rows = [
        "P1;../../etc/passwd;1;mm;;;".to_owned(),
        "a/b:c#d@e;\u{202e}Bore;2;mm;;;".to_owned(),
        format!("P1;{long};3;furlong;;;"),
        "P1;Huge;1e999;mm;;;".to_owned(),
    ];
    lab.import("r.csv", &table(rows));
    let set = lab.everything();
    let data = lab.ok("stats.compute_dataset@1", &[("dataset", s(&set))]);
    let chars = list(&data, &["chars"]);
    let mut shown = 0;
    for c in chars {
        let name = text_at(c, &["char"]).unwrap();
        assert!(name.len() < 256 && !name.contains('\u{202e}'), "{name}");
        shown += list(c, &["entries"]).len() + list(c, &["excluded"]).len();
    }
    assert_eq!((chars.len(), shown), (4, 4));
    let summary = lab.ok("stats.compute_summary@1", &[("dataset", s(&set))]);
    let huge = list(&summary, &["summaries"]).iter().find(|r| text_at(r, &["char"]).unwrap().ends_with("/Huge"));
    assert_eq!(at(huge.unwrap(), &["excluded", "0", "reason"]), &s("NO_VALUE"));
    let undone = lab.call("journal.undo@1", &[]);
    if undone.outcome == Outcome::Committed {
        let left = lab.ok("stats.list_dataset@1", &[]);
        assert!(list(&left, &["datasets"]).is_empty());
    } else {
        panic!("{undone:?}");
    }
}

/// The way a user goes: the program itself, one process for each step.
#[cfg(target_os = "linux")]
#[path = "common/program.rs"]
mod program;

#[cfg(target_os = "linux")]
#[test]
fn the_program_goes_from_a_file_to_a_capability_index() {
    let pc = program::Computer::new("stats-program");
    pc.create_project();
    pc.write("r.csv", &worked());
    pc.write("map.json", MAP);
    pc.fid(&[
        "import",
        "results-csv",
        "--source",
        "root:src/r.csv",
        "--map",
        "root:src/map.json",
        "--source-software",
        "Gauge",
        "--create-missing",
        "true",
    ]);
    let def = r#"{"name":"bore trend","source":{"runs":"all"},"order":"part-sequence"}"#;
    let set = text_at(&pc.fid(&["stats", "save-dataset", "--def", def]), &["id"]).unwrap();
    let listed = pc.fid(&["stats", "list-dataset"]);
    assert_eq!(text_at(at(&listed, &["datasets", "0"]), &["id"]).unwrap(), set);
    let index = pc.fid(&[
        "stats",
        "compute-capability",
        "--dataset",
        &set,
        "--subgroup",
        "fixed:5",
        "--estimator",
        "rbar_d2@1",
    ]);
    close(number(&index, &["indices", "0", "ppk"]), 1.273151614176308);
    close(number(&index, &["indices", "0", "cpk"]), 1.9383333333333332);
    let chart = ["--dataset", &set, "--char", "Bore", "--chart", "xbar-r", "--subgroup", "fixed:5"];
    let limits = pc.fid(&[&["stats", "compute-limits"][..], &chart].concat());
    close(number(&limits, &["values", "location", "ucl"]), 102.308);
    pc.fid(&[&["stats", "freeze-limits"][..], &chart].concat());
    let shown = pc.fid(&[&["stats", "build-control-chart"][..], &chart].concat());
    assert_eq!(list(&shown, &["location", "points"]).len(), 25);
    let (code, refused) = pc.try_fid(&["stats", "compute-summary", "--dataset", "nothing"]);
    assert_eq!((code, refused.error.is_some()), (4, true));
}

/// Options and a whole definition store the same data set. What the program took by itself stands in the
/// answer, and it takes the order of time only where the file knows it.
#[test]
fn a_data_set_is_saved_with_plain_options() {
    let lab = Lab::new("stats-options");
    let why = lab.refused("stats.save_dataset@1", &[("name", s("early"))]);
    assert!(why.contains("stats.order_unknown") && why.contains("no results yet"), "{why}");
    let row = |part: &str, char: &str, time: &str| format!("{part};{char};25.0;mm;24;26;;{time}");
    let file = |name: &str, rows: &[String]| {
        lab.import(name, &format!("part;char;value;unit;lower;upper;status;time\n{}\n", rows.join("\n")));
    };
    let hour = |h: i32| format!("2026-03-01T{h:02}:00:00Z");
    let save = |params: &[(&str, CValue)]| lab.ok("stats.save_dataset@1", params);
    let words = |all: &[&str]| CValue::Arr(all.iter().map(|w| s(w)).collect());
    file("timed.csv", &[row("P1", "Timed", &hour(9)), row("P2", "Timed", &hour(8))]);

    let name = ("name", s("all"));
    let plain = save(std::slice::from_ref(&name));
    let taken: Vec<_> = list(&plain, &["defaults"])
        .iter()
        .map(|d| (text_at(d, &["option"]).unwrap(), at(d, &["value"]).clone(), text_at(d, &["reason"]).unwrap()))
        .collect();
    let all = |option: &str, reason: &str| (option.to_owned(), s("all"), reason.to_owned());
    assert_eq!(
        taken,
        [
            all("runs", "every run of the project"),
            all("chars", "every characteristic that has results"),
            ("order".into(), s("run-time"), "in the order of the times that the source states".into()),
            ("rows_are".into(), CValue::Null, "no file leaves open whether its values are of several pieces".into()),
        ]
    );
    let set = text_at(&plain, &["id"]).unwrap();
    let data = lab.ok("stats.compute_dataset@1", &[("dataset", s(&set))]);
    assert!(text_at(at(&data, &["chars", "0", "entries", "0"]), &["piece"]).unwrap().ends_with(":P2"), "{data:?}");

    // The same data set as a definition, under the same ID, and with every option said.
    let def =
        obj(&[("id", s(&set)), ("name", s("all")), ("source", obj(&[("runs", s("all"))])), ("order", s("run-time"))]);
    let whole = save(&[("def", def.clone())]);
    assert_eq!(at(&whole, &["def_digest"]), at(&plain, &["def_digest"]));
    let said = [
        name.clone(),
        ("id", s(&set)),
        ("runs", words(&["all"])),
        ("chars", words(&["all"])),
        ("order", s("run-time")),
    ];
    let said = save(&said);
    assert_eq!(at(&said, &["def_digest"]), at(&plain, &["def_digest"]));
    assert_eq!(list(&said, &["defaults"]).len(), 1, "{said:?}");

    let refused = |params: &[(&str, CValue)], says: &[&str]| {
        let why = lab.refused("stats.save_dataset@1", params);
        assert!(says.iter().all(|part| why.contains(part)), "{why}");
    };
    refused(&[name.clone(), ("def", def)], &["not both", "`name`"]);
    refused(&[("order", s("stage"))], &["needs a name"]);
    refused(&[name.clone(), ("query", s(&set)), ("runs", words(&["all"]))], &["saved query"]);
    refused(&[name.clone(), ("chars", words(&["Nothing"]))], &["Nothing"]);

    // Files that do not know the order of their values, one characteristic for each.
    file("tie.csv", &[row("P1", "Tie", &hour(9)), row("P2", "Tie", &hour(9))]);
    file("open.csv", &[row("P1", "Open", &hour(9)), row("P2", "Open", "")]);
    file("zones.csv", &[row("P1", "Zones", &hour(9)), row("P2", "Zones", "2026-03-01T09:30:00")]);
    let char = |id: &str| ("chars", words(&[id]));
    refused(&[name.clone(), char("Tie")], &["stats.order_unknown", "the same time", "part-sequence"]);
    refused(&[name.clone(), char("Open")], &["stats.order_unknown", "not every value"]);
    refused(&[name.clone(), char("Zones")], &["stats.order_unknown", "time zone"]);
    refused(std::slice::from_ref(&name), &["stats.order_unknown"]);
    save(&[name.clone(), char("Timed")]);
    // A value that is left out for its unit counts too: once it is corrected, it has a place.
    file("fault.csv", &[row("P1", "Fault", &hour(9)), row("P2", "Fault", "").replace(";mm;", ";-;")]);
    refused(&[name.clone(), char("Fault")], &["stats.order_unknown", "not every value"]);
    file("named.csv", &[row("P1", "all", &hour(9))]);
    refused(&[name.clone(), char("all")], &["has the name `all`"]);
    // Two parts of one time that come later are named where the order is.
    let timed = [("chars", words(&["Timed"])), ("name", s("later"))];
    let later = text_at(&save(&timed), &["id"]).unwrap();
    file("later.csv", &[row("P3", "Timed", &hour(9))]);
    let note =
        "in the order of the times that the source states; parts with the same time are in the order of the rows";
    let capability = lab.ok("stats.compute_capability@1", &[("dataset", s(&later))]);
    assert_eq!(at(&capability, &["indices", "0", "source", "order"]), &s(note));
    save(&[name.clone(), char("Tie"), ("order", s("part-sequence"))]);

    let dfq = "K0100 1\nK1001 P\nK1900 source_software=V\nK2001/1 Series\nK2142/1 mm\nK0001/1 1\nK0001/1 2\n";
    fs::write(lab.0.join("in/s.dfq"), dfq).unwrap();
    lab.ok("import.results_aqdef@1", &[("source", s("root:src/s.dfq")), ("create_missing", CValue::Bool(true))]);
    let series = [name, char("Series"), ("order", s("part-sequence"))];
    refused(&series, &["stats.rows_unclear", "`rows_are`", "`pieces`", "`repeats`"]);
    let saved = save(&[&series[..], &[("rows_are", s("pieces"))]].concat());
    assert_eq!(list(&saved, &["defaults"]).len(), 1, "{saved:?}");
}
