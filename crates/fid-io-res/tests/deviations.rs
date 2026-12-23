//! A size is not compared with deviations from the nominal (REQ-IO.RES.TRANS.MODEL).
#![allow(clippy::unwrap_used)]

use fid_io_res::csv::{map::load_user_map_bytes, r#in as csv};
use fid_io_res::exchange::{Batch, Input};
use fid_project::Uuid;
use std::collections::{BTreeMap, BTreeSet};

const FIELDS: [&str; 7] = ["characteristic_name", "nominal", "actual", "lower_limit", "upper_limit", "unit", "status"];

fn input<'a>() -> Input<'a> {
    Input {
        project: Uuid::parse("018ee362-73fa-7000-8000-000000000001").unwrap(),
        imported_at: "2026-12-01T00:00:00Z",
        software: Some("S"),
        version: None,
        by_id: BTreeSet::new(),
        by_name: BTreeMap::new(),
        ambiguous: BTreeSet::new(),
        plan: None,
        create_missing: true,
    }
}

fn read(said: &str, rows: &str) -> Result<Batch, String> {
    let column = |(i, f): (usize, &&str)| format!(r#"{{"field":"{f}","index":{i},"required":false}}"#);
    let columns: Vec<String> = FIELDS.iter().enumerate().map(column).collect();
    let map = format!(
        r#"{{"schema":"colmap@1","id":"m","version":"1.0.0","layout":"long",{said}"dialect":{{"delimiter":"semicolon","decimal_mark":".","header":true,"quote":"rfc4180","encoding":"utf-8","line_ending":"lf"}},"columns":[{}]}}"#,
        columns.join(",")
    );
    let map = load_user_map_bytes(map.as_bytes()).map_err(|e| format!("{e:?}"))?;
    let table = format!("{}\n{rows}\n", FIELDS.join(";"));
    csv::import(table.as_bytes(), Some(&map), None, false, &input()).map_err(|e| format!("{e:?}"))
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

/// REQ-IO.RES.TRANS.MODEL: a value and its limits that are not of one kind give no side, and no pass.
#[test]
fn a_size_is_not_compared_with_deviations() {
    for (row, side, outcome) in [
        // A bad part that was accepted, a good one that was rejected, and a deviation that was accepted.
        ("Bore;300;299.5;-0.01;;mm;CONFORMS", "299.5 in -0.01 to null UNDECIDABLE", "NOT_DECIDABLE"),
        ("Bore;300;300.001;-0.01;0.01;mm;CONFORMS", "300.001 in -0.01 to 0.01 UNDECIDABLE", "NOT_DECIDABLE"),
        ("Bore;300;0.5;;300.01;mm;CONFORMS", "0.5 in null to 300.01 UNDECIDABLE", "NOT_DECIDABLE"),
        ("Force;;0.5;;300.01;mm;CONFORMS", "0.5 in null to 300.01 UNDECIDABLE", "NOT_DECIDABLE"),
        ("Position X;;0.5;;300.01;mm;CONFORMS", "0.5 in null to 300.01 UNDECIDABLE", "NOT_DECIDABLE"),
        ("Position 5;;0.5;;300.01;mm;CONFORMS", "0.5 in null to 300.01 UNDECIDABLE", "NOT_DECIDABLE"),
        ("Position 5;20;-0.5;;20;mm;CONFORMS", "-0.5 in null to 20 UNDECIDABLE", "NOT_DECIDABLE"),
        ("Neigung 1;;0.3;;45.5;deg;CONFORMS", "0.3 in null to 45.5 UNDECIDABLE", "NOT_DECIDABLE"),
        ("Angularity;;0.3;;5;deg;CONFORMS", "0.3 in null to 5 UNDECIDABLE", "NOT_DECIDABLE"),
        ("Bore;;300.001;-0.01;0.01;mm;CONFORMS", "300.001 in -0.01 to 0.01 UNDECIDABLE", "NOT_DECIDABLE"),
        // What the file rejects stays rejected.
        ("Bore;300;300.001;-0.01;0.01;mm;NONCONFORMS", "300.001 in -0.01 to 0.01 UNDECIDABLE", "NONCONFORMS"),
        // Nothing shows whether a wall has to be 0.2, or 0.2 more than 0.5.
        ("Wall;0.5;0.5;0.2;;mm;CONFORMS", "0.5 in 0.2 to null UNDECIDABLE", "NOT_DECIDABLE"),
    ] {
        let batch = read("", row).unwrap();
        assert_eq!(one(&batch), side, "{row}");
        let result = &batch.transcription.results()[0];
        assert_eq!(result.outcome().as_str(), outcome, "{row}");
        if outcome == "NOT_DECIDABLE" {
            assert_eq!(result.reason().unwrap().as_str(), "limits_not_comparable", "{row}");
        }
        let said = batch.warnings.iter().find(|(code, _)| *code == "limits_not_comparable").unwrap();
        assert!(said.1.contains("limits_are"), "{}", said.1);
    }
    for (row, side) in [
        ("Bore;300;300.02;299.99;300.01;mm;CONFORMS", "300.02 in 299.99 to 300.01 ABOVE_UPPER"),
        ("Shaft;5;5.1;4.5;5.5;mm;CONFORMS", "5.1 in 4.5 to 5.5 INSIDE"),
        ("Form;300;0.03;;0.05;mm;CONFORMS", "0.03 in null to 0.05 INSIDE"),
        // The most common row of all, which only its name tells.
        ("Flatness A;;0.01;;0.02;mm;CONFORMS", "0.01 in null to 0.02 INSIDE"),
        ("Flatness;0.1;0.005;;0.1;mm;CONFORMS", "0.005 in null to 0.1 INSIDE"),
        ("Rundlauf;;0.03;0;0.02;mm;NONCONFORMS", "0.03 in 0 to 0.02 ABOVE_UPPER"),
        ("Delta;300;0.004;-0.01;0.01;mm;CONFORMS", "0.004 in -0.01 to 0.01 INSIDE"),
    ] {
        let batch = read("", row).unwrap();
        assert_eq!(one(&batch), side, "{row}");
        assert!(!batch.warnings.iter().any(|(code, _)| *code == "limits_not_comparable"), "{row}");
    }
}

/// A person can say that all numbers of a table without nominals are sizes. Against numbers that show something else it
/// does not help.
#[test]
fn a_map_can_say_that_the_limits_are_sizes() {
    let sizes = r#""limits_are":"sizes","#;
    assert_eq!(one(&read(sizes, "Force;;0.5;;300.01;N;CONFORMS").unwrap()), "0.5 in null to 300.01 INSIDE");
    assert_eq!(one(&read(sizes, "Bore;300;299.5;-0.01;;mm;CONFORMS").unwrap()), "299.5 in -0.01 to null UNDECIDABLE");
    for wrong in ["deviations", "form", "both"] {
        assert!(read(&format!(r#""limits_are":"{wrong}","#), "A;1;1;;;mm;").unwrap_err().contains("bad_limits_are"));
    }
    let two = read("", "Bore;;5.1;4.5;5.5;mm;CONFORMS").unwrap();
    assert!(two.warnings.iter().any(|(code, _)| *code == "limits_not_confirmed"), "{:?}", two.warnings);
}
