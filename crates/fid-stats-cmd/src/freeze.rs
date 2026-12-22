//! Frozen control limits (RPT.STATS.SPC.FREEZE). A store is the projection for
//! one project branch. Its host supplies the branch, authenticated principal
//! and new entity UUID. An event and the affected elements form one W2 write.
//! All fallible checks precede that write. A host staging a transaction may
//! clone the store; clones share the immutable, potentially large limit data.

use crate::invoke::response;
use fid_canon::{digest, CValue, CanonError};
use fid_stats::{
    compute_limits, ChartType, ComputeLimits, ControlLimits, DataSetReader, LimitError, LimitsOrInsufficient,
    StatsError, SubgroupMode,
};
use fid_types::{text::is_forbidden_char, Digest};
use fid_uuid::Uuid;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

pub const FREEZE_LIMITS: &str = "stats.freeze_limits@1";
pub const UNFREEZE_LIMITS: &str = "stats.unfreeze_limits@1";
pub const FROZEN_LIMITS_ELEMENT: &str = "stats.frozen_limits";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FreezeError {
    Compute(LimitError),
    Encoding(CanonError),
    BadId,
    DuplicateId,
    BadPrincipal,
    LimitsChanged,
    InsufficientData,
    /// No later piece could be judged against these lines, for example because they coincide.
    Unusable(StatsError),
    NotFrozen,
    Divergent,
}

impl FreezeError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Compute(e) => e.code(),
            Self::Unusable(e) => e.code(),
            Self::Encoding(e) => e.code(),
            Self::BadId => "bad_id",
            Self::DuplicateId => "stats.duplicate_frozen_id",
            Self::BadPrincipal => "stats.bad_principal",
            Self::LimitsChanged => "stats.limits_changed",
            Self::InsufficientData => "stats.insufficient_data",
            Self::NotFrozen => "stats.not_frozen",
            Self::Divergent => "stats.divergent_replay",
        }
    }
}

impl fmt::Display for FreezeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Compute(e) => e.fmt(f),
            Self::Unusable(e) => e.fmt(f),
            _ => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for FreezeError {}

/// SHA-256 of exactly the canonical result returned by `stats.compute_limits@1`.
/// The source digest and exclusion list matter even when no chart line moved.
pub fn limits_digest(limits: &ControlLimits) -> Result<Digest, FreezeError> {
    digest(&response(limits)).map(|d| Digest::from_bytes(d.0)).map_err(FreezeError::Encoding)
}

/// The name that limits are frozen under. A characteristic of a saved query has no plan, and the same
/// name in another query is another characteristic.
pub fn scoped(query: Option<&str>, characteristic: &str) -> String {
    query.map_or_else(|| characteristic.to_owned(), |query| format!("query:{query}/{characteristic}"))
}

/// A project element. Characteristic, chart and provenance live in `limits`.
#[derive(Debug, Clone, PartialEq)]
pub struct FrozenLimits {
    pub id: Uuid,
    /// The saved query whose values gave the limits.
    pub query: Option<String>,
    pub limits: Arc<ControlLimits>,
    pub limits_digest: Digest,
    pub frozen_by: String,
    pub supersedes: Option<Uuid>,
    pub active: bool,
}

/// Each freeze keeps its original snapshot, including the active flag at
/// that instant. Subsequent operations affect only the project projection.
#[derive(Debug, Clone, PartialEq)]
pub enum FreezeEvent {
    Freeze {
        dataset: String,
        subgrouping: SubgroupMode,
        min_subgroups: Option<u32>,
        expect: Option<Digest>,
        record: Box<FrozenLimits>,
    },
    Unfreeze {
        id: Uuid,
        characteristic: String,
        chart: ChartType,
        principal: String,
    },
}

impl FreezeEvent {
    pub fn command(&self) -> &'static str {
        match self {
            Self::Freeze { .. } => FREEZE_LIMITS,
            Self::Unfreeze { .. } => UNFREEZE_LIMITS,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FrozenStore {
    records: BTreeMap<Uuid, FrozenLimits>,
    active: BTreeMap<&'static str, BTreeMap<String, Uuid>>,
    journal: Vec<FreezeEvent>,
}

// The authenticated bus identity is supplied by the host, never by parameters.
fn check_principal(principal: &str) -> Result<(), FreezeError> {
    if principal.len() > 256 || principal.trim().is_empty() || principal.chars().any(is_forbidden_char) {
        return Err(FreezeError::BadPrincipal);
    }
    Ok(())
}

impl FrozenStore {
    pub fn journal(&self) -> &[FreezeEvent] {
        &self.journal
    }

    /// Current element state, including superseded or unfrozen records.
    pub fn record(&self, id: Uuid) -> Option<&FrozenLimits> {
        self.records.get(&id)
    }

    /// What has frozen limits, each by its [`scoped`] name.
    pub fn names(&self) -> std::collections::BTreeSet<&str> {
        self.active.values().flat_map(|names| names.keys().map(String::as_str)).collect()
    }

    /// Lookup by [`scoped`] name never reads from a data set or recomputes a chart.
    pub fn active_limits(&self, characteristic: &str, chart: ChartType) -> Option<&FrozenLimits> {
        let id = self.active.get(chart.as_str())?.get(characteristic)?;
        self.record(*id)
    }

    pub fn freeze(
        &mut self,
        reader: &dyn DataSetReader,
        request: &ComputeLimits<'_>,
        expect: Option<Digest>,
        id: &str,
        principal: &str,
    ) -> Result<FrozenLimits, FreezeError> {
        self.freeze_in(None, reader, request, expect, id, principal)
    }

    /// [`Self::freeze`] for the values of a saved query.
    fn freeze_in(
        &mut self,
        query: Option<&str>,
        reader: &dyn DataSetReader,
        request: &ComputeLimits<'_>,
        expect: Option<Digest>,
        id: &str,
        principal: &str,
    ) -> Result<FrozenLimits, FreezeError> {
        check_principal(principal)?;
        let id = Uuid::parse(id).map_err(|_| FreezeError::BadId)?;
        if id.version() != 7 || id.variant_bits() != 0b10 {
            return Err(FreezeError::BadId);
        }
        if self.records.contains_key(&id) {
            return Err(FreezeError::DuplicateId);
        }
        let limits = compute_limits(reader, request).map_err(FreezeError::Compute)?;
        let LimitsOrInsufficient::Values(values) = &limits.values else {
            return Err(FreezeError::InsufficientData);
        };
        for lines in [values.location, values.dispersion] {
            lines.check().map_err(FreezeError::Unusable)?;
        }
        let limits_digest = limits_digest(&limits)?;
        if expect.is_some_and(|expected| expected != limits_digest) {
            return Err(FreezeError::LimitsChanged);
        }

        let supersedes = self.active_limits(&scoped(query, request.characteristic), request.chart).map(|r| r.id);
        let record = FrozenLimits {
            id,
            query: query.map(str::to_owned),
            limits: Arc::new(limits),
            limits_digest,
            frozen_by: principal.to_owned(),
            supersedes,
            active: true,
        };
        let event = FreezeEvent::Freeze {
            dataset: request.dataset.to_owned(),
            subgrouping: request.subgrouping,
            min_subgroups: request.min_subgroups,
            expect,
            record: Box::new(record.clone()),
        };
        self.activate(record.clone());
        self.journal.push(event);
        Ok(record)
    }

    fn activate(&mut self, record: FrozenLimits) {
        if let Some(previous) = record.supersedes.and_then(|old| self.records.get_mut(&old)) {
            previous.active = false;
        }
        let (chart, characteristic) =
            (record.limits.chart.as_str(), scoped(record.query.as_deref(), &record.limits.characteristic));
        self.active.entry(chart).or_default().insert(characteristic, record.id);
        self.records.insert(record.id, record);
    }

    /// Take a stored operation at its word: the numbers are those that were frozen, and no data set is
    /// read. They must have the digest they were stored with, and follow from the operations before.
    pub fn restore(&mut self, event: FreezeEvent) -> Result<(), FreezeError> {
        match &event {
            FreezeEvent::Freeze { record, .. } => {
                check_principal(&record.frozen_by)?;
                let superseded = self
                    .active_limits(&scoped(record.query.as_deref(), &record.limits.characteristic), record.limits.chart)
                    .map(|r| r.id);
                if self.records.contains_key(&record.id)
                    || superseded != record.supersedes
                    || limits_digest(&record.limits)? != record.limits_digest
                {
                    return Err(FreezeError::Divergent);
                }
                self.activate(record.as_ref().clone());
                self.journal.push(event);
            }
            FreezeEvent::Unfreeze { characteristic, chart, principal, .. } => {
                self.unfreeze(characteristic, *chart, principal)?;
                if self.journal.last() != Some(&event) {
                    return Err(FreezeError::Divergent);
                }
            }
        }
        Ok(())
    }

    pub fn unfreeze(&mut self, characteristic: &str, chart: ChartType, principal: &str) -> Result<(), FreezeError> {
        check_principal(principal)?;
        let index = self.active.get_mut(chart.as_str()).ok_or(FreezeError::NotFrozen)?;
        let id = *index.get(characteristic).ok_or(FreezeError::NotFrozen)?;
        let record = self.records.get_mut(&id).ok_or(FreezeError::NotFrozen)?;
        let event = FreezeEvent::Unfreeze {
            id,
            characteristic: characteristic.to_owned(),
            chart,
            principal: principal.to_owned(),
        };
        record.active = false;
        index.remove(characteristic);
        self.journal.push(event);
        Ok(())
    }

    pub fn freeze_json(
        &mut self,
        query: Option<&str>,
        reader: &dyn DataSetReader,
        request: &ComputeLimits<'_>,
        expect: Option<Digest>,
        id: &str,
        principal: &str,
    ) -> Result<CValue, FreezeError> {
        let record = self.freeze_in(query, reader, request, expect, id, principal)?;
        Ok(CValue::Obj(BTreeMap::from([
            ("id".into(), CValue::Str(record.id.to_string())),
            ("limits_digest".into(), CValue::Str(record.limits_digest.to_string())),
        ])))
    }

    pub fn unfreeze_json(
        &mut self,
        characteristic: &str,
        chart: ChartType,
        principal: &str,
    ) -> Result<CValue, FreezeError> {
        self.unfreeze(characteristic, chart, principal)?;
        Ok(CValue::Obj(BTreeMap::new()))
    }

    /// Re-execute on a fresh branch against the historical data-set reader.
    /// Success requires identical output digests, snapshots and supersession
    /// links at every step. A failure never publishes a partially replayed store.
    pub fn replay_exact(reader: &dyn DataSetReader, events: &[FreezeEvent]) -> Result<Self, FreezeError> {
        let mut replay = Self::default();
        for event in events {
            match event {
                FreezeEvent::Freeze { dataset, subgrouping, min_subgroups, expect, record } => {
                    let request = ComputeLimits {
                        dataset,
                        characteristic: &record.limits.characteristic,
                        chart: record.limits.chart,
                        subgrouping: *subgrouping,
                        min_subgroups: *min_subgroups,
                    };
                    let query = record.query.as_deref();
                    let id = record.id.to_string();
                    let new = replay.freeze_in(query, reader, &request, *expect, &id, &record.frozen_by)?;
                    // Canonical JSON numbers merge signed zeros. The stored f64
                    // values must additionally agree bit for bit in exact mode.
                    if line_bits(&new.limits) != line_bits(&record.limits) {
                        return Err(FreezeError::Divergent);
                    }
                }
                FreezeEvent::Unfreeze { characteristic, chart, principal, .. } => {
                    replay.unfreeze(characteristic, *chart, principal)?;
                }
            }
            if replay.journal.last() != Some(event) {
                return Err(FreezeError::Divergent);
            }
        }
        Ok(replay)
    }
}

fn line_bits(limits: &ControlLimits) -> Option<[u64; 6]> {
    let LimitsOrInsufficient::Values(v) = &limits.values else { return None };
    let (a, b) = (v.location, v.dispersion);
    Some([a.centre, a.lcl, a.ucl, b.centre, b.lcl, b.ucl].map(f64::to_bits))
}
