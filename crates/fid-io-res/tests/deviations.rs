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
    let reading = shown.shown.unwrap().reading.to_string() + ",lower_deviation=4,upper_deviation=5,limits=mm";
    let reading = Reading::parse(&reading).unwrap();
    let batch = csv::read(table.as_bytes(), csv::How::Reading(&reading), None, false, &input()).unwrap();
    assert_eq!(one(&batch), "300.001 in 299.99 to 300.01 INSIDE");
    // `lower` and `lower_deviation` contradict each other, and nothing can be added to no nominal.
    let text = reading.to_string();
    assert!(Reading::parse(&(text.clone() + ",lower=1")).is_err());
    assert!(Reading::parse(&text.replace("nominal=2,", "")).is_err());
}
