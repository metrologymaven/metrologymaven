//! The rows an export writes: one per result, every value as authored text.

use super::OutError;
use crate::csv::map::{strip_bom, DecimalMark, Delimiter, Dialect, Field, FieldType, LineEnding};
use fid_canon::{CValue, CanonError};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

/// Schema tag of a records file.
pub const RECORDS_SCHEMA: &str = "results_csv.records@1";
/// Largest records file, in bytes.
pub const MAX_RECORDS_BYTES: usize = 256 * 1024 * 1024;
/// Deepest JSON nesting of a records file (it needs 3).
pub const MAX_RECORDS_DEPTH: usize = 4;
/// The `record_status` of a transcribed result (`IO.RES.TRANS`).
pub const TRANSCRIBED: &str = "transcribed";
/// Key of the result ID in a records file.
pub const RESULT_ID_KEY: &str = "result_id";

/// One result to export: its ID and the value of each vocabulary [`Field`] it has, as
/// authored text. Decimal fields hold `.`-form decimal text (the exporter only swaps the
/// mark); nothing is ever parsed to a float.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultRow {
    result_id: String,
    values: BTreeMap<Field, String>,
    // Series metadata for indexed exports, separate from the CSV column vocabulary.
    pub(crate) source_occurrence: Option<u32>,
    // When the result came into the project. It is no time of measurement.
    pub(crate) recorded_at: Option<String>,
    // The unit is not that of the source; the caller of the import gave it.
    pub(crate) unit_given: bool,
    // An earlier version imported it and did not compare its unit with the headings of the file.
    pub(crate) unit_unchecked: bool,
    // Somebody left it out of the reports of the project.
    pub(crate) left_out_of_reports: bool,
    // Raw field strings cannot attest that a GD&T record is signed off.
    gdt: Option<crate::ilabel::Interpretation>,
}

/// What an export says of results whose unit was not compared with the headings of their file.
pub(crate) fn units_not_compared(rows: &[ResultRow]) -> Option<(&'static str, String)> {
    let doubtful: Vec<&ResultRow> = rows.iter().filter(|r| r.unit_unchecked).collect();
    let first = doubtful.first()?;
    let name = first.get(Field::CharacteristicName).or(first.get(Field::CharacteristicId)).unwrap_or_default();
    let name: String = name.chars().take(40).collect();
    let unit: String = first.get(Field::Unit).unwrap_or_default().chars().take(12).collect();
    let text = format!(
        "{} of {} results were imported by an earlier version that did not compare their unit with the headings of the \
         file, the first is {name} in {unit}. Import the file again to be certain",
        doubtful.len(),
        rows.len()
    );
    Some(("unit_not_compared", text))
}

/// What an export says of results that the reports of the project do not show, so that nobody hands on two sets
/// without knowing it.
pub(crate) fn left_out_of_reports(rows: &[ResultRow]) -> Option<(&'static str, String)> {
    let text = match rows.iter().filter(|r| r.left_out_of_reports).count() {
        0 => return None,
        1 => "contains 1 result that is left out of the reports".to_owned(),
        n => format!("contains {n} results that are left out of the reports"),
    };
    Some(("results_left_out_of_reports", text))
}

impl ResultRow {
    /// A row with no values yet.
    pub fn new(result_id: &str) -> ResultRow {
        ResultRow {
            result_id: result_id.to_owned(),
            values: BTreeMap::new(),
            gdt: None,
            source_occurrence: None,
            recorded_at: None,
            unit_given: false,
            unit_unchecked: false,
            left_out_of_reports: false,
        }
    }

    /// Attach the original reading number within an imported historical series.
    pub fn with_source_occurrence(mut self, n: u32) -> Self {
        self.source_occurrence = Some(n);
        self
    }

    /// The source stated no unit; that of the row was given at the import.
    pub fn with_given_unit(mut self) -> Self {
        self.unit_given = true;
        self
    }

    /// An earlier version of this program imported the row and did not compare its unit with that of its limits.
    pub fn unit_not_compared(&mut self) {
        self.unit_unchecked = true;
    }

    /// The reports of the project do not show the result. An export writes it all the same and says so.
    pub fn left_out_of_reports(&mut self) {
        self.left_out_of_reports = true;
    }

    /// When the result came into the project. Only the name of a file goes by it, no column does.
    pub fn with_recorded_at(mut self, at: &str) -> Self {
        self.recorded_at = Some(at.to_owned());
        self
    }

    /// Sets `field` to `value` (checked when the row is exported).
    pub fn with(mut self, field: Field, value: &str) -> ResultRow {
        if field == Field::Interpretation && self.gdt.is_some() {
            return self;
        }
        self.values.insert(field, value.to_owned());
        self
    }

    /// Attach the stored canonical GD&T record, the sole authority for its label.
    /// Missing rules, malformed records and inconsistent summaries fail closed.
    pub fn with_gdt_record(mut self, bytes: &[u8]) -> Self {
        use crate::ilabel::Interpretation;
        let label = if fid_gdt::requires_provisional_label_bytes(bytes) {
            Interpretation::Provisional
        } else {
            Interpretation::SignedOff
        };
        self.gdt = Some(label);
        self.values.insert(Field::Interpretation, label.as_str().into());
        self
    }

    pub(crate) fn interpretation(&self) -> Option<crate::ilabel::Interpretation> {
        self.gdt.or_else(|| self.get(Field::Interpretation).map(|_| crate::ilabel::Interpretation::Provisional))
    }

    /// The result ID.
    pub fn result_id(&self) -> &str {
        &self.result_id
    }

    /// The value of `field`, if set.
    pub fn get(&self, field: Field) -> Option<&str> {
        if field == Field::Interpretation && self.gdt.is_none() && self.values.contains_key(&field) {
            // A user-supplied summary without its stored rules can never clear a provisional label.
            return Some("provisional");
        }
        self.values.get(&field).map(String::as_str)
    }

    /// Whether `record_status` is `transcribed`.
    pub fn is_transcribed(&self) -> bool {
        self.get(Field::RecordStatus) == Some(TRANSCRIBED)
    }

    /// The characteristic ID ("" if unset; [`check_rows`] refuses that).
    pub(crate) fn characteristic(&self) -> &str {
        self.get(Field::CharacteristicId).unwrap_or("")
    }

    /// The part ID, "" if unset.
    pub(crate) fn part(&self) -> &str {
        self.get(Field::PartId).unwrap_or("")
    }

    fn to_cvalue(&self) -> CValue {
        let mut m = BTreeMap::new();
        m.insert(RESULT_ID_KEY.to_owned(), CValue::Str(self.result_id.clone()));
        for (f, v) in &self.values {
            m.insert(f.as_str().to_owned(), CValue::Str(self.get(*f).unwrap_or(v).into()));
        }
        CValue::Obj(m)
    }
}

fn bad(reason: &'static str, record: Option<usize>) -> OutError {
    OutError::Records { reason, record }
}

/// Reads a records file:
///
/// ```json
/// { "schema": "results_csv.records@1",
///   "records": [ { "result_id": "R1", "characteristic_id": "C1", "actual": "10.012",
///                  "unit": "mm", "record_status": "evaluated", "comment": null } ] }
/// ```
///
/// Every record needs `result_id`; every other key is a field wire name whose value is a
/// string or `null` (absent). Decimal values are strings, so their authored text is kept.
/// Errors are `records_invalid` with reasons `json_syntax`, `invalid_utf8`,
/// `duplicate_key`, `too_large`, `wrong_type`, `missing_key`, `unknown_key`,
/// `unsupported_schema`, and the [`check_rows`] reasons.
pub fn load_records(bytes: &[u8]) -> Result<Vec<ResultRow>, OutError> {
    let body = strip_bom(bytes);
    if body.len() > MAX_RECORDS_BYTES {
        return Err(bad("too_large", None));
    }
    let value = fid_canon::parse_with_limits(body, MAX_RECORDS_BYTES, MAX_RECORDS_DEPTH).map_err(|e| match e {
        CanonError::InputLimit => bad("too_large", None),
        CanonError::DuplicateKey(_) => bad("duplicate_key", None),
        CanonError::InvalidUtf8 => bad("invalid_utf8", None),
        CanonError::Syntax(_) | CanonError::NonFiniteNumber => bad("json_syntax", None),
    })?;
    let top = match &value {
        CValue::Obj(o) => o,
        _ => return Err(bad("wrong_type", None)),
    };
    if top.keys().any(|k| k != "schema" && k != "records") {
        return Err(bad("unknown_key", None));
    }
    match top.get("schema") {
        Some(CValue::Str(s)) if s == RECORDS_SCHEMA => {}
        Some(CValue::Str(_)) => return Err(bad("unsupported_schema", None)),
        Some(_) => return Err(bad("wrong_type", None)),
        None => return Err(bad("missing_key", None)),
    }
    let items = match top.get("records") {
        Some(CValue::Arr(a)) => a,
        Some(_) => return Err(bad("wrong_type", None)),
        None => return Err(bad("missing_key", None)),
    };
    let mut rows = Vec::with_capacity(items.len());
    for (n, item) in items.iter().enumerate() {
        let at = Some(n);
        let o = match item {
            CValue::Obj(o) => o,
            _ => return Err(bad("wrong_type", at)),
        };
        let id = match o.get(RESULT_ID_KEY) {
            Some(CValue::Str(s)) => s,
            Some(_) => return Err(bad("wrong_type", at)),
            None => return Err(bad("missing_key", at)),
        };
        let mut row = ResultRow::new(id);
        for (k, v) in o {
            if k == RESULT_ID_KEY {
                continue;
            }
            let field = Field::parse(k).ok_or_else(|| bad("unknown_key", at))?;
            match v {
                CValue::Null => {}
                CValue::Str(s) => row = row.with(field, s),
                _ => return Err(bad("wrong_type", at)),
            }
        }
        rows.push(row);
    }
    check_rows(&rows)?;
    Ok(rows)
}

/// Checks rows before export. Reasons (`records_invalid`, naming the row position):
/// `missing_result_id`, `duplicate_result_id`, `missing_characteristic_id`,
/// `bad_decimal` (not `[+-]? digit+ (. digit+)? ([eE] [+-]? digit+)?`), `bad_enum` (a
/// value outside the field's closed list) and `transcription_source_missing` (a
/// transcribed result without `source_software` or `source_version`).
pub fn check_rows(rows: &[ResultRow]) -> Result<(), OutError> {
    let point = Dialect::new(Delimiter::Comma, DecimalMark::Point, true, LineEnding::Lf)
        .map_err(|_| bad("bad_decimal", None))?;
    let mut ids = BTreeSet::new();
    for (n, row) in rows.iter().enumerate() {
        let at = Some(n);
        if row.result_id.is_empty() {
            return Err(bad("missing_result_id", at));
        }
        if !ids.insert(row.result_id.as_str()) {
            return Err(bad("duplicate_result_id", at));
        }
        if row.characteristic().is_empty() {
            return Err(bad("missing_characteristic_id", at));
        }
        for (f, v) in &row.values {
            match f.field_type() {
                FieldType::Decimal => {
                    point.from_point_decimal(v).map_err(|_| bad("bad_decimal", at))?;
                }
                FieldType::Enum(values) if !values.contains(&v.as_str()) => return Err(bad("bad_enum", at)),
                _ => {}
            }
        }
        let has = |f: Field| row.get(f).is_some_and(|s| !s.is_empty());
        if row.is_transcribed() && !(has(Field::SourceSoftware) && has(Field::SourceVersion)) {
            return Err(bad("transcription_source_missing", at));
        }
    }
    Ok(())
}

/// SHA-256 of the RFC 8785 canonical form of `rows` as a records file (null values
/// dropped), with the rows in export order (characteristic, part, result ID), so the same
/// records in another input order give the same digest. Journaled so a replay can tell
/// its input is the same.
pub fn records_digest(rows: &[ResultRow]) -> Result<Digest, OutError> {
    let mut top = BTreeMap::new();
    top.insert("schema".to_owned(), CValue::Str(RECORDS_SCHEMA.to_owned()));
    let ordered = super::render::ordered(rows);
    top.insert("records".to_owned(), CValue::Arr(ordered.iter().map(|(_, r)| r.to_cvalue()).collect()));
    let bytes = fid_canon::to_canonical_bytes(&CValue::Obj(top)).map_err(|_| bad("json_syntax", None))?;
    Ok(Digest::from_bytes(fid_canon::digest_bytes(&bytes).0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_export_names_units_that_were_not_compared() {
        let row = |name: &str| ResultRow::new("r").with(Field::CharacteristicName, name).with(Field::Unit, "dm");
        let mut rows = vec![row("Pin"), row(&"Bore".repeat(100)), row("Slot")];
        assert_eq!(units_not_compared(&rows), None);
        rows.iter_mut().skip(1).for_each(ResultRow::unit_not_compared);
        let (code, text) = units_not_compared(&rows).unwrap_or_default();
        assert!(code == "unit_not_compared" && text.starts_with("2 of 3 results"), "{text}");
        // One detail of an answer holds 256 characters.
        assert!(text.contains("BoreBore") && text.contains(" in dm.") && text.chars().count() <= 256, "{text}");
    }
}
