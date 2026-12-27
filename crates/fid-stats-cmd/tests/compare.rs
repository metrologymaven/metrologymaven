//! RPT.STATS.CMP.STEP and RPT.STATS.CMP.DIFF. Start with materialised readings,
//! without a project writer, evaluation engine or record journal.
#![allow(clippy::unwrap_used, clippy::panic)]

use fid_canon::{to_canonical_bytes, CValue};
use fid_stats_cmd::compare::{
    compare_existing_reference_json, compare_json, compare_parts, compare_reference, compare_reference_json,
    step_dataset, step_json, CmpValue, CompareError, Move, PieceCursor,
};
use fid_stats_cmd::dataset::{Candidate, Column, Materialised, Reading};
use std::collections::BTreeMap;

fn reading(record: &str, run: &str, value: f64) -> Reading {
    Reading::new(record, "P", run, value, "length", "mm")
}

fn column(id: &str, entries: Vec<Reading>) -> Column {
    let mut c = Column::new(id, "length", "mm");
    c.entries = entries;
    c
}

fn three_parts() -> Materialised {
    let csv = include_str!("../../../fixtures/rpt/stats/three_part_run/values.csv");
    let mut columns = BTreeMap::new();
    for line in csv.lines().skip(1) {
        let [record, run, sequence, id, value, outcome]: [&str; 6] =
            line.split(',').collect::<Vec<_>>().try_into().unwrap();
        if outcome == "NOT_DECIDABLE" {
            continue;
        }
        let mut entry = reading(record, run, value.parse().unwrap());
        entry.key = (sequence.parse().unwrap(), 0);
        entry.outcome = outcome.into();
        columns.entry(id).or_insert_with(|| column(id, vec![])).entries.push(entry);
    }
    for c in columns.values_mut() {
        c.entries.sort_by_key(|e| e.key);
    }
    let mut data = Materialised::from_columns(columns.into_values().collect());
    data.digest = fid_types::Digest::from_bytes([0x42; 32]);
    data
}

fn field<'a>(object: &'a CValue, key: &str) -> &'a CValue {
    let CValue::Obj(map) = object else { panic!("expected an object") };
    &map[key]
}

fn rows(object: &CValue) -> &[CValue] {
    let CValue::Arr(rows) = field(object, "rows") else { panic!("expected rows") };
    rows
}

#[test]
fn stepping_returns_the_stored_entries_without_mutation_or_wrapping() {
    let data = three_parts();
    let before = data.digest;
    let first = step_dataset(&data, None, Move::First).unwrap();
    let second = step_dataset(&data, Some("P/r1"), Move::Next).unwrap();
    let last = step_dataset(&data, None, Move::Last).unwrap();
    for (i, view) in [(1, &first), (2, &second), (3, &last)] {
        assert_eq!(view.piece, ("P".into(), format!("r{i}")));
        assert_eq!((view.position, view.count, view.at_bound), (i, 3, false));
        assert_eq!(view.rows.len(), if i == 2 { 4 } else { 5 });
        for (index, row) in view.rows.iter().enumerate() {
            let j = index + 1;
            assert_eq!(row.characteristic, format!("C{j}"));
            assert_eq!(row.record, format!("rec-{i}-{j}"));
            assert_eq!(row.value.to_bits(), (10. * j as f64 + f64::from(i)).to_bits());
            assert_eq!(row.outcome, "CONFORMS");
        }
    }
    assert_eq!(step_dataset(&data, None, Move::Piece("r2")).unwrap(), second);
    assert_eq!(step_dataset(&data, Some("r3"), Move::Prev).unwrap(), second);
    for (run, mv, position) in [("r1", "prev", 1.), ("r3", "NEXT", 3.)] {
        let view = step_json(&data, Some(run), mv).unwrap();
        assert_eq!(field(&view, "status"), &CValue::Str("AT_BOUND".into()));
        assert_eq!(field(&view, "at_bound"), &CValue::Bool(true));
        assert_eq!(field(&view, "position"), &CValue::Num(position));
    }
    assert_eq!(data.digest, before);
    assert_eq!(step_dataset(&data, None, Move::First).unwrap(), first);
}

#[test]
fn cursor_uses_the_earliest_key_across_columns_then_record_bytes() {
    let mut late = reading("a", "r1", 3.);
    late.key = (2, 0);
    let mut early = reading("c", "r1", -0.);
    early.key = (1, 0);
    early.outcome = "NONCONFORMS".into();
    let mut tie = reading("b", "r2", 7.);
    tie.key = (1, 0);
    let data = Materialised::from_columns(vec![column("C1", vec![late]), column("C2", vec![tie, early])]);
    let cursor = PieceCursor::new(&data, None).unwrap();
    let (next, bound) = cursor.step(Move::Next).unwrap();
    assert!(!bound);
    assert_eq!(next.piece().unwrap().1, "r1");
    assert_eq!(cursor.piece().unwrap().1, "r2");
    let view = step_json(&data, None, "piece:P/r1").unwrap();
    assert_eq!(rows(&view).len(), 2);
    assert_eq!(to_canonical_bytes(field(&rows(&view)[1], "value_bits")).unwrap(), br#""0x8000000000000000""#);
    assert_eq!(field(&rows(&view)[1], "outcome"), &CValue::Str("NONCONFORMS".into()));
}

#[test]
fn part_comparisons_retain_order_ids_and_provenance() {
    let data = three_parts();
    let result = compare_parts(&data, "r1", "P/r2").unwrap();
    assert_eq!(result.algorithm, "stats.cmp.diff@1.0.0");
    assert_eq!(result.kernel_version, env!("CARGO_PKG_VERSION"));
    assert_eq!(result.dataset_digest, data.digest);
    assert_eq!(result.rows.len(), 5);
    for (index, row) in result.rows.iter().enumerate() {
        let j = index + 1;
        assert_eq!(row.characteristic, format!("C{j}"));
        assert_eq!(row.unit, "mm");
        assert_eq!(row.record_a, Some(format!("rec-1-{j}")));
        if j == 5 {
            assert_eq!(row.record_b, None);
            assert_eq!(row.value, CmpValue::MissingInB);
        } else {
            assert_eq!(row.record_b, Some(format!("rec-2-{j}")));
            assert_eq!(row.value, CmpValue::Diff(-1.));
        }
    }
    let json = compare_json(&data, "r1", "r2").unwrap();
    let last = &rows(&json)[4];
    assert_eq!(field(last, "status"), &CValue::Str("MISSING_IN_B".into()));
    assert_eq!(field(last, "value"), &CValue::Null);
    assert_eq!(field(last, "value_bits"), &CValue::Null);
    let repeat = compare_json(&data, "P/r1", "P/r2").unwrap();
    assert_eq!(to_canonical_bytes(&json).unwrap(), to_canonical_bytes(&repeat).unwrap());
    assert_eq!(compare_parts(&data, "r2", "r1").unwrap().rows[4].value, CmpValue::MissingInA);
}

#[test]
fn repeated_results_never_select_an_arbitrary_record_or_convert_units() {
    let mut inches = reading("i", "b", 1.);
    inches.unit = "inch".into();
    let data = Materialised::from_columns(vec![
        column("D", vec![]),
        column("C", vec![reading("c", "a", 25.4), inches]),
        column("B", vec![reading("d", "b", 9.), reading("e", "b", 9.)]),
        column("A", vec![reading("a", "a", 1.), reading("b", "a", 2.), reading("f", "b", 7.)]),
    ]);
    let result = compare_parts(&data, "a", "b").unwrap();
    assert_eq!(result.rows[0].value, CmpValue::MultipleResults);
    assert_eq!(result.rows[0].record_a, None);
    assert_eq!(result.rows[0].record_b.as_deref(), Some("f"));
    assert_eq!(result.rows[1].value, CmpValue::MultipleResults);
    assert_eq!(result.rows[2].value, CmpValue::UnitMismatch);
    assert_eq!(result.rows[3].record_a, None);
    assert_eq!(result.rows[3].record_b, None);
    for row in rows(&compare_json(&data, "a", "b").unwrap()) {
        assert_eq!(field(row, "value"), &CValue::Null);
    }
    assert_eq!(step_dataset(&data, None, Move::Piece("a")).unwrap().rows.len(), 3);
}

#[test]
fn golden_reference_differences_preserve_direction_and_every_bit() {
    let csv = include_str!("../../../fixtures/rpt/stats/golden_part/values.csv");
    let mut records = vec![];
    let mut columns = vec![];
    for line in csv.lines().skip(1) {
        let [id, reference, a, b, c]: [&str; 5] = line.split(',').collect::<Vec<_>>().try_into().unwrap();
        let golden = reading(&format!("golden-{id}"), "golden", reference.parse().unwrap());
        records.push(Candidate::new(id, golden));
        let entries = [("r1", a), ("r2", b), ("r3", c)]
            .into_iter()
            .map(|(run, v)| reading(&format!("{run}-{id}"), run, v.parse().unwrap()))
            .collect();
        columns.push(column(id, entries));
    }
    let data = Materialised::from_columns(columns);
    for (index, run) in ["r1", "r2", "r3"].into_iter().enumerate() {
        let result = compare_reference(&data, run, "golden", &records).unwrap();
        assert_eq!(result.rows.len(), 5);
        for (j, row) in result.rows.iter().enumerate() {
            let CmpValue::Diff(delta) = row.value else { panic!("missing difference") };
            let observed = &data.chars[j].entries[index];
            assert_eq!(delta.to_bits(), (observed.value - records[j].value.unwrap()).to_bits());
            assert_eq!(row.record_a.as_ref(), Some(&observed.record));
            assert_eq!(row.record_b.as_ref(), Some(&records[j].record));
        }
    }
    let json = compare_reference_json(&data, "r1", "P/golden", &records).unwrap();
    assert_eq!(to_canonical_bytes(field(&rows(&json)[2], "value_bits")).unwrap(), br#""0x8000000000000000""#);
}

#[test]
fn reference_filtering_precedes_counting_and_preserves_an_empty_run() {
    let data = Materialised::from_columns(vec![column("C", vec![reading("a", "a", 11.)])]);
    let mut excluded = reading("excluded", "ref", 123.);
    excluded.outcome = "NOT_DECIDABLE".into();
    let mut refs = vec![Candidate::new("C", excluded), Candidate::new("C", reading("other", "other", 5.))];
    let mut voided = Candidate::new("C", reading("void", "ref", 200.));
    voided.voided = true;
    refs.push(voided);
    let mut wrong_unit = Candidate::new("C", reading("wrong-unit", "ref", 1.));
    wrong_unit.char_unit = "inch".into();
    refs.push(wrong_unit);
    let compare = |items: &[Candidate]| compare_reference(&data, "a", "ref", items).unwrap().rows[0].value;
    assert_eq!(compare(&refs), CmpValue::MissingInB);
    let inch = Candidate::new("C", Reading::new("inch", "P", "ref", 1., "length", "inch"));
    assert_eq!(compare(&[inch]), CmpValue::UnitMismatch);
    refs.push(Candidate::new("C", reading("ok", "ref", 8.)));
    assert_eq!(compare(&refs), CmpValue::Diff(3.));
    refs.push(Candidate::new("C", reading("extra", "ref", 7.)));
    assert_eq!(compare(&refs), CmpValue::MultipleResults);
}

#[test]
fn reference_and_piece_comparison_both_require_matching_quantity_kinds() {
    // A displacement and a position can both be reported in mm.
    let a = reading("01", "a", 2.);
    let b = Reading::new("02", "P", "b", 4., "position", "mm");
    let data = Materialised::from_columns(vec![column("C", vec![a, b.clone()])]);
    let refs = [Candidate::new("C", b)];
    for json in [compare_json(&data, "a", "b").unwrap(), compare_reference_json(&data, "a", "b", &refs).unwrap()] {
        let row = &rows(&json)[0];
        assert_eq!(field(row, "status"), &CValue::Str("UNIT_MISMATCH".into()));
        assert_eq!(field(row, "value"), &CValue::Null);
        assert_eq!(field(row, "value_bits"), &CValue::Null);
        assert_eq!(field(row, "record_a"), &CValue::Str("01".into()));
        assert_eq!(field(row, "record_b"), &CValue::Str("02".into()));
    }
}

#[test]
fn known_empty_reference_is_missing_in_b_even_if_another_project_has_the_run() {
    let data = Materialised::from_columns(vec![column("C", vec![reading("a", "a", 2.)])]);
    let known = ("Q".to_owned(), "ref".to_owned());
    let other = [Candidate::new("C", reading("b", "ref", 1.))];
    for records in [&[][..], &other[..]] {
        let result = compare_existing_reference_json(&data, "a", &known, records).unwrap();
        assert_eq!(field(&result, "b"), &CValue::Str("Q/ref".into()));
        let row = &rows(&result)[0];
        assert_eq!(field(row, "status"), &CValue::Str("MISSING_IN_B".into()));
        assert_eq!(field(row, "record_a"), &CValue::Str("a".into()));
        assert_eq!(field(row, "record_b"), &CValue::Null);
        assert_eq!(field(row, "value"), &CValue::Null);
    }
    assert_eq!(compare_reference(&data, "a", "Q/unknown", &other), Err(CompareError::RunNotFound));
}

#[test]
fn unknown_empty_and_ambiguous_ids_never_select_an_implicit_piece() {
    let empty = Materialised::from_columns(vec![]);
    assert_eq!(step_json(&empty, None, "first"), Err(CompareError::PieceNotFound));
    let p = reading("one", "shared", 2.);
    let q = Reading::new("two", "Q", "shared", 3., "length", "mm");
    let data = Materialised::from_columns(vec![column("C", vec![p.clone(), q.clone()])]);
    assert_eq!(step_json(&data, None, "piece:unknown"), Err(CompareError::PieceNotFound));
    assert_eq!(step_json(&data, Some("missing"), "next"), Err(CompareError::PieceNotFound));
    assert_eq!(step_json(&data, None, "piece:"), Err(CompareError::BadMove));
    assert_eq!(step_json(&data, None, "piece:shared"), Err(CompareError::AmbiguousPiece));
    assert_eq!(compare_parts(&data, "P/shared", "unknown"), Err(CompareError::PieceNotFound));
    assert_eq!(compare_parts(&data, "shared", "Q/shared"), Err(CompareError::AmbiguousPiece));
    assert_eq!(compare_parts(&data, "P/shared", "Q/shared").unwrap().rows[0].value, CmpValue::Diff(-1.));
    let refs = [Candidate::new("C", p), Candidate::new("C", q)];
    assert_eq!(compare_reference(&data, "P/shared", "missing", &refs), Err(CompareError::RunNotFound));
    assert_eq!(compare_reference(&data, "P/shared", "shared", &refs), Err(CompareError::AmbiguousRun));
}

#[test]
fn reject_non_finite_records_and_arithmetic_overflow() {
    let make = |x, y| Materialised::from_columns(vec![column("C", vec![reading("bad", "a", x), reading("b", "b", y)])]);
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let data = make(bad, 0.);
        let err = CompareError::NonFinite { record: "bad".into() };
        assert_eq!(step_json(&data, None, "piece:a"), Err(err.clone()));
        assert_eq!(compare_json(&data, "a", "b"), Err(err));
    }
    assert_eq!(compare_parts(&make(f64::MAX, -f64::MAX), "a", "b").unwrap_err().code(), "stats.non_finite_result");
}
