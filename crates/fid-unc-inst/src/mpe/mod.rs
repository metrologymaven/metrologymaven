//! From the accuracy terms of a datasheet to an instrument model (spec node
//! `UNC.INST.MPE.DERIVE`): the mapping table `mpe-map/v1`, its lint, and the derivation.
//!
//! **A derived model is a claim, not a measurement.** It takes a maker's maximum permissible errors
//! (MPE) at their word, so no result that rests on it can be above evidence class UEC-1
//! ([`UEC_MAX`]). What a term stands for is a judgement in the mapping table, which has to be
//! reviewed by somebody who is not its author. The tables of this crate ([`shipped`]) are drafts. It checks
//! the state of the review a table declares, not who the reviewer is.
//!
//! # The mapping table
//!
//! ```text
//! { "schema": "mpe-map/v1", "map_id": "mpe-map/<part>@<semver>",
//!   "standard": { "designator": "<label>", "edition": "<label>" },
//!   "terms": [{ "symbol": "<label>", "clause": "<label>", "formula": <formula>,
//!               "contributor_id": "uc:<name>@<semver>",
//!               "distribution": {"kind": "rectangular"} | {"kind": "normal_k", "k": "<number>"},
//!               "applicability": { "task_kinds": ["<token>", ...],
//!                                  "max_length": {"value": "<number>", "unit": "<unit>"} },
//!               "note"?: "<at most 280 characters>" }, ...],
//!   "review": { "authors": ["<label>", ...], "reviewers": ["<label>", ...],
//!               "status": "draft" | "reviewed", "edition_held": true | false } }
//!
//! <formula> = {"kind": "constant", "unit": "<unit>"}
//!           | {"kind": "constant_plus_length", "unit": "<unit>", "length_unit": "<unit>"}
//!           | {"kind": "min_of", "of": [<formula>, ...]}        two or more, none a min_of
//! ```
//!
//! A `<label>` is 1 to 24 characters of `[A-Za-z0-9_,.]`. That is too little for a sentence, which
//! is the point: the text of a standard is copyrighted, and only designators, clause numbers and
//! symbols may be here. A designator is written with `_` for a blank or a hyphen. IDs have their
//! own grammar. Only `note` may hold words.
//!
//! # The datasheet values
//!
//! ```text
//! { "schema": "mpe-values/v1", "model": "im:<name>@<semver>", "device_class": "<token>",
//!   "source": "<citation>", "max_length"?: {"value": "<number>", "unit": "<unit>"},
//!   "terms": { "<symbol>": <value>, ... } }
//!
//! <value> = {"a": "<number>", "unit": "<unit>"}                                  a
//!         | {"a", "unit", "divisor": "<number>", "length_unit": "<unit>"}        a + L/divisor
//!         | {"min_of": [<value>, ...]}
//! ```
//!
//! `1.5 um + L/333` with L in mm is `{"a": "1.5", "unit": "um", "divisor": "333",
//! "length_unit": "mm"}`. The shape has to be that of the formula and the units of the same kind
//! (`unit_mismatch`). A value for a symbol the table does not have is refused rather than ignored.
//!
//! # The derived model
//!
//! An `instrument-model/v1` of kind `spec_derived` ([`crate::model`]). A term with symbol `EX_L`
//! gives one input and the constants of its MPE:
//!
//! | Parameter | Value |
//! |---|---|
//! | `err_ex_l` | the error as a fraction of the MPE: 0, with `rect(-1, 1)`, or `normal(0, 1/k)` |
//! | `mpe_ex_l_a` | the constant part in SI |
//! | `mpe_ex_l_divisor` | length over MPE, for a part that grows with the length |
//!
//! So the error at length L is `err_ex_l * (a + L/divisor)`: one random quantity however many
//! lengths are evaluated, as a term that is one contributor should be. The parts of a `min_of` have
//! a number: `mpe_ex_l_1_a`, `mpe_ex_l_2_a`. The model has one range axis, `length`, from 0 to the
//! smallest `max_length` of the terms and the datasheet.
//!
//! # The derivation record
//!
//! ([`RECORD_SCHEMA`]) names the table and the digests of table, values and model, `uec_max`, and
//! for each term its symbol, clause, contributor, distribution, MPE in SI and applicability. An
//! `instrument-model/v1` has no place for these.

pub mod command;

use crate::model::{
    self, array, hex, is_token, number_to_si, obj, pointer, s, unit_of, InstrumentModel, Members, ModelError, SiUnit,
    MAX_DEPTH, MAX_INPUT_BYTES,
};
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue};
use fid_kci::kci::sha256_digest;
use fid_kunc::model::{is_model_name, is_semver};
use fid_types::text::is_forbidden_char;
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// The table for tactile CMMs (`UNC.INST.MPE.CMM.TABLE`).
const CMM_TACTILE: &str = include_str!("../../data/mpe-map-cmm-tactile.json");

/// The table with this ID that the program ships. All of them are drafts, so only a dry run gives a model.
pub fn shipped(id: &str) -> Option<&'static str> {
    (id == "mpe-map/cmm-tactile@0.1.0").then_some(CMM_TACTILE)
}

/// The schema of a mapping table.
pub const MAP_SCHEMA: &str = "mpe-map/v1";
/// The schema of the datasheet values.
pub const VALUES_SCHEMA: &str = "mpe-values/v1";
/// The schema of a derivation record.
pub const RECORD_SCHEMA: &str = "mpe-derivation/v1";
/// The highest evidence class of a result that rests on a derived model.
pub const UEC_MAX: u8 = 1;
/// Longest label, in characters.
pub const MAX_LABEL: usize = 24;
/// Longest note, in characters.
pub const MAX_NOTE: usize = 280;
/// Most terms of a table.
pub const MAX_TERMS: usize = 64;
/// Most parts of a `min_of`, most task kinds and most authors or reviewers.
pub const MAX_PARTS: usize = 16;

// ------------------------------------------------------------------ errors

/// Why a table or a datasheet gives no model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MpeError {
    /// `term_missing{symbol}`: the datasheet has no value for a term of the table.
    TermMissing { symbol: String },
    /// `map_not_reviewed`: the table is a draft.
    MapNotReviewed,
    /// `map_not_found`.
    MapNotFound,
    /// `derivation_differs`: the version is stored with another table or datasheet behind it, or with
    /// none.
    DerivationDiffers,
    /// `unit_mismatch{symbol}`: a value in a unit of another kind than the formula's.
    UnitMismatch { symbol: String },
    /// `text_not_allowed{field}`: words outside a note, or a character no text may have.
    TextNotAllowed { field: String },
    /// `text_too_long{field}`: a note over [`MAX_NOTE`] characters.
    TextTooLong { field: String },
    /// `schema_invalid{document, field}`: the JSON pointer of the member.
    SchemaInvalid { document: &'static str, field: String },
    /// The datasheet's own part of the model (`model`, `device_class`, `source`).
    Model(ModelError),
}

impl MpeError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            MpeError::TermMissing { .. } => "term_missing",
            MpeError::MapNotReviewed => "map_not_reviewed",
            MpeError::MapNotFound => "map_not_found",
            MpeError::DerivationDiffers => "derivation_differs",
            MpeError::UnitMismatch { .. } => "unit_mismatch",
            MpeError::TextNotAllowed { .. } => "text_not_allowed",
            MpeError::TextTooLong { .. } => "text_too_long",
            MpeError::SchemaInvalid { .. } => "schema_invalid",
            MpeError::Model(e) => e.code(),
        }
    }
}

impl fmt::Display for MpeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.code();
        match self {
            MpeError::TermMissing { symbol } | MpeError::UnitMismatch { symbol } => write!(f, "{code}: {symbol}"),
            MpeError::MapNotReviewed => write!(f, "{code}: the mapping table is a draft, which only a dry run may use"),
            MpeError::MapNotFound => write!(f, "{code}: no mapping table has this ID"),
            MpeError::DerivationDiffers => {
                write!(f, "{code}: this version is stored with another table or datasheet behind it, or with none")
            }
            MpeError::TextNotAllowed { field } | MpeError::TextTooLong { field } => write!(f, "{code}: {field:?}"),
            MpeError::SchemaInvalid { document, field } => write!(f, "{code}: {document} at {field:?}"),
            MpeError::Model(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for MpeError {}

const MAP: &str = "the mapping table";
const VALUES: &str = "the datasheet values";

fn bad(document: &'static str, field: impl Into<String>) -> MpeError {
    MpeError::SchemaInvalid { document, field: field.into() }
}

/// A refusal of the shared readers, which only know pointers.
fn within(document: &'static str) -> impl Fn(ModelError) -> MpeError {
    move |e| bad(document, e.field())
}

fn json(bytes: &[u8], document: &'static str) -> Result<CValue, MpeError> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(bad(document, ""));
    }
    parse_with_limits(bytes, MAX_INPUT_BYTES, MAX_DEPTH).map_err(|_| bad(document, ""))
}

// ------------------------------------------------------------------ the lint

/// Whether `t` is a label: 1 to [`MAX_LABEL`] characters of `[A-Za-z0-9_,.]`.
pub fn is_label(t: &str) -> bool {
    (1..=MAX_LABEL).contains(&t.len())
        && t.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b',' | b'.'))
}

/// Every place of a mapping table that holds text it must not hold (REQ-005), in the byte order of
/// the member names, then the first defect of the document itself, if it has one. An empty list
/// means the table can be used.
pub fn lint(bytes: &[u8]) -> Vec<MpeError> {
    let value = match json(bytes, MAP) {
        Ok(v) => v,
        Err(e) => return vec![e],
    };
    let mut found = Vec::new();
    text_of(&value, "", "", &mut found);
    if let Err(e) = read_map(value) {
        found.push(e);
    }
    found
}

/// Checks every string at or below `v`, which is the member `key` at `at`.
fn text_of(v: &CValue, key: &str, at: &str, found: &mut Vec<MpeError>) {
    match v {
        CValue::Str(t) => {
            let field = || at.to_owned();
            match key {
                // An ID that is none is refused by the reader.
                "schema" | "map_id" | "contributor_id" => {}
                "note" if t.chars().count() > MAX_NOTE => found.push(MpeError::TextTooLong { field: field() }),
                "note" if t.chars().any(is_forbidden_char) => found.push(MpeError::TextNotAllowed { field: field() }),
                "note" => {}
                _ if !is_label(t) => found.push(MpeError::TextNotAllowed { field: field() }),
                _ => {}
            }
        }
        CValue::Arr(items) => {
            for (i, item) in items.iter().enumerate() {
                text_of(item, key, &format!("{at}/{i}"), found);
            }
        }
        CValue::Obj(o) => {
            for (k, item) in o {
                // The name of a member is text as well.
                let field = pointer(at, &model::shown_name(k));
                if !is_label(k) {
                    found.push(MpeError::TextNotAllowed { field: field.clone() });
                }
                text_of(item, k, &field, found);
            }
        }
        _ => {}
    }
}

// ------------------------------------------------------------------ the mapping table

/// How an MPE is stated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Formula {
    /// The same everywhere.
    Constant(SiUnit),
    /// A constant and a part that grows with the length.
    ConstantPlusLength,
    /// The smallest of several.
    MinOf(Vec<Formula>),
}

/// What is assumed about the error within the MPE.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Spread {
    /// Anywhere within +-MPE alike: u = MPE / sqrt(3).
    Rectangular,
    /// Normal, with the MPE at `k` standard deviations: u = MPE / k.
    NormalK(f64),
}

/// One term of a table.
#[derive(Debug, Clone, PartialEq)]
pub struct MpeTerm {
    /// The symbol.
    pub symbol: String,
    /// The clause that defines it.
    pub clause: String,
    /// The shape of its value.
    pub formula: Formula,
    /// `uc:<name>@<semver>`, what the term stands for.
    pub contributor_id: String,
    /// The assumption about the error.
    pub spread: Spread,
    /// The tasks it may be used for.
    pub task_kinds: Vec<String>,
    /// The largest length it may be used for, in metres.
    pub max_length: f64,
}

/// A mapping table.
#[derive(Debug, Clone, PartialEq)]
pub struct MpeMap {
    /// `mpe-map/<part>@<semver>`.
    pub id: String,
    /// The terms, in the order of the document.
    pub terms: Vec<MpeTerm>,
    /// Whether it is reviewed.
    pub reviewed: bool,
    value: CValue,
}

impl MpeMap {
    /// Reads a table that passes the [`lint`]; otherwise its first finding.
    pub fn parse(bytes: &[u8]) -> Result<MpeMap, MpeError> {
        match lint(bytes).into_iter().next() {
            Some(e) => Err(e),
            None => read_map(json(bytes, MAP)?),
        }
    }

    /// SHA-256 of the canonical document.
    pub fn digest(&self) -> Result<Digest, MpeError> {
        digest_of(&self.value, MAP)
    }
}

fn canonical(v: &CValue, document: &'static str) -> Result<Vec<u8>, MpeError> {
    to_canonical_bytes(v).map_err(|_| bad(document, ""))
}

fn digest_of(v: &CValue, document: &'static str) -> Result<Digest, MpeError> {
    Ok(sha256_digest(&canonical(v, document)?))
}

/// Whether `id` is `mpe-map/<part>@<semver>`.
pub fn is_map_id(id: &str) -> bool {
    let parts = id.strip_prefix("mpe-map/").and_then(|r| r.split_once('@'));
    parts.is_some_and(|(name, semver)| is_model_name(name) && is_semver(semver))
}

/// The name part of the parameters of a term: `EX_L` is `ex_l`.
fn param_name(symbol: &str) -> String {
    symbol.to_ascii_lowercase().replace(['.', ','], "_")
}

/// A length `{"value", "unit"}` in metres, above zero.
fn length(v: CValue, at: &str) -> Result<f64, ModelError> {
    let mut m = Members::of(v, at, &["unit", "value"])?;
    let wrong = |field: String| ModelError::SchemaInvalid { field };
    let unit = m.string("unit")?;
    let shift = match unit_of(&unit) {
        Some((SiUnit::Metre, shift)) => shift,
        _ => return Err(wrong(m.ptr("unit"))),
    };
    let x = model::number(&mut m, "value", shift)?;
    if x > 0.0 {
        Ok(x)
    } else {
        Err(wrong(m.ptr("value")))
    }
}

fn read_formula(v: CValue, at: &str, nested: bool) -> Result<Formula, ModelError> {
    let mut m = Members::of(v, at, &["kind", "length_unit", "of", "unit"])?;
    let wrong = |field: String| ModelError::SchemaInvalid { field };
    let kind = m.string("kind")?;
    let allowed: &[&str] = match kind.as_str() {
        "constant" => &["unit"],
        "constant_plus_length" => &["length_unit", "unit"],
        "min_of" if !nested => &["of"],
        _ => return Err(wrong(m.ptr("kind"))),
    };
    let unit = |m: &mut Members, k: &str| {
        let symbol = m.string(k)?;
        match unit_of(&symbol) {
            Some((u @ (SiUnit::Metre | SiUnit::Radian), _)) => Ok(u),
            _ => Err(ModelError::SchemaInvalid { field: m.ptr(k) }),
        }
    };
    let formula = match kind.as_str() {
        "constant" => Formula::Constant(unit(&mut m, "unit")?),
        "constant_plus_length" => {
            for k in allowed {
                if unit(&mut m, k)? != SiUnit::Metre {
                    return Err(wrong(m.ptr(k)));
                }
            }
            Formula::ConstantPlusLength
        }
        _ => {
            let of = m.ptr("of");
            let items = array(m.need("of")?, &of, MAX_PARTS)?;
            let parts = items.into_iter().enumerate().map(|(i, p)| read_formula(p, &format!("{of}/{i}"), true));
            let parts = parts.collect::<Result<Vec<_>, _>>()?;
            // One unit for all, and at least two to choose from.
            if parts.len() < 2 || !parts.windows(2).all(|w| matches!(w, [a, b] if unit_kind(a) == unit_kind(b))) {
                return Err(wrong(of));
            }
            Formula::MinOf(parts)
        }
    };
    if let Some(k) = ["length_unit", "of", "unit"].into_iter().find(|k| m.take(k).is_some()) {
        return Err(wrong(m.ptr(k)));
    }
    Ok(formula)
}

/// The unit of the MPE a formula gives.
fn unit_kind(f: &Formula) -> SiUnit {
    match f {
        Formula::Constant(u) => *u,
        Formula::ConstantPlusLength => SiUnit::Metre,
        Formula::MinOf(parts) => parts.first().map_or(SiUnit::Metre, unit_kind),
    }
}

fn read_term(v: CValue, at: &str) -> Result<MpeTerm, ModelError> {
    const KEYS: [&str; 7] = ["applicability", "clause", "contributor_id", "distribution", "formula", "note", "symbol"];
    let wrong = |field: String| ModelError::SchemaInvalid { field };
    let mut m = Members::of(v, at, &KEYS)?;
    let (symbol, clause) = (m.string("symbol")?, m.string("clause")?);
    let contributor_id = m.string("contributor_id")?;
    let parts = contributor_id.strip_prefix("uc:").and_then(|r| r.split_once('@'));
    if !parts.is_some_and(|(name, semver)| is_model_name(name) && is_semver(semver)) {
        return Err(wrong(m.ptr("contributor_id")));
    }
    let formula = read_formula(m.need("formula")?, &m.ptr("formula"), false)?;
    let mut d = Members::of(m.need("distribution")?, &m.ptr("distribution"), &["k", "kind"])?;
    let spread = match d.string("kind")?.as_str() {
        "rectangular" if d.take("k").is_none() => Spread::Rectangular,
        "normal_k" => {
            let k = model::number(&mut d, "k", 0)?;
            // Below 1 the MPE would be exceeded more often than not.
            if !(1.0..=10.0).contains(&k) {
                return Err(wrong(d.ptr("k")));
            }
            Spread::NormalK(k)
        }
        _ => return Err(wrong(d.ptr("kind"))),
    };
    let mut a = Members::of(m.need("applicability")?, &m.ptr("applicability"), &["max_length", "task_kinds"])?;
    let kinds_at = a.ptr("task_kinds");
    let mut task_kinds = Vec::new();
    for (i, k) in array(a.need("task_kinds")?, &kinds_at, MAX_PARTS)?.into_iter().enumerate() {
        match k {
            CValue::Str(k) if is_token(&k) && !task_kinds.contains(&k) => task_kinds.push(k),
            _ => return Err(wrong(format!("{kinds_at}/{i}"))),
        }
    }
    let max_length = length(a.need("max_length")?, &a.ptr("max_length"))?;
    if !matches!(m.take("note"), None | Some(CValue::Str(_))) {
        return Err(wrong(m.ptr("note")));
    }
    Ok(MpeTerm { symbol, clause, formula, contributor_id, spread, task_kinds, max_length })
}

/// Whether the table counts as reviewed: it says so, and somebody who is not an author did it.
fn read_review(v: CValue) -> Result<bool, ModelError> {
    let mut m = Members::of(v, "/review", &["authors", "edition_held", "reviewers", "status"])?;
    let wrong = |field: String| ModelError::SchemaInvalid { field };
    let names = |m: &mut Members, k: &str| match m.need(k)? {
        CValue::Arr(items) if items.len() <= MAX_PARTS => items
            .into_iter()
            .map(|i| match i {
                CValue::Str(s) => Ok(s),
                _ => Err(ModelError::SchemaInvalid { field: m.ptr(k) }),
            })
            .collect::<Result<BTreeSet<String>, _>>(),
        _ => Err(ModelError::SchemaInvalid { field: m.ptr(k) }),
    };
    let (authors, reviewers) = (names(&mut m, "authors")?, names(&mut m, "reviewers")?);
    if authors.is_empty() {
        return Err(wrong(m.ptr("authors")));
    }
    if !matches!(m.need("edition_held")?, CValue::Bool(_)) {
        return Err(wrong(m.ptr("edition_held")));
    }
    match m.string("status")?.as_str() {
        "draft" => Ok(false),
        "reviewed" if reviewers.difference(&authors).next().is_some() => Ok(true),
        "reviewed" => Err(wrong(m.ptr("reviewers"))),
        _ => Err(wrong(m.ptr("status"))),
    }
}

fn read_map(value: CValue) -> Result<MpeMap, MpeError> {
    let at = within(MAP);
    let mut m =
        Members::of(value.clone(), "", &["map_id", "review", "schema", "standard", "terms"]).map_err(within(MAP))?;
    if m.string("schema").map_err(&at)? != MAP_SCHEMA {
        return Err(bad(MAP, "/schema"));
    }
    let id = m.string("map_id").map_err(&at)?;
    if !is_map_id(&id) {
        return Err(bad(MAP, "/map_id"));
    }
    let standard = m.need("standard").map_err(&at)?;
    let mut standard = Members::of(standard, "/standard", &["designator", "edition"]).map_err(&at)?;
    standard.string("designator").map_err(&at)?;
    standard.string("edition").map_err(&at)?;
    let mut terms = Vec::new();
    let mut names = BTreeSet::new();
    for (i, t) in array(m.need("terms").map_err(&at)?, "/terms", MAX_TERMS).map_err(&at)?.into_iter().enumerate() {
        let term = read_term(t, &format!("/terms/{i}")).map_err(&at)?;
        // `EX.L` and `EX_L` would share the names of their parameters.
        if !names.insert(param_name(&term.symbol)) {
            return Err(bad(MAP, format!("/terms/{i}/symbol")));
        }
        terms.push(term);
    }
    let reviewed = read_review(m.need("review").map_err(&at)?).map_err(&at)?;
    Ok(MpeMap { id, terms, reviewed, value })
}

// ------------------------------------------------------------------ the MPE of a term

/// One MPE in SI: `a`, or `a + L/divisor`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mpe {
    /// The constant part, above zero.
    pub a: f64,
    /// Metres of length for each unit of MPE, above zero.
    pub divisor: Option<f64>,
}

/// A term with its values.
#[derive(Debug, Clone, PartialEq)]
pub struct DerivedTerm {
    /// The term of the table.
    pub term: MpeTerm,
    /// Its MPE; of several, the smallest counts.
    pub mpe: Vec<Mpe>,
}

/// sqrt(3) as the sum of two doubles.
const SQRT_3: (f64, f64) = (1.7320508075688772, 1.0035084221806903e-16);

/// `a + b` and the rounding error of it (Knuth).
fn two_sum(a: f64, b: f64) -> (f64, f64) {
    let s = a + b;
    let t = s - a;
    (s, (a - (s - t)) + (b - t))
}

/// `a * b` and the rounding error of it (Dekker, with the splitting of Veltkamp). Exact unless a
/// factor is above 2^996 or the product near the smallest doubles, which no MPE is.
fn two_product(a: f64, b: f64) -> (f64, f64) {
    let split = |x: f64| {
        let c = 134_217_729.0 * x;
        let hi = c - (c - x);
        (hi, x - hi)
    };
    let p = a * b;
    let ((ah, al), (bh, bl)) = (split(a), split(b));
    (p, ((ah * bh - p) + ah * bl + al * bh) + al * bl)
}

/// `(h + t) / (d.0 + d.1)` as a sum of two doubles.
fn divide((h, t): (f64, f64), d: (f64, f64)) -> (f64, f64) {
    let q = h / d.0;
    let (p, e) = two_product(q, d.0);
    two_sum(q, (((h - p) - e) - q * d.1 + t) / d.0)
}

impl Mpe {
    /// The MPE at `length` metres, as a sum of two doubles.
    fn at(&self, length: f64) -> (f64, f64) {
        let Some(divisor) = self.divisor else { return (self.a, 0.0) };
        let (q, ql) = divide((length, 0.0), (divisor, 0.0));
        let (h, t) = two_sum(self.a, q);
        two_sum(h, t + ql)
    }
}

impl DerivedTerm {
    /// The standard uncertainty of the term at a length of `length` metres (REQ-006): MPE/sqrt(3)
    /// or MPE/k. It is computed with two doubles, so the only error to speak of is that of the last
    /// rounding and those of the constants in SI. `None` beyond the length the term is for.
    pub fn standard_uncertainty(&self, length: f64) -> Option<f64> {
        if !(0.0..=self.term.max_length).contains(&length) {
            return None;
        }
        let smaller = |a: (f64, f64), b: (f64, f64)| if (b.0, b.1) < (a.0, a.1) { b } else { a };
        let mpe = self.mpe.iter().map(|m| m.at(length)).reduce(smaller)?;
        let u = divide(
            mpe,
            match self.term.spread {
                Spread::Rectangular => SQRT_3,
                Spread::NormalK(k) => (k, 0.0),
            },
        );
        Some(u.0)
    }
}

// ------------------------------------------------------------------ the derivation

/// A derived model with its record.
#[derive(Debug, Clone, PartialEq)]
pub struct Derived {
    /// The model.
    pub model: InstrumentModel,
    /// The terms, in the order of the table.
    pub terms: Vec<DerivedTerm>,
    /// Whether the table is a draft, so nothing may be kept of this.
    pub draft: bool,
    /// The canonical derivation record.
    pub record: Vec<u8>,
    /// Its SHA-256.
    pub record_digest: Digest,
    /// The canonical `{"map", "record", "values"}`, from which the derivation can be repeated.
    pub evidence: Vec<u8>,
}

fn read_mpe(formula: &Formula, v: CValue, at: &str, symbol: &str) -> Result<Vec<Mpe>, MpeError> {
    let err = within(VALUES);
    let mismatch = || MpeError::UnitMismatch { symbol: symbol.to_owned() };
    let positive = |m: &mut Members, k: &str, shift: i32| {
        let text = m.string(k).map_err(within(VALUES))?;
        number_to_si(&text, shift).filter(|x| *x > 0.0).ok_or_else(|| bad(VALUES, m.ptr(k)))
    };
    // The unit of a member, which has to be of the kind the formula has.
    let shift = |m: &mut Members, k: &str, want: SiUnit| {
        let unit = m.string(k).map_err(within(VALUES))?;
        let (got, shift) = unit_of(&unit).ok_or_else(|| bad(VALUES, m.ptr(k)))?;
        if got == want {
            Ok(shift)
        } else {
            Err(mismatch())
        }
    };
    match formula {
        Formula::Constant(want) => {
            let mut m = Members::of(v, at, &["a", "unit"]).map_err(&err)?;
            let by = shift(&mut m, "unit", *want)?;
            Ok(vec![Mpe { a: positive(&mut m, "a", by)?, divisor: None }])
        }
        Formula::ConstantPlusLength => {
            let mut m = Members::of(v, at, &["a", "divisor", "length_unit", "unit"]).map_err(&err)?;
            let by = shift(&mut m, "unit", SiUnit::Metre)?;
            let length = shift(&mut m, "length_unit", SiUnit::Metre)?;
            // MPE[unit] = L[length_unit] / divisor, so in SI the divisor has both powers of ten.
            Ok(vec![Mpe { a: positive(&mut m, "a", by)?, divisor: Some(positive(&mut m, "divisor", length - by)?) }])
        }
        Formula::MinOf(parts) => {
            let mut m = Members::of(v, at, &["min_of"]).map_err(&err)?;
            let list = m.ptr("min_of");
            let items = array(m.need("min_of").map_err(&err)?, &list, MAX_PARTS).map_err(&err)?;
            if items.len() != parts.len() {
                return Err(bad(VALUES, list));
            }
            let each = parts.iter().zip(items).enumerate();
            let each = each.map(|(i, (f, v))| read_mpe(f, v, &format!("{list}/{i}"), symbol));
            Ok(each.collect::<Result<Vec<_>, _>>()?.concat())
        }
    }
}

/// The parameters of a term, in the wire form of the model.
fn params_of(t: &DerivedTerm) -> Vec<CValue> {
    let name = param_name(&t.term.symbol);
    let h = |x: f64| CValue::Str(hex(x));
    let dist = match t.term.spread {
        Spread::Rectangular => obj([("kind", s("rect")), ("params", obj([("a", h(-1.0)), ("b", h(1.0))]))]),
        Spread::NormalK(k) => obj([("kind", s("normal")), ("params", obj([("mu", h(0.0)), ("sigma", h(1.0 / k))]))]),
    };
    let error = obj([("dist", dist), ("name", s(&format!("err_{name}"))), ("unit", s("1")), ("value", h(0.0))]);
    let mut out = vec![error];
    let one = t.mpe.len() == 1;
    let unit = unit_kind(&t.term.formula).as_str();
    for (i, m) in t.mpe.iter().enumerate() {
        let part = if one { String::new() } else { format!("_{}", i + 1) };
        out.push(obj([("name", s(&format!("mpe_{name}{part}_a"))), ("unit", s(unit)), ("value", h(m.a))]));
        if let Some(d) = m.divisor {
            out.push(obj([("name", s(&format!("mpe_{name}{part}_divisor"))), ("unit", s("1")), ("value", h(d))]));
        }
    }
    out
}

fn term_value(t: &DerivedTerm) -> CValue {
    let h = |x: f64| CValue::Str(hex(x));
    let unit = unit_kind(&t.term.formula).as_str();
    let mpe = t.mpe.iter().map(|m| {
        let mut o = BTreeMap::from([("a".to_owned(), h(m.a)), ("unit".to_owned(), s(unit))]);
        if let Some(d) = m.divisor {
            o.insert("divisor".to_owned(), h(d));
        }
        CValue::Obj(o)
    });
    let spread = match t.term.spread {
        Spread::Rectangular => obj([("kind", s("rectangular"))]),
        Spread::NormalK(k) => obj([("k", h(k)), ("kind", s("normal_k"))]),
    };
    let kinds = t.term.task_kinds.iter().map(|k| s(k)).collect();
    obj([
        ("applicability", obj([("max_length", h(t.term.max_length)), ("task_kinds", CValue::Arr(kinds))])),
        ("clause", s(&t.term.clause)),
        ("contributor_id", s(&t.term.contributor_id)),
        ("distribution", spread),
        ("mpe", CValue::Arr(mpe.collect())),
        ("symbol", s(&t.term.symbol)),
    ])
}

/// Derives the model of the datasheet `values` with the table `map` (REQ-001, -002, -003, -006).
/// A draft table derives too, and the result says so; it is up to the command to refuse it.
pub fn derive(map: &MpeMap, values: &[u8]) -> Result<Derived, MpeError> {
    let value = json(values, VALUES)?;
    let err = within(VALUES);
    const KEYS: [&str; 6] = ["device_class", "max_length", "model", "schema", "source", "terms"];
    let mut m = Members::of(value.clone(), "", &KEYS).map_err(&err)?;
    if m.string("schema").map_err(&err)? != VALUES_SCHEMA {
        return Err(bad(VALUES, "/schema"));
    }
    let CValue::Obj(mut given) = m.need("terms").map_err(&err)? else { return Err(bad(VALUES, "/terms")) };
    let mut terms = Vec::with_capacity(map.terms.len());
    for term in &map.terms {
        let v = given.remove(&term.symbol).ok_or_else(|| MpeError::TermMissing { symbol: term.symbol.clone() })?;
        let mpe = read_mpe(&term.formula, v, &pointer("/terms", &term.symbol), &term.symbol)?;
        terms.push(DerivedTerm { term: term.clone(), mpe });
    }
    if let Some(k) = given.keys().next() {
        let shown = if is_label(k) { k.clone() } else { model::UNSHOWN_NAME.to_owned() };
        return Err(bad(VALUES, pointer("/terms", &shown)));
    }
    let own = m.take("max_length").map(|v| length(v, "/max_length")).transpose().map_err(&err)?;
    for t in &mut terms {
        // The instrument may end before the term does.
        t.term.max_length = own.map_or(t.term.max_length, |x| x.min(t.term.max_length));
    }
    let longest = terms.iter().map(|t| t.term.max_length).fold(f64::INFINITY, f64::min);

    let axis = [("axis", s("length")), ("max", s(&hex(longest))), ("min", s("0")), ("unit", s("m"))];
    let mut document = BTreeMap::from([
        ("kind".to_owned(), s("spec_derived")),
        ("params".to_owned(), CValue::Arr(terms.iter().flat_map(params_of).collect())),
        ("range".to_owned(), CValue::Arr(vec![obj(axis)])),
        ("schema".to_owned(), s(model::SCHEMA)),
    ]);
    for (from, to) in [("model", "id"), ("device_class", "device_class"), ("source", "source")] {
        if let Some(v) = m.take(from) {
            document.insert(to.to_owned(), v);
        }
    }
    let model = InstrumentModel::parse(&canonical(&CValue::Obj(document), VALUES)?).map_err(MpeError::Model)?;

    let digest = |d: Digest| s(d.as_str());
    let record = obj([
        ("map_digest", digest(map.digest()?)),
        ("map_id", s(&map.id)),
        ("model", s(&model.id())),
        ("model_digest", digest(model.digest())),
        ("schema", s(RECORD_SCHEMA)),
        ("terms", CValue::Arr(terms.iter().map(term_value).collect())),
        ("uec_max", CValue::Num(f64::from(UEC_MAX))),
        ("values_digest", digest(digest_of(&value, VALUES)?)),
    ]);
    let bytes = canonical(&record, VALUES)?;
    let evidence = canonical(&obj([("map", map.value.clone()), ("record", record), ("values", value)]), VALUES)?;
    let record_digest = sha256_digest(&bytes);
    Ok(Derived { model, terms, draft: !map.reviewed, record: bytes, record_digest, evidence })
}
