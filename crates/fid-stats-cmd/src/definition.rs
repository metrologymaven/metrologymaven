//! Versioned data-set definitions and journaled user exclusions. A store belongs to one
//! project branch. It holds references and untrusted text, never measurements.
//! RPT.STATS.DSET.DEF and the two W2 commands of RPT.STATS.DSET.EXCL.

use crate::dataset::ExclusionReason;
use crate::invoke::{obj, text};
use fid_canon::CValue;
use fid_types::{text::is_forbidden_char, Digest};
use fid_uuid::Uuid;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub const ELEMENT_TYPE: &str = "stats.dataset_def";
const MAX_ITEMS: usize = 65_536;
const MAX_ID: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DefError {
    Invalid { field: &'static str, id: String },
    NotFound,
    ReasonRequired,
    NotExcluded,
    AutoExcluded(ExclusionReason),
    ReplayMismatch,
}

impl DefError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Invalid { .. } => "stats.dataset_invalid",
            Self::NotFound => "stats.dataset_not_found",
            Self::ReasonRequired => "stats.exclusion_reason_required",
            Self::NotExcluded => "stats.not_excluded",
            Self::AutoExcluded(_) => "stats.auto_excluded",
            Self::ReplayMismatch => "stats.replay_mismatch",
        }
    }
}

impl fmt::Display for DefError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())?;
        match self {
            Self::Invalid { field, id } if !id.is_empty() => write!(f, " {field}: {id:?}"),
            Self::Invalid { field, .. } => write!(f, " {field}"),
            Self::AutoExcluded(reason) => write!(f, " {}", reason.as_str()),
            _ => Ok(()),
        }
    }
}
impl std::error::Error for DefError {}

fn invalid(field: &'static str) -> DefError {
    DefError::Invalid { field, id: String::new() }
}

/// Project and saved-query lookups at the journal head used for this command.
pub trait References {
    fn has_run(&self, id: &str) -> bool;
    fn has_stage(&self, id: &str) -> bool;
    fn has_char(&self, id: &str) -> bool;
    fn has_query(&self, id: &str) -> bool;
    /// Adapters that expose several namespaces must check the selected source.
    fn has_source_char(&self, _source: &DataSetSource, id: &str) -> bool {
        self.has_char(id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunSelection {
    All,
    List(Vec<String>),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CharSelection {
    All,
    List(Vec<String>),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataSetSource {
    Project { runs: RunSelection, stages: Option<Vec<String>> },
    Catalog { query: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderKey {
    Stage,
    RunTime,
    PartSequence,
}
impl OrderKey {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stage => "stage",
            Self::RunTime => "run-time",
            Self::PartSequence => "part-sequence",
        }
    }
}

/// What several values of one characteristic in one file are, where the file does not say (D-104).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowsAre {
    Pieces,
    Repeats,
}
impl RowsAre {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pieces => "pieces",
            Self::Repeats => "repeats",
        }
    }
}

/// C6. This is data. Keep access explicit (no Display or Deref), preserve the
/// original string in canonical JSON, and enforce each field's own text limit.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct UntrustedText(String);

impl UntrustedText {
    pub fn as_str(&self) -> &str {
        &self.0
    }
    fn to_value(&self) -> CValue {
        text(self.as_str())
    }
}
impl From<&str> for UntrustedText {
    fn from(s: &str) -> Self {
        Self(s.to_owned())
    }
}
impl From<String> for UntrustedText {
    fn from(s: String) -> Self {
        Self(s)
    }
}
impl PartialEq<&str> for UntrustedText {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserExclusion {
    pub record: String,
    /// Untrusted user text. The spelling is preserved after validation.
    pub reason: UntrustedText,
    pub by: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataSetDef {
    /// Empty for an inline definition or a request to create a new element.
    pub id: String,
    pub schema: u32,
    /// Untrusted display text.
    pub name: UntrustedText,
    pub source: DataSetSource,
    pub chars: CharSelection,
    pub order: OrderKey,
    pub rows_are: Option<RowsAre>,
    pub user_exclusions: Vec<UserExclusion>,
}

// Bound both the typed and JSON entry points. Never echo unbounded input in a diagnostic.
fn valid_text(s: &str, max: usize) -> bool {
    s.len() <= 4 * max && !s.trim().is_empty() && s.chars().count() <= max && !s.chars().any(is_forbidden_char)
}

fn check_id(s: &str, field: &'static str) -> Result<(), DefError> {
    if valid_text(s, MAX_ID) {
        Ok(())
    } else {
        Err(invalid(field))
    }
}

fn check_reason(s: &str) -> Result<(), DefError> {
    if valid_text(s, 500) {
        Ok(())
    } else {
        Err(DefError::ReasonRequired)
    }
}

type Object = BTreeMap<String, CValue>;

fn object<'a>(v: &'a CValue, field: &'static str, keys: &[&str]) -> Result<&'a Object, DefError> {
    let CValue::Obj(map) = v else { return Err(invalid(field)) };
    if map.keys().any(|k| !keys.contains(&k.as_str())) {
        return Err(invalid(field));
    }
    Ok(map)
}

fn string<'a>(v: Option<&'a CValue>, field: &'static str) -> Result<&'a str, DefError> {
    match v {
        Some(CValue::Str(s)) => Ok(s),
        _ => Err(invalid(field)),
    }
}

fn items<'a>(v: &'a CValue, field: &'static str) -> Result<&'a [CValue], DefError> {
    match v {
        CValue::Arr(list) if list.len() <= MAX_ITEMS => Ok(list),
        _ => Err(invalid(field)),
    }
}

fn ids(v: &CValue, field: &'static str) -> Result<Vec<String>, DefError> {
    items(v, field)?
        .iter()
        .map(|v| {
            let id = string(Some(v), field)?;
            check_id(id, field)?;
            Ok(id.to_owned())
        })
        .collect()
}

fn id_array(ids: &[String]) -> CValue {
    CValue::Arr(ids.iter().cloned().map(CValue::Str).collect())
}

impl DataSetSource {
    fn parse(value: &CValue) -> Result<Self, DefError> {
        let o = object(value, "source", &["runs", "stages", "query"])?;
        if let Some(v) = o.get("query") {
            if o.len() != 1 {
                return Err(invalid("source"));
            }
            return Ok(Self::Catalog { query: string(Some(v), "source.query")?.to_owned() });
        }
        let runs = match o.get("runs").ok_or_else(|| invalid("source.runs"))? {
            CValue::Str(s) if s == "all" => RunSelection::All,
            v => RunSelection::List(ids(v, "source.runs")?),
        };
        let stages = o.get("stages").map(|v| ids(v, "source.stages")).transpose()?;
        Ok(Self::Project { runs, stages })
    }

    fn to_value(&self) -> CValue {
        let mut o = Object::new();
        match self {
            Self::Catalog { query } => {
                o.insert("query".into(), CValue::Str(query.clone()));
            }
            Self::Project { runs, stages } => {
                o.insert(
                    "runs".into(),
                    match runs {
                        RunSelection::All => CValue::Str("all".into()),
                        RunSelection::List(list) => id_array(list),
                    },
                );
                if let Some(ids) = stages {
                    o.insert("stages".into(), id_array(ids));
                }
            }
        }
        CValue::Obj(o)
    }
}

impl UserExclusion {
    fn parse(v: &CValue) -> Result<Self, DefError> {
        let o = object(v, "user_exclusions", &["record", "reason", "by"])?;
        let reason = string(o.get("reason"), "reason")?;
        check_reason(reason)?;
        Ok(Self {
            record: string(o.get("record"), "record")?.to_owned(),
            reason: reason.into(),
            by: string(o.get("by"), "by")?.to_owned(),
        })
    }

    fn to_value(&self) -> CValue {
        obj([("record", text(&self.record)), ("reason", self.reason.to_value()), ("by", text(&self.by))])
    }
}

fn check_ids(list: &[String], field: &'static str, exists: impl Fn(&str) -> bool) -> Result<(), DefError> {
    if list.is_empty() || list.len() > MAX_ITEMS {
        return Err(invalid(field));
    }
    let mut seen = BTreeSet::new();
    for id in list {
        check_id(id, field)?;
        if !seen.insert(id) || !exists(id) {
            return Err(DefError::Invalid { field, id: id.clone() });
        }
    }
    Ok(())
}

impl DataSetDef {
    /// Parse only the definition schema. In particular, a query cannot be combined with
    /// project filters, and a definition cannot acquire embedded measurement values.
    pub fn parse(v: &CValue) -> Result<Self, DefError> {
        let o = object(v, "def", &["id", "schema", "name", "source", "chars", "order", "rows_are", "user_exclusions"])?;
        if !matches!(o.get("schema"), None | Some(CValue::Num(1.0))) {
            return Err(invalid("schema"));
        }
        let id = o.get("id").map(|v| string(Some(v), "id")).transpose()?.unwrap_or_default();
        let name = string(o.get("name"), "name")?;
        let source = DataSetSource::parse(o.get("source").ok_or_else(|| invalid("source"))?)?;
        let chars = match o.get("chars") {
            None => CharSelection::All,
            Some(CValue::Str(s)) if s == "all" => CharSelection::All,
            Some(v) => CharSelection::List(ids(v, "chars")?),
        };
        let order = match string(o.get("order"), "order")? {
            "stage" => OrderKey::Stage,
            "run-time" => OrderKey::RunTime,
            "part-sequence" => OrderKey::PartSequence,
            _ => return Err(invalid("order")),
        };
        let rows_are = match o.get("rows_are") {
            None => None,
            Some(CValue::Str(s)) if s == "pieces" => Some(RowsAre::Pieces),
            Some(CValue::Str(s)) if s == "repeats" => Some(RowsAre::Repeats),
            Some(_) => return Err(invalid("rows_are")),
        };
        let user_exclusions = match o.get("user_exclusions") {
            None => Vec::new(),
            Some(v) => items(v, "user_exclusions")?.iter().map(UserExclusion::parse).collect::<Result<_, _>>()?,
        };
        let def = Self { id: id.into(), schema: 1, name: name.into(), source, chars, order, rows_are, user_exclusions };
        def.check(None)?;
        Ok(def)
    }

    pub fn validate(&self, refs: &dyn References) -> Result<(), DefError> {
        self.check(Some(refs))
    }

    fn check(&self, refs: Option<&dyn References>) -> Result<(), DefError> {
        if self.schema != 1 {
            return Err(invalid("schema"));
        }
        if !self.id.is_empty() {
            check_id(&self.id, "id")?;
        }
        if !valid_text(self.name.as_str(), 200) {
            return Err(invalid("name"));
        }
        match &self.source {
            DataSetSource::Project { runs, stages } => {
                if let RunSelection::List(ids) = runs {
                    check_ids(ids, "source.runs", |id| refs.is_none_or(|r| r.has_run(id)))?;
                }
                if let Some(ids) = stages {
                    check_ids(ids, "source.stages", |id| refs.is_none_or(|r| r.has_stage(id)))?;
                }
            }
            DataSetSource::Catalog { query } => {
                check_id(query, "source.query")?;
                if refs.is_some_and(|r| !r.has_query(query)) {
                    return Err(DefError::Invalid { field: "source.query", id: query.clone() });
                }
            }
        }
        if let CharSelection::List(ids) = &self.chars {
            check_ids(ids, "chars", |id| refs.is_none_or(|r| r.has_source_char(&self.source, id)))?;
        }
        if self.user_exclusions.len() > MAX_ITEMS {
            return Err(invalid("user_exclusions"));
        }
        let mut seen = BTreeSet::new();
        for e in &self.user_exclusions {
            check_id(&e.record, "record")?;
            check_id(&e.by, "by")?;
            check_reason(e.reason.as_str())?;
            if !seen.insert(&e.record) {
                return Err(invalid("user_exclusions"));
            }
        }
        Ok(())
    }

    /// List order is significant except for the set of excluded record IDs.
    pub fn to_value(&self) -> CValue {
        let mut sorted: Vec<_> = self.user_exclusions.iter().collect();
        sorted.sort_unstable_by_key(|e| &e.record);
        let chars = match &self.chars {
            CharSelection::All => CValue::Str("all".into()),
            CharSelection::List(list) => id_array(list),
        };
        let mut value = obj([
            ("id", text(&self.id)),
            ("schema", CValue::Num(f64::from(self.schema))),
            ("name", self.name.to_value()),
            ("source", self.source.to_value()),
            ("chars", chars),
            ("order", text(self.order.as_str())),
            ("user_exclusions", CValue::Arr(sorted.into_iter().map(UserExclusion::to_value).collect())),
        ]);
        if let (CValue::Obj(fields), Some(rows)) = (&mut value, self.rows_are) {
            fields.insert("rows_are".into(), text(rows.as_str()));
        }
        value
    }

    pub fn digest(&self) -> Result<Digest, DefError> {
        self.check(None)?;
        let hash = fid_canon::digest(&self.to_value()).map_err(|_| invalid("def"))?;
        Ok(Digest::from_bytes(hash.0))
    }
}

/// A W2 operation contains no result records. Creation keeps the original empty request ID
/// and the event records the assigned UUID, so replay never invokes an ID generator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DefinitionChange {
    Save(Box<DataSetDef>),
    Exclude { record: String, reason: UntrustedText },
    Reinclude { record: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefinitionEvent {
    pub dataset: String,
    pub principal: String,
    pub change: DefinitionChange,
    pub def_digest: Digest,
}

impl DefinitionEvent {
    pub fn command(&self) -> &'static str {
        match self.change {
            DefinitionChange::Save(_) => "stats.save_dataset@1",
            DefinitionChange::Exclude { .. } => "stats.exclude_dataset@1",
            DefinitionChange::Reinclude { .. } => "stats.reinclude_dataset@1",
        }
    }
}

/// One branch's stats.dataset_def elements and accepted operations. Validation, lookup
/// and hashing precede publishing the new element and its single journal event.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DefinitionStore {
    definitions: BTreeMap<String, (DataSetDef, Digest)>,
    events: Vec<DefinitionEvent>,
    /// The data sets whose digest was taken from an event and not yet compared ([`Self::check`]).
    unchecked: BTreeSet<String>,
}

impl DefinitionStore {
    pub fn journal(&self) -> &[DefinitionEvent] {
        &self.events
    }

    pub fn get(&self, id: &str) -> Result<&DataSetDef, DefError> {
        self.definitions.get(id).map(|(def, _)| def).ok_or(DefError::NotFound)
    }

    fn commit(&mut self, def: DataSetDef, principal: &str, change: DefinitionChange) -> Result<CValue, DefError> {
        check_id(principal, "principal")?;
        let def_digest = def.digest()?;
        let dataset = def.id.clone();
        let result = obj([("id", text(&dataset)), ("def_digest", text(def_digest.as_str()))]);
        self.definitions.insert(dataset.clone(), (def, def_digest));
        self.events.push(DefinitionEvent { dataset, principal: principal.into(), change, def_digest });
        Ok(result)
    }

    /// The caller obtains new_id from the project UUIDv7 allocator. Ignore it on update.
    pub fn save(
        &mut self,
        mut def: DataSetDef,
        refs: &dyn References,
        new_id: &str,
        principal: &str,
    ) -> Result<CValue, DefError> {
        let creating = def.id.is_empty();
        if creating && !def.user_exclusions.is_empty() {
            // Only the exclusion command may attribute a reason to a principal.
            return Err(invalid("user_exclusions"));
        }
        // Save cannot remove, replace or forge existing exclusions. Replay derives the
        // same list from preceding events, so the command need not duplicate it.
        def.user_exclusions.clear();
        def.validate(refs)?;
        let change = DefinitionChange::Save(Box::new(def.clone()));
        if creating {
            let id = Uuid::parse(new_id).map_err(|_| invalid("id"))?;
            if id.version() != 7 || id.variant_bits() != 0b10 || self.definitions.contains_key(&id.to_string()) {
                return Err(invalid("id"));
            }
            def.id = id.to_string();
        } else {
            def.user_exclusions.clone_from(&self.get(&def.id)?.user_exclusions);
        }
        self.commit(def, principal, change)
    }

    /// R0. The map already orders IDs, so a stable name sort preserves the tie-break.
    pub fn list(&self) -> Result<CValue, DefError> {
        let mut rows: Vec<_> = self.definitions.values().collect();
        rows.sort_by(|a, b| a.0.name.cmp(&b.0.name));
        let summaries = rows
            .into_iter()
            .map(|(def, digest)| {
                let kind = match def.source {
                    DataSetSource::Project { .. } => "project",
                    DataSetSource::Catalog { .. } => "catalog",
                };
                obj([
                    ("id", text(&def.id)),
                    ("name", def.name.to_value()),
                    ("source_kind", text(kind)),
                    ("def_digest", text(digest.as_str())),
                ])
            })
            .collect();
        Ok(obj([("datasets", CValue::Arr(summaries))]))
    }

    /// The caller resolves membership against the source snapshot before editing.
    /// Replacing an existing reason preserves the one-exclusion-per-record invariant.
    pub fn exclude(&mut self, dataset: &str, record: &str, reason: &str, principal: &str) -> Result<CValue, DefError> {
        check_reason(reason)?;
        check_id(record, "record")?;
        check_id(principal, "principal")?;
        let mut def = self.get(dataset)?.clone();
        def.user_exclusions.retain(|e| e.record != record);
        def.user_exclusions.push(UserExclusion { record: record.into(), reason: reason.into(), by: principal.into() });
        self.commit(def, principal, DefinitionChange::Exclude { record: record.into(), reason: reason.into() })
    }

    pub fn reinclude(
        &mut self,
        dataset: &str,
        record: &str,
        automatic: Option<ExclusionReason>,
        principal: &str,
    ) -> Result<CValue, DefError> {
        let current = self.get(dataset)?;
        if let Some(reason) = automatic {
            return Err(DefError::AutoExcluded(reason));
        }
        let mut def = current.clone();
        let n = def.user_exclusions.len();
        def.user_exclusions.retain(|e| e.record != record);
        if n == def.user_exclusions.len() {
            return Err(DefError::NotExcluded);
        }
        self.commit(def, principal, DefinitionChange::Reinclude { record: record.into() })
    }

    fn edit(&mut self, event: &DefinitionEvent, record: &str, reason: Option<&UntrustedText>) -> Result<(), DefError> {
        check_id(&event.principal, "principal")?;
        let (def, digest) = self.definitions.get_mut(&event.dataset).ok_or(DefError::NotFound)?;
        let before = def.user_exclusions.iter().position(|e| e.record == record);
        if let Some(at) = before {
            def.user_exclusions.remove(at);
        }
        match reason {
            Some(reason) => def.user_exclusions.push(UserExclusion {
                record: record.into(),
                reason: reason.clone(),
                by: event.principal.clone(),
            }),
            None if before.is_none() => return Err(DefError::NotExcluded),
            None => {}
        }
        *digest = event.def_digest;
        self.unchecked.insert(event.dataset.clone());
        self.events.push(event.clone());
        Ok(())
    }

    /// Compare each digest that [`Self::restore`] took from an event with the definition.
    pub fn check(&mut self) -> Result<(), DefError> {
        for id in std::mem::take(&mut self.unchecked) {
            let (def, digest) = self.definitions.get(&id).ok_or(DefError::NotFound)?;
            if def.digest()? != *digest {
                return Err(DefError::ReplayMismatch);
            }
        }
        Ok(())
    }

    /// Re-execute accepted operations, checking every intermediate digest, not just
    /// the final state after paired exclusion and reinclusion operations cancel.
    pub fn replay(events: &[DefinitionEvent], refs: &dyn References) -> Result<Self, DefError> {
        let mut store = Self::default();
        for event in events {
            store.restore(event, refs)?;
            store.check()?;
        }
        Ok(store)
    }

    /// Repeat one accepted operation. The digest of an exclusion is taken from its event: a definition
    /// has to be hashed as a whole, and a project can have thousands. [`Self::check`] compares it.
    pub fn restore(&mut self, event: &DefinitionEvent, refs: &dyn References) -> Result<(), DefError> {
        let id = &event.dataset;
        let by = &event.principal;
        match &event.change {
            DefinitionChange::Save(def) => self.save(def.as_ref().clone(), refs, id, by)?,
            DefinitionChange::Exclude { record, reason } => {
                check_reason(reason.as_str())?;
                check_id(record, "record")?;
                self.edit(event, record, Some(reason))?;
                return Ok(());
            }
            DefinitionChange::Reinclude { record } => {
                self.edit(event, record, None)?;
                return Ok(());
            }
        };
        self.unchecked.remove(id);
        if self.events.last() == Some(event) {
            Ok(())
        } else {
            Err(DefError::ReplayMismatch)
        }
    }
}
