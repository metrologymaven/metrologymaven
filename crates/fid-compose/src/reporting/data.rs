//! The project as a report sees it at the current head: its stages and the results that were imported into
//! them, in the forms that `RPT.MODEL.BIND` reads.
//!
//! An imported result is the claim of its source file. Its pass or fail was not decided here, so the report
//! gets the decision `NOT_DECIDABLE` (`label_only`) under `dr:as-reported-by-source@1`, and the uncertainty
//! statement of the import, which says that there is no uncertainty. What the file says stands in a table of
//! its own ([`Imported`]).
//!
//! A value that cannot be shown exactly as a quantity (no unit, a unit that reports do not know, a number in
//! another form) has no row in the table of results. It is only in the table of the file.

use crate::interop::{bad, fields, get, payload, text, Fields};
use fid_bus::error::BusError;
use fid_bus::handler::StateView;
use fid_canon::CValue::{self, Null, Str};
use fid_io_res::trans::model::{decimal_places, transcribe, SourceInfo};
use fid_num::kdec::Decimal;
use fid_project::{uuid_v5, IdService, ReplaySource, Tree, Uuid};
use fid_report::bind::{
    AtHead, CharacteristicItem, EntityKind, JournalHead, JournalReads, Journaled, MemoryGenMetadata, MemoryModel,
    ResultItem, RunItem, StageItem, RESULT_RECORD_SCHEMA_V2,
};
use fid_report::fmt::{Characteristic, LimitSet, LimitUnit, SiValue, ValueKind};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

/// What the source file says about one value.
pub(super) struct Imported {
    pub name: String,
    pub stage: Uuid,
    pub value: String,
    pub limits: String,
    pub side: &'static str,
    pub status: String,
    pub uncertainty: String,
    pub source: String,
    /// Whether the table of results has the value too.
    pub shown: bool,
}

pub(super) struct Data {
    pub model: MemoryModel,
    pub metadata: MemoryGenMetadata,
    /// Label of every stage that is not removed, in project order.
    pub stages: Vec<(Uuid, String)>,
    pub imported: Vec<Imported>,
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
        let number = Decimal::parse(number.trim().strip_prefix('+').unwrap_or(number.trim())).ok()?;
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
    if asked.iter().flatten().any(|n| unit.scaled(n).is_none()) {
        return Ok(None);
    }
    let Some(si) = unit.si(number) else { return Ok(None) };
    let decimals = asked.iter().flatten().map(String::as_str).chain([number]).filter_map(decimal_places).max();
    let [nominal, lower, upper] = asked;
    Ok(Some(Found {
        stage,
        requirement: Requirement { name: name.to_owned(), unit: symbol.to_owned(), nominal, lower, upper, copy: 0 },
        decimals: decimals.unwrap_or(0),
        bits: si.to_bits(),
        result: result.clone(),
    }))
}

fn imported(result: &Fields, record: &Fields, name: &str, stage: Uuid) -> Result<Imported, BusError> {
    let value = fields(get(result, "value")?)?;
    let reported = fields(get(result, "as_reported")?)?;
    let unit = optional(value, "unit");
    let with_unit = |number: &str| unit.map_or_else(|| number.to_owned(), |u| format!("{number} {u}"));
    let limit = |key, word| optional(reported, key).map(|n| format!("{word} {}", with_unit(n)));
    let limits: Vec<String> =
        [limit("lower_limit", "min"), limit("upper_limit", "max")].into_iter().flatten().collect();
    let side = match (text(result, "side")?, limits.is_empty()) {
        ("INSIDE", _) => "inside",
        ("ABOVE_UPPER", _) => "above the upper limit",
        ("BELOW_LOWER", _) => "below the lower limit",
        (_, true) => "no limits in the file",
        _ => "cannot be compared",
    };
    let file = text(record, "file_sha256")?;
    let short = file.get(..19).unwrap_or(file);
    Ok(Imported {
        name: name.to_owned(),
        stage,
        value: with_unit(text(value, "text")?),
        limits: limits.join(", "),
        side,
        status: optional(reported, "status").unwrap_or("none").to_owned(),
        uncertainty: optional(reported, "uncertainty").unwrap_or("none").to_owned(),
        source: format!("{} {}, file {short}", text(record, "source_software")?, text(record, "source_version")?),
        shown: false,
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
    pub(super) fn read(view: &dyn StateView, tree: &Tree, namespace: Uuid, project: Uuid) -> Result<Data, BusError> {
        let head = super::head(view);
        let mut runs: Vec<Uuid> = Vec::new();
        let mut stages = Vec::new();
        let mut labels = Vec::new();
        for id in tree.stages() {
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
                head: JournalHead::new(head),
                characteristics: vec![],
                elements: vec![],
                stages,
                runs,
                results: vec![],
            },
            metadata: MemoryGenMetadata::default(),
            stages: labels,
            imported: vec![],
            namespace,
            project,
            entities: BTreeMap::new(),
            statements: BTreeMap::new(),
        };
        data.results(view, tree, &head)?;
        Ok(data)
    }

    fn results(&mut self, view: &dyn StateView, tree: &Tree, head: &Digest) -> Result<(), BusError> {
        let live: BTreeSet<Uuid> = self.stages.iter().map(|(id, _)| *id).collect();
        let mut found = Vec::new();
        let mut taken: BTreeSet<(Uuid, Requirement)> = BTreeSet::new();
        for id in tree.tree_order() {
            let Some(element) = tree.element(id).filter(|e| e.type_id() == "results.transcribed_result") else {
                continue;
            };
            for (stage, slot) in element.slots() {
                let Some(digest) = slot.digest.filter(|_| live.contains(stage)) else { continue };
                let result = fields(payload(view, &digest)?)?;
                let of_record = fields(get(result, "record")?)?;
                let record = Digest::parse(text(of_record, "digest")?).map_err(bad)?;
                let record = fields(payload(view, &record)?)?;
                let name = name(result)?;
                let mut as_in_file = imported(result, record, &name, *stage)?;
                if let Some(mut one) = quantity(result, &name, *stage)? {
                    while !taken.insert((*stage, one.requirement.clone())) {
                        one.requirement.copy += 1;
                    }
                    as_in_file.shown = true;
                    found.push((one, record));
                }
                self.imported.push(as_in_file);
            }
        }
        let position: BTreeMap<Uuid, usize> = self.stages.iter().enumerate().map(|(i, (id, _))| (*id, i)).collect();
        self.imported.sort_by_cached_key(|i| (natural(&i.name), position.get(&i.stage).copied()));

        let mut decimals: BTreeMap<Requirement, usize> = BTreeMap::new();
        for (one, _) in &found {
            let most = decimals.entry(one.requirement.clone()).or_default();
            *most = (*most).max(one.decimals);
        }
        let mut characteristics = BTreeMap::new();
        for (requirement, decimals) in decimals {
            let (id, item) = self.characteristic(&requirement, decimals)?;
            self.model.characteristics.push(item);
            characteristics.insert(requirement, id);
        }
        for (one, record) in found {
            let Some(characteristic) = characteristics.get(&one.requirement) else { continue };
            self.result(&one, record, *characteristic, head)?;
        }
        Ok(())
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
