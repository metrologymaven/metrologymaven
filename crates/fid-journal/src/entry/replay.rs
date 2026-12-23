//! The replay record of a `command` entry (decision D-076, REQ-CORE.JRN.ENTRY-016 to -018).
//!
//! A [`ReplayRecord`] holds what a replay needs besides the arguments, the seed, the time and
//! the state: the class-N inputs the handler observed, in the order in which it read them, and
//! the decisions and scalar values it produced. It is the payload field `replay`, committed in
//! the header as `command.replay_commit`, and its presence is what makes a header version 3.
//!
//! An empty record states that nothing was observed. An entry without a record (schema version
//! 1 or 2) states nothing, so a replay must not treat it as one that observed nothing. A record
//! with a [gap](ReplayRecord::gaps) states that the command read something the journal does not
//! hold.
//!
//! The record has one JSON form. [`ReplayRecord::to_value`] and [`ReplayRecord::from_value`]
//! apply the same checks, so what cannot be read back is never written. Everything here is D0.

use super::{parse_digest, EntryError};
use fid_canon::{digest_bytes, to_canonical_bytes, CValue, Digest};
use std::collections::{BTreeMap, BTreeSet};

/// The `schema` of a replay record.
pub const REPLAY_RECORD_SCHEMA: &str = "fid.replay-record/1";
/// Most observations of one record.
pub const MAX_OBSERVATIONS: usize = 4096;
/// Most canonical bytes of inline observation values, summed over one record.
pub const MAX_INLINE_OBSERVATION_BYTES: usize = 1 << 20;
/// Most gaps of one record.
pub const MAX_GAPS: usize = 64;
/// Most decisions of one record.
pub const MAX_DECISIONS: usize = 65_536;
/// Most output values of one record.
pub const MAX_OUTPUT_VALUES: usize = 65_536;
/// Most context values of one record.
pub const MAX_CONTEXT: usize = 16;
/// Longest decision, entity or context value, in bytes.
pub const MAX_TEXT_BYTES: usize = 256;
/// Longest observation kind and quantity, in bytes.
pub const MAX_NAME_BYTES: usize = 64;
/// Longest gap, in bytes.
pub const MAX_GAP_BYTES: usize = 128;

/// One class-N input as the handler read it.
#[derive(Debug, Clone, PartialEq)]
pub enum ObservedInput {
    /// The value itself. Its bytes, for a replay, are its RFC 8785 form.
    Inline { kind: String, value: CValue },
    /// The bytes are a blob of the store, which the entry also references.
    Blob { kind: String, digest: Digest },
}

impl ObservedInput {
    /// The observation kind, e.g. `clock` (`CORE.RPL.EXEC.SUBST`).
    pub fn kind(&self) -> &str {
        match self {
            ObservedInput::Inline { kind, .. } | ObservedInput::Blob { kind, .. } => kind,
        }
    }

    /// The bytes of an inline observation, `None` for a blob.
    pub fn inline_bytes(&self) -> Result<Option<Vec<u8>>, EntryError> {
        match self {
            ObservedInput::Inline { value, .. } => Ok(Some(to_canonical_bytes(value)?)),
            ObservedInput::Blob { .. } => Ok(None),
        }
    }

    /// The SHA-256 of the observation's bytes.
    pub fn digest(&self) -> Result<Digest, EntryError> {
        match self {
            ObservedInput::Inline { value, .. } => Ok(digest_bytes(&to_canonical_bytes(value)?)),
            ObservedInput::Blob { digest, .. } => Ok(*digest),
        }
    }
}

/// The scalar value of one output of the entry.
#[derive(Debug, Clone, PartialEq)]
pub struct OutputValue {
    /// The stable ID the header output names.
    pub entity: String,
    /// The quantity kind that selects a replay tolerance, e.g. `length`.
    pub quantity: String,
    /// Finite.
    pub value: f64,
}

/// What a replay needs of one command besides its arguments, seed, time and state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReplayRecord {
    /// Inputs that every handler of the project shares, e.g. `namespace`.
    pub context: BTreeMap<String, String>,
    /// The class-N inputs, in the order in which the handler read them.
    pub observations: Vec<ObservedInput>,
    /// Inputs the command read that the journal does not hold. Not replayable unless empty.
    pub gaps: BTreeSet<String>,
    /// Conformance decisions, in order.
    pub decisions: Vec<String>,
    /// Scalar values of outputs, at most one per entity.
    pub values: Vec<OutputValue>,
}

fn bad(at: &str, why: &str) -> EntryError {
    EntryError::Schema(format!("replay.{at}: {why}"))
}

/// `^[a-z][a-z0-9_]*$` with at most [`MAX_NAME_BYTES`] bytes.
fn is_name(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() <= MAX_NAME_BYTES
        && b.first().is_some_and(u8::is_ascii_lowercase)
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

/// Dotted [names](is_name) with at most [`MAX_GAP_BYTES`] bytes.
fn is_gap(s: &str) -> bool {
    s.len() <= MAX_GAP_BYTES && s.split('.').all(is_name)
}

fn is_text(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= MAX_TEXT_BYTES && !s.chars().any(char::is_control)
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn object<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

type Obj = BTreeMap<String, CValue>;

/// The object `v`, which has exactly `keys`.
fn closed<'a>(v: &'a CValue, at: &str, keys: &[&str]) -> Result<&'a Obj, EntryError> {
    match v {
        CValue::Obj(o) if o.len() == keys.len() && keys.iter().all(|k| o.contains_key(*k)) => Ok(o),
        _ => Err(bad(at, &format!("expected an object with exactly {}", keys.join(", ")))),
    }
}

fn string<'a>(o: &'a Obj, k: &str, at: &str) -> Result<&'a str, EntryError> {
    match o.get(k) {
        Some(CValue::Str(s)) => Ok(s),
        _ => Err(bad(at, &format!("{k} is not a string"))),
    }
}

/// The items of the array `o[k]`, at most `max`.
fn items<'a>(o: &'a Obj, k: &str, max: usize) -> Result<&'a [CValue], EntryError> {
    match o.get(k) {
        Some(CValue::Arr(a)) if a.len() <= max => Ok(a),
        Some(CValue::Arr(_)) => Err(bad(k, &format!("more than {max} items"))),
        _ => Err(bad(k, "expected an array")),
    }
}

/// `"0x"` and 16 lowercase hex digits, or the value they stand for.
fn bits(v: Option<&CValue>, at: &str) -> Result<f64, EntryError> {
    let value = match v {
        Some(CValue::F64Bits(f)) => *f,
        Some(CValue::Str(s)) => {
            let hex = s
                .strip_prefix("0x")
                .filter(|h| h.len() == 16 && h.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)));
            let bits = hex.and_then(|h| u64::from_str_radix(h, 16).ok());
            f64::from_bits(bits.ok_or_else(|| bad(at, "value is not 0x and 16 lowercase hex digits"))?)
        }
        _ => return Err(bad(at, "value is not a bit pattern")),
    };
    Ok(value)
}

impl ReplayRecord {
    /// Whether the record has no [gap](ReplayRecord::gaps), so that a replay can substitute
    /// every input the command read.
    pub fn is_complete(&self) -> bool {
        self.gaps.is_empty()
    }

    /// The digests of the blobs that the observations name, without duplicates.
    pub fn blobs(&self) -> BTreeSet<[u8; 32]> {
        self.observations
            .iter()
            .filter_map(|o| match o {
                ObservedInput::Blob { digest, .. } => Some(digest.0),
                ObservedInput::Inline { .. } => None,
            })
            .collect()
    }

    fn check(&self) -> Result<(), EntryError> {
        if self.context.len() > MAX_CONTEXT {
            return Err(bad("context", &format!("more than {MAX_CONTEXT} values")));
        }
        if !self.context.iter().all(|(k, v)| is_name(k) && is_text(v)) {
            return Err(bad("context", "expected names with a non-empty text of at most 256 bytes"));
        }
        if self.observations.len() > MAX_OBSERVATIONS {
            return Err(bad("observations", &format!("more than {MAX_OBSERVATIONS}")));
        }
        let mut inline = 0usize;
        for (i, o) in self.observations.iter().enumerate() {
            if !is_name(o.kind()) {
                return Err(bad(&format!("observations[{i}]"), "kind is not a lowercase identifier"));
            }
            if let ObservedInput::Inline { value, .. } = o {
                inline = inline.saturating_add(to_canonical_bytes(value)?.len());
                if inline > MAX_INLINE_OBSERVATION_BYTES {
                    return Err(bad("observations", "inline values over 1 MiB"));
                }
            }
        }
        if self.gaps.len() > MAX_GAPS || !self.gaps.iter().all(|g| is_gap(g)) {
            return Err(bad("gaps", "expected at most 64 dotted lowercase names"));
        }
        if self.decisions.len() > MAX_DECISIONS || !self.decisions.iter().all(|d| is_text(d)) {
            return Err(bad("decisions", "expected at most 65536 non-empty texts of at most 256 bytes"));
        }
        if self.values.len() > MAX_OUTPUT_VALUES {
            return Err(bad("values", &format!("more than {MAX_OUTPUT_VALUES}")));
        }
        let mut seen = BTreeSet::new();
        for (i, v) in self.values.iter().enumerate() {
            let at = format!("values[{i}]");
            if !is_text(&v.entity) || !is_name(&v.quantity) {
                return Err(bad(&at, "expected an entity ID and a quantity name"));
            }
            if !v.value.is_finite() {
                return Err(EntryError::NonFiniteNumber);
            }
            if !seen.insert(v.entity.as_str()) {
                return Err(bad(&at, "the entity has a value already"));
            }
        }
        Ok(())
    }

    /// The record as JSON (module documentation of the form: D-076), after its checks.
    pub fn to_value(&self) -> Result<CValue, EntryError> {
        self.check()?;
        let observations = self
            .observations
            .iter()
            .map(|o| match o {
                ObservedInput::Inline { kind, value } => object([("kind", text(kind)), ("value", value.clone())]),
                ObservedInput::Blob { kind, digest } => {
                    object([("kind", text(kind)), ("blob", text(&digest.to_string()))])
                }
            })
            .collect();
        let values = self
            .values
            .iter()
            .map(|v| {
                object([
                    ("entity", text(&v.entity)),
                    ("quantity", text(&v.quantity)),
                    ("value", CValue::F64Bits(v.value)),
                ])
            })
            .collect();
        Ok(object([
            ("schema", text(REPLAY_RECORD_SCHEMA)),
            ("context", CValue::Obj(self.context.iter().map(|(k, v)| (k.clone(), text(v))).collect())),
            ("observations", CValue::Arr(observations)),
            ("gaps", CValue::Arr(self.gaps.iter().map(|g| text(g)).collect())),
            ("decisions", CValue::Arr(self.decisions.iter().map(|d| text(d)).collect())),
            ("values", CValue::Arr(values)),
        ]))
    }

    /// Reads a record; anything but the one form that [`ReplayRecord::to_value`] writes is a
    /// `schema` error.
    pub fn from_value(v: &CValue) -> Result<ReplayRecord, EntryError> {
        let o = closed(v, "record", &["schema", "context", "observations", "gaps", "decisions", "values"])?;
        if string(o, "schema", "record")? != REPLAY_RECORD_SCHEMA {
            return Err(bad("schema", &format!("expected {REPLAY_RECORD_SCHEMA}")));
        }
        let Some(CValue::Obj(context)) = o.get("context") else { return Err(bad("context", "expected an object")) };
        let context = context
            .keys()
            .map(|k| Ok((k.clone(), string(context, k, "context")?.to_string())))
            .collect::<Result<_, EntryError>>()?;
        let mut observations = Vec::new();
        for (i, v) in items(o, "observations", MAX_OBSERVATIONS)?.iter().enumerate() {
            let at = format!("observations[{i}]");
            let blob = matches!(v, CValue::Obj(m) if m.contains_key("blob"));
            let m = closed(v, &at, if blob { &["kind", "blob"] } else { &["kind", "value"] })?;
            let kind = string(m, "kind", &at)?.to_string();
            observations.push(if blob {
                let digest = parse_digest(string(m, "blob", &at)?).ok_or_else(|| bad(&at, "blob is not a digest"))?;
                ObservedInput::Blob { kind, digest }
            } else {
                let value = m.get("value").cloned().ok_or_else(|| bad(&at, "missing value"))?;
                ObservedInput::Inline { kind, value }
            });
        }
        let texts = |k: &str, max: usize| {
            items(o, k, max)?
                .iter()
                .map(|v| match v {
                    CValue::Str(s) => Ok(s.clone()),
                    _ => Err(bad(k, "expected strings")),
                })
                .collect::<Result<Vec<String>, EntryError>>()
        };
        let gaps = texts("gaps", MAX_GAPS)?;
        if !gaps.windows(2).all(|w| matches!(w, [a, b] if a < b)) {
            return Err(bad("gaps", "not sorted, or not unique"));
        }
        let decisions = texts("decisions", MAX_DECISIONS)?;
        let mut values = Vec::new();
        for (i, v) in items(o, "values", MAX_OUTPUT_VALUES)?.iter().enumerate() {
            let at = format!("values[{i}]");
            let m = closed(v, &at, &["entity", "quantity", "value"])?;
            values.push(OutputValue {
                entity: string(m, "entity", &at)?.to_string(),
                quantity: string(m, "quantity", &at)?.to_string(),
                value: bits(m.get("value"), &at)?,
            });
        }
        let record = ReplayRecord { context, observations, gaps: gaps.into_iter().collect(), decisions, values };
        record.check()?;
        Ok(record)
    }
}
