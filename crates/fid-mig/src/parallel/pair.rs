//! One-to-one immutable pairing (MIG.PARALLEL.PAIR).
//! Reserve confirmed table endpoints first, so overrides can disambiguate
//! collisions without silently discarding either unpaired endpoint.
use crate::{
    proj::{
        object, text,
        xid::{self, Kind, XidIndex},
    },
    src::reg::is_date,
};
use fid_canon::CValue;
use fid_gdt::chars::record::ResultRecord;
use fid_io_res::trans::model::TranscribedResult;
use fid_types::PrincipalKind;
use fid_uuid::Uuid;
use std::collections::BTreeMap;

pub const SCHEMA: &str = "mig-pairing@1";
pub const MAX_ROWS: usize = 100_000;
const MAX_SUGGESTIONS: usize = 100_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairError {
    Schema,
    Unconfirmed { row: usize },
    UnknownItem { item: String },
    Conflict { item: String, first: String, second: String },
}

impl PairError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Schema => "pairing_table_schema",
            Self::Unconfirmed { .. } => "pairing_unconfirmed",
            Self::UnknownItem { .. } => "pairing_unknown_item",
            Self::Conflict { .. } => "pairing_conflict",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableRow {
    pub incumbent_id: String,
    pub char_id: Uuid,
    pub confirmed_by: Option<String>,
    pub at: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingTable {
    pub rows: Vec<TableRow>,
}

impl PairingTable {
    pub fn load(bytes: &[u8]) -> Result<Self, PairError> {
        let v = fid_canon::parse_with_limits(bytes, 16 * 1024 * 1024, 5).map_err(|_| PairError::Schema)?;
        let o = object(&v).filter(|o| o.len() == 2 && text(o, "schema") == Some(SCHEMA)).ok_or(PairError::Schema)?;
        let Some(CValue::Arr(a)) = o.get("rows") else {
            return Err(PairError::Schema);
        };
        if a.len() > MAX_ROWS {
            return Err(PairError::Schema);
        }
        let mut rows = Vec::new();
        for row in a {
            let o = object(row).ok_or(PairError::Schema)?;
            if o.keys().any(|k| !matches!(k.as_str(), "incumbent_id" | "char_id" | "confirmed_by" | "at")) {
                return Err(PairError::Schema);
            }
            rows.push(TableRow {
                incumbent_id: xid::normalize(text(o, "incumbent_id").ok_or(PairError::Schema)?)
                    .map_err(|_| PairError::Schema)?,
                char_id: Uuid::parse(text(o, "char_id").ok_or(PairError::Schema)?).map_err(|_| PairError::Schema)?,
                confirmed_by: text(o, "confirmed_by").map(str::to_owned),
                at: text(o, "at").filter(|s| is_date(s)).ok_or(PairError::Schema)?.to_owned(),
            });
        }
        Ok(Self { rows })
    }
}

/// Minimal immutable projections. The caller selects a single run and part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncumbentRow {
    pub incumbent_id: String,
    pub name: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OurRow {
    pub char_id: Uuid,
    /// The imported entity ID may differ from a QIF-preserved characteristic QPId.
    pub entity_id: Uuid,
    pub name: String,
}

impl IncumbentRow {
    pub fn from_record(r: &TranscribedResult, name: &str) -> Result<Self, PairError> {
        // Read the canonical text field, without ever interpreting display escapes.
        let bytes = r.to_canonical_json().map_err(|_| PairError::Schema)?;
        let v = fid_canon::parse(&bytes).map_err(|_| PairError::Schema)?;
        let id = object(&v).and_then(|o| text(o, "characteristic")).ok_or(PairError::Schema)?;
        Ok(Self { incumbent_id: xid::normalize(id).map_err(|_| PairError::Schema)?, name: name.to_owned() })
    }
}

impl OurRow {
    pub fn from_record(r: &ResultRecord, entity_id: Uuid, name: &str) -> Result<Self, PairError> {
        let char_id = Uuid::parse(r.characteristic().as_str()).map_err(|_| PairError::Schema)?;
        Ok(Self { char_id, entity_id, name: name.to_owned() })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Basis {
    ExternalId,
    Table,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pair {
    pub incumbent_id: String,
    pub char_id: Uuid,
    pub basis: Basis,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub incumbent_id: String,
    pub char_id: Uuid,
    pub status: &'static str,
}
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Pairing {
    pub pairs: Vec<Pair>,
    pub unpaired_incumbent: Vec<String>,
    pub unpaired_ours: Vec<Uuid>,
    pub suggestions: Vec<Suggestion>,
    pub suggestions_truncated: bool,
}

#[derive(Default)]
struct Links {
    incumbents: BTreeMap<String, Uuid>,
    ours: BTreeMap<Uuid, Pair>,
}
impl Links {
    fn link(&mut self, id: &str, ours: Uuid, basis: Basis) -> Result<(), PairError> {
        if let Some(old) = self.incumbents.get(id) {
            return Err(PairError::Conflict { item: id.to_owned(), first: old.to_string(), second: ours.to_string() });
        }
        if let Some(old) = self.ours.get(&ours) {
            return Err(PairError::Conflict {
                item: ours.to_string(),
                first: old.incumbent_id.clone(),
                second: id.to_owned(),
            });
        }
        self.incumbents.insert(id.to_owned(), ours);
        self.ours.insert(ours, Pair { incumbent_id: id.to_owned(), char_id: ours, basis });
        Ok(())
    }
}

pub fn pair(
    namespace: &str,
    index: &XidIndex,
    incumbents: &[IncumbentRow],
    ours: &[OurRow],
    table: Option<&PairingTable>,
    principals: &BTreeMap<String, PrincipalKind>,
) -> Result<Pairing, PairError> {
    if incumbents.len() > MAX_ROWS || ours.len() > MAX_ROWS || table.is_some_and(|t| t.rows.len() > MAX_ROWS) {
        return Err(PairError::Schema);
    }
    let mut left = BTreeMap::new();
    let mut right = BTreeMap::new();
    let mut entities = BTreeMap::new();
    for (i, r) in incumbents.iter().enumerate() {
        let id = xid::normalize(&r.incumbent_id).map_err(|_| PairError::Schema)?;
        if r.name.len() > 4096 {
            return Err(PairError::Schema);
        }
        if let Some((n, _)) = left.insert(id.clone(), (i, r)) {
            return Err(PairError::Conflict { item: id, first: format!("row {n}"), second: format!("row {i}") });
        }
    }
    for (i, r) in ours.iter().enumerate() {
        if r.name.len() > 4096 {
            return Err(PairError::Schema);
        }
        if let Some((n, _)) = right.insert(r.char_id, (i, r)) {
            return Err(PairError::Conflict {
                item: r.char_id.to_string(),
                first: format!("record {n}"),
                second: format!("record {i}"),
            });
        }
        entities.entry(r.entity_id).or_insert_with(Vec::new).push(r.char_id);
    }
    let mut links = Links::default();
    if let Some(table) = table {
        for (i, r) in table.rows.iter().enumerate() {
            if r.confirmed_by.as_ref().and_then(|who| principals.get(who)) != Some(&PrincipalKind::Human) {
                return Err(PairError::Unconfirmed { row: i + 1 });
            }
            if !is_date(&r.at) {
                return Err(PairError::Schema);
            }
            let id = xid::normalize(&r.incumbent_id).map_err(|_| PairError::Schema)?;
            if !left.contains_key(&id) {
                return Err(PairError::UnknownItem { item: id });
            }
            if !right.contains_key(&r.char_id) {
                return Err(PairError::UnknownItem { item: r.char_id.to_string() });
            }
            links.link(&id, r.char_id, Basis::Table)?;
        }
    }
    for id in left.keys() {
        if links.incumbents.contains_key(id) {
            continue;
        }
        for entity in index.lookup(namespace, Kind::Characteristic, id) {
            for &ours in entities.get(&entity).into_iter().flatten() {
                if !links.ours.get(&ours).is_some_and(|p| p.basis == Basis::Table) {
                    links.link(id, ours, Basis::ExternalId)?;
                }
            }
        }
    }
    let mut out = Pairing::default();
    let mut names = BTreeMap::new();
    for (&id, (_, r)) in &right {
        if !links.ours.contains_key(&id) {
            out.unpaired_ours.push(id);
            if !r.name.is_empty() {
                names.entry(r.name.to_lowercase()).or_insert_with(Vec::new).push(id);
            }
        }
    }
    for (id, (_, r)) in left {
        if !links.incumbents.contains_key(&id) {
            for &char_id in names.get(&r.name.to_lowercase()).into_iter().flatten() {
                if out.suggestions.len() == MAX_SUGGESTIONS {
                    out.suggestions_truncated = true;
                    break;
                }
                out.suggestions.push(Suggestion { incumbent_id: id.clone(), char_id, status: "UNCONFIRMED" });
            }
            out.unpaired_incumbent.push(id);
        }
    }
    out.pairs = links.ours.into_values().collect();
    Ok(out)
}
