//! Every way into the program times every unit times every place where a table can name it: a value is held against
//! limits in its own unit or against none (REQ-IO.RES.CSV.IN-031). The expected answers are written down by hand.
#![allow(clippy::unwrap_used)]

use fid_io_res::csv::{
    map::{load_user_map_bytes, ColumnMap},
    r#in as csv,
    reading::Reading,
};
use fid_io_res::exchange::{Batch, Input};
use fid_io_res::{aqdef::r#in as aqdef, dmis};
use fid_project::Uuid;
use std::collections::{BTreeMap, BTreeSet};

fn input() -> Input<'static> {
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

/// The unit, the decision and the side of the only result, or `refused`.
fn said(batch: Result<Batch, fid_io_res::exchange::Error>) -> String {
    let Ok(batch) = batch else { return "refused".to_owned() };
    let [one] = batch.transcription.results() else { return "not one result".to_owned() };
    let unit = one.unit().map_or("no unit".to_owned(), |u| u.escaped());
    format!("{unit} {} {}", one.outcome().as_str(), one.side().as_str())
}

/// A workbook with these cells as texts, numbers where they are some.
fn book(rows: &[Vec<&str>]) -> Vec<u8> {
    let mut sheet = String::new();
    for (r, row) in rows.iter().enumerate() {
        sheet.push_str(&format!("<row r=\"{}\">", r + 1));
        for (c, text) in row.iter().enumerate().filter(|(_, t)| !t.is_empty()) {
            let at = format!("{}{}", char::from(b'A' + u8::try_from(c).unwrap()), r + 1);
            let cell = match text.parse::<f64>() {
                Ok(_) => format!("<c r=\"{at}\"><v>{text}</v></c>"),
                Err(_) => format!("<c r=\"{at}\" t=\"inlineStr\"><is><t>{text}</t></is></c>"),
            };
            sheet.push_str(&cell);
        }
        sheet.push_str("</row>");
    }
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const DOC: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    const TYPE: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml";
    let parts = [
        (
            "[Content_Types].xml",
            format!(
                "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" \
                 ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Override \
                 PartName=\"/xl/workbook.xml\" ContentType=\"{TYPE}.sheet.main+xml\"/><Override \
                 PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"{TYPE}.worksheet+xml\"/></Types>"
            ),
        ),
        (
            "_rels/.rels",
            format!("<Relationships xmlns=\"{REL}\"><Relationship Id=\"r1\" Type=\"{DOC}/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>"),
        ),
        (
            "xl/workbook.xml",
            format!("<workbook xmlns=\"{MAIN}\" xmlns:r=\"{DOC}\"><sheets><sheet name=\"Data\" sheetId=\"1\" r:id=\"r1\"/></sheets></workbook>"),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            format!("<Relationships xmlns=\"{REL}\"><Relationship Id=\"r1\" Type=\"{DOC}/worksheet\" Target=\"worksheets/sheet1.xml\"/></Relationships>"),
        ),
        ("xl/worksheets/sheet1.xml", format!("<worksheet xmlns=\"{MAIN}\"><sheetData>{sheet}</sheetData></worksheet>")),
    ];
    let (mut out, mut central) = (Vec::new(), Vec::new());
    for (name, text) in &parts {
        let (size, at) = (u32::try_from(text.len()).unwrap(), u32::try_from(out.len()).unwrap());
        let mut head = vec![20, 0, 0, 0, 0, 0, 0, 0, 0x21, 0];
        for n in [crc32fast::hash(text.as_bytes()), size, size] {
            head.extend(n.to_le_bytes());
        }
        head.extend(u16::try_from(name.len()).unwrap().to_le_bytes());
        head.extend([0, 0]);
        out.extend(*b"PK\x03\x04");
        out.extend(&head);
        out.extend(name.as_bytes());
        out.extend(text.as_bytes());
        central.extend(*b"PK\x01\x02\x14\x00");
        central.extend(&head);
        central.extend([0; 10]);
        central.extend(at.to_le_bytes());
        central.extend(name.as_bytes());
    }
    let (size, at) = (u32::try_from(central.len()).unwrap(), u32::try_from(out.len()).unwrap());
    out.extend(central);
    out.extend(*b"PK\x05\x06\0\0\0\0\x05\0\x05\0");
    out.extend(size.to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend([0, 0]);
    out
}

fn text(rows: &[Vec<&str>]) -> Vec<u8> {
    let lines: Vec<String> = rows.iter().map(|r| r.join(";")).collect();
    (lines.join("\n") + "\n").into_bytes()
}

/// Characteristic, value, unit, lower limit, upper limit and status in these columns.
fn map() -> ColumnMap {
    let fields = ["characteristic_name", "actual", "unit", "lower_limit", "upper_limit", "status"];
    let column = |(i, f): (usize, &&str)| format!(r#"{{"field":"{f}","index":{i},"required":{}}}"#, i < 2);
    let columns: Vec<String> = fields.iter().enumerate().map(column).collect();
    let text = format!(
        r#"{{"schema":"colmap@1","id":"m","version":"1.0.0","layout":"long","dialect":{{"delimiter":"semicolon","decimal_mark":".","header":true,"quote":"rfc4180","encoding":"utf-8"}},"columns":[{}]}}"#,
        columns.join(",")
    );
    load_user_map_bytes(text.as_bytes()).unwrap()
}

const UNITS: [&str; 6] = ["mm", "inch", "um", "dm", "", "Hundertstel"];

/// Where the unit stands, the table for it, and what comes out for each of [`UNITS`].
type Place = (&'static str, fn(&'static str) -> Vec<Vec<&'static str>>, [&'static str; 6]);

const HEAD: [&str; 6] = ["Characteristic", "Actual", "Unit", "Lower limit", "Upper limit", "Status"];
const INSIDE: [&str; 6] = [
    "mm CONFORMS INSIDE",
    "in CONFORMS INSIDE",
    "um CONFORMS INSIDE",
    "dm CONFORMS INSIDE",
    "no unit CONFORMS INSIDE",
    "Hundertstel NOT_DECIDABLE UNDECIDABLE",
];

fn heading(name: &'static str, unit: &str) -> &'static str {
    if unit.is_empty() {
        name
    } else {
        format!("{name} [{unit}]").leak()
    }
}

fn row(unit: &'static str) -> Vec<&'static str> {
    vec!["Bore", "5.1", unit, "1", "10", "OK"]
}

const PLACES: [Place; 5] = [
    ("column", |u| vec![HEAD.to_vec(), row(u)], INSIDE),
    (
        "column, limits in mm",
        |u| {
            let head = vec![HEAD[0], HEAD[1], HEAD[2], "Lower limit [mm]", "Upper limit [mm]", HEAD[5]];
            vec![head, row(u)]
        },
        ["mm CONFORMS INSIDE", "refused", "refused", "refused", "refused", "refused"],
    ),
    (
        "column, value in mm",
        |u| vec![vec![HEAD[0], "Actual [mm]", HEAD[2], HEAD[3], HEAD[4], HEAD[5]], row(u)],
        ["mm CONFORMS INSIDE", "refused", "refused", "refused", "refused", "refused"],
    ),
    (
        "heading of the value",
        |u| vec![vec![HEAD[0], heading("Actual", u), HEAD[2], HEAD[3], HEAD[4], HEAD[5]], row("")],
        // The limits can be in another unit than the one that only the heading of the value names.
        ["refused", "refused", "refused", "refused", "no unit CONFORMS INSIDE", "refused"],
    ),
    (
        "heading of the value, limits in mm",
        |u| {
            let head = vec![HEAD[0], heading("Actual", u), HEAD[2], "Lower limit [mm]", "Upper limit [mm]", HEAD[5]];
            vec![head, row("")]
        },
        ["mm CONFORMS INSIDE", "refused", "refused", "refused", "refused", "refused"],
    ),
];

#[test]
fn tables_in_every_unit_at_every_place() {
    let (map, input) = (map(), input());
    let mut wrong = Vec::new();
    let mut runs = 0;
    for (place, table, expected) in PLACES {
        for (unit, expected) in UNITS.into_iter().zip(expected) {
            let rows = table(unit);
            for (kind, bytes) in [("csv", text(&rows)), ("xlsx", book(&rows))] {
                let shown = csv::import(&bytes, None, None, false, &input);
                let reading = shown.as_ref().ok().and_then(|b| b.shown.as_ref()).map(|s| s.reading.clone());
                let stored = reading.map(|reading| {
                    let any = Reading { file: None, ..reading.clone() };
                    [reading, any].map(|r| said(csv::read(&bytes, csv::How::Reading(&r), None, false, &input)))
                });
                let mapped = said(csv::import(&bytes, Some(&map), None, false, &input));
                let mut got = vec![("no map", said(shown))];
                got.extend(stored.into_iter().flatten().map(|s| ("reading", s)));
                // A map keeps the word of a cell as it stands.
                got.push(("map", mapped.replace("inch ", "in ")));
                for (how, got) in got {
                    runs += 1;
                    if got != expected {
                        wrong.push(format!("{place}, {unit:?}, {kind}, {how}: {got}, not {expected}"));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} of {runs}:\n{}", wrong.len(), wrong.join("\n"));
    assert!(runs > 120, "{runs}");
}

#[test]
fn a_line_above_the_table_holds_for_every_reading() {
    let input = input();
    let table = |unit: &'static str| {
        vec![
            vec!["Units", unit],
            vec!["Characteristic", "Actual", "Lower limit", "Upper limit", "Status"],
            vec!["Bore", "5.1", "1", "10", "OK"],
        ]
    };
    // `Units: Hundertstel` says that the numbers are no millimetres.
    let expected = [INSIDE[0], INSIDE[1], INSIDE[2], INSIDE[3], INSIDE[4], "refused"];
    for make in [text as fn(&[Vec<&str>]) -> Vec<u8>, book] {
        let reading =
            |unit| csv::import(&make(&table(unit)), None, None, false, &input).unwrap().shown.unwrap().reading;
        for (unit, expected) in UNITS.into_iter().zip(expected) {
            let bytes = make(&table(unit));
            assert_eq!(said(csv::import(&bytes, None, None, false, &input)), expected, "{unit}");
            if expected != "refused" {
                assert_eq!(said(csv::read(&bytes, csv::How::Reading(&reading(unit)), None, false, &input)), expected);
            }
            // That of the table in mm, for every table with these headings.
            let any = Reading { file: None, ..reading("mm") };
            let got = said(csv::read(&bytes, csv::How::Reading(&any), None, false, &input));
            // A line that names no unit says nothing, and the reading says mm.
            let want = if ["mm", ""].contains(&unit) { INSIDE[0] } else { "refused" };
            assert_eq!(got, want, "{unit}");
        }
    }
}

/// A unit that is no length above the table contradicts a reading in mm too, if no other line agrees with it.
#[test]
fn a_line_with_another_kind_of_unit_is_not_passed_over() {
    let input = input();
    let table = |above: &str| format!("{above}Characteristic;Actual\nBore;5\n").into_bytes();
    let mm = csv::import(&table("Units: mm\n"), None, None, false, &input).unwrap().shown.unwrap().reading;
    let any = Reading { file: None, ..mm };
    let read = |above: &str| said(csv::read(&table(above), csv::How::Reading(&any), None, false, &input));
    for above in ["Units: deg\n", "Unit: N\n", "Units;kN\n", "Units: mm\nUnits: inch\n"] {
        assert_eq!(read(above), "refused", "{above}");
    }
    for above in ["", "Units: mm\n", "Units: deg\nUnits: mm\n", "Unit: mm\nUnit: N\n", "Operator: N\n"] {
        assert_eq!(read(above), "mm NOT_DECIDABLE UNDECIDABLE", "{above}");
    }
}

/// A UNITS statement that nobody understands leaves values without a unit. Limits from before it can be in another one.
#[test]
fn dmis_limits_in_an_unknown_unit_are_none() {
    let of = |first: &str, second: &str| {
        let text = format!(
            "DMISMN/'x',05.3\nFILNAM/'x',05.3\n{first}T(A)=TOL/CORTOL,XAXIS,-0.1,0.1\n{second}TA(A)=TOL/CORTOL,XAXIS,0.05,INTOL\nENDFIL\n"
        );
        let how = dmis::Said { sizes: Some(dmis::Sizes::Deviations), limits: Some(dmis::Limits::Deviations) };
        let batch = dmis::import(text.as_bytes(), how, &input()).unwrap();
        batch.transcription.results()[0].side().as_str().to_owned()
    };
    assert_eq!(of("UNITS/MM,ANGDEC\n", ""), "INSIDE");
    for (first, second) in [
        ("UNITS/MM,ANGDEC\n", "UNITS/FURLONG,ANGDEC\n"),
        ("", "UNITS/FURLONG,ANGDEC\n"),
        ("UNITS/FURLONG,ANGDEC\n", "UNITS/PARSEC,ANGDEC\n"),
        ("UNITS/FURLONG,ANGDEC\n", ""),
    ] {
        assert_eq!(of(first, second), "UNDECIDABLE", "{first}{second}");
    }
}

/// A result in a form that nobody knows is no result, but it was a reading of its characteristic.
#[test]
fn a_dmis_line_that_is_not_read_keeps_its_place() {
    let line =
        |i: u32| if i == 3 { "TA(A)=TOL/FLAT,INTOL\n".to_owned() } else { format!("TA(A)=TOL/FLAT,{i}.0,INTOL\n") };
    let lines: String = (1..=5).map(line).collect();
    let text = format!("DMISMN/'x',05.3\nFILNAM/'x',05.3\nUNITS/MM,ANGDEC\nT(A)=TOL/FLAT,9.0\n{lines}ENDFIL\n");
    let how = dmis::Said { sizes: None, limits: None };
    let batch = dmis::import(text.as_bytes(), how, &input()).unwrap();
    let results = batch.transcription.results();
    let noted =
        |i: usize| String::from_utf8(results[i].to_canonical_json().unwrap()).unwrap().contains("rows_left_out");
    assert_eq!(
        (results.len(), (0..4).map(noted).collect::<Vec<_>>()),
        (4, vec![false, false, true, false]),
        "{:?}",
        batch.warnings
    );
}

#[test]
fn other_formats_state_one_unit_for_the_value_and_its_limits() {
    for (unit, expected) in UNITS.into_iter().zip(INSIDE) {
        let line = if unit.is_empty() { String::new() } else { format!("K2142/1 {unit}\n") };
        let text = format!(
            "K0100 1\nK1001 P\nK1900 source_software=V\nK2001/1 A\n{line}K2110/1 1\nK2111/1 10\nK0001/1/1 5.1\n"
        );
        let batch = aqdef::import(text.as_bytes(), &input()).unwrap();
        let one = &batch.transcription.results()[0];
        // A DFQ states no verdict of its own.
        let side = expected.rsplit(' ').next().unwrap();
        assert_eq!((one.outcome().as_str(), one.side().as_str()), ("NOT_DECIDABLE", side), "{unit}");
    }
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/dmis/out/twelve_results.dmo");
    let file = std::fs::read_to_string(path).unwrap();
    for (word, symbol) in [("MM", "mm"), ("INCH", "in"), ("CM", "cm"), ("FURLONG", "")] {
        assert!(file.contains("UNITS/MM"));
        let file = file.replace("UNITS/MM", &format!("UNITS/{word}"));
        let how = dmis::Said { sizes: Some(dmis::Sizes::Deviations), limits: None };
        let batch = dmis::import(file.as_bytes(), how, &input()).unwrap();
        for one in batch.transcription.results() {
            let unit = one.unit().map(|u| u.escaped()).unwrap_or_default();
            assert!(unit == symbol || unit == "deg", "{word}: {unit}");
        }
        assert!(batch.transcription.results().len() > 10);
    }
}
