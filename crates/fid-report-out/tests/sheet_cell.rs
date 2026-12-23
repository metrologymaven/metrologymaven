//! Acceptance criteria of spec node `RPT.OUTPUT.SHEET.CELL`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, CValue};
use fid_report::bind::{ResolvedReport, UnitOverrideMode};
use fid_report_out::sheet::cell::{tables, Cell, SafeText, SheetError, SheetTable};

const BRACKET: &[u8] = include_bytes!("../../../fixtures/rpt/model/golden/bracket_3stage.resolved.json");
const INJECTION: &[u8] = include_bytes!("../../../fixtures/rpt/output/sheet/injection.json");

fn bracket() -> ResolvedReport {
    ResolvedReport::from_canonical_bytes(BRACKET).unwrap()
}

/// The bracket report with `payload` in place of its tables.
fn report(payload: &str) -> ResolvedReport {
    let mut r = bracket();
    let blocks = &mut r.pages[0].blocks;
    blocks.retain(|b| b.kind.as_str() == "table");
    blocks.truncate(1);
    blocks[0].payload = parse(payload.as_bytes()).unwrap();
    r.pages.truncate(1);
    r
}

fn convert(payload: &str) -> Result<SheetTable, SheetError> {
    tables(&report(payload), false).map(|t| t.into_iter().next().unwrap())
}

/// A table of one column, each cell given as JSON.
fn column(cells: &[String]) -> Result<SheetTable, SheetError> {
    let rows: Vec<String> = cells.iter().map(|c| format!("[{c}]")).collect();
    convert(&format!(r#"{{"header":["Measured"],"rows":[{}],"schema":"resolved_table@1"}}"#, rows.join(",")))
}

/// A value as `fid-report` writes it.
fn value(canonical: &str, unit: &str, labels: &str, markers: &str) -> String {
    format!(
        r#"{{"kind":"value","value":{{"canonical":"{canonical}","display":"{canonical}","formatter":"fmt.length@1","labels":[{labels}],"markers":[{markers}],"side":"not_applicable","unit":"{unit}"}}}}"#
    )
}

fn words(s: &str) -> String {
    format!(r#"{{"kind":"text","text":"{s}"}}"#)
}

/// A table as text: the header, then the rows; numbers as `#digits/decimals`.
fn shown(t: &SheetTable) -> Vec<String> {
    let cell = |c: &Cell| match c {
        Cell::Number { canonical, decimals } => format!("#{canonical}/{decimals}"),
        Cell::Text(t) | Cell::Quantities(t) => t.safe().to_owned(),
        Cell::Empty => String::new(),
    };
    let header = t.header.iter().map(|h| h.text.safe().to_owned()).collect::<Vec<_>>().join(" | ");
    let rows = t.rows.iter().map(|r| r.iter().map(cell).collect::<Vec<_>>().join(" | "));
    std::iter::once(header).chain(rows).collect()
}

fn get<'a>(v: &'a CValue, path: &[&str]) -> &'a CValue {
    path.iter().fold(v, |v, key| match v {
        CValue::Obj(o) => &o[*key],
        CValue::Arr(a) => &a[key.parse::<usize>().unwrap()],
        _ => panic!("{key}"),
    })
}

fn string(v: &CValue) -> &str {
    if let CValue::Str(s) = v {
        s
    } else {
        panic!("{v:?}")
    }
}

/// AC-1: every value of the bracket report is a number with the formatter's digits, or a text that
/// holds its markers.
#[test]
fn ac1_the_cells_have_the_digits_of_the_formatter() {
    let report = bracket();
    let all = tables(&report, false).unwrap();
    let blocks: Vec<_> = report.pages.iter().flat_map(|p| &p.blocks).filter(|b| b.kind.as_str() == "table").collect();
    assert_eq!(all.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["table_01", "table_02"]);
    let stage = "stage | 019a9a9b-0007-7000-8000-00000000000";
    let group = ["Column | Kind | ID".to_owned(), format!("#1/0 | {stage}3"), format!("#2/0 | {stage}1")];
    assert_eq!(shown(&all[0])[..3], group);

    let (table, block) = (&all[1], blocks[1]);
    assert_eq!(table.block, block.id.to_string());
    let CValue::Arr(rows) = get(&block.payload, &["rows"]) else { panic!() };
    assert_eq!(table.rows.len(), rows.len());
    let (mut numbers, mut marked, mut missing) = (0, 0, 0);
    for (out, row) in table.rows.iter().zip(rows) {
        assert_eq!(out.len(), table.header.len());
        let of = |title: &str, unit: &str| {
            let title = format!("{title} [{unit}]");
            let c = table.header.iter().position(|h| h.text.source() == title).unwrap();
            assert_eq!(table.header[c].unit, Some(unit));
            &out[c]
        };
        let plain = |title: &str| {
            let c = table.header.iter().position(|h| h.text.source() == title).unwrap();
            let Cell::Text(t) = &out[c] else { panic!("{title}") };
            t.source().to_owned()
        };
        let number = |v: &CValue| {
            let canonical = string(get(v, &["canonical"])).to_owned();
            let decimals = canonical.len() - canonical.find('.').unwrap() - 1;
            Cell::Number { canonical, decimals }
        };
        assert_eq!(of("Nominal", "mm"), &number(get(row, &["nominal"])));
        assert_eq!((plain("Characteristic ID"), plain("Name")), {
            let of = |key| string(get(row, &[key])).to_owned();
            (of("characteristic_id"), of("name"))
        });
        for stage in ["0", "1", "2"] {
            let from = get(row, &["cells", stage]);
            let n = stage.parse::<usize>().unwrap() + 1;
            assert_eq!(plain(&format!("Stage {n} ID")), string(get(from, &["stage_id"])));
            assert_eq!(plain(&format!("Stage {n} Decision")), string(get(from, &["decision", "text"])));
            let u = get(from, &["uncertainty"]);
            assert_eq!(of(&format!("Stage {n} Uncertainty"), "mm"), &number(get(u, &["value"])));
            let notes = plain(&format!("Stage {n} Notes"));
            for of in
                [get(from, &["measured"]), get(from, &["deviation"]), get(u, &["value"]), get(from, &["decision"])]
            {
                let CValue::Arr(labels) = get(of, &["labels"]) else { panic!() };
                assert!(labels.iter().all(|l| notes.split("; ").any(|n| n == string(l))), "{notes}");
            }
            for (key, title) in [("measured", "Measured"), ("deviation", "Deviation")] {
                let v = get(from, &[key]);
                if v == &CValue::Null {
                    missing += 1;
                    continue;
                }
                if get(v, &["markers"]) != &CValue::Arr(vec![]) {
                    marked += 1;
                    continue;
                }
                numbers += 1;
                assert_eq!(of(&format!("Stage {n} {title}"), string(get(v, &["unit"]))), &number(v));
            }
        }
    }
    assert!(numbers > 200, "{numbers} {marked} {missing}");
    // What else has to be shown with the values of a stage.
    let first = |title: &str| {
        let c = table.header.iter().position(|h| h.text.source() == title).unwrap();
        let Cell::Text(t) = &table.rows[0][c] else { panic!("{title}") };
        t.source()
    };
    assert_eq!(first("Stage 1 Notes"), "interpretation: provisional; conforms; dr:simple-acceptance@1; UEC-1");
    for word in ["transcribed: VendorX unknown", "claimed", "rests on declared input"] {
        assert!(first("Stage 3 Notes").contains(word), "{word}");
    }
    assert!(!table.header.iter().any(|h| h.text.source() == "Nominal Notes"));
}

/// A stage without a result says so, and a nominal value keeps its labels.
#[test]
fn a_stage_without_a_result_says_so() {
    let none =
        r#"{"decision":null,"deviation":null,"measured":null,"record_id":null,"stage_id":"s","status":"no result"}"#;
    let nominal = r#"{"canonical":"11.0","display":"11.0","labels":["basic"],"markers":[],"unit":"mm"}"#;
    let row = format!(r#"{{"cells":[{none}],"characteristic_id":"c","name":"=C01","nominal":{nominal},"row_id":"r"}}"#);
    let table = |stages: &str, row: &str| {
        convert(&format!(r#"{{"columns":[],"rows":[{row}],"schema":"resolved_table@1","stages":[{stages}]}}"#))
    };
    let t = table(r#""s""#, &row).unwrap();
    let header =
        "Characteristic ID | Name | Nominal [mm] | Nominal Notes | Stage 1 ID | Stage 1 Measured | Stage 1 Deviation \
                  | Stage 1 Uncertainty | Stage 1 Decision";
    assert_eq!(shown(&t), [header, "c | '=C01 | #11.0/1 | basic | s | no result |  |  | "]);
    assert!(table(r#""s","t""#, &row).is_err());
    // A cell of another stage, and a status beside a result.
    assert!(table(r#""t""#, &row).is_err());
    for key in ["decision", "deviation", "measured", "uncertainty"] {
        let with = match key {
            "uncertainty" => row.replace(r#""status""#, &format!(r#""uncertainty":{nominal},"status""#)),
            _ => row.replace(&format!(r#""{key}":null"#), &format!(r#""{key}":{nominal}"#)),
        };
        assert!(with != row && table(r#""s""#, &with).is_err(), "{key}");
    }
}

/// Every cell of a stage that has something to say is heard, each label once.
#[test]
fn every_label_of_a_stage_is_in_its_notes() {
    let of = |label: &str, canonical: &str| {
        format!(
            r#"{{"canonical":"{canonical}","display":"{canonical}","labels":["{label}"],"markers":[],"unit":"mm"}}"#
        )
    };
    let cell = |stage: &str, decision: &str| {
        format!(
            r#"{{"decision":{{"labels":["d"],"rule":null,"text":"{decision}"}},"deviation":{},"measured":{},"stage_id":"{stage}","uncertainty":{{"class":"UEC-1","kind":"uncertainty","value":{}}}}}"#,
            of("b", "-0.1"),
            of("a", "9.9"),
            of("c", "0.01")
        )
    };
    let cells = format!("{},{}", cell("s", "does not conform"), cell("t", "conforms"));
    let payload = format!(
        r#"{{"columns":[],"rows":[{{"cells":[{cells}],"characteristic_id":"c","name":"n","nominal":null}}],"schema":"resolved_table@1","stages":["s","t"]}}"#
    );
    let t = convert(&payload).unwrap();
    let row = "c | n |  | s | #9.9/1 | #-0.1/1 | #0.01/2 | does not conform | a; b; c; UEC-1; d \
               | t | #9.9/1 | #-0.1/1 | #0.01/2 | conforms | a; b; c; UEC-1; d";
    assert_eq!(shown(&t)[1], row);
}

/// The tables of all pages, in their order.
#[test]
fn the_tables_of_every_page_are_there() {
    let mut r = report(r#"{"header":["A"],"rows":[],"schema":"resolved_table@1"}"#);
    let mut second = r.pages[0].clone();
    second.blocks[0].payload = parse(br#"{"header":["B"],"rows":[],"schema":"resolved_table@1"}"#).unwrap();
    r.pages.push(second);
    let all = tables(&r, false).unwrap();
    let names: Vec<_> = all.iter().map(|t| (t.name.as_str(), t.header[0].text.source())).collect();
    assert_eq!(names, [("table_01", "A"), ("table_02", "B")]);
}

/// Only the notes column that this step adds is left out when it is empty.
#[test]
fn a_column_called_notes_stays() {
    let t = convert(r#"{"header":["Inspector Notes","Notes"],"rows":[],"schema":"resolved_table@1"}"#).unwrap();
    assert_eq!(shown(&t), ["Inspector Notes | Notes"]);
}

/// The words for what is missing, and angles that are no decimal numbers.
#[test]
fn what_is_no_number_is_a_text() {
    for kind in ["text", "missing", "uncertainty_not_evaluated", "uncertainty_class"] {
        let t = column(&[words("so").replace(r#""kind":"text""#, &format!(r#""kind":"{kind}""#))]).unwrap();
        assert_eq!(shown(&t), ["Measured", "so"], "{kind}");
    }
    let t = column(&[value("12:30:15.5", "dms", "", "").replace(r#""display":"12:30"#, r#""display":"012:30"#)]);
    assert_eq!(shown(&t.unwrap()), ["Measured", "012:30:15.5 dms"]);
    for unit in ["", "MM", "furlong", "=1+1"] {
        let e = column(&[value("1.0", unit, "", "")]).unwrap_err();
        assert!(e.to_string().contains("an unknown unit"), "{e}");
    }
}

/// AC-2: one column for each unit, in the order in which they come.
#[test]
fn ac2_a_column_has_one_unit() {
    let (mm, deg, none) = (value("1.50", "mm", "", ""), value("-90", "deg", "", ""), value("0.5", "1", "", ""));
    let t = column(&[deg.clone(), mm.clone(), deg.clone()]).unwrap();
    assert_eq!(shown(&t), ["Measured [deg] | Measured [mm]", "#-90/0 | ", " | #1.50/2", "#-90/0 | "]);
    // Texts share the column of the only unit, and have their own beside several.
    let text = words("no result");
    assert_eq!(shown(&column(&[mm.clone(), text.clone()]).unwrap()), ["Measured [mm]", "#1.50/2", "no result"]);
    let t = column(&[mm.clone(), text.clone(), deg]).unwrap();
    assert_eq!(
        shown(&t),
        ["Measured [mm] | Measured [deg] | Measured", "#1.50/2 |  | ", " |  | no result", " | #-90/0 | "]
    );
    // A number without a unit is not one in mm.
    let t = column(&[mm, none, text.clone()]).unwrap();
    assert_eq!(shown(&t), ["Measured [mm] | Measured", "#1.50/2 | ", " | #0.5/1", " | no result"]);
    assert_eq!(shown(&column(&[text]).unwrap()), ["Measured", "no result"]);
    assert_eq!(shown(&column(&[]).unwrap()), ["Measured"]);
}

/// AC-3: no text is a formula, in a cell or in the header.
#[test]
fn ac3_no_text_is_a_formula() {
    let CValue::Arr(cases) = parse(INJECTION).unwrap() else { panic!() };
    assert!(cases.len() >= 15);
    for case in &cases {
        let (source, formula) = (string(get(case, &["0"])), get(case, &["1"]) == &CValue::Bool(true));
        let safe = if formula { format!("'{source}") } else { source.to_owned() };
        let text = SafeText::new(source);
        assert_eq!((text.safe(), text.source()), (safe.as_str(), source));
        let json = fid_canon::to_canonical_bytes(&CValue::Str(source.to_owned())).unwrap();
        let json = String::from_utf8(json).unwrap();
        let t = convert(&format!(
            r#"{{"header":[{json}],"rows":[[{{"kind":"text","text":{json}}}]],"schema":"resolved_table@1"}}"#
        ));
        assert_eq!(shown(&t.unwrap()), [safe.clone(), safe]);
    }
    // A title with a unit behind it.
    let t = convert(&format!(
        r#"{{"header":["=A1"],"rows":[[{}]],"schema":"resolved_table@1"}}"#,
        value("1.0", "mm", "", "")
    ));
    assert_eq!(shown(&t.unwrap())[0], "'=A1 [mm]");
    // Nor does one pass for a number.
    for canonical in ["=1+1", "+1", "", "-", "1.", ".5", "1e5", "1.2.3", "1,5", " 1", "--1", "011.0", "-00", "\u{ff11}"]
    {
        let e = column(&[value(canonical, "mm", "", "")]).unwrap_err();
        assert!(e.to_string().contains("no decimal number"), "{canonical:?} {e}");
    }
}

/// AC-4: what is refused, and the block it names.
#[test]
fn ac4_what_is_no_table_is_refused() {
    let mut r = bracket();
    for page in &mut r.pages {
        page.blocks.retain(|b| b.kind.as_str() != "table");
    }
    assert_eq!(tables(&r, false).unwrap_err().to_string(), "report.unsupported_block{no table}");

    let mut r = bracket();
    for units in [None, Some(UnitOverrideMode::Authored)] {
        r.provenance.units = units;
        let e = tables(&r, true).unwrap_err();
        assert_eq!(e.to_string(), "report.units_mismatch{generate the report with SI units}");
        assert!(tables(&r, false).is_ok());
    }
    r.provenance.units = Some(UnitOverrideMode::Si);
    assert!(tables(&r, true).is_ok());

    let id = report("{}").pages[0].blocks[0].id.to_string();
    let cell = words("x");
    for payload in [
        "[]".to_owned(),
        "{}".to_owned(),
        r#"{"schema":"resolved_table@2"}"#.to_owned(),
        r#"{"header":["A"],"schema":"resolved_table@1"}"#.to_owned(),
        r#"{"header":[null],"rows":[],"schema":"resolved_table@1"}"#.to_owned(),
        format!(r#"{{"header":["A"],"rows":[[{cell},{cell}]],"schema":"resolved_table@1"}}"#),
        format!(r#"{{"header":["A"],"rows":[{cell}],"schema":"resolved_table@1"}}"#),
        r#"{"header":["A"],"rows":[["x"]],"schema":"resolved_table@1"}"#.to_owned(),
        r#"{"header":["A"],"rows":[[{"kind":"picture","text":"x"}]],"schema":"resolved_table@1"}"#.to_owned(),
        r#"{"columns":[],"rows":[{"item_id":"i","item_kind":"run","row_id":"r"}],"schema":"resolved_table@1","stages":[]}"#
            .to_owned(),
    ] {
        match convert(&payload) {
            Err(SheetError::UnsupportedBlock { block, .. }) => assert_eq!(block, Some(id.clone()), "{payload}"),
            other => panic!("{payload}: {other:?}"),
        }
    }
}

/// AC-5: a marker is never lost, nor anything else that has to be shown.
#[test]
fn ac5_markers_and_labels_are_kept() {
    let marker = r#"{"key":"tie","text":"rounds to the limit"}"#;
    let two = format!(r#"{marker},{{"key":"nc","text":"does not conform"}}"#);
    // The text is the one shown, not the canonical one.
    let shown_so = value("-10.00", "mm", r#""claimed""#, marker).replace(r#""display":"-10"#, r#""display":"-010"#);
    let t = column(&[shown_so, value("2", "1", "", &two)]).unwrap();
    let expected = [
        "Measured | Notes",
        "'-010.00 mm (rounds to the limit) | claimed",
        "2 (rounds to the limit; does not conform) | ",
    ];
    assert_eq!(shown(&t), expected);

    let uncertainty = value("0.003", "mm", r#""claimed""#, "")
        .replace(r#""kind":"value""#, r#""class":"UEC-1","kind":"uncertainty""#);
    let outcome = |rule: &str| {
        format!(r#"{{"kind":"outcome","outcome":{{"labels":["claimed"],"rule":{rule},"text":"conforms"}}}}"#)
    };
    let t = column(&[uncertainty, outcome(r#""dr:x@1""#), outcome("null")]).unwrap();
    assert_eq!(
        shown(&t),
        ["Measured [mm] | Notes", "#0.003/3 | claimed; UEC-1", "conforms | claimed; dr:x@1", "conforms | claimed"]
    );
}

/// The limits have columns of their own, unless the report was made before reports had them.
#[test]
fn limits_have_their_columns() {
    let of_limit = |text: &str, marker: &str| {
        let cell = value(text, "mm", r#""provisional""#, marker);
        let (_, v) = cell.split_once(r#""value":"#).unwrap();
        v.strip_suffix('}').unwrap().to_owned()
    };
    let row = |limits: &str| {
        format!(r#"{{"cells":[],"characteristic_id":"i","name":"A","nominal":null{limits},"row_id":"r"}}"#)
    };
    let of = |rows: &[String]| {
        let rows = rows.join(",");
        convert(&format!(r#"{{"columns":[],"rows":[{rows}],"schema":"resolved_table@1","stages":[]}}"#))
    };
    let sides = |lower: &str, upper: &str| format!(r#","limits":{{"lower":{lower},"upper":{upper}}}"#);
    let rounded = r#"{"key":"report.marker.rounded","text":"rounded"}"#;
    let rows = [
        row(&sides(&of_limit("9.985", ""), &of_limit("10.015", ""))),
        row(&sides("null", &of_limit("3", rounded))),
        row(r#","limits":null"#),
    ];
    let expected = [
        "Characteristic ID | Name | Nominal | Lower Limit [mm] | Upper Limit [mm] | Nominal Notes",
        "i | A |  | #9.985/3 | #10.015/3 | provisional",
        "i | A |  |  | 3 mm (rounded) | provisional",
        "i | A |  |  |  | ",
    ];
    assert_eq!(shown(&of(&rows).unwrap()), expected);
    assert_eq!(shown(&of(&[row("")]).unwrap()), ["Characteristic ID | Name | Nominal", "i | A | "]);
    for rows in [[row(&sides("null", "null")), row("")], [row(""), row(&sides("null", "null"))]] {
        assert!(matches!(of(&rows), Err(SheetError::UnsupportedBlock { reason: "a member is missing", .. })));
    }
}

/// A character that turns the text around could make a number look like another one, so no file has it.
#[test]
fn a_text_cannot_turn_the_numbers_around() {
    for (text, safe) in [
        ("1.5\u{202e}9.8", "1.5\u{fffd}9.8"),
        ("\u{2066}=1+1", "'\u{fffd}=1+1"),
        ("\u{5d0}\u{200f}\u{5d1}\u{61c}", "\u{5d0}\u{fffd}\u{5d1}\u{fffd}"),
        ("8 \u{b5}m", "8 \u{b5}m"),
    ] {
        let cell = SafeText::new(text);
        assert_eq!((cell.safe(), cell.source()), (safe, text));
    }
}

/// A table that signs its texts itself says what the signs of each row stand for, and that stays with the row.
#[test]
fn the_notes_of_a_row_are_in_its_row() {
    let of = |row_notes: &str| {
        let rows = format!("[{}],[{}]", words("1 mm [b]"), words("2 mm"));
        let payload = r#"{"header":["Value [a]"],"rows":[ROWS],"row_notes":NOTES,"schema":"resolved_table@1"}"#;
        convert(&payload.replace("ROWS", &rows).replace("NOTES", row_notes)).map(|t| shown(&t))
    };
    let both = of(r#"[["[a] claimed","[b] rounded"],["[a] claimed"]]"#).unwrap();
    assert_eq!(both, ["Value [a] | Notes", "1 mm [b] | [a] claimed; [b] rounded", "2 mm | [a] claimed"]);
    assert!(of(r#"[["[a] claimed"]]"#).is_err(), "notes for another number of rows");
    assert!(of(r#"[["[a] claimed"],["[a] rounded"]]"#).is_err(), "a sign with two meanings");
    assert!(of(r#"[["claimed"],[]]"#).is_err(), "a note without a sign");
    assert!(of(r#"[["[a] claimed"],[]],"notes":["[b] rounded"]"#).is_err(), "a note of no row");
}

/// A row that is taken out of a file says which part of a form it is from, and a form without rows says so.
#[test]
fn a_form_keeps_its_heading_and_its_word_for_no_rows() {
    let of = |look: &str, rows: &str| {
        let payload =
            r#"{"header":["","Value"],"rows":ROWS,"form_look":LOOK,"none":"none","schema":"resolved_table@1"}"#;
        shown(&convert(&payload.replace("ROWS", rows).replace("LOOK", look)).unwrap())
    };
    let number = "8".repeat(200);
    let rows = format!("[[{},{}]]", words("Part number"), words(&number));
    let band = r#"{"band":"Part Identity"}"#;
    assert_eq!(of(band, &rows), ["Table |  | Value".to_owned(), format!("Part Identity | Part number | {number}")]);
    assert_eq!(of(band, "[]"), ["Table |  | Value", "Part Identity | none | "]);
    assert_eq!(of("{}", "[]"), [" | Value", "none | "]);
}

/// AC-9: a number that a report repeats from another file is a number with its unit in the title. What is no plain number
/// stays a text, and so does everything in a table without titles, where the column can take no unit.
#[test]
fn ac9_a_repeated_number_is_a_number() {
    let of = |s: &str| format!(r#"{{"kind":"source_value","text":"{s}"}}"#);
    let cells = ["-0.012 mm", "20.050 mm", "none", "+0.1 mm", "2.5E-05 mm", "1 inch", "-x", "007 mm"];
    let shown_ = shown(&column(&cells.map(of)).unwrap());
    let expected =
        ["Measured [mm]", "#-0.012/3", "#20.050/3", "none", "'+0.1 mm", "2.5E-05 mm", "1 inch", "'-x", "007 mm"];
    assert_eq!(shown_, expected);
    assert_eq!(shown(&column(&["3", "12"].map(of)).unwrap()), ["Measured", "#3/0", "#12/0"]);
    // A name is no number, whatever it looks like, and an angle in degrees, minutes and seconds is none either.
    assert_eq!(shown(&column(&[words("1.5 mm"), of("5 dms")]).unwrap()), ["Measured", "1.5 mm", "5 dms"]);
    let bare = format!(r#"{{"header":[""],"rows":[[{}]],"schema":"resolved_table@1"}}"#, of("1.5 mm"));
    assert_eq!(shown(&convert(&bare).unwrap()), ["", "1.5 mm"]);
}
