//! In which unit limits are (REQ-IO.RES.CSV.IN-031 and 037): every heading that was ever thought of, held against rows
//! in many units. A row is judged only where the heading says it plainly, and otherwise one word of the caller is needed.
#![allow(clippy::unwrap_used)]

use fid_io_res::csv::{map::load_user_map_bytes, map::ColumnMap, r#in as csv, reading::Reading};
use fid_io_res::exchange::{Batch, EarlierLimits, Error, Input};
use fid_project::Uuid;
use std::collections::{BTreeMap, BTreeSet};

/// `~` stands for a bar.
const HEADINGS: &str = "USL (max)|USL [3s]|USL [spec]|USL [T1]|USL (C)|USL [H]|USL [C]|Limit [DIN 7168]|Limit (min)|\
    USL [CAD]|USL [1]|Nominal (N)|USL [S]|USL (L)|USL [A]|Wert (Mittel)|Soll|USL PA|USL HB|USL|Maximum|\
    Limit at 20|Abstand um 5|USL [mm]|[mm] USL|USL mm abs|USL in mm|USL [in mm]|USL_mm|USL-mm|USL.mm|\
    USLmm|USL{mm}|USL [\u{339c}]|USL (Min)|USL (MIN)|USL (min.)|USL [Min]|Ma\u{df} min.|USL T2|USL A2|\
    USL H2|USL [T2]|USL (A2)|USL A-1|USL-T2|USL.A2|USL (20 \u{b0}C) [mm]|USL [mm] (20 \u{b0}C)|\
    USL at 20 \u{b0}C [mm]|USL (20 \u{b0}C)|USL bei 20 \u{b0}C|USL (100 %)|Bar length USL|\
    Torsion bar USL|Rad OTG|Drawing rev USL|das Ma\u{df}|USL Cp|USL St. 1|Nennma\u{df} St.|foot USL|\
    um Mitte USL|USL Umfang um max|USL [ST]|USL (PC)|USL [PA]|USL [MA]|USL [HB]|Programm USL|\
    Bore 5 mm USL|USL [mm~\u{b0}]|USL [mm/\u{b0}]|USL [mm / deg]|USL [mm, \u{b0}]|USL mm (inch)|\
    USL mm/inch|USL mm|USL [Nm]|USL Nm|USL [mm2]|USL [mm\u{b2}]|USL [\u{b0}]|USL [deg]|USL deg|\
    USL [N/mm]|USL N/mm|USL [in]|USL_in|USL (inch)|USL [\"]|USL [HV10]|USL (g)|USL [\u{b5}m] ISO|\
    USL \u{b5}m abs|[\u{b5}m] USL|\u{3bc}m USL|USL in \u{b5}m|USL [in inch]|USL [Hundertstel]|\
    USL [tenth]|USL [1/100mm]|USL [1/100 mm]|USL [0.001mm]|USL [x0.01mm]|USL (Hundertstel mm)|\
    USL [\u{b5}]|USL \u{b0}C|USL MPa|USL N/mm\u{b2}|USL um abs|um USL|nm USL|USL nm abs|USL mil abs|\
    USL deg abs|USL [cNm]|USL [cN]|USL [kN]|USL [1/1000 inch]|USL (1/1000\")|USL [thousandth]|USL [mil]|\
    USL [10\u{b5}m]|USL (Einheit: \u{b5}m)|USL (Einheit \u{b5}m)|USL (Angabe in \u{b5}m)|\
    USL (\u{b5}m abs)|USL (\u{b5}m, 20\u{b0}C)|USL (unit: inch)|USL (alle in Zoll)|USL ((\u{b5}m))|\
    USL \u{b5}m)|USL=\u{b5}m|USL <\u{b5}m>|USL \u{b1}\u{b5}m|USLcm|USL 1/100 mm|USL in 1/100 mm|\
    USL 0.01 mm|USL 0,01mm|USL Hundertstel mm|USL Hundertstel|USL 10^-3 mm|USL mm/100|USL (mm/100)|\
    USL (mm x 100)|USL (10\u{207b}\u{b3} mm)|USL (1e-3 mm)|USL (x0.01)|USL in|USL x10 \u{b5}m|\
    USL 1/1000 inch|USL [mm/U]|USL (mA)|USL [min]|USL [kV]|USL [%]|USL \u{ff08}\u{ff4d}\u{ff4d}\u{ff09}|\
    USL m|USL_m|USL-m|USL/m|m USL|USL \"|USL\"|USL ''|USL \u{2033}|USL-in|USL/in|USL.in|USL_in_abs|\
    USL in abs|USL in max|IN USL|USL-um|USL/um|USL.um|USL feet|USL foot|USL in feet|USL ft|USL Metern|\
    USL in Metern|USL mm*100|USL mm\u{b7}1000|USL mm\u{b7}10^-2|USL mm 10^-2|USL mm E-2|USL mm : 100|\
    USL mm (1:100)|USL (E-3 mm)|USL \u{b5}m*10|USL 10*\u{b5}m|USL [mm*100]|USL [mm (x100)]|USL [mm] x100|\
    USL [mm] x 100|USL Millimetern|USL Mikrometern|USL Mikron|USL \u{b5}m-Bereich|USL \u{b5}m/Teil|\
    USL @\u{b5}m|USL \u{b5}m\u{2026}|USL Ra\u{b5}m|USL \u{43c}\u{43a}\u{43c}|USL 1/64\"|USL Uslcm|\
    USL 1000 \u{b5}m|USL [mm] (inch)|USL g|USL A|USL h|USL min|USL Newton|USL kilonewton|USL N cm|USL NM|\
    USL NCM|USL Gramm|USL Grad|USL rad|Upper limit|Obere Grenze|OTG|USL (mm)|USL 2|Max. Ma\u{df}|\
    Upper tolerance limit|Obere Toleranzgrenze|USL Bohrung|USL (N)|USL N|USL HRC|USL (HRC)|USL Shore A|\
    USL (Shore A)|USL \u{b1}0.1|USL [\u{b1}0.1]|USL (0.1 mm)|Toleranz 0,1 mm USL|USL x1|USL x2|\
    100 x 50 USL|M8 x 1 USL|USL S/N|USL N/A|USL (N/A)|USL H/V|USL (10 N)|USL (5 bar)|Mikrometer USL|\
    USL (Mikrometer)|My limit|Tenth sample USL|Teil 1/10 USL|USL 20 deg C|USL 20 \u{b0} C|USL (0.5 in)|\
    USL (20 deg C)";

const UNITS: [&str; 16] =
    ["mm", "\u{b5}m", "cm", "m", "inch", "deg", "rad", "N", "Nm", "kN", "kg", "s", "mA", "HRC", "%", ""];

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

/// Characteristic, value, unit, lower limit, upper limit and status in these columns.
fn map() -> ColumnMap {
    map_of(&["characteristic_name", "actual", "unit", "lower_limit", "upper_limit", "status"])
}

fn map_of(fields: &[&str]) -> ColumnMap {
    let column = |(i, f): (usize, &&str)| format!(r#"{{"field":"{f}","index":{i},"required":{}}}"#, i < 2);
    let columns: Vec<String> = fields.iter().enumerate().map(column).collect();
    let text = format!(
        r#"{{"schema":"colmap@1","id":"m","version":"1.0.0","layout":"long","dialect":{{"delimiter":"semicolon","decimal_mark":".","header":true,"quote":"rfc4180","encoding":"utf-8"}},"columns":[{}]}}"#,
        columns.join(",")
    );
    load_user_map_bytes(text.as_bytes()).unwrap()
}

fn cell(text: &str) -> String {
    if text.contains(['"', ';']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_owned()
    }
}

fn read(head: [&str; 4], unit: &str, input: &Input<'_>, mapped: bool) -> Result<Batch, Error> {
    let [value, units, low, high] = head.map(cell);
    let text = format!("Characteristic;{value};{units};{low};{high};Status\nBore;5.1;{};1;10;OK\n", cell(unit));
    csv::import(text.as_bytes(), mapped.then(map).as_ref(), None, false, input)
}

fn said(batch: Result<Batch, Error>) -> String {
    match batch {
        Err(e) => e.code.to_owned(),
        Ok(batch) => {
            let one = batch.transcription.results().last().unwrap();
            format!("{} {}", one.outcome().as_str(), one.side().as_str())
        }
    }
}

const JUDGED: &str = "CONFORMS INSIDE";

/// The headings that say it plainly, written down by hand: a unit, or only a name.
const PLAIN: [(&str, &str); 9] = [
    ("USL|Soll|Maximum|Upper limit|Obere Grenze|OTG|Upper tolerance limit|Obere Toleranzgrenze", ""),
    ("USL [mm]|USL (mm)|USL mm|USL in mm|USL_mm|USL-mm", "mm"),
    ("USL \u{b5}m|USL in \u{b5}m|USL [\u{b5}m]|USL-um|USL_um|USL um", "\u{b5}m"),
    ("USL [in]|USL_in|USL-in|USL in|USL (inch)|USL [\"]|USL \"|USL ''|USL inch", "inch"),
    ("USL ft|USL foot|USL feet|USL in feet", "ft"),
    ("USL mil|USL [mil]", "mil"),
    ("USL rad", "rad"),
    ("USL m|USL_m|USL-m", "m"),
    ("USL [deg]|USL deg|USL [\u{b0}]|USL Grad|USL \u{b0}", "deg"),
];

#[test]
fn no_heading_is_judged_that_does_not_say_its_unit_plainly() {
    let plain = |heading: &str| {
        let found = PLAIN.iter().find(|(list, _)| list.split('|').any(|h| h == heading));
        found.map(|(_, unit)| *unit)
    };
    let length = |unit: &str| ["mm", "\u{b5}m", "cm", "m", "inch", "ft", "mil"].contains(&unit);
    let (mut wrong, mut asked, mut all) = (Vec::new(), 0, 0);
    for heading in HEADINGS.split('|').map(|h| h.trim().replace('~', "|")) {
        all += 1;
        let mut asks = false;
        for unit in UNITS {
            let got = said(read(["Actual", "Unit", "LSL", &heading], unit, &input(), true));
            let expected = match plain(&heading) {
                Some("") => JUDGED,
                Some(_) if unit.is_empty() => "value_unit_unknown",
                Some(named) if named == unit => JUDGED,
                // Degrees and newtons beside the lengths of a table have a unit of their own.
                Some(named) if length(named) && !length(unit) => JUDGED,
                Some(_) => "unit_not_of_heading",
                None => "limit_unit_unknown",
            };
            asks |= got == "limit_unit_unknown";
            if got != expected {
                wrong.push(format!("{heading} with {unit:?}: {got}, not {expected}"));
            }
        }
        asked += usize::from(asks);
    }
    println!("{asked} of {all} headings need the word");
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn one_word_answers_it() {
    let with = |word| Input { limit_unit: Some(word), ..input() };
    let of = |high: &str, unit: &str, word| said(read(["Actual", "Unit", "LSL", high], unit, &with(word), true));
    for high in ["USL (max)", "USL \u{b1}0.1", "M8 x 1", "USL mm*100", "S/N", "USL"] {
        assert_eq!(of(high, "mm", "mm"), JUDGED, "{high}");
        assert_eq!(of(high, "deg", "row"), JUDGED, "{high}");
        // The word is held against the rows like a heading.
        for unit in ["\u{b5}m", "inch", "deg"] {
            assert_eq!(of(high, unit, "mm"), "unit_not_of_heading", "{high} {unit}");
        }
    }
    // It overrules no heading that says it plainly.
    for word in ["\u{b5}m", "deg", "N"] {
        assert_eq!(of("USL [mm]", word, word), "units_contradict", "{word}");
    }
    assert_eq!(of("USL [mm]", "inch", "row"), "unit_not_of_heading");
    for word in ["widgets", "-", "", " ", "Hundertstel"] {
        assert_eq!(of("USL (max)", "mm", word), "limit_unit_invalid", "{word:?}");
    }
    let error = read(["Actual", "Unit", "LSL", "USL (max)"], "mm", &input(), true).err().unwrap();
    assert_eq!((error.at.as_str(), error.column.contains("USL (max)")), ("1", true));
    assert!(error.column.ends_with("Say it with --limit-unit mm"), "{error:?}");
}

/// A unit that only the heading of the value names is not that of the limits.
#[test]
fn the_unit_of_the_value_alone_is_not_that_of_its_limits() {
    for mapped in [true, false] {
        // Without a map the third column would be one that is not read.
        let of = |head: [&str; 4], unit: &str, input: &Input<'_>| said(read(head, unit, input, mapped));
        let bare = ["Actual [mm]", "Unit", "LSL", "USL"];
        assert_eq!(of(bare, "", &input()), "limit_unit_unknown", "{mapped}");
        // A column of units is that of every number of the row.
        assert_eq!(of(bare, "mm", &input()), JUDGED);
        assert_eq!(of(["Actual [mm]", "Unit", "LSL [mm]", "USL [mm]"], "", &input()), JUDGED);
        for word in ["mm", "row"] {
            assert_eq!(of(bare, "", &Input { limit_unit: Some(word), ..input() }), JUDGED);
        }
        assert_eq!(of(bare, "", &Input { limit_unit: Some("\u{b5}m"), ..input() }), "unit_not_of_heading");
        assert_eq!(of(bare, "", &Input { unit: Some("mm"), ..input() }), JUDGED);
        // No unit anywhere: all numbers are in one, which the caller knows.
        let none = ["Actual", "Unit", "LSL", "USL"];
        assert_eq!(of(none, "", &input()), JUDGED);
        assert_eq!(of(none, "", &Input { unit: Some("mm"), ..input() }), JUDGED);
        assert_eq!(
            of(["Actual", "Unit", "LSL [mm]", "USL [\u{b5}m]"], "mm", &input()),
            if mapped { "units_contradict" } else { "headings_unclear" }
        );
    }
    // Without limits there is nothing to compare, and a heading that says something else is named.
    for high in ["", "10"] {
        let text = format!("Characteristic;Wert 1;Unit;L;USL;Status\nBore;5.1;mm;;{high};OK\n");
        let batch = csv::import(text.as_bytes(), Some(&map()), None, false, &input());
        match high {
            "" => assert!(batch.unwrap().warnings.iter().any(|w| w.1.contains("Wert 1"))),
            _ => assert_eq!(said(batch), "limit_unit_unknown"),
        }
    }
    let text = "Characteristic;Actual;LSL;USL\nBore;5;1;10\n";
    let error = csv::import(text.as_bytes(), None, None, false, &Input { limit_unit: Some("mm"), ..input() });
    assert_eq!(said(error), "value_unit_unknown");
}

/// Neither a heading of the value nor one of the limits is taken as if it said nothing, also without any unit.
#[test]
fn an_unclear_heading_is_asked_about_without_units_too() {
    for (value, high) in [
        ("Actual", "USL [1/100]"),
        ("Actual", "USL (Hundertstel mm)"),
        ("Actual [N]", "USL [kN]"),
        ("Actual bar", "USL mbar"),
        ("Actual (Hundertstel)", "USL [mm]"),
        ("Actual [mm]", "USL [mm] (inch)"),
    ] {
        assert_eq!(
            said(read([value, "Unit", "LSL", high], "", &input(), true)),
            "limit_unit_unknown",
            "{value} {high}"
        );
        // One row that is left out would be every one.
        let text = format!("Characteristic;{value};Unit;LSL;{high};Status\nBore;5.1;;1;10;OK\n");
        assert_eq!(said(csv::import(text.as_bytes(), Some(&map()), None, true, &input())), "limit_unit_unknown");
    }
    let given = Input { unit: Some("mm"), ..input() };
    let batch = read(["Actual", "Unit", "LSL", "USL (max)"], "", &given, true).unwrap();
    assert!(batch.warnings.iter().any(|w| w.0 == "unit_of_heading_unclear" && w.1.contains("USL (max)")));
    let batch = read(["Actual", "Unit", "LSL", "USL"], "mm", &input(), false).unwrap();
    assert!(batch.warnings.iter().any(|w| w.0 == "limits_in_row_unit" && w.1.contains("Unit")), "{:?}", batch.warnings);
    let many = "Characteristic;Actual (a);Unit;LSL (b);USL (c);Nominal (d);Status\nBore;5.1;mm;1;10;5;OK\n";
    let word = Input { limit_unit: Some("row"), ..input() };
    let all = map_of(&["characteristic_name", "actual", "unit", "lower_limit", "upper_limit", "nominal"]);
    let batch = csv::import(many.as_bytes(), Some(&all), None, false, &word).unwrap();
    assert!(batch.warnings.iter().any(|w| w.0 == "unit_of_heading_unclear" && w.1.contains("and 1 more")));
}

/// A report of this program and a workbook can have the unit beside each number.
#[test]
fn a_cell_that_names_its_unit_needs_no_heading() {
    let read = |row: &str| {
        let text = format!("Characteristic;Actual;LSL;USL;Status\nBore;{row};OK\n");
        said(csv::import(text.as_bytes(), None, None, false, &input()))
    };
    assert_eq!(read("5.1 mm;1 mm;10 mm"), JUDGED);
    assert_eq!(read("5.1 mm;1 mm;10"), "limit_unit_unknown");
    assert_eq!(read("5.1 mm;1;10"), "limit_unit_unknown");
}

/// Every way in which a unit gets into a table beside its headings.
#[test]
fn no_unit_beside_the_headings_is_passed_over() {
    let map_of = |header: bool, columns: &str| {
        let columns: Vec<String> = columns
            .split(' ')
            .enumerate()
            .filter(|(_, f)| *f != "-")
            .map(|(i, f)| format!(r#"{{"field":"{f}","index":{i},"required":false}}"#))
            .collect();
        let text = format!(
            r#"{{"schema":"colmap@1","id":"m","version":"1.0.0","layout":"long","dialect":{{"delimiter":"semicolon","decimal_mark":".","header":{header},"quote":"rfc4180","encoding":"utf-8"}},"columns":[{}]}}"#,
            columns.join(",")
        );
        load_user_map_bytes(text.as_bytes()).unwrap()
    };
    const ALL: &str = "characteristic_name actual unit lower_limit upper_limit status";
    let word = |limit_unit, unit| Input { limit_unit, unit, ..input() };
    let mapped = |header, columns: &str, text: &str, input: &Input<'_>| {
        said(csv::import(text.as_bytes(), Some(&map_of(header, columns)), None, false, input))
    };
    let shown = |text: &str, input: &Input<'_>| said(csv::import(text.as_bytes(), None, None, false, input));
    let mut wrong = Vec::new();
    let mut is = |what: &str, got: String, want: &str| {
        if got != want {
            wrong.push(format!("{what}: {got}, not {want}"));
        }
    };
    // Limits without a heading.
    let row = "Bore;5.1;mm;1;10;OK\n";
    is("no headings", mapped(false, ALL, row, &input()), JUDGED);
    is("no headings, um", mapped(false, ALL, row, &word(Some("um"), None)), "unit_not_of_heading");
    let blank = "Characteristic;Actual [mm];Unit;;;Status\nBore;5.1;;1;10;OK\n";
    is("blank headings", mapped(true, ALL, blank, &input()), "limit_unit_unknown");
    is("blank headings, um", mapped(true, ALL, blank, &word(Some("um"), None)), "unit_not_of_heading");
    // The unit of the limits is not that of a value that names none.
    let silent = "Characteristic;Actual;Unit;LSL [mm];USL [mm];Status\nBore;5.1;;1;10;OK\n";
    for (limits, unit, want) in [
        (None, None, "value_unit_unknown"),
        (Some("mm"), None, "value_unit_unknown"),
        (Some("row"), None, "value_unit_unknown"),
        (None, Some("mm"), JUDGED),
    ] {
        is("silent value", shown(silent, &word(limits, unit)), want);
        is("silent value, map", mapped(true, ALL, silent, &word(limits, unit)), want);
    }
    is(
        "no column of units",
        shown("Characteristic;Actual;LSL [mm];USL [mm];Status\nBore;5.1;1;10;OK\n", &input()),
        "value_unit_unknown",
    );
    let given = word(None, Some("mm"));
    is("no column, given", shown("Characteristic;Actual;LSL [mm];USL [mm];Status\nBore;5.1;1;10;OK\n", &given), JUDGED);
    let odd = "Characteristic;Actual (Hundertstel);Unit;LSL;USL;Status\nBore;5.1;;1;10;OK\n";
    is("odd value", mapped(true, ALL, odd, &word(Some("mm"), None)), "value_unit_unknown");
    is("odd value, row", mapped(true, ALL, odd, &word(Some("row"), None)), JUDGED);
    // One row says nothing among others that do. A `-` says that there is none.
    let two = |unit: &str| {
        format!("Characteristic;Actual;Unit;LSL;USL;Status\nPin;5.1;mm;1;10;OK\nBore;5.1;{unit};1;10;OK\n")
    };
    is("a row without a unit", shown(&two(""), &input()), "value_unit_unknown");
    is("a row with none", shown(&two("-"), &input()), JUDGED);
    is("a row in another", shown(&two("deg"), &input()), JUDGED);
    let left_out = csv::import(two("").as_bytes(), None, None, true, &input()).unwrap();
    assert_eq!((left_out.transcription.results().len(), left_out.dropped.len()), (1, 1));
    // Lines above the table.
    let table = "Characteristic;Actual;LSL;USL;Status\nBore;5.1;1;10;OK\n";
    let with_unit = "Characteristic;Actual;Unit;LSL;USL;Status\nBore;5.1;mm;1;10;OK\n";
    for above in ["", "Units: mm\n", "Units;mm\n", "Report;7\n", "Probe: 3 mm\n", "Units: mm\nUnits: deg\n"] {
        is(above, shown(&format!("{above}{table}"), &input()), JUDGED);
    }
    for above in [
        "Units;mm;um;um\n",
        "Values;mm;Limits;um\n",
        "Limits: um\n",
        "Units: mm\nLimits [um]\n",
        "Units: mm\nLimits in inch\n",
        "All limits in inch\n",
        "Units: mm\nLimits;um\n",
    ] {
        is(above, shown(&format!("{above}{table}"), &input()), "limit_unit_unknown");
        is(above, shown(&format!("{above}{with_unit}"), &input()), "limit_unit_unknown");
        is(above, shown(&format!("{above}{with_unit}"), &word(Some("mm"), None)), JUDGED);
    }
    // Other columns of units.
    for table in [
        "Characteristic;Actual;Unit;LSL;USL;Limit unit;Status\nBore;5.1;mm;1;10;um;OK\n",
        "Characteristic;Actual;Unit;LSL;Unit;USL;Unit;Status\nBore;5.1;mm;1;um;10;um;OK\n",
    ] {
        is(table, shown(table, &input()), "limit_unit_unknown");
    }
    let second = "actual characteristic_name unit lower_limit upper_limit - status";
    let table = "Actual;Characteristic;Unit;LSL;USL;Unit;Status\n5.1;Bore;mm;1;10;um;OK\n";
    is("a second column", mapped(true, second, table, &input()), "limit_unit_unknown");
    is(
        "a second column, no headings",
        mapped(false, second, "5.1;Bore;mm;1;10;um;OK\n", &input()),
        "limit_unit_unknown",
    );
    // An angle by its name gets no length, and its limits are held against its value all the same.
    for name in ["Winkelhebel Laenge", "Angle 1"] {
        let bare = format!("Characteristic;Actual [mm];LSL;USL;Status\n{name};5.1;1;10;OK\n");
        is(name, shown(&bare, &input()), "limit_unit_unknown");
        is(name, shown(&bare, &word(Some("um"), None)), "unit_not_of_heading");
        is(name, shown(&bare, &word(Some("mm"), None)), JUDGED);
        let limits = silent.replace("Bore", name);
        is(name, shown(&limits, &word(None, Some("in"))), "unit_not_of_heading");
    }
    // Nominals like limits.
    let nominal = |head: &str| format!("Characteristic;Actual [mm];{head}\nBore;5.1;5\n");
    is("nominal", shown(&nominal("Nominal"), &input()), "limit_unit_unknown");
    is("nominal in inch", shown(&nominal("Nominal"), &word(Some("inch"), None)), "unit_not_of_heading");
    is("nominal [mm]", shown(&nominal("Nominal [mm]"), &input()), "NOT_DECIDABLE UNDECIDABLE");
    // Other headings further down, with rows left out.
    let again = "Characteristic;Actual;Unit;LSL [mm];USL [mm];Status\nBore;5.1;mm;1;10;OK\n\
                 Characteristic;Actual;Unit;LSL [um];USL [um];Status\nPin;5.1;mm;1;10;OK\n";
    is("headings again", said(csv::import(again.as_bytes(), Some(&map()), None, true, &input())), "headings_unclear");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The refusal names the word that is right for most tables, and the one word is enough.
#[test]
fn the_word_that_is_proposed_is_enough() {
    for (table, word) in [
        ("Characteristic;Actual [mm];LSL;USL;Status\nBore;5.1;1;10;OK\n", "--limit-unit mm"),
        ("Characteristic;Actual;Unit;LSL (max);USL;Status\nBore;5.1;mm;1;10;OK\nA;5;deg;1;10;OK\n", "--limit-unit row"),
        ("Characteristic;Wert 1;Unit;LSL;USL;Status\nBore;5.1;;1;10;OK\n", "--limit-unit row"),
        ("Characteristic;Actual;Unit;LSL [mm];USL [mm];Status\nBore;5.1;;1;10;OK\n", "--unit mm"),
        ("Characteristic;Actual;LSL [mm];USL [mm];Status\nBore;5.1;1;10;OK\n", "--unit mm"),
    ] {
        let mapped = table.contains("(max)") || table.contains("Wert 1");
        let map = mapped.then(map);
        let read = |input: &Input<'_>| csv::import(table.as_bytes(), map.as_ref(), None, false, input);
        let error = read(&input()).err().unwrap();
        let (_, said) = error.column.rsplit_once(fid_io_res::exchange::SAY).unwrap();
        assert_eq!(said, word, "{error:?}");
        let (key, value) = word.split_once(' ').unwrap();
        let input = match key {
            "--unit" => Input { unit: Some(value), ..input() },
            _ => Input { limit_unit: Some(value), ..input() },
        };
        assert!(read(&input).is_ok(), "{table}");
    }
    let table = "Characteristic;Actual;Unit;LSL (max);USL;Status\nBore;5.1;mm;1;10;OK\nA;5;deg;1;10;OK\n";
    let error = csv::import(table.as_bytes(), Some(&map()), None, false, &Input { limit_unit: Some("mm"), ..input() });
    assert!(error.err().unwrap().column.contains("--limit-unit row"));
    for word in ["ROW", "Row", "MM"] {
        let table = table.replace("deg", "mm");
        let input = Input { limit_unit: Some(word), ..input() };
        assert!(csv::import(table.as_bytes(), Some(&map()), None, false, &input).is_ok(), "{word}");
    }
}

/// The words behind `Say it with`, put into the input.
fn answered<'a>(error: &'a Error, input: &Input<'a>) -> Option<Input<'a>> {
    let (_, words) = error.column.rsplit_once(fid_io_res::exchange::SAY)?;
    let mut input = Input { by_id: BTreeSet::new(), by_name: BTreeMap::new(), ..*input };
    for word in words.split("--").skip(1) {
        match word.split_once(' ').unwrap() {
            ("limit-unit", unit) => input.limit_unit = Some(unit.trim()),
            ("unit", unit) => input.unit = Some(unit.trim()),
            other => unreachable!("{other:?}"),
        }
    }
    Some(input)
}

/// A person is asked once about a table, whatever is unclear in it, and the words that are shown are enough.
#[test]
fn one_answer_is_enough_for_any_table() {
    let mut seed = 7_u64;
    let mut pick = |n: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(seed >> 33).unwrap() % n
    };
    let (mut asked, mut unanswered) = (0, 0);
    for _ in 0..6000 {
        let of = |name: &str, n: usize| {
            let forms = ["", "", "", " [mm]", " (max)", " [um]", " in mm"];
            format!("{name}{}", forms[n])
        };
        let head = [of("Actual", pick(5)), of("Nominal", pick(7)), of("LSL", pick(7)), of("USL", pick(7))];
        let above = ["", "", "", "", "Units: mm\n", "Limits: um\n", "Rev: A;Shift: N\n", "Report in mm\n"][pick(8)];
        let mapped = above.is_empty() && pick(2) == 0;
        let units =
            [["mm", "mm", "mm", "", "", "-", "deg", "um"], ["N", "N", "", "kN", "-", "mm", "NM", "inch"]][pick(2)];
        let most = 1 + pick(units.len());
        let mut text = format!("{above}Characteristic;{};Unit;{};{};{};Status\n", head[0], head[1], head[2], head[3]);
        for i in 0..=pick(5) {
            let some = |s: &str, n: usize| if n == 0 { String::new() } else { s.to_owned() };
            let (nominal, low, high) = (some("5.0", pick(3)), some("1.5", pick(3)), some("9.5", pick(4)));
            text.push_str(&format!("C{i};5.1;{};{nominal};{low};{high};OK\n", units[pick(most)]));
        }
        let fields = "characteristic_name actual unit nominal lower_limit upper_limit status";
        let columns: Vec<String> = fields
            .split(' ')
            .enumerate()
            .map(|(i, f)| format!(r#"{{"field":"{f}","index":{i},"required":false}}"#))
            .collect();
        let map = format!(
            r#"{{"schema":"colmap@1","id":"m","version":"1.0.0","layout":"long","dialect":{{"delimiter":"semicolon","decimal_mark":".","header":true,"quote":"rfc4180","encoding":"utf-8"}},"columns":[{}]}}"#,
            columns.join(",")
        );
        let map = mapped.then(|| load_user_map_bytes(map.as_bytes()).unwrap());
        let read = |input: &Input<'_>| csv::import(text.as_bytes(), map.as_ref(), None, false, input);
        let asks = |e: &Error| ["limit_unit_unknown", "value_unit_unknown"].contains(&e.code);
        let Err(error) = read(&input()) else { continue };
        if !asks(&error) {
            continue;
        }
        asked += 1;
        assert!(error.column.lines().all(|line| line.chars().count() <= 256), "{error:?}");
        let Some(input) = answered(&error, &input()) else {
            unanswered += 1;
            continue;
        };
        if let Err(second) = read(&input) {
            assert!(!asks(&second), "{text}\n{error:?}\n{second:?}");
        }
    }
    assert!(asked > 1000 && unanswered < asked / 2, "{asked} {unanswered}");
}

/// What a person said of the limits of one table counts for the next one with the same headings, and never against
/// what the next file says itself.
#[test]
fn the_word_is_remembered() {
    let table = |above: &str, unit: &str, value: &str| {
        format!("{above}Characteristic;Actual [mm];Unit;LSL;USL;Status\nBore;{value};{unit};1;10;OK\n")
    };
    let first = table("", "", "5.1");
    let word = Input { limit_unit: Some("mm"), ..input() };
    let shown = csv::import(first.as_bytes(), None, None, false, &word).unwrap().shown.unwrap();
    assert!(shown.reading.to_string().ends_with(",all=mm,limits=mm"), "{}", shown.reading);
    // The reading stores it without the word, and it is offered for the table of the next week.
    assert_eq!(said(csv::read(first.as_bytes(), csv::How::Reading(&shown.reading), None, false, &input())), JUDGED);
    let earlier = [shown.reading.clone()];
    let next = |text: &str| csv::read(text.as_bytes(), csv::How::Show(&earlier), None, false, &input());
    let batch = next(&table("", "", "5.2")).unwrap();
    assert!(
        batch.warnings.iter().any(|w| w.0 == "limits_as_before" && w.1.contains("read in mm")),
        "{:?}",
        batch.warnings
    );
    assert_eq!(batch.shown.unwrap().reading.limits.as_deref(), Some("mm"));
    assert_eq!(said(next(&table("Limits: um\n", "", "5.2"))), "limit_unit_unknown");
    assert_eq!(said(next(&first.replace("[mm]", "[um]"))), "limit_unit_unknown");
    // A reading for every table with these headings is held against the lines of each.
    let any = Reading { file: None, ..shown.reading.clone() };
    let by = |text: &str| said(csv::read(text.as_bytes(), csv::How::Reading(&any), None, false, &input()));
    assert_eq!(
        (by(&table("", "", "5.2")), by(&table("Limits: um\n", "", "5.2"))),
        (JUDGED.into(), "limit_unit_unknown".into())
    );

    // By a map: with the same map and the same headings.
    let odd =
        |head: &str, unit: &str| format!("Characteristic;Actual;Unit;LSL;{head};Status\nBore;5.1;{unit};1;10;OK\n");
    let batch = csv::import(odd("USL (max)", "mm").as_bytes(), Some(&map()), None, false, &word).unwrap();
    let (headings, word) = batch.limits_said.unwrap();
    let known = [EarlierLimits { map: map().identity().digest.as_str().to_owned(), headings, word }];
    let later = Input { earlier_limits: &known, ..input() };
    let of = |text: &str| said(csv::import(text.as_bytes(), Some(&map()), None, false, &later));
    assert_eq!(of(&odd("USL (max)", "mm").replace("5.1", "5.3")), JUDGED);
    assert_eq!(of(&odd("USL (max)", "um")), "unit_not_of_heading");
    assert_eq!(of(&odd("USL (inch)x", "mm")), "limit_unit_unknown");
    let other = [EarlierLimits { map: "sha256:0".to_owned(), ..known[0].clone() }];
    let text = odd("USL (max)", "mm");
    let other = Input { earlier_limits: &other, ..input() };
    assert_eq!(said(csv::import(text.as_bytes(), Some(&map()), None, false, &other)), "limit_unit_unknown");
}

/// The second round of a review: a unit is a matter wherever it stands, if it measures the same in another size.
#[test]
fn a_unit_anywhere_is_held_against_the_rows() {
    let shown = |text: &str, input: &Input<'_>| said(csv::import(text.as_bytes(), None, None, false, input));
    let table = |above: &str, unit: &str, below: &str| {
        format!("{above}Characteristic;Actual;Unit;LSL;USL;Status\nBore;5.1;{unit};1;10;OK\n{below}")
    };
    let given = Input { unit: Some("mm"), ..input() };
    let mut wrong = Vec::new();
    let mut is = |what: &str, got: String, want: &str| {
        if got != want {
            wrong.push(format!("{what:?}: {got}, not {want}"));
        }
    };
    for (above, unit) in [
        ("Limits: kN\n", "N"),
        ("Limits [kN]\n", "N"),
        ("Units;N;kN;kN\n", "N"),
        ("Limits: 1/100 mm\n", "mm"),
        ("Limits um\n", "mm"),
        ("Limits [um] abs\n", "mm"),
        ("Limits: um (abs)\n", "mm"),
        ("Unit;MPa;Limits: kPa\n", "MPa"),
    ] {
        is(above, shown(&table(above, unit, ""), &input()), "limit_unit_unknown");
        is(above, shown(&table(above, unit, ""), &Input { limit_unit: Some(unit), ..input() }), JUDGED);
        // Below the table some of them are no remark but a row that cannot be read.
        let below = shown(&table("", unit, above), &input());
        is(above, if below == "malformed" { "limit_unit_unknown".into() } else { below }, "limit_unit_unknown");
    }
    for above in ["Limits: um\n", "Units: mm\nLimits: um\n"] {
        is(above, shown(&table(above, "mm", ""), &given), "limit_unit_unknown");
        let bare = format!("{above}Characteristic;Actual;LSL;USL;Status\nBore;5.1;1;10;OK\n");
        is(above, shown(&bare, &given), "limit_unit_unknown");
    }
    // What is no matter is not asked about.
    for (above, unit) in [
        ("Rev: A;Shift: N;Report in mm\n", "mm"),
        ("Drawing (mm)\n", "mm"),
        ("Units;mm;mm;mm\n", "mm"),
        ("Units: mm / deg\n", "deg"),
        ("Probe: 3 mm;Temp: 20 \u{b0}C;Raum: 3\n", "um"),
        ("ISO 2768-m;Teil um die Achse\n", "mm"),
        ("Machine: M;Max: 5\n", "N"),
    ] {
        is(above, shown(&table(above, unit, ""), &input()), JUDGED);
    }
    // Columns of units, row by row.
    let beside = |rows: &str| format!("Characteristic;Actual;Unit;LSL;USL;Limit unit;Status\n{rows}");
    is("same", shown(&beside("A;5.1;mm;1;10;mm;OK\nB;5.1;um;1;10;um;OK\n"), &input()), JUDGED);
    is("other", shown(&beside("A;5.1;mm;1;10;mm;OK\nB;5.1;um;1;10;mm;OK\n"), &input()), "limit_unit_unknown");
    is("kN", shown(&beside("A;5.1;N;1;10;kN;OK\n"), &input()), "limit_unit_unknown");
    is("part", shown(&beside("A;5.1;mm;1;10;1/100 mm;OK\n"), &input()), "limit_unit_unknown");
    is("given", shown(&beside("A;5.1;mm;1;10;um;OK\n"), &given), "limit_unit_unknown");
    // A unit in the cells of one row.
    is(
        "cells",
        shown("Characteristic;Actual;LSL;USL;Status\nA;5.1 mm;1 mm;10 mm;OK\nB;5.1;1;10;OK\n", &input()),
        "value_unit_unknown",
    );
    // A row of units below the headings, or other headings, with bad rows left out.
    for second in [";mm;;um;um;\n", "Pos;Wert 1;E;UGW [um];OGW [um];S\n"] {
        let text = table("", "mm", "").replacen("Status\n", &format!("Status\n{second}"), 1);
        for map in [None, Some(map())] {
            is(second, said(csv::import(text.as_bytes(), map.as_ref(), None, true, &input())), "limit_unit_unknown");
        }
    }
    // What is remembered: `row` gives no unit to a row without one, and mN is not MN.
    let word = |word: &str, headings: &str| EarlierLimits {
        map: map().identity().digest.as_str().to_owned(),
        headings: headings.to_owned(),
        word: word.to_owned(),
    };
    let by_map = |text: &str, input: &Input<'_>| csv::import(text.as_bytes(), Some(&map()), None, false, input);
    let head = "Characteristic;Actual;Unit;LSL (max);USL;Status\n";
    let first = format!("{head}A;5.1;mm;1;10;OK\nB;5;deg;1;10;OK\n");
    let said_row = by_map(&first, &Input { limit_unit: Some("row"), ..input() }).unwrap().limits_said.unwrap();
    let known = [word("row", &said_row.0)];
    let second = format!("{head}A;5.1;mm;1;10;OK\nB;5.1;;1;10;OK\n");
    is("row", said(by_map(&second, &Input { earlier_limits: &known, ..input() })), "value_unit_unknown");
    is("row now", said(by_map(&second, &Input { limit_unit: Some("row"), ..input() })), "value_unit_unknown");
    let force =
        |unit: &str, row: &str| format!("Characteristic;Actual;Unit;LSL;USL [{unit}];Status\nA;5.1;{row};1;10;OK\n");
    let first = by_map(&force("mN", "mN"), &Input { limit_unit: Some("mN"), ..input() }).unwrap().limits_said.unwrap();
    let known = [word("mN", &first.0)];
    let later = Input { earlier_limits: &known, ..input() };
    is("mN", said(by_map(&force("mN", "mN"), &later)), JUDGED);
    is("MN", said(by_map(&force("MN", "mN"), &later)), "limit_unit_unknown");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The third round: many lines, headings that name another size, and measurements that are no units.
#[test]
fn what_names_a_unit_is_counted_once_and_a_measurement_is_none() {
    let mut wrong = Vec::new();
    let mut is = |what: &str, got: String, want: &str| {
        if got != want {
            wrong.push(format!("{what:?}: {got}, not {want}"));
        }
    };
    let shown = |text: &str, input: &Input<'_>| csv::import(text.as_bytes(), None, None, false, input);
    let mapped = |text: &str, input: &Input<'_>| csv::import(text.as_bytes(), Some(&map()), None, false, input);
    let table = |above: &str, below: &str| {
        format!("{above}Characteristic;Actual;Unit;LSL;USL;Status\nBore;5.1;mm;1;10;OK\n{below}")
    };
    // The last of many lines, and more units than are kept.
    is(
        "many lines",
        said(shown(&table("", &format!("{}Limits: um\n", "Note: all in mm\n".repeat(300))), &input())),
        "limit_unit_unknown",
    );
    let forces: String =
        (1..150).map(|i| format!("Load in 1/{i} N{}", if i % 15 == 14 { "\n" } else { ";" })).collect::<String>()
            + "\n";
    // Rows as wide as the headings, or the comma between the columns would be in doubt.
    let wide = "Characteristic;Actual;Unit;LSL;USL;Status;a;b;c;d;e;f;g;h;i\nBore;5.1;mm;1;10;OK\n";
    is("many units", said(shown(&format!("{forces}{wide}"), &input())), "limit_unit_unknown");
    // A line without a number has its unit in any column.
    let text = table("", "Limits;;um;;;\n");
    is("remark", said(csv::import(text.as_bytes(), Some(&map()), None, true, &input())), "limit_unit_unknown");
    // A heading that names another size holds against the unit that is given for the rows, and no command is offered.
    let given = Input { unit: Some("mm"), ..input() };
    for (head, unit) in [("USL (\u{b5}m abs)", "mm"), ("USL [1/100 mm]", "mm"), ("USL [MN]", "mN")] {
        let text = format!("Characteristic;Actual;Unit;LSL;{head};Status\nBore;5.1;{unit};1;10;OK\n");
        is(
            head,
            said(mapped(&text, &Input { unit: given.unit.filter(|given| *given == unit), ..input() })),
            "limit_unit_unknown",
        );
        let error = mapped(&text, &input()).err().unwrap();
        assert!(
            !error.column.contains(fid_io_res::exchange::SAY) && error.column.contains("--limit-unit row"),
            "{error:?}"
        );
    }
    is(
        "no other size",
        said(mapped("Characteristic;Actual;Unit;LSL;USL (max);Status\nB;5.1;mm;1;10;OK\n", &given)),
        JUDGED,
    );
    for above in [
        "Limits in Hundertstel\n",
        "Limits in Hundertstel mm\n",
        "Limits_um\n",
        "Limits USL2 um\n",
        "Limits_in_um_abs\n",
        "Limits 'um'\n",
        "Limits in <um>\n",
    ] {
        is(above, said(shown(&table(above, ""), &input())), "limit_unit_unknown");
    }
    // Harmless.
    for above in [
        "MPE_E = 0.9 + L/350 um\n",
        "Probe 3 um\n",
        "Stylus ruby 3 mm x 50 mm\n",
        "Program: Deckel_in_Vorrichtung\n",
        "Program: Halter_um_90_Grad\n",
        "Program: Platte_m_Bohrung\n",
        "Ball R5 um\n",
        "Ball \u{d8}3 um\n",
    ] {
        is(above, said(shown(&table(above, ""), &input())), JUDGED);
    }
    for cell in ["0.1 mm", "3 um", "-0.02 mm"] {
        let text = format!("Characteristic;Actual;Unit;LSL;USL;Deviation;Status\nBore;5.1;mm;1;10;{cell};OK\n");
        is(cell, said(shown(&text, &input())), JUDGED);
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
