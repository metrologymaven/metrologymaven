//! Dimensional results for a draft based on the existing locked layout.
//! AIAG PPAP 4th Ed., §2.2.9 [unverified]. Source decisions are never recomputed.
use crate::{
    hdr::{validate_fai_text, PartRevisionId},
    layout::{
        ppap::{resolve_ppap_form, ResolvedPpapReport, DEFAULT_MAX_PARTS_PER_GROUP, DEFAULT_PPAP_ROWS_PER_PAGE},
        FormNumericFormatter,
    },
};
use fid_kdec::Outcome;
use fid_project::{uuid_v7, ObservationSource, Uuid};
use fid_registry::{CommandDef, DefError};
use fid_report::{
    bind::{FieldId, FieldSource, FieldValue, RowSource},
    doc::{is_v7, Text, Untrusted},
};
use std::collections::{BTreeMap, BTreeSet};
pub const CREATE: &str = "report.create_ppap@1";
pub const SET: &str = "report.set_header_ppap@1";
pub const GENERATE: &str = "report.generate_ppap@1";
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let fid_canon::CValue::Arr(v) =
        fid_canon::parse(include_bytes!("ppap.json")).map_err(|_| DefError::Json("ppap"))?
    else {
        return Err(DefError::Json("ppap"));
    };
    v.into_iter().map(CommandDef::from_value).collect()
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    PartsInvalid,
    TextInvalid,
    NotFound,
    InvalidRecord,
    Layout,
}
impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Self::PartsInvalid => "report.ppap_parts_invalid",
            Self::TextInvalid => "report.text_invalid",
            Self::NotFound => "report.not_found",
            Self::InvalidRecord => "report.store_invalid",
            Self::Layout => "report.layout_invalid",
        }
    }
}
pub type Header = BTreeMap<String, Untrusted<Text>>;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub id: Uuid,
    pub part_rev: PartRevisionId,
    pub drawing_rev: Uuid,
    pub header: Header,
    pub parts: Vec<Uuid>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Create { ppap: Uuid, part_rev: PartRevisionId, drawing_rev: Uuid },
    Set { ppap: Uuid, parts: Vec<Uuid>, header: Header },
}
#[derive(Clone, Debug)]
pub struct Balloon {
    pub number: u32,
    pub characteristic: Uuid,
    pub specification: Untrusted<Text>,
}
#[derive(Clone, Copy, Debug)]
pub struct Reading {
    pub id: Uuid,
    pub part: Uuid,
    pub characteristic: Uuid,
    pub position: u64,
    pub outcome: Outcome,
}
/// Data is scoped to the caller's project snapshot, with revisions from runs or part instances.
#[derive(Default)]
pub struct Snapshot {
    pub revisions: BTreeMap<Uuid, PartRevisionId>,
    pub drawings: BTreeMap<Uuid, Vec<Balloon>>,
    pub readings: Vec<Reading>,
}
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Store {
    records: BTreeMap<Uuid, Record>,
    journal: Vec<Event>,
}
/// The form shows the established CONFORMS wire label. Programmatic callers
/// receive a separate all-parts decision for each dimensional row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowOutcome {
    Ok,
    NotOk(BTreeMap<&'static str, Vec<usize>>),
}
pub struct Draft {
    pub layout: ResolvedPpapReport,
    pub outcomes: BTreeMap<u32, RowOutcome>,
}
impl Store {
    pub fn journal(&self) -> &[Event] {
        &self.journal
    }
    pub fn get(&self, id: Uuid) -> Result<&Record, Error> {
        self.records.get(&id).ok_or(Error::NotFound)
    }
    pub fn create_ppap(
        &mut self,
        part_rev: PartRevisionId,
        drawing_rev: Uuid,
        source: &mut dyn ObservationSource,
    ) -> Result<Uuid, Error> {
        let (ms, bits) = source.draw_v7().map_err(|_| Error::InvalidRecord)?;
        let ppap = uuid_v7(ms, &bits).map_err(|_| Error::InvalidRecord)?;
        self.apply(Event::Create { ppap, part_rev, drawing_rev }, &Snapshot::default())?;
        Ok(ppap)
    }
    pub fn set_header_ppap(
        &mut self,
        ppap: Uuid,
        parts: Vec<Uuid>,
        fields: &BTreeMap<String, String>,
        snapshot: &Snapshot,
    ) -> Result<(), Error> {
        let mut header = self.get(ppap)?.header.clone();
        for (k, v) in fields {
            header.insert(k.clone(), validate_fai_text(v).map_err(|_| Error::TextInvalid)?);
        }
        self.apply(Event::Set { ppap, parts, header }, snapshot)
    }
    fn apply(&mut self, event: Event, snapshot: &Snapshot) -> Result<(), Error> {
        match &event {
            Event::Create { ppap, part_rev, drawing_rev } => {
                if !is_v7(ppap) || !is_v7(drawing_rev) || self.records.contains_key(ppap) {
                    return Err(Error::InvalidRecord);
                }
                self.records.insert(
                    *ppap,
                    Record {
                        id: *ppap,
                        part_rev: *part_rev,
                        drawing_rev: *drawing_rev,
                        header: BTreeMap::new(),
                        parts: vec![],
                    },
                );
            }
            Event::Set { ppap, parts, header } => {
                let record = self.records.get_mut(ppap).ok_or(Error::NotFound)?;
                validate_parts(snapshot, record.part_rev, parts)?;
                for (k, v) in header {
                    if !matches!(
                        k.as_str(),
                        "part_number"
                            | "part_name"
                            | "part_revision"
                            | "drawing_number"
                            | "submission_id"
                            | "organisation_name"
                            | "inspection_facility"
                            | "submission_level"
                    ) || v.untrusted_value().len() > 512
                    {
                        return Err(Error::TextInvalid);
                    }
                }
                record.parts.clone_from(parts);
                record.header.clone_from(header)
            }
        }
        self.journal.push(event);
        Ok(())
    }
    pub fn replay_exact(events: &[Event], snapshot: &Snapshot) -> Result<Store, Error> {
        let mut out = Self::default();
        for e in events {
            out.apply(e.clone(), snapshot)?
        }
        Ok(out)
    }
    /// R1. The layout formatter is invoked for each selected result ID.
    pub fn generate_ppap(
        &self,
        ppap: Uuid,
        snapshot: &Snapshot,
        head: u64,
        formatter: &dyn FormNumericFormatter,
    ) -> Result<Draft, Error> {
        let record = self.get(ppap)?;
        validate_parts(snapshot, record.part_rev, &record.parts)?;
        let samples: Vec<_> = (1..=record.parts.len()).map(|n| format!("part_{n}")).collect();
        let balloons = snapshot.drawings.get(&record.drawing_rev).ok_or(Error::NotFound)?;
        let mut latest = BTreeMap::new();
        let parts: BTreeSet<_> = record.parts.iter().copied().collect();
        for result in &snapshot.readings {
            if result.position > head || !parts.contains(&result.part) {
                continue;
            }
            let key = (result.part, result.characteristic);
            if latest.get(&key).is_none_or(|old: &&Reading| (result.position, result.id) > (old.position, old.id)) {
                latest.insert(key, result);
            }
        }
        let mut rows = Vec::new();
        let mut outcomes = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for b in balloons {
            if !seen.insert(b.number) {
                return Err(Error::InvalidRecord);
            }
            let mut row = RowSource::new();
            row.insert(field("balloon")?, text(&b.number.to_string())?);
            row.insert(field("spec")?, FieldValue::Text(b.specification.clone()));
            let mut causes = BTreeMap::<&str, Vec<usize>>::new();
            for (n, (part, col)) in record.parts.iter().zip(&samples).enumerate() {
                let (val, why) = match latest.get(&(*part, b.characteristic)) {
                    Some(r) => {
                        let formatted = formatter.format_result(&r.id).map_err(|_| Error::Layout)?;
                        let shown = formatted.text();
                        let mut fragments = vec![shown.display];
                        let symbol = shown.unit.symbol();
                        if symbol != "1" {
                            fragments.push(symbol);
                        }
                        fragments.extend(shown.markers.iter().map(|m| m.text.as_str()));
                        fragments.extend(shown.labels.iter().map(|l| l.text.as_str()));
                        (text(&fragments.join(" "))?, r.outcome.wire())
                    }
                    None => (text("no result")?, "missing"),
                };
                row.insert(field(col)?, val);
                if why != "CONFORMS" {
                    causes.entry(why).or_default().push(n + 1)
                }
            }
            let outcome = if causes.is_empty() {
                outcomes.insert(b.number, RowOutcome::Ok);
                "CONFORMS".to_owned()
            } else {
                outcomes.insert(b.number, RowOutcome::NotOk(causes.clone()));
                let details = causes
                    .into_iter()
                    .map(|(key, ns)| {
                        format!("{key} [{}]", ns.iter().map(usize::to_string).collect::<Vec<_>>().join(", "))
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("not OK: {details}")
            };
            row.insert(field("outcome")?, text(&outcome)?);
            rows.push(row);
        }
        let source = BoundRecord { record, rows };
        let layout =
            resolve_ppap_form(&[&source], formatter, &samples, DEFAULT_MAX_PARTS_PER_GROUP, DEFAULT_PPAP_ROWS_PER_PAGE)
                .map_err(|_| Error::Layout)?;
        Ok(Draft { layout, outcomes })
    }
}
fn validate_parts(snapshot: &Snapshot, rev: PartRevisionId, parts: &[Uuid]) -> Result<(), Error> {
    if !(1..=300).contains(&parts.len()) || parts.iter().any(|p| snapshot.revisions.get(p) != Some(&rev)) {
        return Err(Error::PartsInvalid);
    }
    Ok(())
}
fn field(key: &str) -> Result<FieldId, Error> {
    FieldId::new(key).ok_or(Error::InvalidRecord)
}
fn text(t: &str) -> Result<FieldValue, Error> {
    Untrusted::text(t).map(FieldValue::Text).map_err(|_| Error::TextInvalid)
}
struct BoundRecord<'a> {
    record: &'a Record,
    rows: Vec<RowSource>,
}
impl FieldSource for BoundRecord<'_> {
    fn field(&self, id: &FieldId) -> Option<FieldValue> {
        self.record.header.get(id.as_str()).cloned().map(FieldValue::Text)
    }
    fn rows(&self, id: &FieldId) -> Vec<RowSource> {
        if id.as_str() == "ppap_rows" {
            self.rows.clone()
        } else {
            vec![]
        }
    }
}

use fid_canon::CValue;

fn identifier(v: &CValue) -> Result<Uuid, Error> {
    let CValue::Str(s) = v else { return Err(Error::InvalidRecord) };
    let id: Uuid = s.parse().map_err(|_| Error::InvalidRecord)?;
    if !is_v7(&id) || id.to_string() != *s {
        return Err(Error::InvalidRecord);
    }
    Ok(id)
}

impl Store {
    /// Handle the CLI and MCP projection with the caller's immutable head.
    /// The draft object is the same canonical form hashed by the locked layout.
    pub fn execute(
        &mut self,
        command: &str,
        params: &CValue,
        snapshot: &Snapshot,
        head: u64,
        formatter: &dyn FormNumericFormatter,
        source: &mut dyn ObservationSource,
    ) -> Result<CValue, Error> {
        let CValue::Obj(p) = params else { return Err(Error::InvalidRecord) };
        let allowed: &[&str] = match command {
            CREATE => &["part_rev", "drawing_rev"],
            SET => &["ppap", "parts", "header"],
            GENERATE => &["ppap"],
            _ => return Err(Error::InvalidRecord),
        };
        if p.keys().any(|k| !allowed.contains(&k.as_str())) {
            return Err(Error::InvalidRecord);
        }
        let id = |k: &str| identifier(p.get(k).ok_or(Error::InvalidRecord)?);
        let ppap = match command {
            CREATE => {
                let rev = PartRevisionId::new(id("part_rev")?).ok_or(Error::InvalidRecord)?;
                self.create_ppap(rev, id("drawing_rev")?, source)?
            }
            SET => {
                let ppap = id("ppap")?;
                let Some(CValue::Arr(list)) = p.get("parts") else { return Err(Error::PartsInvalid) };
                if !(1..=300).contains(&list.len()) {
                    return Err(Error::PartsInvalid);
                }
                let parts = list.iter().map(identifier).collect::<Result<_, _>>().map_err(|_| Error::PartsInvalid)?;
                let mut header = BTreeMap::new();
                if let Some(field) = p.get("header") {
                    let CValue::Obj(map) = field else { return Err(Error::TextInvalid) };
                    for (k, value) in map {
                        let CValue::Str(v) = value else { return Err(Error::TextInvalid) };
                        header.insert(k.clone(), v.clone());
                    }
                }
                self.set_header_ppap(ppap, parts, &header, snapshot)?;
                ppap
            }
            GENERATE => {
                let report = self.generate_ppap(id("ppap")?, snapshot, head, formatter)?.layout;
                let draft =
                    crate::layout::ppap::ppap_resolved_to_value(&report.fields, &report.column_groups, &report.pages);
                return Ok(CValue::Obj(BTreeMap::from([
                    ("draft".into(), draft),
                    ("digest".into(), CValue::Str(report.canonical_digest.to_string())),
                ])));
            }
            _ => return Err(Error::InvalidRecord),
        };
        Ok(CValue::Obj(BTreeMap::from([("ppap".into(), CValue::Str(ppap.to_string()))])))
    }
}
