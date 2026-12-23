//! Canonical JSON (RFC 8785, `fid-canon`) of the transcription types. Absent core
//! values are null. Series positions are decimal strings (CORE.JRN.CANON).

use std::collections::BTreeMap;

use fid_canon::CValue;
use fid_types::Digest;

use super::{AsReported, SkippedRow, SourceText, TransError, TranscribedResult, Transcription, TranscriptionRecord};
use super::{DECISION_RULE, RECORD_SCHEMA, RESULT_SCHEMA, STATUS_TRANSCRIBED, TRANSCRIPTION_SCHEMA};

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect::<BTreeMap<_, _>>())
}

fn s(v: &str) -> CValue {
    CValue::Str(v.to_owned())
}

fn t(v: &SourceText) -> CValue {
    s(v.raw())
}

fn opt(v: Option<&SourceText>) -> CValue {
    v.map_or(CValue::Null, t)
}

fn d(v: &Digest) -> CValue {
    s(v.as_str())
}

pub(super) fn record_id_inputs(file: &Digest) -> CValue {
    obj([("kind", s("transcription_record")), ("file_sha256", d(file))])
}

// Keep the established ID inputs and result bytes for sources without a series.
fn with_occurrence(mut value: CValue, occurrence: Option<u32>) -> CValue {
    if let (CValue::Obj(fields), Some(n)) = (&mut value, occurrence) {
        fields.insert("source_occurrence".into(), s(&n.to_string()));
    }
    value
}

pub(super) fn result_id_inputs(
    file: &Digest,
    characteristic: &str,
    part: Option<&str>,
    occurrence: Option<u32>,
) -> CValue {
    with_occurrence(
        obj([
            ("kind", s("transcribed_result")),
            ("file_sha256", d(file)),
            ("characteristic", s(characteristic)),
            ("part", part.map_or(CValue::Null, s)),
        ]),
        occurrence,
    )
}

pub(super) fn record_value(r: &TranscriptionRecord) -> CValue {
    let mut value = obj([
        ("schema", s(RECORD_SCHEMA)),
        ("id", s(&r.id.to_string())),
        ("source_software", t(&r.source_software)),
        ("source_version", t(&r.source_version)),
        ("file_sha256", d(&r.file_sha256)),
        ("imported_at", s(&r.imported_at)),
        ("format", s(&r.format)),
    ]);
    if let CValue::Obj(ref mut fields) = value {
        if !r.raw_fields.is_empty() {
            fields.insert("raw_fields".into(), CValue::Arr(r.raw_fields.iter().map(t).collect()));
        }
        // Only a record of an import that left something out has these members.
        if r.skipped_count > 0 {
            let row = |row: &SkippedRow| {
                obj([
                    ("at", s(&row.at)),
                    ("column", s(&row.column)),
                    ("reason", s(row.reason)),
                    ("characteristic", opt(row.characteristic.as_ref())),
                    ("value", opt(row.value.as_ref())),
                    ("status", opt(row.status.as_ref())),
                ])
            };
            fields.insert("skipped_rows".into(), CValue::Arr(r.skipped.iter().map(row).collect()));
            fields.insert("skipped_row_count".into(), CValue::U64(r.skipped_count as u64));
        }
    }
    value
}

/// The statement as `fid-kunc` wrote it, embedded as a JSON object.
fn uncertainty(r: &TranscribedResult) -> Result<CValue, TransError> {
    fid_canon::parse(r.uncertainty.canonical_json()).map_err(|_| TransError::Internal("uncertainty_statement"))
}

pub(super) fn result_value(r: &TranscribedResult) -> Result<CValue, TransError> {
    let result = obj([
        ("schema", s(RESULT_SCHEMA)),
        ("id", s(&r.id.to_string())),
        ("record", obj([("id", s(&r.record.to_string())), ("digest", d(&r.record_digest))])),
        ("source_row", CValue::U64(r.source_row as u64)),
        ("characteristic", t(&r.characteristic)),
        ("part", opt(r.part.as_ref())),
        ("measurand", opt(r.measurand.as_ref())),
        ("evaluation_basis", s(r.evaluation_basis.as_str())),
        ("status", s(STATUS_TRANSCRIBED)),
        ("value", obj([("text", t(&r.value)), ("unit", opt(r.unit.as_ref()))])),
        ("uncertainty", uncertainty(r)?),
        ("uncertainty_digest", d(&r.uncertainty.digest())),
        (
            "decision",
            obj([
                ("rule", s(DECISION_RULE)),
                ("outcome", s(r.outcome.as_str())),
                ("reason", r.reason.map_or(CValue::Null, |c| s(c.as_str()))),
            ]),
        ),
        ("side", s(r.side.as_str())),
        (
            "claim",
            obj([
                ("claimed", CValue::Bool(r.is_claimed())),
                ("declared_input", CValue::Bool(r.rests_on_declared_input())),
                ("uncharacterized_input", CValue::Bool(r.rests_on_uncharacterized_input())),
            ]),
        ),
        ("spec_context", CValue::Null),
        ("algorithm", CValue::Null),
        ("kernel_version", CValue::Null),
        ("input_digests", CValue::Arr(r.input_digests().iter().map(d).collect())),
        ("as_reported", as_reported(&r.as_reported)),
    ]);
    Ok(with_occurrence(result, r.source_occurrence))
}

/// `nominal` and `measured_at` are there only if the source states them, so results without them keep their
/// bytes.
fn as_reported(a: &AsReported) -> CValue {
    let mut value = obj([
        ("value", t(&a.value)),
        ("unit", opt(a.unit.as_ref())),
        ("status", opt(a.status.as_ref())),
        ("uncertainty", opt(a.uncertainty.as_ref())),
        ("decision_rule", opt(a.decision_rule.as_ref())),
        ("outcome", opt(a.outcome.as_ref())),
        ("lower_limit", opt(a.lower_limit.as_ref())),
        ("upper_limit", opt(a.upper_limit.as_ref())),
    ]);
    if let CValue::Obj(fields) = &mut value {
        if let Some(limits) = a.limits_are {
            fields.insert("limits_are".into(), s(limits.as_str()));
        }
        for (key, stated) in [("nominal", &a.nominal), ("measured_at", &a.measured_at)] {
            if let Some(stated) = stated {
                fields.insert(key.into(), t(stated));
            }
        }
    }
    value
}

pub(super) fn transcription_value(x: &Transcription) -> Result<CValue, TransError> {
    let results = x.results.iter().map(result_value).collect::<Result<Vec<_>, _>>()?;
    Ok(obj([
        ("schema", s(TRANSCRIPTION_SCHEMA)),
        ("record", record_value(&x.record)),
        ("results", CValue::Arr(results)),
        (
            "dropped",
            CValue::Arr(
                x.dropped
                    .iter()
                    .map(|e| obj([("row", CValue::U64(e.row as u64)), ("reason", s(e.reason.as_str()))]))
                    .collect(),
            ),
        ),
    ]))
}

pub(super) fn bytes_of(v: &CValue) -> Result<Vec<u8>, TransError> {
    fid_canon::to_canonical_bytes(v).map_err(|_| TransError::Internal("canonical_json"))
}

pub(super) fn digest_of(v: &CValue) -> Result<Digest, TransError> {
    Ok(Digest::from_bytes(fid_canon::digest_bytes(&bytes_of(v)?).0))
}
