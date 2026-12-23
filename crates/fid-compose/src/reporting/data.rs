//! The project as a report sees it at the current head: its stages and the results that were imported into
//! them, in the forms that `RPT.MODEL.BIND` reads.
//!
//! An imported result is the claim of its source file. Its pass or fail was not decided here, so the report
//! gets the decision `NOT_DECIDABLE` (`label_only`) under `dr:as-reported-by-source@1`, and the uncertainty
//! statement of the import, which says that there is no uncertainty. What the file says stands in a table of
//! its own ([`Imported`]).
//!
//! A value that cannot be shown exactly as a quantity (no unit, a unit that reports do not know, a number in
//! another form or with more than [`MAX_DIGITS`] digits, limits that contradict each other) has no row in the
//! table of results. It is only in the table of the file, which has the texts of the file.

use crate::interop::unchecked::{limits_by_row, unchecked, Value};
use crate::interop::{bad, fields, get, payload, text, Fields};
use fid_bus::error::BusError;
use fid_bus::handler::StateView;
use fid_canon::CValue::{self, Null, Str};
use fid_io_res::csv::units::is_known_unit;
use fid_io_res::trans::model::compare::{stored, stored_mismatch};
use fid_io_res::trans::model::{decimal_places, transcribe, SourceInfo};
use fid_num::kdec::Decimal;
use fid_project::{uuid_v5, IdService, ReplaySource, Tree, Uuid};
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

/// Where a value is, as its file states the value and the limits.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    Inside,
    Above,
    Below,
    NoLimits,
    /// The lower limit is above the upper one.
    Contradiction,
    /// Nobody knows the unit, so nobody knows how large the value is.
    UnitUnknown,
    /// One of value and limits is a size and the other a deviation, or nothing shows which it is.
    OtherKind(Mismatch),
    Unknown,
}

impl Place {
    pub(super) fn words(self) -> &'static str {
        match self {
            Place::Inside => "inside",
            Place::Above => "above the upper limit",
            Place::Below => "below the lower limit",
            Place::NoLimits => "no limits in the file",
            Place::Contradiction => "limits contradict each other",
            Place::UnitUnknown => "not compared, the unit is not known",
            Place::OtherKind(Mismatch::LimitsAreDeviations) => "not comparable, the limits look like deviations",
            Place::OtherKind(Mismatch::ValueIsDeviation) => "not comparable, the value looks like a deviation",
            Place::OtherKind(Mismatch::Unclear) => "not comparable, these can be sizes or deviations",
            Place::Unknown => "cannot be compared",
        }
    }
}

/// Which numbers are not those of the file, but its nominal with its deviation added.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Calculated {
    pub limits: bool,
    pub value: bool,
}

/// What the source file says about one value.
pub(super) struct Imported {
    pub name: String,
    pub part: Option<String>,
    pub stage: Uuid,
    pub value: String,
    pub nominal: Option<String>,
    /// The value minus the nominal, if there is one that can be read.
    pub deviation: Option<String>,
    pub limits: String,
    pub place: Place,
    pub status: Option<String>,
    pub uncertainty: Option<String>,
    pub measured: Option<String>,
    /// Its file, as an index into [`Data::files`].
    pub file: usize,
    /// It is compared with its limits, and nothing in the file confirms that these are of its kind.
    pub unconfirmed: bool,
    /// Which of its numbers the import calculated from the nominal and the deviations of the file.
    pub calculated: Calculated,
    /// Whether the table of results has the value too.
    pub shown: bool,
    /// The unit, if an earlier version imported the value without comparing it with the headings of the file, and it is
    /// not the usual one. The file has to say whether the limits are in it.
    pub unit_unchecked: Option<String>,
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
    /// Its limits are in the unit of each row, by its column of units alone.
    pub limits_by_row: bool,
}

pub(super) struct Data {
    pub model: MemoryModel,
    pub metadata: MemoryGenMetadata,
    /// Label of every stage that is not removed, in project order.
    pub stages: Vec<(Uuid, String)>,
    pub imported: Vec<Imported>,
    pub files: Vec<SourceFile>,
    /// The characteristics and stages of the results that are left out.
    pub left_out: BTreeSet<(Uuid, Uuid)>,
    /// Those of these characteristics that have no other result. They are not in the model, unless a template asks for
    /// one by its ID.
    absent: Vec<CharacteristicItem>,
    /// The namespace of the IDs that are made here.
    namespace: Uuid,
    project: Uuid,
    entities: BTreeMap<Uuid, (EntityKind, Vec<u8>)>,
    statements: BTreeMap<Digest, Vec<u8>>,
}

/// A unit that reports show, and how a number in it becomes one in SI units.
#[derive(Clone, Copy)]
struct Unit {
    kind: ValueKind,
    shown: fid_num::fmt::Unit,
    si: &'static str,
    /// The factor to metres as `digits` and a power of ten.
    factor: (u128, i32),
}

fn unit(symbol: &str) -> Option<Unit> {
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

impl Unit {
    /// `number` in metres, radians or 1. Degrees stay degrees.
    fn scaled(&self, number: &str) -> Option<Decimal> {
        let number = decimal(number)?;
        let (digits, power) = self.factor;
        let factor = Decimal::new(false, digits, 0).ok()?;
        number.mul(&factor).ok()?.shift10(power).ok()
    }

    /// The nearest binary number of `number` in SI units.
    fn si(&self, number: &str) -> Option<f64> {
        let value = self.scaled(number)?.to_f64().ok()?;
        let value = if self.degrees() { value * (core::f64::consts::PI / 180.0) } else { value };
        value.is_finite().then_some(value)
    }

    fn degrees(&self) -> bool {
        self.shown == fid_num::fmt::Unit::Deg
    }
}

/// What the drawing asks for, as far as the file says it. Values that share all of it share a row.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Requirement {
    name: String,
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
    result: Fields,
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

/// What the source file says of a result, without its file.
pub(super) fn result_in(result: &Fields, stage: Uuid) -> Result<Imported, BusError> {
    imported(result, 0, &name(result)?, stage)
}

/// The value as a quantity, unless it cannot be shown as one.
fn quantity(result: &Fields, name: &str, stage: Uuid) -> Result<Option<Found>, BusError> {
    let value = fields(get(result, "value")?)?;
    let reported = fields(get(result, "as_reported")?)?;
    if text(result, "evaluation_basis")? != "RESULTS_ONLY" {
        return Ok(None);
    }
    let Some((symbol, unit)) = optional(value, "unit").and_then(|s| Some((s, unit(s)?))) else { return Ok(None) };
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
        requirement: Requirement { name: name.to_owned(), unit: symbol.to_owned(), nominal, lower, upper, copy: 0 },
        decimals: decimals.unwrap_or(0),
        whole,
        bits: si.to_bits(),
        result: result.clone(),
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
fn difference(a: &str, b: &str) -> Option<String> {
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
        (_, "unit_not_of_heading") => "its unit is not the one that a heading of its numbers names".to_owned(),
        ("", "characteristic_not_found") => "the project does not have this characteristic".to_owned(),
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
        limits_by_row: false,
    })
}

fn imported(result: &Fields, file: usize, name: &str, stage: Uuid) -> Result<Imported, BusError> {
    let value = fields(get(result, "value")?)?;
    let reported = fields(get(result, "as_reported")?)?;
    let unit = optional(value, "unit");
    // "0.5 1" could be read as 0.51, so the unit of a plain number is not shown.
    let unit = unit.filter(|unit| *unit != "1");
    let with_unit = |number: &str| unit.map_or_else(|| number.to_owned(), |u| format!("{number} {u}"));
    let limit = |key, word| optional(reported, key).map(|n| format!("{word} {}", with_unit(n)));
    let limits: Vec<String> =
        [limit("lower_limit", "min"), limit("upper_limit", "max")].into_iter().flatten().collect();
    let (other_kind, unconfirmed) = match stored(&CValue::Obj(result.clone())) {
        Kinds::Different(why) => (Some(why), false),
        found => (None, found == Kinds::Unsaid),
    };
    let place = match (text(result, "side")?, limits.is_empty()) {
        _ if contradict(reported) => Place::Contradiction,
        // Also of a project that an earlier version wrote, which compared such a value.
        (_, false) if unit.is_some_and(|unit| !is_known_unit(unit)) => Place::UnitUnknown,
        // The same.
        _ if other_kind.is_some() => other_kind.map_or(Place::Unknown, Place::OtherKind),
        ("INSIDE", _) => Place::Inside,
        ("ABOVE_UPPER", _) => Place::Above,
        ("BELOW_LOWER", _) => Place::Below,
        (_, true) => Place::NoLimits,
        _ => Place::Unknown,
    };
    Ok(Imported {
        name: name.to_owned(),
        part: optional(result, "part").map(str::to_owned),
        stage,
        value: with_unit(text(value, "text")?),
        nominal: optional(reported, "nominal").map(with_unit),
        deviation: optional(reported, "nominal")
            .and_then(|nominal| difference(text(value, "text").ok()?, nominal))
            .map(|n| with_unit(&n)),
        limits: limits.join(", "),
        place,
        status: optional(reported, "status").map(str::to_owned),
        uncertainty: optional(reported, "uncertainty").map(str::to_owned),
        // The time as the source writes it, beside the zone that it states.
        measured: match reported.get("measured_at") {
            Some(CValue::Obj(at)) => optional(at, "text").map(str::to_owned),
            _ => None,
        },
        file,
        unconfirmed: unconfirmed && matches!(place, Place::Inside | Place::Above | Place::Below),
        calculated: Calculated {
            limits: ["lower_deviation", "upper_deviation"].iter().any(|key| optional(reported, key).is_some()),
            value: optional(reported, "value_deviation").is_some(),
        },
        shown: false,
        unit_unchecked: None,
    })
}

/// The record of the result as GDT writes one (`fid.gdt-result/2`), so that reports read one form.
fn result_record(found: &Found, si: &str, head: &Digest) -> Result<CValue, BusError> {
    let s = |v: &str| Str(v.to_owned());
    let result = &found.result;
    let of_record = fields(get(result, "record")?)?;
    Ok(super::obj([
        ("schema", s(RESULT_RECORD_SCHEMA_V2)),
        ("run", s(&found.stage.to_string())),
        ("characteristic", s(text(result, "characteristic")?)),
        ("measurand", s(&found.requirement.name)),
        ("evaluation_basis", s("RESULTS_ONLY")),
        ("value", super::obj([("value", s(&format!("0x{:016x}", found.bits))), ("unit", s(si))])),
        (
            "uncertainty",
            super::obj([
                ("class", s("UEC-0")),
                ("uec0_reason", s("u_missing")),
                ("method", Null),
                ("statement", s(text(result, "uncertainty_digest")?)),
                ("claimed", CValue::Bool(false)),
                ("declared_input", CValue::Bool(false)),
                ("uncharacterized_input", CValue::Bool(false)),
            ]),
        ),
        (
            "decision",
            super::obj([
                ("source", s("unc")),
                ("rule", s(text(fields(get(result, "decision")?)?, "rule")?)),
                ("outcome", s("NOT_DECIDABLE")),
                ("reason", s("label_only")),
                ("basis", Null),
            ]),
        ),
        ("algorithm", Null),
        ("kernel_version", Null),
        ("input_digests", get(result, "input_digests")?.clone()),
        ("journal_entry", s(head.as_str())),
        ("source_record", s(text(of_record, "digest")?)),
        ("source_result", s(text(result, "id")?)),
        ("interpretation", s("provisional")),
        ("interpretation_rules", CValue::Arr(vec![])),
        ("interpretation_register", s("none")),
    ]))
}

fn derived(namespace: &Uuid, value: &CValue) -> Result<Uuid, BusError> {
    Ok(uuid_v5(namespace, &bytes(value)?))
}

fn bytes(value: &CValue) -> Result<Vec<u8>, BusError> {
    fid_canon::to_canonical_bytes(value).map_err(|_| bad("the result has no canonical form"))
}

impl Data {
    /// The results at the head of `view`, of every stage or of `only` one, but for those in `out`.
    pub(super) fn read(
        view: &dyn StateView,
        tree: &Tree,
        head: &Digest,
        namespace: Uuid,
        project: Uuid,
        only: Option<Uuid>,
        out: &BTreeSet<Uuid>,
    ) -> Result<Data, BusError> {
        let mut runs: Vec<Uuid> = Vec::new();
        let mut stages = Vec::new();
        let mut labels = Vec::new();
        for id in tree.stages().iter().filter(|id| only.is_none_or(|only| only == **id)) {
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
            imported: vec![],
            files: vec![],
            left_out: BTreeSet::new(),
            absent: vec![],
            namespace,
            project,
            entities: BTreeMap::new(),
            statements: BTreeMap::new(),
        };
        data.results(view, tree, head, out)?;
        Ok(data)
    }

    /// The results that are not in `out`. Those have a place in the names and numbers of the others.
    fn results(
        &mut self,
        view: &dyn StateView,
        tree: &Tree,
        head: &Digest,
        out: &BTreeSet<Uuid>,
    ) -> Result<(), BusError> {
        let live: BTreeSet<Uuid> = self.stages.iter().map(|(id, _)| *id).collect();
        let mut files: BTreeMap<Digest, usize> = BTreeMap::new();
        let by_row = limits_by_row(view)?;
        // A file whose rows were all left out has a record and no result.
        for id in tree.tree_order() {
            let Some(element) = tree.element(id).filter(|e| e.type_id() == "results.transcription_record") else {
                continue;
            };
            for digest in element.slots().iter().filter(|(stage, _)| live.contains(stage)).filter_map(|(_, s)| s.digest)
            {
                if let std::collections::btree_map::Entry::Vacant(new) = files.entry(digest) {
                    new.insert(self.files.len());
                    let file = source_file(fields(payload(view, &digest)?)?)?;
                    self.files.push(SourceFile { limits_by_row: by_row.contains(id), ..file });
                }
            }
        }
        let mut found = Vec::new();
        // One for each of `self.imported`, in its order.
        let mut values = Vec::new();
        let mut taken: BTreeSet<(Uuid, Requirement)> = BTreeSet::new();
        // Of `self.imported` too.
        let (mut left_out, mut absent) = (Vec::new(), Vec::new());
        for id in tree.tree_order() {
            let Some(element) = tree.element(id).filter(|e| e.type_id() == "results.transcribed_result") else {
                continue;
            };
            for (stage, slot) in element.slots() {
                let Some(digest) = slot.digest.filter(|_| live.contains(stage)) else { continue };
                let result = fields(payload(view, &digest)?)?;
                let of_record = fields(get(result, "record")?)?;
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
                if let Some(mut one) = quantity(result, &name, *stage)? {
                    while !taken.insert((*stage, one.requirement.clone())) {
                        one.requirement.copy += 1;
                    }
                    if out.contains(id) {
                        absent.push(one);
                    } else {
                        found.push((one, record, self.imported.len()));
                    }
                }
                let one = imported(result, file, &name, *stage)?;
                let unit = optional(fields(get(result, "value")?)?, "unit").map(str::to_owned);
                values.push(Value { element: *id, file: digest, unit, has_limits: !one.limits.is_empty() });
                self.imported.push(one);
                left_out.push(out.contains(id));
            }
        }
        for i in unchecked(view, &values)? {
            if let (Some(one), Some(value)) = (self.imported.get_mut(i), values.get_mut(i)) {
                one.unit_unchecked = value.unit.take();
            }
        }
        // All values of a row get the same decimals. Where that is more digits than a binary number gives
        // back, none of them is shown as a quantity.
        let mut digits: BTreeMap<Requirement, (usize, u32)> = BTreeMap::new();
        for (one, ..) in &found {
            let (decimals, whole) = digits.entry(one.requirement.clone()).or_default();
            (*decimals, *whole) = ((*decimals).max(one.decimals), (*whole).max(one.whole));
        }
        digits.retain(|_, (decimals, whole)| *decimals + *whole as usize <= MAX_DIGITS as usize);
        found.retain(|(one, ..)| digits.contains_key(&one.requirement));
        for (.., i) in &found {
            if let Some(imported) = self.imported.get_mut(*i) {
                imported.shown = true;
            }
        }
        let mut left_out = left_out.into_iter();
        self.imported.retain(|_| !left_out.next().unwrap_or(false));
        let position: BTreeMap<Uuid, usize> = self.stages.iter().enumerate().map(|(i, (id, _))| (*id, i)).collect();
        self.imported.sort_by_cached_key(|i| (i.file, natural(&i.name), position.get(&i.stage).copied()));

        let mut characteristics = BTreeMap::new();
        for (requirement, (decimals, _)) in digits {
            let (id, item) = self.characteristic(&requirement, decimals)?;
            self.model.characteristics.push(item);
            characteristics.insert(requirement, id);
        }
        absent.retain(|one| one.decimals + one.whole as usize <= MAX_DIGITS as usize);
        for one in absent {
            let id = match characteristics.get(&one.requirement) {
                Some(id) => *id,
                None => {
                    let (id, item) = self.characteristic(&one.requirement, one.decimals)?;
                    self.absent.push(item);
                    characteristics.insert(one.requirement, id);
                    id
                }
            };
            self.left_out.insert((id, one.stage));
        }
        for (one, record, _) in found {
            let Some(characteristic) = characteristics.get(&one.requirement) else { continue };
            self.result(&one, record, *characteristic, head)?;
        }
        Ok(())
    }

    /// Takes the characteristic that `why` does not find into the model, if all its results are left out.
    pub(super) fn ask_for(&mut self, why: &str) -> bool {
        let at = self.absent.iter().position(|item| why.contains(&item.id.to_string()));
        at.map(|at| self.model.characteristics.push(self.absent.swap_remove(at))).is_some()
    }

    fn characteristic(&mut self, r: &Requirement, decimals: usize) -> Result<(Uuid, CharacteristicItem), BusError> {
        let unit = unit(&r.unit).ok_or_else(|| bad("unknown unit"))?;
        let limit = |text: &Option<String>| text.as_deref().and_then(|t| unit.scaled(t));
        let (lower, upper) = (limit(&r.lower), limit(&r.upper));
        let of_limits = if unit.degrees() { LimitUnit::Deg } else { LimitUnit::Si };
        let limits = (lower.is_some() || upper.is_some()).then_some(LimitSet { lower, upper, unit: of_limits });
        let name = if r.copy == 0 { r.name.clone() } else { format!("{}, value {}", r.name, r.copy + 1) };
        let s = |t: &Option<String>| t.as_ref().map_or(Null, |t| Str(t.clone()));
        let key = super::obj([
            ("kind", Str("report_characteristic".into())),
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

    fn result(&mut self, one: &Found, record: &Fields, characteristic: Uuid, head: &Digest) -> Result<(), BusError> {
        let unit = unit(&one.requirement.unit).ok_or_else(|| bad("unknown unit"))?;
        let id = derived(
            &self.namespace,
            &super::obj([
                ("kind", Str("report_result".into())),
                ("stage", Str(one.stage.to_string())),
                ("result", Str(text(&one.result, "id")?.to_owned())),
            ]),
        )?;
        let statement = bytes(get(&one.result, "uncertainty")?)?;
        let digest = Digest::from_bytes(fid_canon::digest_bytes(&statement).0);
        self.statements.insert(digest, statement);
        self.entities.insert(id, (EntityKind::Result, bytes(&result_record(one, unit.si, head)?)?));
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
        self.model.results.push(ResultItem { id, characteristic, stage: one.stage });
        Ok(())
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

    /// A project of an earlier version has the side of such a value stored.
    #[test]
    fn a_stored_value_in_an_unknown_unit_is_not_inside() {
        let place = |unit: &str| {
            let text = format!(
                r#"{{"value":{{"text":"5.1","unit":"{unit}"}},"side":"INSIDE","as_reported":{{"lower_limit":"1","upper_limit":"10","status":"OK"}}}}"#
            );
            let Ok(CValue::Obj(result)) = fid_canon::parse(text.as_bytes()) else { return "no result" };
            let stage = fid_project::Uuid::parse("018ee362-73fa-7000-8000-000000000001");
            stage.ok().and_then(|s| super::imported(&result, 0, "Bore", s).ok()).map_or("refused", |i| i.place.words())
        };
        assert_eq!(place("mm"), "inside");
        assert_eq!(place("N"), "inside");
        assert_eq!(place("Hundertstel"), "not compared, the unit is not known");
    }

    /// The same for a size that an earlier version compared with deviations.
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

    /// No command of the program makes a template that names a characteristic yet, so this is not seen from outside.
    #[test]
    fn a_characteristic_that_is_left_out_comes_when_it_is_asked_for() {
        use super::*;
        let id = |n: u128| Uuid::from_u128(n);
        let head = JournalHead::new(Digest::TOMBSTONE);
        let model = MemoryModel {
            head,
            characteristics: vec![],
            elements: vec![],
            stages: vec![],
            runs: vec![],
            results: vec![],
        };
        let item = |n| CharacteristicItem {
            id: id(n),
            name: format!("C{n}"),
            char_type: String::new(),
            balloon: None,
            element: None,
            tags: vec![],
        };
        let mut data = Data {
            model,
            metadata: MemoryGenMetadata::default(),
            stages: vec![],
            imported: vec![],
            files: vec![],
            left_out: BTreeSet::new(),
            absent: vec![item(1), item(2)],
            namespace: id(9),
            project: id(9),
            entities: BTreeMap::new(),
            statements: BTreeMap::new(),
        };
        assert!(!data.ask_for(&format!("report.not_found: {}", id(3))));
        assert!(data.ask_for(&format!("report.not_found: {}", id(2))));
        assert_eq!(data.model.characteristics.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["C2"]);
        // Once: a second refusal is one for another reason.
        assert!(!data.ask_for(&format!("report.not_found: {}", id(2))));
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
}
