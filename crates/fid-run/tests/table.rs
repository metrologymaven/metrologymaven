//! AUTO.RUN.TABLE through the I/O dialect and real bracket program.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
use common::*;
use fid_io_res::csv::map::{DecimalMark, Delimiter, Dialect, LineEnding};
use fid_program::{BoundValue, Family};
use fid_run::{
    bindings_from_table, prepare_run, results_table, take_serials, BindCtx, BindingSource, ResultRow, RunFlags, Table,
};
use std::collections::BTreeMap;
fn dialect() -> Dialect {
    Dialect::new(Delimiter::Comma, DecimalMark::Point, true, LineEnding::Lf).unwrap()
}
fn read_table(csv: &str) -> Table {
    let mut records = csv.lines().map(|l| dialect().decode_record(l).unwrap());
    Table { header: records.next().unwrap(), rows: records.collect() }
}
fn fixture() -> Table {
    read_table(include_str!("../../../fixtures/tables/bracket-batch.csv"))
}
fn family() -> Family {
    Family::from_program(&bracket(), &catalogue()).unwrap()
}
#[test]
fn preserves_decimals_and_units() {
    let f = family();
    let mut t = fixture();
    let rows = bindings_from_table(&t, f.params()).unwrap();
    assert_eq!(rows.len(), 3);
    for (r, cells) in rows.iter().zip(&t.rows) {
        assert_eq!(r["hole_spacing"], BoundValue::Quantity { value: cells[0].clone(), unit: "mm".into() })
    }
    t.rows.truncate(1);
    t.header[0] = "hole_spacing".into();
    t.rows[0][0] = "4.724 in".into();
    assert_eq!(
        bindings_from_table(&t, f.params()).unwrap()[0]["hole_spacing"],
        BoundValue::Quantity { value: "4.724".into(), unit: "in".into() }
    );
    t.rows[0][0] = "120".into();
    let e = bindings_from_table(&t, f.params()).unwrap_err();
    assert_eq!(e.len(), 1);
    assert_eq!(e[0].code, "missing_unit");
}
#[test]
fn all_errors_without_partial_success() {
    let f = family();
    let t = read_table(include_str!("../../../fixtures/tables/bracket-errors.csv"));
    let e = bindings_from_table(&t, f.params()).unwrap_err();
    assert_eq!(
        e.iter().map(|x| (x.row, x.column.as_str(), x.code)).collect::<Vec<_>>(),
        vec![(2, "hole_count", "wrong_type"), (3, "scan", "missing_parameter")]
    );
    let mut t = fixture();
    t.header.push("colour".into());
    assert_eq!(bindings_from_table(&t, f.params()).unwrap_err()[0].code, "unknown_column");
    t.header.pop();
    t.header[0] = "hole_spacing [rad]".into();
    assert!(bindings_from_table(&t, f.params()).unwrap_err().iter().all(|x| x.code == "wrong_unit"));
}
#[test]
fn golden_results_are_in_batch_order() {
    let w = World::at("released");
    let cat = catalogue();
    let mut ids = Counting::default();
    let mut ctx = BindCtx { lifecycle: &w.store, catalogue: &cat, inputs: &Scans, run_ids: &mut ids };
    let t = fixture();
    let rows = bindings_from_table(&t, family().params()).unwrap();
    let records: Vec<_> = rows
        .into_iter()
        .map(|binding| {
            prepare_run(&mut ctx, identified(), BindingSource::Binding(binding), &w.alice, RunFlags::default())
                .unwrap()
                .record
        })
        .collect();
    let outputs: Vec<_> = t.rows.iter().map(|r| BTreeMap::from([("spacing".into(), r[0].clone())])).collect();
    let batch: Vec<_> = records.iter().zip(&outputs).map(|(record, results)| ResultRow { record, results }).collect();
    let results = results_table(&batch, &["spacing".into()]);
    let d = dialect();
    let csv: String = std::iter::once(&results.header)
        .chain(&results.rows)
        .map(|r| d.encode_record(&r.iter().map(String::as_str).collect::<Vec<_>>()).unwrap())
        .collect();
    assert_eq!(csv, include_str!("../../../fixtures/tables/bracket-results.csv").replace("\r\n", "\n"));
}

/// Decision D-082, point 5: the column `{serial}` is no parameter, and its errors name their cells.
#[test]
fn the_serial_column_is_taken_out() {
    let table = |header: &[&str], rows: &[&[&str]]| {
        let own = |v: &[&str]| v.iter().map(|c| (*c).to_owned()).collect::<Vec<_>>();
        Table { header: own(header), rows: rows.iter().map(|r| own(r)).collect() }
    };
    let mut t = table(&["a", "{serial}", "serial"], &[&["1", "SN-1", "x"], &["2", "", "y"], &["3"]]);
    assert_eq!(take_serials(&mut t).unwrap(), [Some("SN-1".into()), None, None]);
    assert_eq!(t, table(&["a", "serial"], &[&["1", "x"], &["2", "y"], &["3"]]));
    let mut t = table(&["a"], &[&["1"], &["2"]]);
    assert_eq!(take_serials(&mut t).unwrap(), [None, None]);
    let errors = |mut t: Table| -> Vec<(usize, String, &str)> {
        take_serials(&mut t).unwrap_err().into_iter().map(|e| (e.row, e.column, e.code)).collect()
    };
    let bad = table(&["{serial}", "a"], &[&["SN 1", "1"], &["SN-2", "1", "2"], &["CON", "1"]]);
    let want = [(1, "{serial}", "bad_serial"), (2, "3", "unknown_column"), (3, "{serial}", "bad_serial")];
    assert_eq!(errors(bad), want.map(|(row, column, code)| (row, column.to_owned(), code)));
    let twice = table(&["{serial}", "{serial}"], &[&["1", "2"]]);
    assert_eq!(errors(twice), [(0, "{serial}".to_owned(), "duplicate_column")]);
}
