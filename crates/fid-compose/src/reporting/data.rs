//! The project as a report sees it at the current head: its stages, the results that were imported into them
//! and the distances and angles that were measured in them, in the forms that `RPT.MODEL.BIND` reads.
//!
//! Every value is one [`Value`], wherever it comes from ([`Origin`]). What was measured here has no uncertainty
//! and no decision rule yet, so its decision is `NOT_DECIDABLE` (`rule_missing`).
//!
//! An imported result is the claim of its source file. Its pass or fail was not decided here, so the report
//! gets the decision `NOT_DECIDABLE` (`label_only`) under `dr:as-reported-by-source@1`, and the uncertainty
//! statement of the import, which says that there is no uncertainty. What the file says stands in a table of
//! its own.
//!
//! A value that cannot be shown exactly as a quantity (no unit, a unit that reports do not know, a number in
//! another form or with more than [`MAX_DIGITS`] digits, limits that contradict each other) has no row in the
//! table of results. It is only in the table of the file, which has the texts of the file.
//!
//! What the project has and a report does not show is in [`Data::left_out`].

use super::left_out::{LeftOut, Why};
use super::measured::Relation;
use super::omit::{Omissions, Shown};
use super::run::OfRun;
use crate::interop::{bad, fields, get, payload, text, Fields};
use fid_bus::error::BusError;
use fid_bus::handler::{EntityId, StateView};
use fid_canon::CValue::{self, Null, Str};
use fid_construct_cmd::relate::{RELATION_TYPES, RELATION_VALUE_KIND};
use fid_io_res::trans::model::compare::{stored, stored_mismatch};
use fid_io_res::trans::model::{decimal_places, transcribe, SourceInfo};
use fid_num::kdec::Decimal;
use fid_project::{uuid_v5, ElementState, IdService, ReplaySource, Tree, Uuid};
use fid_report::bind::{
    AtHead, CharacteristicItem, EntityKind, JournalHead, JournalReads, Journaled, MemoryGenMetadata, MemoryModel,
    ResultItem, RunItem, StageItem, RESULT_RECORD_SCHEMA_V2,
};
use fid_report::fmt::{Characteristic, LimitSet, LimitUnit, SiValue, ValueKind};
use fid_types::kinds::{Kinds, Mismatch};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

/// Decimals of so many digits have a binary number of their own, which gives the digits back.
const MAX_DIGITS: u32 = 15;

/// Where a value is, compared with its limits. For an imported one both are as the file states them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    Inside,
    Above,
    Below,
    NoLimits,
    /// The lower limit is above the upper one.
    Contradiction,
    /// One of value and limits is a size and the other a deviation, or nothing shows which it is.
    OtherKind(Mismatch),
    Unknown,
}

/// Where a value comes from. The order is that of the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Origin {
    /// Measured in this project.
    Measured,
    /// Imported from a file, an index into [`Data::files`].
    File(usize),
}

/// One value with what it is compared with. Status, part and time are what a source file says.
pub(super) struct Value {
    pub name: String,
    pub part: Option<String>,
    pub stage: Uuid,
    pub value: String,
    pub nominal: Option<String>,
    /// The value minus the nominal, if there is one that can be read.
    pub deviation: Option<String>,
    pub limits: String,
    pub place: Place,
    /// How far the value is beyond the limit, if that can be calculated.
    pub beyond: Option<String>,
    pub status: Option<String>,
    pub uncertainty: Option<String>,
    /// Whether the project has an uncertainty for the value, which the report does not show yet.
    pub evaluated: bool,
    pub measured: Option<String>,
    pub origin: Origin,
    /// Of a value measured here: what was measured between which elements.
    pub how: Option<String>,
    /// It is compared with its limits, and nothing in the file confirms that these are of its kind.
    pub unconfirmed: bool,
    /// Whether the table of results has the value too.
    pub shown: bool,
}

impl Place {
    pub(super) fn words(self) -> &'static str {
        match self {
            Place::Inside => "inside",
            Place::Above => "above the upper limit",
            Place::Below => "below the lower limit",
            Place::NoLimits => "no limits",
            Place::Contradiction => "limits contradict each other",
            Place::OtherKind(Mismatch::LimitsAreDeviations) => "not comparable, the limits look like deviations",
            Place::OtherKind(Mismatch::ValueIsDeviation) => "not comparable, the value looks like a deviation",
            Place::OtherKind(Mismatch::Unclear) => "not comparable, these can be sizes or deviations",
            Place::Unknown => "cannot be compared",
        }
    }
}

impl Value {
    pub(super) fn imported(&self) -> bool {
        matches!(self.origin, Origin::File(_))
    }

    /// Where the value is, in words.
    pub(super) fn compared(&self) -> String {
        match (self.place, &self.beyond) {
            (Place::NoLimits, _) if self.imported() => "no limits in the file".to_owned(),
            (place, Some(beyond)) => format!("{beyond} {}", place.words()),
            (place, None) => place.words().to_owned(),
        }
    }
}

/// A row of a source file that the import left out.
pub(super) struct Skipped {
    pub at: String,
    pub characteristic: Option<String>,
    pub value: Option<String>,
    pub status: Option<String>,
    pub why: String,
}

/// A file from which results were imported.
pub(super) struct SourceFile {
    pub software: String,
    pub sha256: String,
    pub imported_at: String,
    /// The first rows that were left out, and how many there are.
    pub skipped: Vec<Skipped>,
    pub skipped_count: usize,
}

pub(super) struct Data {
    pub model: MemoryModel,
    pub metadata: MemoryGenMetadata,
    /// Label of every stage that is not removed, in project order.
    pub stages: Vec<(Uuid, String)>,
    pub values: Vec<Value>,
    pub files: Vec<SourceFile>,
    /// The results that were deleted and not imported again, with the reason (D-114).
    pub deleted: Vec<(Value, String)>,
    pub left_out: Vec<LeftOut>,
    /// The results among `values`, and those that somebody left out.
    pub results: [Vec<Shown>; 2],
    /// The lines about the part and who measured it with what ([`super::stated`]).
    pub stated: Vec<String>,
    /// What the report is of: `this project`, or `this run` on the branch of a program run.
    pub here: &'static str,
    /// The records of the values that the project has an uncertainty for ([`Value::evaluated`]).
    pub evaluated: BTreeSet<Uuid>,
    /// Where the first value of each characteristic is among `values`: every table has the same order.
    pub order: BTreeMap<Uuid, usize>,
    /// The namespace of the IDs that are made here.
    namespace: Uuid,
    project: Uuid,
    entities: BTreeMap<Uuid, (EntityKind, Vec<u8>)>,
    statements: BTreeMap<Digest, Vec<u8>>,
}

/// A unit that reports show, and how a number in it becomes one in SI units.
#[derive(Clone, Copy)]
pub(super) struct Unit {
    pub kind: ValueKind,
    pub shown: fid_num::fmt::Unit,
    si: &'static str,
    /// The factor to metres as `digits` and a power of ten.
    factor: (u128, i32),
}

impl Unit {
    pub fn of(symbol: &str) -> Option<Unit> {
        use fid_num::fmt::Unit as Shown;
        let (shown, factor) = match symbol {
            "m" => (Shown::M, (1, 0)),
            "mm" => (Shown::Mm, (1, -3)),
            "um" | "\u{b5}m" | "\u{3bc}m" => (Shown::Um, (1, -6)),
            "in" => (Shown::In, (254, -4)),
            "deg" | "\u{b0}" => (Shown::Deg, (1, 0)),
            "rad" => (Shown::Rad, (1, 0)),
            "1" => (Shown::One, (1, 0)),
            _ => return None,
        };
        let (kind, si) = match shown {
            Shown::Deg | Shown::Rad => (ValueKind::Angle, "si:rad"),
            Shown::One => (ValueKind::Scalar, "si:1"),
            _ => (ValueKind::Length, "si:m"),
        };
        Some(Unit { kind, shown, si, factor })
    }

    /// `number` in metres, radians or 1. Degrees stay degrees.
    pub fn scaled(&self, number: &str) -> Option<Decimal> {
        let number = decimal(number)?;
        let (digits, power) = self.factor;
        let factor = Decimal::new(false, digits, 0).ok()?;
        number.mul(&factor).ok()?.shift10(power).ok()
    }

    /// The nearest binary number of `number` in SI units.
    pub fn si(&self, number: &str) -> Option<f64> {
        let value = self.scaled(number)?.to_f64().ok()?;
        let value = if self.degrees() { value * (core::f64::consts::PI / 180.0) } else { value };
        value.is_finite().then_some(value)
    }

    fn degrees(&self) -> bool {
        self.shown == fid_num::fmt::Unit::Deg
    }
}

/// What the drawing asks for, as far as it is known. Values that share all of it share a row.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Requirement {
    name: String,
    /// Measured in this project. Such a value never shares a row with one that was imported.
    measured: bool,
    unit: String,
    nominal: Option<String>,
    lower: Option<String>,
    upper: Option<String>,
    /// Further values of the same stage.
    copy: usize,
}

struct Found {
    stage: Uuid,
    requirement: Requirement,
    decimals: usize,
    /// Digits before the point of the longest number.
    whole: u32,
    /// Bits of the value in SI units.
    bits: u64,
    from: From,
}

/// What the record of a result is made of.
enum From {
    Import { result: Fields, record: Fields },
    Relation { element: Uuid, value: Digest, algorithm: String },
}

fn optional<'a>(o: &'a Fields, key: &str) -> Option<&'a str> {
    match o.get(key) {
        Some(Str(s)) if !s.trim().is_empty() => Some(s),
        _ => None,
    }
}

/// Text in the order in which a person counts: `C2` before `C10`.
pub(super) fn natural(name: &str) -> Vec<(bool, usize, String)> {
    let mut parts: Vec<(bool, String)> = Vec::new();
    for c in name.chars() {
        let digit = c.is_ascii_digit();
        match parts.last_mut() {
            Some((d, part)) if *d == digit => part.push(c),
            _ => parts.push((digit, c.to_string())),
        }
    }
    parts
        .into_iter()
        .map(|(digit, part)| {
            let part = if digit { part.trim_start_matches('0').to_owned() } else { part };
            // Numbers of more digits are greater. The length of other text does not matter.
            (!digit, if digit { part.len() } else { 0 }, part)
        })
        .collect()
}

fn name(result: &Fields) -> Result<String, BusError> {
    let mut name = text(result, "characteristic")?.to_owned();
    if let Some(measurand) = optional(result, "measurand").filter(|m| *m != name) {
        name = format!("{name} {measurand}");
    }
    if let Some(part) = optional(result, "part") {
        name = format!("{name}, part {part}");
    }
    if let Some(reading) = optional(result, "source_occurrence") {
        name = format!("{name}, reading {reading}");
    }
    Ok(name)
}

/// The value as a quantity, unless it cannot be shown as one.
fn quantity(result: &Fields, record: &Fields, name: &str, stage: Uuid) -> Result<Option<Found>, BusError> {
    let value = fields(get(result, "value")?)?;
    let reported = fields(get(result, "as_reported")?)?;
    if text(result, "evaluation_basis")? != "RESULTS_ONLY" {
        return Ok(None);
    }
    let Some((symbol, unit)) = optional(value, "unit").and_then(|s| Some((s, Unit::of(s)?))) else { return Ok(None) };
    let number = text(value, "text")?;
    let asked = ["nominal", "lower_limit", "upper_limit"].map(|key| optional(reported, key).map(str::to_owned));
    if asked.iter().flatten().any(|n| unit.scaled(n).is_none())
        || contradict(reported)
        || stored_mismatch(&CValue::Obj(result.clone())).is_some()
    {
        return Ok(None);
    }
    let Some(si) = unit.si(number) else { return Ok(None) };
    let numbers = || asked.iter().flatten().map(String::as_str).chain([number]);
    let decimals = numbers().filter_map(decimal_places).max();
    let whole = numbers().filter_map(|n| whole_digits(&decimal(n)?)).max().unwrap_or(0);
    let [nominal, lower, upper] = asked;
    Ok(Some(Found {
        stage,
        requirement: Requirement {
            name: name.to_owned(),
            measured: false,
            unit: symbol.to_owned(),
            nominal,
            lower,
            upper,
            copy: 0,
        },
        decimals: decimals.unwrap_or(0),
        whole,
        bits: si.to_bits(),
        from: From::Import { result: result.clone(), record: record.clone() },
    }))
}

fn decimal(number: &str) -> Option<Decimal> {
    Decimal::parse(number.trim().strip_prefix('+').unwrap_or(number.trim())).ok()
}

/// How many digits `number` has before its point. Zeros in front do not count.
fn whole_digits(number: &Decimal) -> Option<u32> {
    let digits = i32::try_from(number.coeff().checked_ilog10().map_or(0, |n| n + 1)).ok()?;
    u32::try_from((digits + number.exp10()).max(0)).ok()
}

/// `a` minus `b` with the decimals of the one that has more, if so many digits can be calculated.
pub(super) fn difference(a: &str, b: &str) -> Option<String> {
    let places = decimal_places(a)?.max(decimal_places(b)?);
    let whole = |number: &str| {
        let number = decimal(number)?;
        let zeros = i32::try_from(places).ok()?.checked_add(number.exp10())?;
        let coeff = i128::try_from(number.coeff()).ok()?;
        let whole = coeff.checked_mul(10_i128.checked_pow(u32::try_from(zeros).ok()?)?)?;
        Some(if number.is_negative() { -whole } else { whole })
    };
    let difference = whole(a)?.checked_sub(whole(b)?)?;
    let digits = format!("{:0>width$}", difference.unsigned_abs(), width = places + 1);
    let (before, after) = digits.split_at_checked(digits.len() - places)?;
    let sign = if difference < 0 { "-" } else { "" };
    Some(if places == 0 { format!("{sign}{before}") } else { format!("{sign}{before}.{after}") })
}

/// How far `value` is beyond the limit that `place` names. Nothing if the digits do not show it.
fn beyond(place: Place, value: &str, [lower, upper]: [Option<&str>; 2]) -> Option<String> {
    let by = match place {
        Place::Above => difference(value, upper?)?,
        Place::Below => difference(lower?, value)?,
        _ => return None,
    };
    (!by.starts_with('-') && by.chars().any(|c| ('1'..='9').contains(&c))).then_some(by)
}

/// `number` with the other sign.
pub(super) fn negated(number: &str) -> String {
    match number.strip_prefix('-') {
        Some(number) => number.to_owned(),
        None => format!("-{}", number.strip_prefix('+').unwrap_or(number)),
    }
}

/// Whether the lower limit is above the upper one.
fn contradict(reported: &Fields) -> bool {
    let limit = |key| optional(reported, key).and_then(decimal);
    matches!((limit("lower_limit"), limit("upper_limit")), (Some(lower), Some(upper)) if lower > upper)
}

fn skipped(row: &CValue) -> Result<Skipped, BusError> {
    let row = fields(row)?;
    let said = |key| optional(row, key).map(str::to_owned);
    let why = match (text(row, "column")?, text(row, "reason")?) {
        ("actual", _) if said("value").is_none() => "it has no value".to_owned(),
        ("actual", _) => "the value is not a number".to_owned(),
        ("", "characteristic_not_found") => "the project does not have this characteristic".to_owned(),
        ("", "characteristic_ambiguous") => {
            "more than one characteristic of this run has this ID, and its name does not say which it is".to_owned()
        }
        ("", "missing_characteristic") => "it names no characteristic".to_owned(),
        ("", reason) => reason.replace('_', " "),
        (column, _) => format!("nothing readable in the column for the {}", column.replace('_', " ")),
    };
    Ok(Skipped {
        at: text(row, "at")?.to_owned(),
        characteristic: said("characteristic"),
        value: said("value"),
        status: said("status"),
        why,
    })
}

fn source_file(record: &Fields) -> Result<SourceFile, BusError> {
    let rows = match record.get("skipped_rows") {
        Some(CValue::Arr(rows)) => rows.iter().map(skipped).collect::<Result<Vec<_>, _>>()?,
        _ => vec![],
    };
    let count = match record.get("skipped_row_count") {
        Some(CValue::U64(n)) => usize::try_from(*n).unwrap_or(usize::MAX),
        Some(CValue::Num(n)) => *n as usize,
        _ => 0,
    };
    Ok(SourceFile {
        software: format!("{} {}", text(record, "source_software")?, text(record, "source_version")?),
        sha256: text(record, "file_sha256")?.to_owned(),
        imported_at: text(record, "imported_at")?.to_owned(),
        skipped_count: count.max(rows.len()),
        skipped: rows,
    })
}

fn with_unit(number: &str, unit: Option<&str>) -> String {
    // "0.5 1" could be read as 0.51, so the unit of a plain number is not shown.
    unit.filter(|unit| *unit != "1").map_or_else(|| number.to_owned(), |unit| format!("{number} {unit}"))
}

/// `min 19.95 mm, max 20.05 mm`, or nothing without a limit.
fn limits([lower, upper]: [Option<String>; 2]) -> String {
    let sides = [lower.map(|n| format!("min {n}")), upper.map(|n| format!("max {n}"))];
    sides.into_iter().flatten().collect::<Vec<_>>().join(", ")
}

/// A distance or an angle that was measured in this project, as `name`.
fn measured(relation: &Relation, name: &str, how: String, stage: Uuid) -> Value {
    let with_unit = |number: &String| with_unit(number, Some(relation.unit));
    let sums = [relation.lower.as_ref().map(with_unit), relation.upper.as_ref().map(with_unit)];
    Value {
        name: name.to_owned(),
        part: None,
        stage,
        value: with_unit(&relation.value),
        nominal: relation.nominal.as_ref().map(with_unit),
        deviation: relation.deviation.as_ref().map(with_unit),
        limits: relation.asked.clone().unwrap_or_else(|| limits(sums)),
        place: relation.place,
        beyond: beyond(relation.place, &relation.value, [relation.lower.as_deref(), relation.upper.as_deref()])
            .map(|by| with_unit(&by)),
        status: None,
        uncertainty: None,
        evaluated: false,
        measured: None,
        origin: Origin::Measured,
        how: Some(how),
        unconfirmed: false,
        shown: relation.asked.is_none(),
    }
}

fn imported(result: &Fields, file: usize, name: &str, stage: Uuid) -> Result<Value, BusError> {
    let value = fields(get(result, "value")?)?;
    let reported = fields(get(result, "as_reported")?)?;
    let unit = optional(value, "unit");
    let with_unit = |number: &str| with_unit(number, unit);
    let limits = limits(["lower_limit", "upper_limit"].map(|key| optional(reported, key).map(with_unit)));
    let (other_kind, unconfirmed) = match stored(&CValue::Obj(result.clone())) {
        Kinds::Different(why) => (Some(why), false),
        found => (None, found == Kinds::Unsaid),
    };
    let place = match (text(result, "side")?, limits.is_empty()) {
        _ if contradict(reported) => Place::Contradiction,
        // Also of a project that an earlier version wrote, which compared such a value.
        _ if other_kind.is_some() => other_kind.map_or(Place::Unknown, Place::OtherKind),
        ("INSIDE", _) => Place::Inside,
        ("ABOVE_UPPER", _) => Place::Above,
        ("BELOW_LOWER", _) => Place::Below,
        (_, true) => Place::NoLimits,
        _ => Place::Unknown,
    };
    Ok(Value {
        name: name.to_owned(),
        part: optional(result, "part").map(str::to_owned),
        stage,
        value: with_unit(text(value, "text")?),
        nominal: optional(reported, "nominal").map(with_unit),
        deviation: optional(reported, "nominal")
            .and_then(|nominal| difference(text(value, "text").ok()?, nominal))
            .map(|n| with_unit(&n)),
        limits,
        place,
        beyond: beyond(place, text(value, "text")?, ["lower_limit", "upper_limit"].map(|key| optional(reported, key)))
            .map(|by| with_unit(&by)),
        status: optional(reported, "status").map(str::to_owned),
        uncertainty: optional(reported, "uncertainty").map(str::to_owned),
        evaluated: false,
        measured: optional(reported, "measured_at").map(str::to_owned),
        origin: Origin::File(file),
        how: None,
        unconfirmed: unconfirmed && matches!(place, Place::Inside | Place::Above | Place::Below),
        shown: false,
    })
}

/// The record of the result as GDT writes one (`fid.gdt-result/2`), so that reports read one form.
fn result_record(found: &Found, si: &str, head: &Digest) -> Result<CValue, BusError> {
    let s = |v: &str| Str(v.to_owned());
    let name = &found.requirement.name;
    let (characteristic, basis, statement, rule, reason, algorithm, inputs, source) = match &found.from {
        From::Import { result, .. } => {
            let digest = text(fields(get(result, "record")?)?, "digest")?;
            (
                text(result, "characteristic")?,
                "RESULTS_ONLY",
                s(text(result, "uncertainty_digest")?),
                s(text(fields(get(result, "decision")?)?, "rule")?),
                "label_only",
                Null,
                get(result, "input_digests")?.clone(),
                Some((digest, text(result, "id")?)),
            )
        }
        From::Relation { value, algorithm, .. } => {
            let inputs = CValue::Arr(vec![s(value.as_str())]);
            (name.as_str(), "FEATURES", Null, Null, "rule_missing", s(algorithm), inputs, None)
        }
    };
    let mut record = BTreeMap::from([
        ("schema", s(RESULT_RECORD_SCHEMA_V2)),
        ("run", s(&found.stage.to_string())),
        ("characteristic", s(characteristic)),
        ("measurand", s(name)),
        ("evaluation_basis", s(basis)),
        ("value", super::obj([("value", s(&format!("0x{:016x}", found.bits))), ("unit", s(si))])),
        (
            "uncertainty",
            super::obj([
                ("class", s("UEC-0")),
                ("uec0_reason", s("u_missing")),
                ("method", Null),
                ("statement", statement),
                ("claimed", CValue::Bool(false)),
                ("declared_input", CValue::Bool(false)),
                ("uncharacterized_input", CValue::Bool(false)),
            ]),
        ),
        (
            "decision",
            super::obj([
                ("source", s("unc")),
                ("rule", rule),
                ("outcome", s("NOT_DECIDABLE")),
                ("reason", s(reason)),
                ("basis", Null),
            ]),
        ),
        ("algorithm", algorithm),
        ("kernel_version", Null),
        ("input_digests", inputs),
        ("journal_entry", s(head.as_str())),
        ("interpretation", s("provisional")),
        ("interpretation_rules", CValue::Arr(vec![])),
        ("interpretation_register", s("none")),
    ]);
    if let Some((digest, result)) = source {
        record.extend([("source_record", s(digest)), ("source_result", s(result))]);
    }
    Ok(CValue::Obj(record.into_iter().map(|(key, value)| (key.to_owned(), value)).collect()))
}

fn derived(namespace: &Uuid, value: &CValue) -> Result<Uuid, BusError> {
    Ok(uuid_v5(namespace, &bytes(value)?))
}

/// The distance or angle with the value `digest`, if this version can show it.
fn relation(view: &dyn StateView, digest: &Digest) -> Result<Option<Relation>, BusError> {
    let value = view.entity(&EntityId::new(digest.as_str())?).filter(|v| v.kind == RELATION_VALUE_KIND);
    let value = value.ok_or_else(|| bad("the value of a measured distance or angle is missing"))?;
    Relation::read(value.body)
}

/// Says so if the value `digest`, which the report does not show, is outside of its limits.
pub(super) fn was_outside(view: &dyn StateView, digest: Option<Digest>) -> Result<Option<String>, BusError> {
    let Some(digest) = digest else { return Ok(None) };
    let place = relation(view, &digest)?.map(|relation| relation.place);
    Ok(place.filter(|place| matches!(place, Place::Above | Place::Below)).map(|_| "outside its limits".to_owned()))
}

/// The end of `id` that no other of `all` has, for things with the same name.
pub(super) fn end_of(id: &Uuid, all: &[Uuid]) -> String {
    /// Fewer digits would look like a number of something.
    const LEAST: usize = 4;
    let id = id.to_string();
    let others: Vec<String> = all.iter().map(Uuid::to_string).filter(|other| *other != id).collect();
    let ends = (LEAST..id.len()).filter_map(|n| id.get(id.len() - n..));
    let mut own = ends.filter(|end| !others.iter().any(|other| other.ends_with(end)));
    format!("\u{2026}{}", own.next().unwrap_or(&id))
}

/// What the project calls a stage, also a removed one. Two stages can have the same label: then with the end of the ID.
pub(super) fn label(tree: &Tree, id: &Uuid) -> Option<String> {
    let of = |id: &Uuid| tree.stage(id).map(|stage| stage.label().as_untrusted_str());
    let label = of(id)?;
    let same: Vec<Uuid> = tree.stages().iter().filter(|other| of(other) == Some(label)).copied().collect();
    Some(if same.len() > 1 { format!("{label} ({})", end_of(id, &same)) } else { label.to_owned() })
}

fn bytes(value: &CValue) -> Result<Vec<u8>, BusError> {
    fid_canon::to_canonical_bytes(value).map_err(|_| bad("the result has no canonical form"))
}

impl Data {
    /// The results at the head of `view`, of every stage or of the run that `only` is about. `scans` is what
    /// [`super::scans`] takes care of.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn read(
        view: &dyn StateView,
        tree: &Tree,
        head: &Digest,
        namespace: Uuid,
        project: Uuid,
        scans: &super::scans::Comparisons,
        only: Option<&OfRun>,
        omitted: &Omissions,
    ) -> Result<Data, BusError> {
        let mut runs: Vec<Uuid> = Vec::new();
        let mut stages = Vec::new();
        let mut labels = Vec::new();
        for id in tree.stages().iter().filter(|id| only.is_none_or(|only| only.stage == **id)) {
            // A project without stages of its own has one that nobody named and that belongs to no run.
            let (run, removed, label) = match tree.stage(id) {
                Some(stage) => (stage.run(), stage.removed(), stage.label().as_untrusted_str()),
                None => (tree.root(), false, "Default stage"),
            };
            stages.push(StageItem { id: *id, run, removed });
            if !removed {
                labels.push((*id, label.to_owned()));
            }
            if !runs.contains(&run) {
                runs.push(run);
            }
        }
        // The order of the runs in the project stands for their start times, which it does not keep.
        let runs = runs.into_iter().zip(0..).map(|(id, start_ms)| RunItem { id, start_ms }).collect();
        let mut data = Data {
            model: MemoryModel {
                head: JournalHead::new(*head),
                characteristics: vec![],
                elements: vec![],
                stages,
                runs,
                results: vec![],
            },
            metadata: MemoryGenMetadata::default(),
            stages: labels,
            values: vec![],
            files: vec![],
            deleted: vec![],
            left_out: vec![],
            results: Default::default(),
            stated: vec![],
            here: if only.is_some() { "this run" } else { "this project" },
            evaluated: BTreeSet::new(),
            order: BTreeMap::new(),
            namespace,
            project,
            entities: BTreeMap::new(),
            statements: BTreeMap::new(),
        };
        data.results(view, tree, head, only, omitted)?;
        data.left_out.extend(super::left_out::elements(tree, scans, only));
        Ok(data)
    }

    fn results(
        &mut self,
        view: &dyn StateView,
        tree: &Tree,
        head: &Digest,
        only: Option<&OfRun>,
        omitted: &Omissions,
    ) -> Result<(), BusError> {
        let live: BTreeSet<Uuid> = self.stages.iter().map(|(id, _)| *id).collect();
        let uncertain = crate::decisions::Uncertain::read(tree, view)?;
        let mut files: BTreeMap<Digest, usize> = BTreeMap::new();
        // A file whose rows were all left out has a record and no result.
        for id in tree.tree_order() {
            let Some(element) = tree.element(id).filter(|e| e.type_id() == "results.transcription_record") else {
                continue;
            };
            for digest in element.slots().iter().filter(|(stage, _)| live.contains(stage)).filter_map(|(_, s)| s.digest)
            {
                if let std::collections::btree_map::Entry::Vacant(new) = files.entry(digest) {
                    new.insert(self.files.len());
                    self.files.push(source_file(fields(payload(view, &digest)?)?)?);
                }
            }
        }
        let mut found = Vec::new();
        for id in tree.tree_order() {
            let Some(element) = tree.element(id).filter(|e| e.type_id() == "results.transcribed_result") else {
                continue;
            };
            for (stage, slot) in element.slots() {
                let Some(digest) = slot.digest else { continue };
                // Another part, not a stage that was removed.
                if only.is_some_and(|only| only.stage != *stage) {
                    continue;
                }
                let result = fields(payload(view, &digest)?)?;
                if !live.contains(stage) {
                    let name = name(result)?;
                    // The file does not matter: only the value is looked at.
                    let bad = super::about::reason(&imported(result, 0, &name, *stage)?);
                    self.left_out.push(LeftOut { stage: label(tree, stage), bad, ..LeftOut::new(Why::Removed, name) });
                    continue;
                }
                let of_record = fields(get(result, "record")?)?;
                if omitted.has(id) {
                    let name = name(result)?;
                    let bad = super::about::reason(&imported(result, 0, &name, *stage)?);
                    self.results[1].push(Shown { id: *id, name, also: None, bad });
                    continue;
                }
                let digest = Digest::parse(text(of_record, "digest")?).map_err(bad)?;
                let record = fields(payload(view, &digest)?)?;
                let file = match files.get(&digest) {
                    Some(file) => *file,
                    None => {
                        files.insert(digest, self.files.len());
                        self.files.push(source_file(record)?);
                        self.files.len() - 1
                    }
                };
                let name = name(result)?;
                if let Some(one) = quantity(result, record, &name, *stage)? {
                    found.push((one, self.values.len()));
                }
                let mut value = imported(result, file, &name, *stage)?;
                value.evaluated = uncertain.has(stage, text(result, "characteristic")?, text(result, "id")?);
                self.results[0].push(Shown { id: *id, name: name.clone(), also: None, bad: None });
                self.values.push(value);
            }
        }
        found.extend(self.relations(view, tree, &live, only, omitted)?);
        let mut taken: BTreeSet<(Uuid, Requirement)> = BTreeSet::new();
        for (one, _) in &mut found {
            while !taken.insert((one.stage, one.requirement.clone())) {
                one.requirement.copy += 1;
            }
        }
        for gone in crate::delete::results(tree) {
            for (stage, slot) in gone.element().slots() {
                let Some(digest) = slot.digest.filter(|_| live.contains(stage)) else { continue };
                let result = fields(payload(view, &digest)?)?;
                let one = imported(result, 0, &name(result)?, *stage)?;
                self.deleted.push((one, gone.reason().unwrap_or("none was given").to_owned()));
            }
        }
        // All values of a row get the same decimals. Where that is more digits than a binary number gives
        // back, none of them is shown as a quantity.
        let mut digits: BTreeMap<Requirement, (usize, u32)> = BTreeMap::new();
        for (one, _) in &found {
            let (decimals, whole) = digits.entry(one.requirement.clone()).or_default();
            (*decimals, *whole) = ((*decimals).max(one.decimals), (*whole).max(one.whole));
        }
        digits.retain(|r, (decimals, whole)| r.measured || *decimals + *whole as usize <= MAX_DIGITS as usize);
        found.retain(|(one, _)| digits.contains_key(&one.requirement));
        // The indices of `found` hold until the values are sorted.
        let mut evaluated = Vec::new();
        for (_, i) in &found {
            if let Some(value) = self.values.get_mut(*i) {
                value.shown = true;
            }
            evaluated.push(self.values.get(*i).is_some_and(|value| value.evaluated));
        }
        // Where each value was before they are sorted.
        let mut values: Vec<(usize, Value)> = std::mem::take(&mut self.values).into_iter().enumerate().collect();
        let position: BTreeMap<Uuid, usize> = self.stages.iter().enumerate().map(|(i, (id, _))| (*id, i)).collect();
        values.sort_by_cached_key(|(_, i)| (i.origin, natural(&i.name), position.get(&i.stage).copied()));
        let places: BTreeMap<usize, usize> = values.iter().enumerate().map(|(new, (old, _))| (*old, new)).collect();
        self.values = values.into_iter().map(|(_, value)| value).collect();

        let mut characteristics = BTreeMap::new();
        for (requirement, (decimals, _)) in digits {
            let (id, item) = self.characteristic(&requirement, decimals)?;
            self.model.characteristics.push(item);
            characteristics.insert(requirement, id);
        }
        for ((one, i), evaluated) in found.into_iter().zip(evaluated) {
            let Some(characteristic) = characteristics.get(&one.requirement) else { continue };
            let place = places.get(&i).copied().unwrap_or(usize::MAX);
            let first = self.order.entry(*characteristic).or_insert(place);
            *first = place.min(*first);
            let id = self.result(&one, *characteristic, head)?;
            if evaluated {
                self.evaluated.insert(id);
            }
        }
        Ok(())
    }

    /// Adds the current distances and angles of the stages `live`, and notes those that are not current. Gives
    /// those that the table of results can show, each with its index in [`Data::values`].
    fn relations(
        &mut self,
        view: &dyn StateView,
        tree: &Tree,
        live: &BTreeSet<Uuid>,
        only: Option<&OfRun>,
        omitted: &Omissions,
    ) -> Result<Vec<(Found, usize)>, BusError> {
        let mut found = Vec::new();
        for id in tree.tree_order() {
            let Some(element) = tree.element(id).filter(|e| RELATION_TYPES.contains(&e.type_id())) else { continue };
            // What is not measured on the part of the run, or has no value, is among the features of the run.
            if only.is_some_and(|only| !only.relations.contains(id)) {
                continue;
            }
            let shown = super::measured::name(tree, id);
            // Every element has a slot for every stage, also for those in which nobody measured it.
            let mut measured_somewhere = false;
            for (stage, slot) in element.slots().iter().filter(|(id, _)| only.is_none_or(|only| only.stage == **id)) {
                if !live.contains(stage) {
                    if slot.digest.is_some() {
                        measured_somewhere = true;
                        self.left_out.push(LeftOut {
                            stage: label(tree, stage),
                            bad: was_outside(view, slot.digest)?,
                            ..LeftOut::new(Why::Removed, shown.clone())
                        });
                    }
                    continue;
                }
                if slot.state == ElementState::NotComputed {
                    continue;
                }
                measured_somewhere = true;
                // A project with one stage has nothing to tell apart.
                let at = if live.len() > 1 { label(tree, stage) } else { None };
                let left_out = |why| LeftOut { stage: at.clone(), ..LeftOut::new(why, shown.clone()) };
                let digest = match (slot.state, slot.digest) {
                    (ElementState::Current, Some(digest)) => digest,
                    (ElementState::Outdated, _) => {
                        let bad = was_outside(view, slot.digest)?.map(|bad| format!("was {bad}"));
                        self.left_out.push(LeftOut { bad, ..left_out(Why::Outdated) });
                        continue;
                    }
                    _ => {
                        self.left_out.push(left_out(Why::NoValue));
                        continue;
                    }
                };
                let Some(relation) = relation(view, &digest)? else {
                    self.left_out.push(left_out(Why::Unreadable));
                    continue;
                };
                let out = omitted.has(id);
                let bad = if out { was_outside(view, slot.digest)? } else { None };
                self.results[usize::from(out)].push(Shown { id: *id, name: shown.clone(), also: None, bad });
                if out {
                    continue;
                }
                let between: Vec<String> = relation.between.iter().map(|id| super::measured::name(tree, id)).collect();
                let how = format!("{}: {}", relation.what, between.join(" and "));
                if relation.asked.is_none() {
                    // The same characteristic can come from a file too, and the rows have to be told apart.
                    let name = if self.files.is_empty() {
                        shown.clone()
                    } else {
                        format!("{shown}, measured in {}", self.here)
                    };
                    let requirement = Requirement {
                        name,
                        measured: true,
                        unit: relation.unit.to_owned(),
                        nominal: relation.nominal.clone(),
                        lower: relation.lower.clone(),
                        upper: relation.upper.clone(),
                        copy: 0,
                    };
                    let one = Found {
                        stage: *stage,
                        requirement,
                        decimals: relation.decimals,
                        whole: 0,
                        bits: relation.si.to_bits(),
                        from: From::Relation { element: *id, value: digest, algorithm: relation.algorithm.clone() },
                    };
                    found.push((one, self.values.len()));
                }
                self.values.push(measured(&relation, &shown, how, *stage));
            }
            if !measured_somewhere {
                self.left_out.push(LeftOut::new(Why::NoValue, shown));
            }
        }
        Ok(found)
    }

    fn characteristic(&mut self, r: &Requirement, decimals: usize) -> Result<(Uuid, CharacteristicItem), BusError> {
        let unit = Unit::of(&r.unit).ok_or_else(|| bad("unknown unit"))?;
        let limit = |text: &Option<String>| text.as_deref().and_then(|t| unit.scaled(t));
        let (lower, upper) = (limit(&r.lower), limit(&r.upper));
        let of_limits = if unit.degrees() { LimitUnit::Deg } else { LimitUnit::Si };
        let limits = (lower.is_some() || upper.is_some()).then_some(LimitSet { lower, upper, unit: of_limits });
        let name = if r.copy == 0 { r.name.clone() } else { format!("{}, value {}", r.name, r.copy + 1) };
        let s = |t: &Option<String>| t.as_ref().map_or(Null, |t| Str(t.clone()));
        let kind = if r.measured { "report_characteristic_measured" } else { "report_characteristic" };
        let key = super::obj([
            ("kind", Str(kind.into())),
            ("name", Str(name.clone())),
            ("unit", Str(r.unit.clone())),
            ("nominal", s(&r.nominal)),
            ("lower", s(&r.lower)),
            ("upper", s(&r.upper)),
        ]);
        let id = derived(&self.namespace, &key)?;
        let shown = Characteristic {
            id: name.clone(),
            kind: Some(unit.kind),
            unit: unit.shown,
            decimals: Some(u8::try_from(decimals).unwrap_or(u8::MAX).min(fid_num::fmt::MAX_DECIMALS)),
            limits,
            nominal: r.nominal.as_deref().and_then(|n| unit.si(n)).map(SiValue::new),
        };
        self.metadata.characteristics.insert(id, shown);
        self.entities.insert(id, (EntityKind::Characteristic, bytes(&key)?));
        let item =
            CharacteristicItem { id, name, char_type: String::new(), balloon: None, element: None, tags: vec![] };
        Ok((id, item))
    }

    fn result(&mut self, one: &Found, characteristic: Uuid, head: &Digest) -> Result<Uuid, BusError> {
        let unit = Unit::of(&one.requirement.unit).ok_or_else(|| bad("unknown unit"))?;
        let of = match &one.from {
            From::Import { result, .. } => text(result, "id")?.to_owned(),
            From::Relation { element, .. } => element.to_string(),
        };
        let id = derived(
            &self.namespace,
            &super::obj([
                ("kind", Str("report_result".into())),
                ("stage", Str(one.stage.to_string())),
                ("result", Str(of)),
            ]),
        )?;
        self.entities.insert(id, (EntityKind::Result, bytes(&result_record(one, unit.si, head)?)?));
        self.model.results.push(ResultItem { id, characteristic, stage: one.stage });
        let From::Import { result, record } = &one.from else { return Ok(id) };
        let statement = bytes(get(result, "uncertainty")?)?;
        let digest = Digest::from_bytes(fid_canon::digest_bytes(&statement).0);
        self.statements.insert(digest, statement);
        // The record is made again from what the project keeps of it, so its ID has to be the same.
        let info = SourceInfo {
            software: text(record, "source_software")?.to_owned(),
            version: Some(text(record, "source_version")?.to_owned()),
            file_sha256: Digest::parse(text(record, "file_sha256")?).map_err(bad)?,
            imported_at: text(record, "imported_at")?.to_owned(),
            format: text(record, "format")?.to_owned(),
        };
        let (mut none, existing) = (ReplaySource::new(vec![]), Vec::new());
        let ids = IdService::new(self.namespace, &mut none, &existing);
        let source = transcribe(&[], &info, &ids).map_err(|e| bad(e.code()))?.record().clone();
        if source.id().to_string() != text(record, "id")? {
            return Err(bad("the record of the import does not belong to this project"));
        }
        self.metadata.transcriptions.insert(id, source);
        Ok(id)
    }

    fn at(&self, kind: EntityKind, bytes: &[u8]) -> AtHead {
        AtHead::Committed(Journaled { project: self.project, seq: 0, kind, bytes: bytes.to_vec() })
    }
}

/// Only the current head: everything of it is there from position 0 on.
impl JournalReads for Data {
    fn head_seq(&self, head: &JournalHead) -> Option<u64> {
        (*head == self.model.head).then_some(0)
    }
    fn current_head(&self) -> Option<JournalHead> {
        Some(self.model.head)
    }
    fn entity(&self, id: &Uuid, _: u64) -> AtHead {
        self.entities.get(id).map_or(AtHead::Absent, |(kind, bytes)| self.at(*kind, bytes))
    }
    fn statement(&self, project: &Uuid, digest: &Digest, _: u64) -> AtHead {
        match self.statements.get(digest) {
            Some(bytes) if *project == self.project => self.at(EntityKind::Statement, bytes),
            _ => AtHead::Absent,
        }
    }
}

#[cfg(test)]
mod tests {
    use fid_canon::CValue;

    /// A size that an earlier version compared with deviations.
    #[test]
    fn a_stored_size_beside_deviations_is_not_inside() {
        let place = |value: &str, side: &str, limits: &str| {
            let text = format!(
                r#"{{"value":{{"text":"{value}","unit":"mm"}},"side":"{side}","as_reported":{{"nominal":"300",{limits}}}}}"#
            );
            let Ok(CValue::Obj(result)) = fid_canon::parse(text.as_bytes()) else { return "no result" };
            let stage = fid_project::Uuid::parse("018ee362-73fa-7000-8000-000000000001");
            stage.ok().and_then(|s| super::imported(&result, 0, "Bore", s).ok()).map_or("refused", |i| i.place.words())
        };
        let both = r#""lower_limit":"-0.01","upper_limit":"0.01""#;
        let limits = "not comparable, the limits look like deviations";
        assert_eq!(place("299.5", "INSIDE", r#""lower_limit":"-0.01""#), limits);
        assert_eq!(place("300.001", "ABOVE_UPPER", both), limits);
        assert_eq!(place("0.004", "INSIDE", both), "inside");
        let value = "not comparable, the value looks like a deviation";
        assert_eq!(place("0.5", "INSIDE", r#""upper_limit":"300.01""#), value);
        assert_eq!(place("300.02", "ABOVE_UPPER", r#""upper_limit":"300.01""#), "above the upper limit");
    }

    #[test]
    fn a_deviation_is_the_exact_difference() {
        for (value, nominal, deviation) in [
            ("8.031", "8.000", Some("0.031")),
            ("7.9", "8.000", Some("-0.100")),
            ("+25.0", "25", Some("0.0")),
            ("0.3", "0.1", Some("0.2")),
            ("-1.5", "2", Some("-3.5")),
            ("10", "12", Some("-2")),
            ("1000000000000000.001", "0.001", Some("1000000000000000.000")),
            ("oval", "8", None),
        ] {
            assert_eq!(super::difference(value, nominal).as_deref(), deviation, "{value} {nominal}");
        }
    }

    #[test]
    fn how_far_a_value_is_beyond_a_limit_is_said_only_if_its_digits_show_it() {
        use super::Place::{Above, Below, Inside};
        for (place, value, lower, upper, by) in [
            (Above, "20.074", Some("19.95"), Some("20.05"), Some("0.024")),
            (Below, "-0.3", Some("0.1"), None, Some("0.4")),
            (Above, "20.05", None, Some("20.05"), None),
            (Above, "20.04", None, Some("20.05"), None),
            (Below, "19", None, Some("20"), None),
            (Inside, "20", Some("19"), Some("21"), None),
            (Above, "oval", None, Some("20"), None),
        ] {
            assert_eq!(super::beyond(place, value, [lower, upper]).as_deref(), by, "{value}");
        }
    }
}
