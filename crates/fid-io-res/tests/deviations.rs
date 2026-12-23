//! Tables that state tolerances, or values, as deviations from the nominal (REQ-IO.RES.CSV.IN-055 to 058).
#![allow(clippy::unwrap_used)]

use fid_io_res::csv::{map::load_user_map_bytes, map::ColumnMap, r#in as csv, reading::Reading};
use fid_io_res::exchange::{Batch, Error, Input};
use fid_project::Uuid;
use std::collections::{BTreeMap, BTreeSet};

fn map(fields: &[&str]) -> ColumnMap {
    try_map(fields).unwrap()
}

fn try_map(fields: &[&str]) -> Result<ColumnMap, String> {
    let column = |(i, f): (usize, &&str)| format!(r#"{{"field":"{f}","index":{i},"required":false}}"#);
    let columns: Vec<String> = fields.iter().enumerate().map(column).collect();
    let text = format!(
        r#"{{"schema":"colmap@1","id":"m","version":"1.0.0","layout":"long","dialect":{{"delimiter":"semicolon","decimal_mark":".","header":true,"quote":"rfc4180","encoding":"utf-8"}},"columns":[{}]}}"#,
        columns.join(",")
    );
    load_user_map_bytes(text.as_bytes()).map_err(|e| format!("{e:?}"))
}

fn input<'a>() -> Input<'a> {
    Input {
        project: Uuid::parse("018ee362-73fa-7000-8000-000000000001").unwrap(),
        imported_at: "2026-12-01T00:00:00Z",
        software: Some("S"),
        version: None,
        by_id: BTreeSet::new(),
        by_name: BTreeMap::new(),
        create_missing: true,
        file: None,
        unit: None,
        limit_unit: None,
        earlier_limits: &[],
    }
}

const TOLERANCES: [&str; 6] =
    ["characteristic_name", "nominal", "actual", "lower_deviation", "upper_deviation", "unit"];

fn read(fields: &[&str], rows: &str) -> Result<Batch, Error> {
    let head = fields.join(";");
    csv::import(format!("{head}\n{rows}\n").as_bytes(), Some(&map(fields)), None, false, &input())
}

/// Value, limits and side of the only result.
fn one(batch: &Batch) -> String {
    let json = String::from_utf8(batch.transcription.results()[0].to_canonical_json().unwrap()).unwrap();
    let of = |key: &str| {
        let at = json.find(&format!("\"{key}\":")).unwrap() + key.len() + 3;
        json[at..].split([',', '}']).next().unwrap().replace('"', "")
    };
    let value = json.split("\"value\":{\"text\":\"").nth(1).unwrap().split('"').next().unwrap();
    format!("{value} in {} to {} {}", of("lower_limit"), of("upper_limit"), of("side"))
}

#[test]
fn limits_are_the_nominal_with_each_deviation_added() {
    for (row, want) in [
        ("Bore;300;300.001;-0.01;0.01;mm", "300.001 in 299.99 to 300.01 INSIDE"),
        // The bad part of the finding, with one limit only.
        ("Bore;300;299.5;-0.01;;mm", "299.5 in 299.99 to null BELOW_LOWER"),
        ("Bore;300.0;300.02;;+0.015;mm", "300.02 in null to 300.015 ABOVE_UPPER"),
        // A fit, and 0.
        ("Shaft;20;20.01;0.002;0.021;mm", "20.01 in 20.002 to 20.021 INSIDE"),
        ("Shaft;20;20;-0.021;0;mm", "20 in 19.979 to 20 INSIDE"),
        ("Position;0;0.03;0;0.05;mm", "0.03 in 0 to 0.05 INSIDE"),
        ("Left;-10;-10.2;-0.1;0.1;mm", "-10.2 in -10.1 to -9.9 BELOW_LOWER"),
        // No rounding, whatever the digits are.
        ("Fine;0.1;0.3;-0.05;0.2;mm", "0.3 in 0.05 to 0.3 INSIDE"),
    ] {
        assert_eq!(one(&read(&TOLERANCES, row).unwrap()), want, "{row}");
    }
}

/// What the file states stays beside what follows from it.
#[test]
fn the_deviations_of_the_file_are_kept_and_named() {
    let batch = read(&TOLERANCES, "Bore;300;300.001;-0.010;0.01;mm").unwrap();
    let json = String::from_utf8(batch.transcription.results()[0].to_canonical_json().unwrap()).unwrap();
    assert!(json.contains(r#""lower_deviation":"-0.010""#) && json.contains(r#""upper_deviation":"0.01""#), "{json}");
    let said = |batch: &Batch, code: &str| batch.warnings.iter().find(|w| w.0 == code).map(|w| w.1.clone());
    let text = said(&batch, "limits_calculated").unwrap();
    assert!(text.contains("nominal") && text.contains("Bore") && text.contains("299.990 to 300.01"), "{text}");
    // An amount without its sign reads like a fit, so it is pointed out.
    let unsigned = read(&TOLERANCES, "Bore;300;300.001;0.01;0.02;mm").unwrap();
    let text = said(&unsigned, "lower_deviation_above_zero").unwrap();
    assert!(text.contains("line 2") && text.contains("minus"), "{text}");
    assert_eq!(said(&batch, "lower_deviation_above_zero"), None);
}

#[test]
fn a_value_can_be_a_deviation_too() {
    let fields = ["characteristic_name", "nominal", "deviation", "lower_limit", "upper_limit", "unit"];
    let batch = read(&fields, "Bore;300;0.5;299.99;300.01;mm").unwrap();
    assert_eq!(one(&batch), "300.5 in 299.99 to 300.01 ABOVE_UPPER");
    let fields = ["characteristic_name", "nominal", "deviation", "lower_deviation", "upper_deviation", "unit"];
    let batch = read(&fields, "Bore;300;-0.004;-0.01;0.01;mm").unwrap();
    assert_eq!(one(&batch), "299.996 in 299.99 to 300.01 INSIDE");
    // Beside a measured value the deviation is only a remark.
    let fields = ["characteristic_name", "nominal", "actual", "deviation", "lower_limit", "upper_limit", "unit"];
    let batch = read(&fields, "Bore;300;300.001;7;299.99;300.01;mm").unwrap();
    assert_eq!(one(&batch), "300.001 in 299.99 to 300.01 INSIDE");
}

#[test]
fn without_a_nominal_nothing_is_added_to_nothing() {
    let e = read(&TOLERANCES, "Bore;;300.001;-0.01;0.01;mm").err().unwrap();
    assert_eq!((e.code, e.at.as_str()), ("nominal_missing", "2"));
    // Without a deviation none is needed.
    assert!(read(&TOLERANCES, "Bore;;300.001;;;mm").is_ok());
    let no_nominal = ["characteristic_name", "actual", "lower_deviation", "unit"];
    assert!(try_map(&no_nominal).unwrap_err().contains("nominal"));
    let twice = ["characteristic_name", "nominal", "actual", "lower_limit", "lower_deviation", "unit"];
    assert!(try_map(&twice).unwrap_err().contains("lower"));
    // The amounts of both without a sign: 300.01 to 300.01, or 300.02 to 300.01.
    for row in ["Bore;300;300.001;0.01;0.01;mm", "Bore;300;300.001;0.02;0.01;mm"] {
        let e = read(&TOLERANCES, row).err().unwrap();
        assert_eq!(e.code, "deviations_unsigned", "{row}: {e:?}");
    }
    // Numbers that no machine writes.
    let e = read(&TOLERANCES, &format!("Bore;1{};5;-0.{}1;1;mm", "0".repeat(30), "0".repeat(30))).err().unwrap();
    assert_eq!(e.code, "malformed", "{e:?}");
}

/// The unit of a deviation is asked for like that of a limit.
#[test]
fn a_deviation_has_the_unit_of_its_value() {
    let heads = "Name;Nominal;Actual;Lower [um];Upper [um];Unit\nBore;300;300.001;-10;10;mm\n";
    let e = csv::import(heads.as_bytes(), Some(&map(&TOLERANCES)), None, false, &input()).err().unwrap();
    assert!(["unit_not_of_heading", "limit_unit_unknown"].contains(&e.code), "{e:?}");
}

/// Without a map the program shows the way, and the reading that says it reads the table.
#[test]
fn a_reading_can_name_deviations() {
    let table = "Characteristic;Nominal [mm];Actual [mm];-Tol [mm];+Tol [mm]\nBore;300;300.001;-0.01;0.01\n";
    let shown = csv::import(table.as_bytes(), None, None, false, &input()).unwrap();
    let said = shown.warnings.iter().find(|w| w.0 == "tolerances_not_read").unwrap().1.clone();
    assert!(said.contains("lower_deviation=4,upper_deviation=5"), "{said}");
    assert_eq!(one(&shown), "300.001 in null to null UNDECIDABLE");
    let reading = shown.shown.unwrap().reading.to_string() + ",lower_deviation=4,upper_deviation=5";
    let reading = Reading::parse(&reading).unwrap();
    let batch = csv::read(table.as_bytes(), csv::How::Reading(&reading), None, false, &input()).unwrap();
    assert_eq!(one(&batch), "300.001 in 299.99 to 300.01 INSIDE");
    // `lower` and `lower_deviation` contradict each other, and nothing can be added to no nominal.
    let text = reading.to_string();
    assert!(Reading::parse(&(text.clone() + ",lower=1")).is_err());
    assert!(Reading::parse(&text.replace("nominal=2,", "")).is_err());
}

/// REQ-IO.RES.TRANS.MODEL: a value and its limits that are not of one kind give no side, and no pass.
#[test]
fn a_size_is_not_compared_with_deviations() {
    let limits = ["characteristic_name", "nominal", "actual", "lower_limit", "upper_limit", "unit", "status"];
    for (row, side, outcome) in [
        // A bad part that was accepted, a good one that was rejected, and a deviation that was accepted.
        ("Bore;300;299.5;-0.01;;mm;OK", "299.5 in -0.01 to null UNDECIDABLE", "NOT_DECIDABLE"),
        ("Bore;300;300.001;-0.01;0.01;mm;OK", "300.001 in -0.01 to 0.01 UNDECIDABLE", "NOT_DECIDABLE"),
        ("Bore;300;0.5;;300.01;mm;OK", "0.5 in null to 300.01 UNDECIDABLE", "NOT_DECIDABLE"),
        ("Force;;0.5;;300.01;mm;OK", "0.5 in null to 300.01 UNDECIDABLE", "NOT_DECIDABLE"),
        ("Position X;;0.5;;300.01;mm;OK", "0.5 in null to 300.01 UNDECIDABLE", "NOT_DECIDABLE"),
        ("Position 5;;0.5;;300.01;mm;OK", "0.5 in null to 300.01 UNDECIDABLE", "NOT_DECIDABLE"),
        ("Position 5;20;-0.5;;20;mm;OK", "-0.5 in null to 20 UNDECIDABLE", "NOT_DECIDABLE"),
        ("Neigung 1;;0.3;;45.5;deg;OK", "0.3 in null to 45.5 UNDECIDABLE", "NOT_DECIDABLE"),
        ("Angularity;;0.3;;5;deg;OK", "0.3 in null to 5 UNDECIDABLE", "NOT_DECIDABLE"),
        ("Bore;;300.001;-0.01;0.01;mm;OK", "300.001 in -0.01 to 0.01 UNDECIDABLE", "NOT_DECIDABLE"),
        // What the file rejects stays rejected.
        ("Bore;300;300.001;-0.01;0.01;mm;NOK", "300.001 in -0.01 to 0.01 UNDECIDABLE", "NONCONFORMS"),
        // Nothing shows whether a wall has to be 0.2, or 0.2 more than 0.5.
        ("Wall;0.5;0.5;0.2;;mm;OK", "0.5 in 0.2 to null UNDECIDABLE", "NOT_DECIDABLE"),
    ] {
        let batch = read(&limits, row).unwrap();
        assert_eq!(one(&batch), side, "{row}");
        let result = &batch.transcription.results()[0];
        assert_eq!(result.outcome().as_str(), outcome, "{row}");
        if outcome == "NOT_DECIDABLE" {
            assert_eq!(result.reason().unwrap().as_str(), "limits_not_comparable", "{row}");
        }
        let said = batch.warnings.iter().find(|(code, _)| *code == "limits_not_comparable").unwrap();
        assert!(said.1.contains("lower_deviation and upper_deviation"), "{}", said.1);
    }
    for (row, side) in [
        ("Bore;300;300.02;299.99;300.01;mm;OK", "300.02 in 299.99 to 300.01 ABOVE_UPPER"),
        ("Shaft;5;5.1;4.5;5.5;mm;OK", "5.1 in 4.5 to 5.5 INSIDE"),
        ("Form;300;0.03;;0.05;mm;OK", "0.03 in null to 0.05 INSIDE"),
        // The most common row of all, which only its name tells.
        ("Flatness A;;0.01;;0.02;mm;OK", "0.01 in null to 0.02 INSIDE"),
        ("Flatness;0.1;0.005;;0.1;mm;OK", "0.005 in null to 0.1 INSIDE"),
        ("Rundlauf;;0.03;0;0.02;mm;NOK", "0.03 in 0 to 0.02 ABOVE_UPPER"),
        ("Delta;300;0.004;-0.01;0.01;mm;OK", "0.004 in -0.01 to 0.01 INSIDE"),
    ] {
        let batch = read(&limits, row).unwrap();
        assert_eq!(one(&batch), side, "{row}");
        assert!(!batch.warnings.iter().any(|(code, _)| *code == "limits_not_comparable"), "{row}");
    }
    // The limits that are calculated are sizes, however small they are.
    let wall = read(&TOLERANCES, "Wall;0.5;0.5;-0.3;;mm").unwrap();
    assert_eq!(one(&wall), "0.5 in 0.2 to null INSIDE");
}

/// What the answer offers is what the reader takes, with the unit in the headings or in a column.
#[test]
fn the_offered_reading_is_taken_word_by_word() {
    for (low, high) in [("-Tol", "+Tol"), ("Tol -", "Tol +"), ("Lower tolerance", "Upper tolerance"), ("LTOL", "UTOL")]
    {
        let headed =
            format!("Characteristic;Nominal [mm];Actual [mm];{low} [mm];{high} [mm]\nBore;300;300.001;-0.01;0.01\n");
        let column = format!("Characteristic;Nominal;Actual;{low};{high};Unit\nBore;300;300.001;-0.01;0.01;mm\n");
        for table in [headed, column] {
            let shown = csv::import(table.as_bytes(), None, None, false, &input()).unwrap();
            let said = &shown.warnings.iter().find(|w| w.0 == "tolerances_not_read").unwrap().1;
            let (_, rest) = said.split_once("the reading below and `").unwrap();
            let more = rest.split('`').next().unwrap();
            let reading = Reading::parse(&(shown.shown.unwrap().reading.to_string() + more)).unwrap();
            let batch = csv::read(table.as_bytes(), csv::How::Reading(&reading), None, false, &input());
            assert_eq!(one(&batch.unwrap_or_else(|e| panic!("{table}: {e:?}"))), "300.001 in 299.99 to 300.01 INSIDE");
        }
    }
}

/// A limit that is taken for a deviation would give a limit of 600, and a hostile exponent a text without end.
#[test]
fn what_is_no_deviation_is_refused() {
    let why = |row: &str| read(&TOLERANCES, row).unwrap_err().code;
    assert_eq!(why("Bore;300;305;;300.01;mm"), "deviations_are_sizes");
    assert_eq!(why("Bore;300;305;299.99;300.01;mm"), "deviations_are_sizes");
    assert_eq!(why("Bore;10;15;;12;mm"), "deviations_are_sizes");
    assert_eq!(why("Bore;1;1.5;;1.1;mm"), "deviations_are_sizes");
    for row in ["Bore;1e-70000;1;-1e-70000;1e-70000;mm", "Bore;0e-70000;1;-0.1;0.1;mm", "Bore;1;1;-1e-70000;0.1;mm"] {
        assert_eq!(why(row), "malformed", "{row}");
    }
    let fields = ["characteristic_name", "nominal", "deviation", "lower_deviation", "upper_deviation", "unit"];
    assert_eq!(read(&fields, "Bore;300;300.001;-0.01;0.01;mm").unwrap_err().code, "deviations_are_sizes");
    let lower = ["characteristic_name", "nominal", "deviation", "lower_limit", "unit"];
    assert_eq!(read(&lower, "Bore;10;8.5;9;mm").unwrap_err().code, "deviations_are_sizes");
    // Position 0.1 off a coordinate of 0.1, and a value far from its nominal that was calculated from its deviation.
    assert_eq!(one(&read(&TOLERANCES, "X;0.1;0.15;-0.1;0.1;mm").unwrap()), "0.15 in 0.0 to 0.2 INSIDE");
    assert_eq!(one(&read(&fields, "Wall;1;-0.95;-0.1;0.1;mm").unwrap()), "0.05 in 0.9 to 1.1 BELOW_LOWER");
}

/// The schema has a member for everything that the program writes.
#[test]
fn the_schema_knows_the_deviations() {
    let schema = include_str!("../../../schemas/io/transcribed-result-1.schema.json");
    let fields = ["characteristic_name", "nominal", "deviation", "lower_deviation", "upper_deviation", "unit"];
    let batch = read(&fields, "Wall;1;-0.05;-0.1;0.1;mm").unwrap();
    let json = String::from_utf8(batch.transcription.results()[0].to_canonical_json().unwrap()).unwrap();
    for member in ["lower_deviation", "upper_deviation", "value_deviation"] {
        assert!(json.contains(&format!("\"{member}\":")) && schema.contains(&format!("\"{member}\":")), "{member}");
    }
    assert!(schema.contains("\"limits_not_comparable\""));
}

/// What a person says of the limits goes before what the numbers look like: for the table, and for each row.
#[test]
fn a_person_can_say_what_the_limits_are() {
    let fields = ["characteristic_name", "nominal", "actual", "lower_limit", "upper_limit", "limits_are", "unit"];
    let all = |word: &str, rows: &str| {
        let column = |(i, f): (usize, &&str)| format!(r#"{{"field":"{f}","index":{i},"required":false}}"#);
        let columns: Vec<String> = fields.iter().enumerate().map(column).collect();
        let text = format!(
            r#"{{"schema":"colmap@1","id":"m","version":"1.0.0","layout":"long","limits_are":"{word}","dialect":{{"delimiter":"semicolon","decimal_mark":".","header":true,"quote":"rfc4180","encoding":"utf-8"}},"columns":[{}]}}"#,
            columns.join(",")
        );
        let map = load_user_map_bytes(text.as_bytes()).map_err(|e| format!("{e:?}"))?;
        let table = format!("{}\n{rows}\n", fields.join(";"));
        csv::import(table.as_bytes(), Some(&map), None, false, &input()).map_err(|e| format!("{} {}", e.code, e.column))
    };
    let is = |word, row, want| assert_eq!(one(&all(word, row).unwrap()), want, "{word} {row}");
    is("sizes", "Wall;;0.5;0.2;;;mm", "0.5 in 0.2 to null INSIDE");
    // Beside a nominal the numbers can show that it is not so.
    is("sizes", "Bore;300;299.5;-0.01;;;mm", "299.5 in -0.01 to null UNDECIDABLE");
    is("sizes", "Force;;0.5;;300.01;;mm", "0.5 in null to 300.01 INSIDE");
    is("deviations", "Bore;300;300.001;-0.01;0.01;;mm", "300.001 in 299.99 to 300.01 INSIDE");
    is("deviations", "Bore;300;299.5;-0.01;;;mm", "299.5 in 299.99 to null BELOW_LOWER");
    // The row goes before the table.
    is("sizes", "Bore;300;300.001;-0.01;0.01;Deviations;mm", "300.001 in 299.99 to 300.01 INSIDE");
    is("deviations", "Bore;300;300.001;299.99;300.01;sizes;mm", "300.001 in 299.99 to 300.01 INSIDE");
    let why = |word: &str, row: &str| all(word, row).map(|_| ()).unwrap_err();
    assert!(why("both", "Bore;300;300;;;;mm").contains("bad_limits_are"));
    assert!(why("form", "Bore;300;300;;;;mm").contains("bad_limits_are"));
    assert!(why("sizes", "Bore;300;300;299;301;relative;mm").contains("limits_are_unknown"));
    assert!(why("deviations", "Bore;;300;-1;1;;mm").contains("nominal_missing"));
    // It is kept with the result, for the decision and the report.
    let kept = all("sizes", "Wall;;0.5;0.2;;;mm").unwrap();
    let json = String::from_utf8(kept.transcription.results()[0].to_canonical_json().unwrap()).unwrap();
    assert!(json.contains(r#""limits_are":"sizes""#), "{json}");
    assert!(!kept.warnings.iter().any(|(code, _)| code.starts_with("limits_not")), "{:?}", kept.warnings);
}

/// The same in a reading, and what a reading shows is what it takes.
#[test]
fn a_reading_can_say_what_the_limits_are() {
    let table = "Characteristic;Actual;Lower limit;Kind;Unit\nWall;0.5;0.2;sizes;mm\nRib;0.6;0.2;sizes;mm\n";
    let shown = csv::import(table.as_bytes(), None, None, false, &input()).unwrap();
    let said = shown.warnings.iter().find(|w| w.0 == "limits_not_comparable").unwrap();
    assert!(said.1.starts_with("2 results are") && said.1.contains("limits_are=sizes"), "{}", said.1);
    let plain = shown.shown.unwrap().reading.to_string();
    for more in ["sizes", "4"] {
        let text = format!("{plain},limits_are={more}");
        let reading = Reading::parse(&text).unwrap();
        assert_eq!(reading.to_string(), text);
        let batch = csv::read(table.as_bytes(), csv::How::Reading(&reading), None, false, &input()).unwrap();
        assert_eq!(one(&batch), "0.5 in 0.2 to null INSIDE");
    }
    for wrong in ["form", "deviations", "99999999", ""] {
        assert!(Reading::parse(&format!("{plain},limits_are={wrong}")).is_err(), "{wrong}");
    }
}

/// Two limits without a nominal are compared, and the answer says that nothing confirms them.
#[test]
fn what_nothing_confirms_is_said() {
    let fields = ["characteristic_name", "actual", "lower_limit", "upper_limit", "unit"];
    let batch = read(&fields, "Bore;5.1;4.5;5.5;mm\nBore 2;5.7;4.5;5.5;mm\nFlatness;0.1;0;0.2;mm").unwrap();
    assert_eq!(one(&batch), "5.1 in 4.5 to 5.5 INSIDE");
    let said = |code: &str| batch.warnings.iter().find(|w| w.0 == code).map(|w| w.1.clone()).unwrap_or_default();
    assert!(said("limits_not_confirmed").contains("2 results are") && said("limits_not_confirmed").contains("Bore 2"));
    assert!(said("read_as_form").contains("1 result is") && said("read_as_form").contains("Flatness"));
}
