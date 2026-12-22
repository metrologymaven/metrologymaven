//! Acceptance criteria of spec node IO.RES.TRANS.TABLE. The small table is written by hand and the numbers of
//! the large one come from `fixtures/io/res/trans/table/make_fixtures.py`, a reader and writer of its own.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue::{self, Arr, Null, Num, Obj, Str};
use fid_io_res::aqdef::r#in as dfq;
use fid_io_res::csv::{map::load_user_map_bytes, r#in as csv};
use fid_io_res::dmis;
use fid_io_res::exchange::Input;
use fid_io_res::trans::model::{load_rows, transcribe, SourceInfo, SourceRow, SourceStatus, Transcription};
use fid_io_res::trans::table::{Table, TableError};
use fid_project::{IdService, ReplaySource, Uuid};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const NAMESPACE: &str = "0b6f8c1e-3d2a-4f5b-9c7e-a1b2c3d4e5f6";

fn data(name: &str) -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io").join(name)).unwrap()
}

fn with_ids<T>(f: impl FnOnce(&IdService<'_>) -> T) -> T {
    let mut replay = ReplaySource::new(Vec::new());
    f(&IdService::new(Uuid::parse(NAMESPACE).unwrap(), &mut replay, &Vec::new()))
}

fn sha(bytes: &[u8]) -> Digest {
    Digest::from_bytes(fid_canon::digest_bytes(bytes).0)
}

fn bytes(table: &Table) -> Vec<u8> {
    fid_canon::to_canonical_bytes(&table.to_value().unwrap()).unwrap()
}

fn from_bytes(bytes: &[u8]) -> Result<Table, TableError> {
    Table::from_value(&fid_canon::parse(bytes).unwrap())
}

fn source(file: &str) -> SourceInfo {
    SourceInfo {
        software: "VendorX".into(),
        version: None,
        file_sha256: sha(file.as_bytes()),
        imported_at: "2026-11-17T10:00:00Z".into(),
        format: "csv".into(),
    }
}

fn transcription(rows: &[SourceRow]) -> Transcription {
    with_ids(|ids| transcribe(rows, &source("a file"), ids)).unwrap()
}

fn row(characteristic: &str, value: &str) -> SourceRow {
    SourceRow { characteristic: Some(characteristic.into()), value: Some(value.into()), ..Default::default() }
}

/// Writes the results as a table, and compares what comes back in every way there is.
fn round_trip(source: &Transcription) -> Table {
    let written = bytes(&Table::new(source).unwrap());
    let table = from_bytes(&written).unwrap();
    assert_eq!(bytes(&table), written);
    assert_eq!(table.len(), source.results().len());
    assert_eq!(table.record(), (source.record().id(), source.record().digest().unwrap()));
    with_ids(|ids| {
        let all: Vec<_> = table.results(ids).map(Result::unwrap).collect();
        assert_eq!(all, source.results());
        for (i, before) in source.results().iter().enumerate() {
            let one = table.result(i, ids).unwrap();
            assert_eq!(one, all[i]);
            assert_eq!(one.to_canonical_json().unwrap(), before.to_canonical_json().unwrap());
            assert_eq!(table.digest(i, ids).unwrap(), sha(&before.to_canonical_json().unwrap()));
            assert_eq!(table.id(i, ids).unwrap(), before.id());
        }
        assert!(table.result(table.len(), ids).is_err() && table.id(table.len(), ids).is_err());
    });
    assert_eq!(table.text("unit", table.len()), None);
    table
}

#[test]
fn every_import_comes_back_byte_for_byte() {
    let input = |unit| Input {
        project: Uuid::parse(NAMESPACE).unwrap(),
        imported_at: "2026-12-01T00:00:00Z",
        software: Some("VendorC 2"),
        version: None,
        by_id: BTreeSet::new(),
        by_name: BTreeMap::new(),
        create_missing: true,
        file: None,
        unit,
    };
    let map = load_user_map_bytes(&data("res/csv/in/user_map.json")).unwrap();
    let mut results = 0;
    let mut check = |name: &str, batch: Result<fid_io_res::exchange::Batch, _>| {
        let batch = batch.unwrap_or_else(|e: fid_io_res::exchange::Error| panic!("{name}: {e:?}"));
        assert!(!batch.transcription.results().is_empty(), "{name}");
        results += round_trip(&batch.transcription).len();
    };
    for (name, sheet, skip) in
        [("cmm_export.csv", None, false), ("missing_actual.csv", None, true), ("readings.xlsx", Some("Data"), false)]
    {
        check(name, csv::import(&data(&format!("res/csv/in/{name}")), Some(&map), sheet, skip, &input(None)));
    }
    for name in ["in/history.dfq", "in/no_software.dfq", "in/extra_fields.dfq", "out/r.golden.dfq"] {
        for unit in [None, Some("mm")] {
            let batch = dfq::import(&data(&format!("res/aqdef/{name}")), &input(unit));
            // A file that states every unit refuses that of the caller.
            if batch.as_ref().is_err_and(|e| e.code == "unit_unused") {
                continue;
            }
            check(name, batch);
        }
    }
    for name in ["twelve_results.dmo", "units_switch.dmo", "with_unknown.dmo"] {
        check(name, dmis::import(&data(&format!("dmis/out/{name}")), Some(dmis::Sizes::Deviations), &input(None)));
    }
    assert!(results > 30, "{results}");
}

#[test]
fn hostile_texts_and_every_member_come_back() {
    for name in ["rows_basic", "rows_edge"] {
        let (source, rows) = load_rows(&data(&format!("res/trans/model/{name}.json"))).unwrap();
        round_trip(&with_ids(|ids| transcribe(&rows, &source, ids)).unwrap());
    }
    let full = |i: u32| SourceRow {
        part: Some(format!("P{i}")),
        source_occurrence: Some(7 * i),
        measurand: Some(String::new()),
        unit: Some("\u{e9}\u{1}\"\\".into()),
        unit_given: i % 2 == 0,
        status: SourceStatus::Undecided,
        status_text: Some("?".into()),
        uncertainty: Some("0.1".into()),
        decision_rule: Some("r".into()),
        outcome: Some("o".into()),
        lower_limit: Some("1".into()),
        upper_limit: Some("x".into()),
        nominal: Some("2".into()),
        measured_at: Some("2026-01-01T10:00:00Z".into()),
        time_unplaced: i % 3 == 0,
        source_line: Some(9 - i),
        has_features: i == 1,
        ..row("C", "+1.50e0")
    };
    round_trip(&transcription(&[full(0), full(1), full(2), row("D", "1")]));
    // A row that the import left out makes a gap in the numbers of the rows.
    let table = round_trip(&transcription(&[row("A", "1"), row("B", "no number"), row("C", "1")]));
    assert_eq!(table.text("source_row", 1).unwrap(), "2");
    let none = round_trip(&transcription(&[]));
    assert!(none.is_empty());
}

#[test]
fn a_table_written_by_hand() {
    let hand = data("res/trans/table/small.table.json");
    let table = from_bytes(&hand).unwrap();
    assert_eq!(bytes(&table), hand);
    let Obj(expected) = fid_canon::parse(&data("res/trans/table/expected.json")).unwrap() else { panic!() };
    let Arr(rows) = &expected["small"] else { panic!() };
    assert_eq!(rows.len(), table.len());
    for (i, expected) in rows.iter().enumerate() {
        let Obj(expected) = expected else { panic!() };
        for (member, value) in expected {
            let found = match member.as_str() {
                "id" => Some(with_ids(|ids| table.id(i, ids)).unwrap().to_string()),
                _ => table.text(member, i).map(|t| t.into_owned()),
            };
            assert_eq!(found.map_or(Null, Str), *value, "{member} of row {i}");
        }
    }
    let last = with_ids(|ids| table.result(3, ids)).unwrap();
    assert!(last.as_reported().unit.is_none() && last.unit().is_some());
    assert!(last.value().is("1.0e1"));
}

#[test]
fn a_hundred_thousand_results() {
    let mut x = 1_u64;
    let rows: Vec<SourceRow> = (0..100_000_u32)
        .map(|i| {
            x = x * 48271 % 2_147_483_647;
            let digits = (x % 900_000 + 100_000).to_string();
            SourceRow {
                part: Some(format!("P{:05}", i / 8 + 1)),
                unit: Some("mm".into()),
                source_line: Some(i + 2),
                ..row(&format!("Characteristic {}", i % 8 + 1), &format!("{}.{}", &digits[..2], &digits[2..]))
            }
        })
        .collect();
    let file = source("synthetic IO.RES.TRANS.TABLE source large");
    let source = with_ids(|ids| transcribe(&rows, &file, ids)).unwrap();
    let start = std::time::Instant::now();
    let written = bytes(&Table::new(&source).unwrap());
    let wrote = start.elapsed();
    let table = from_bytes(&written).unwrap();
    println!("{} bytes, written in {wrote:?}, read in {:?}", written.len(), start.elapsed() - wrote);
    assert!(written.len() <= 4 << 20);
    let lines: String = with_ids(|ids| {
        let line = |i| {
            let (value, line) = (table.text("value", i).unwrap(), table.text("source_line", i).unwrap());
            format!("{} {value} {line}\n", table.id(i, ids).unwrap())
        };
        (0..table.len()).map(line).collect()
    });
    let Obj(expected) = fid_canon::parse(&data("res/trans/table/expected.json")).unwrap() else { panic!() };
    let Obj(large) = &expected["large"] else { panic!() };
    assert_eq!(large["bytes"], Num(written.len() as f64));
    assert_eq!(large["sha256"], Str(sha(&written).to_string()));
    assert_eq!(large["lines_sha256"], Str(sha(lines.as_bytes()).to_string()));
    with_ids(|ids| assert!(table.results(ids).map(Result::unwrap).eq(source.results().iter().cloned())));
}

/// The value at a path of member names.
fn at<'a>(value: &'a mut CValue, path: &[&str]) -> &'a mut CValue {
    path.iter().fold(value, |v, key| {
        let Obj(o) = v else { panic!("{key}") };
        o.get_mut(*key).unwrap()
    })
}

fn list(items: &[&str]) -> CValue {
    Arr(items.iter().map(|s| Str((*s).into())).collect())
}

fn column(pairs: &[(&str, CValue)]) -> CValue {
    Obj(pairs.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect())
}

#[test]
fn a_changed_table_is_refused_with_its_reason() {
    let small = fid_canon::parse(&data("res/trans/table/small.table.json")).unwrap();
    let of = |of: &[f64], texts: &[&str]| {
        column(&[("of", Arr(of.iter().map(|n| Num(*n)).collect())), ("texts", list(texts))])
    };
    let (a, b) = ("Diameter of the bore A", "Diameter of the bore B");
    let all = |v: CValue| column(&[("all", v)]);
    let text = |s: &str| Str(s.into());
    let no_length = "the column has not as many rows as the table";
    let no_form = "the column does not have the form for its values";
    let no_value = "a value is not one that this member can have";
    let no_index = "an index points at no text";
    let cases: Vec<(&str, CValue, &str)> = vec![
        // Lengths.
        ("value", column(&[("each", list(&["1", "2", "3"]))]), no_length),
        ("characteristic", of(&[0.0, 1.0, 0.0], &[a, b]), no_length),
        // Indices.
        ("characteristic", of(&[0.0, 1.0, 0.0, 2.0], &[a, b]), no_index),
        ("characteristic", of(&[0.0, 1.0, 0.0, -1.0], &[a, b]), no_index),
        ("characteristic", of(&[0.0, 1.0, 0.0, 0.5], &[a, b]), no_index),
        ("characteristic", of(&[0.0, 1.0, 0.0, f64::MAX], &[a, b]), no_index),
        // Texts: not used, twice, in another order.
        ("characteristic", of(&[0.0, 1.0, 0.0, 1.0], &[a, b, "c"]), no_form),
        ("characteristic", of(&[0.0, 1.0, 0.0, 1.0], &[a, a]), no_form),
        ("characteristic", of(&[1.0, 0.0, 1.0, 0.0], &[a, b]), no_form),
        // Another form than the writer's.
        ("characteristic", column(&[("each", list(&[a, b, a, b]))]), no_form),
        ("unit", column(&[("each", list(&["mm", "mm", "mm", "mm"]))]), no_form),
        ("source_row", column(&[("each", list(&["0", "1", "2", "3"]))]), no_form),
        ("part", of(&[0.0, 0.0, 1.0, 1.0], &["1", "2"]), no_form),
        // Values that the member cannot have.
        ("value", column(&[("each", list(&["1", "2", "3", "0,4"]))]), no_value),
        ("value", all(Null), no_value),
        ("characteristic", all(Null), no_value),
        ("part", all(text(" ")), no_value),
        ("source_row", column(&[("from", text("18446744073709551614"))]), no_value),
        ("source_line", column(&[("from", text("4294967293"))]), no_value),
        ("source_line", column(&[("each", list(&["1", "2", "3", "04"]))]), no_value),
        ("source_line", column(&[("from", text("02"))]), "it does not begin with a whole number"),
        ("unit_given", all(text("yes")), no_value),
        ("evaluation_basis", all(text("points")), no_value),
        ("outcome", all(text("PASS")), no_value),
        ("side", all(text("OUTSIDE")), no_value),
        ("reason", all(text("other")), no_value),
        ("unit", all(text(&"x".repeat(4097))), no_value),
        ("unit", all(Num(1.0)), "a value is neither a text nor null"),
        ("unit", column(&[("each", text("mm"))]), "a list is expected"),
        // Not a column.
        ("unit", text("mm"), "a column is not an object"),
        ("unit", column(&[]), "the form of a column is not known"),
        ("unit", column(&[("some", Null)]), "the form of a column is not known"),
        ("unit", column(&[("all", Null), ("each", list(&[]))]), "the form of a column is not known"),
        // Rows that do not go together.
        ("characteristic", all(text(a)), "two rows are the same result"),
        ("reason", all(Null), "it does not fit the outcome"),
        ("reason", all(text("no_source_status")), "it does not fit the outcome"),
    ];
    for (member, changed, why) in cases {
        let mut table = small.clone();
        *at(&mut table, &["columns", member]) = changed.clone();
        assert_eq!(Table::from_value(&table), Err(TableError::Malformed(member, why)), "{member}: {changed:?}");
    }
    // Two parts that differ only in case and blanks are one.
    let mut table = small.clone();
    *at(&mut table, &["columns", "part"]) = column(&[("each", list(&["a", "b", "A ", "c"]))]);
    assert_eq!(Table::from_value(&table), Err(TableError::Malformed("characteristic", "two rows are the same result")));

    let changes: Vec<(&str, &[&str], CValue)> = vec![
        ("schema", &["schema"], text("transcribed-table@2")),
        ("file_sha256", &["file_sha256"], text("sha256:12")),
        ("record", &["record", "digest"], Null),
        ("record", &["record", "id"], text("1")),
        ("record", &["record"], Null),
        ("rows", &["rows"], Num(4.5)),
        ("rows", &["rows"], Num(-1.0)),
        ("rows", &["rows"], text("4")),
        ("uncertainty", &["uncertainty"], Null),
        ("uncertainty", &["uncertainty", "class"], text("UEC-3")),
        ("columns", &["columns"], Null),
    ];
    for (member, path, changed) in changes {
        let mut table = small.clone();
        *at(&mut table, path) = changed;
        let error = Table::from_value(&table).unwrap_err();
        assert!(matches!(&error, TableError::Malformed(m, _) if *m == member), "{member}: {error}");
        assert_eq!(error.code(), "table_malformed");
    }
    // A member too many, one too few and one with another name.
    for (away, new) in [(None, Some("id")), (Some("unit"), None), (Some("unit"), Some("Unit"))] {
        let mut table = small.clone();
        let Obj(columns) = at(&mut table, &["columns"]) else { panic!() };
        away.map(|member| columns.remove(member));
        new.map(|member| columns.insert(member.into(), column(&[("all", Null)])));
        assert_eq!(Table::from_value(&table).unwrap_err().code(), "table_malformed");
    }
    for value in [Null, column(&[]), Arr(vec![])] {
        assert_eq!(Table::from_value(&value).unwrap_err().code(), "table_malformed");
    }
}

#[test]
fn a_table_that_would_grow_too_large_is_refused_first() {
    let small = fid_canon::parse(&data("res/trans/table/small.table.json")).unwrap();
    // 20 kB: 10 000 rows, and each would have five texts of 4 kB.
    let mut table = small.clone();
    *at(&mut table, &["rows"]) = Num(10_000.0);
    let long = "x".repeat(4000);
    for member in ["unit", "measurand", "as_reported.status", "as_reported.outcome", "characteristic"] {
        *at(&mut table, &["columns", member]) = column(&[("all", Str(long.clone()))]);
    }
    *at(&mut table, &["columns", "source_occurrence"]) = column(&[("from", Str("0".into()))]);
    for (member, value) in [("part", Null), ("value", Str("1".into())), ("side", Str("INSIDE".into()))] {
        *at(&mut table, &["columns", member]) = column(&[("all", value)]);
    }
    for (member, value) in [("outcome", "NOT_DECIDABLE"), ("reason", "no_source_status")] {
        *at(&mut table, &["columns", member]) = column(&[("all", Str(value.into()))]);
    }
    assert!(fid_canon::to_canonical_bytes(&table).unwrap().len() < 23_000);
    let start = std::time::Instant::now();
    assert_eq!(Table::from_value(&table), Err(TableError::TooLarge));
    assert!(start.elapsed().as_millis() < 200);
    assert_eq!(TableError::TooLarge.code(), "table_too_large");
    // The same table with 1 000 rows is a good one.
    *at(&mut table, &["rows"]) = Num(1_000.0);
    assert_eq!(Table::from_value(&table).unwrap().len(), 1_000);

    *at(&mut table, &["rows"]) = Num(1_048_577.0);
    assert_eq!(Table::from_value(&table), Err(TableError::TooLarge));
    *at(&mut table, &["rows"]) = Num(f64::MAX);
    assert!(Table::from_value(&table).is_err());
}

/// Whatever is changed in a table: it is refused, or it is the one form of its rows.
#[test]
fn a_damaged_table_is_refused_or_in_its_only_form() {
    let whole = data("res/trans/table/small.table.json");
    let mut x = 1_u64;
    let mut next = |below: usize| {
        x = x * 48271 % 2_147_483_647;
        x as usize % below
    };
    let (mut parsed, mut read) = (0, 0);
    for _ in 0..40_000 {
        let mut bytes = whole.clone();
        let place = next(bytes.len());
        match next(3) {
            0 => bytes[place] = b"0123456789,\"[]{}aA .-e"[next(22)],
            1 => drop(bytes.remove(place)),
            // Two pieces change places, so that names, texts and numbers meet that fit elsewhere.
            _ => {
                let other = next(bytes.len());
                let length = next(12).min(bytes.len() - place.max(other));
                (0..length).for_each(|i| bytes.swap(place + i, other + i));
            }
        }
        let Ok(value) = fid_canon::parse(&bytes) else { continue };
        parsed += 1;
        let Ok(table) = Table::from_value(&value) else { continue };
        read += 1;
        assert_eq!(table.to_value().unwrap(), value);
        with_ids(|ids| assert_eq!(table.results(ids).filter(Result::is_ok).count(), table.len()));
    }
    assert!(parsed > 5_000 && read > 500, "{parsed} {read}");
}
