//! The accepted operations of a session as journal events, and back. An event holds what the
//! operation decided: a definition with its digest, frozen limits with all their numbers. Reading it
//! therefore needs no data set, and limits stay as they were frozen when the values behind them, or
//! the version of the program, have changed since.

use crate::dashboard::{Dashboard, DashboardEvent, SAVE_DASHBOARD};
use crate::definition::{DataSetDef, DataSetSource, DefinitionChange, DefinitionEvent, References};
use crate::dispatch::StatsSession;
use crate::freeze::{FreezeEvent, FrozenLimits, FREEZE_LIMITS, UNFREEZE_LIMITS};
use crate::invoke::{obj, response, subgroup_mode, text};
use fid_canon::CValue;
use fid_stats::{
    ChartType, ControlLimits, LimitValues, LimitsOrInsufficient, Lines, ReviewStatus, SubgroupExclusion, SubgroupMode,
    TableRef,
};
use fid_types::Digest;
use fid_uuid::Uuid;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

/// The commands whose events a session keeps.
pub const STORED: [&str; 6] = [
    "stats.exclude_dataset@1",
    FREEZE_LIMITS,
    "stats.reinclude_dataset@1",
    SAVE_DASHBOARD,
    "stats.save_dataset@1",
    UNFREEZE_LIMITS,
];

/// A stored event that does not say what this version writes, or does not follow from the ones before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredError(pub String);

impl fmt::Display for StoredError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "stats.stored_event_invalid: {}", self.0)
    }
}
impl std::error::Error for StoredError {}

type Result<T> = std::result::Result<T, StoredError>;
type Fields = BTreeMap<String, CValue>;

fn bad(at: &str) -> StoredError {
    StoredError(at.to_owned())
}
fn wrong(e: impl fmt::Display) -> StoredError {
    StoredError(e.to_string())
}
fn fields<'a>(v: &'a CValue, at: &str) -> Result<&'a Fields> {
    if let CValue::Obj(o) = v {
        Ok(o)
    } else {
        Err(bad(at))
    }
}
fn get<'a>(o: &'a Fields, key: &str) -> Result<&'a CValue> {
    o.get(key).ok_or_else(|| bad(key))
}
fn string<'a>(o: &'a Fields, key: &str) -> Result<&'a str> {
    if let CValue::Str(s) = get(o, key)? {
        Ok(s)
    } else {
        Err(bad(key))
    }
}
fn list<'a>(o: &'a Fields, key: &str) -> Result<&'a [CValue]> {
    if let CValue::Arr(items) = get(o, key)? {
        Ok(items)
    } else {
        Err(bad(key))
    }
}
fn number(o: &Fields, key: &str) -> Result<f64> {
    match get(o, key)? {
        CValue::Num(n) if n.is_finite() => Ok(*n),
        _ => Err(bad(key)),
    }
}
fn whole(v: &CValue, key: &str) -> Result<u32> {
    match v {
        CValue::Num(n) if (0.0..=f64::from(u32::MAX)).contains(n) && n.fract() == 0. => Ok(*n as u32),
        _ => Err(bad(key)),
    }
}
fn digest(o: &Fields, key: &str) -> Result<Digest> {
    Digest::parse(string(o, key)?).map_err(|_| bad(key))
}
fn uuid(o: &Fields, key: &str) -> Result<Uuid> {
    Uuid::parse(string(o, key)?).map_err(|_| bad(key))
}
fn known<T: Copy>(name: &str, all: impl IntoIterator<Item = (&'static str, T)>, at: &str) -> Result<T> {
    all.into_iter().find(|(n, _)| *n == name).map(|(_, v)| v).ok_or_else(|| bad(at))
}
fn chart(o: &Fields) -> Result<ChartType> {
    let all = [ChartType::XbarR, ChartType::XbarS, ChartType::Imr].map(|c| (c.as_str(), c));
    known(string(o, "chart")?, all, "chart")
}
fn optional<T>(o: &Fields, key: &str, read: impl FnOnce() -> Result<T>) -> Result<Option<T>> {
    match o.get(key) {
        None | Some(CValue::Null) => Ok(None),
        Some(_) => read().map(Some),
    }
}

/// The references of a stored definition were checked when it was saved. What it names may have
/// been removed since, and then the data set says so when it is read, not every command.
struct Checked;
impl References for Checked {
    fn has_run(&self, _: &str) -> bool {
        true
    }
    fn has_stage(&self, _: &str) -> bool {
        true
    }
    fn has_char(&self, _: &str) -> bool {
        true
    }
    fn has_query(&self, _: &str) -> bool {
        true
    }
    fn has_source_char(&self, _: &DataSetSource, _: &str) -> bool {
        true
    }
}

impl DefinitionEvent {
    pub fn to_value(&self) -> CValue {
        let change = match &self.change {
            DefinitionChange::Save(def) => obj([("def", def.to_value())]),
            DefinitionChange::Exclude { record, reason } => {
                obj([("record", text(record)), ("reason", text(reason.as_str()))])
            }
            DefinitionChange::Reinclude { record } => obj([("record", text(record))]),
        };
        obj([
            ("dataset", text(&self.dataset)),
            ("by", text(&self.principal)),
            ("change", change),
            ("def_digest", text(self.def_digest.as_str())),
        ])
    }

    fn from_value(command: &str, value: &CValue) -> Result<Self> {
        let o = fields(value, "event")?;
        let change = fields(get(o, "change")?, "change")?;
        let record = || string(change, "record").map(str::to_owned);
        Ok(Self {
            dataset: string(o, "dataset")?.to_owned(),
            principal: string(o, "by")?.to_owned(),
            def_digest: digest(o, "def_digest")?,
            change: match command {
                "stats.save_dataset@1" => {
                    DefinitionChange::Save(Box::new(DataSetDef::parse(get(change, "def")?).map_err(wrong)?))
                }
                "stats.exclude_dataset@1" => {
                    DefinitionChange::Exclude { record: record()?, reason: string(change, "reason")?.into() }
                }
                _ => DefinitionChange::Reinclude { record: record()? },
            },
        })
    }
}

fn group_text(mode: SubgroupMode) -> CValue {
    text(&match mode {
        SubgroupMode::Individuals => "individuals".to_owned(),
        SubgroupMode::FixedSize(n) => format!("fixed:{n}"),
        SubgroupMode::ByPiece(n) => format!("piece:{n}"),
    })
}

fn lines(v: &CValue) -> Result<Lines> {
    let o = fields(v, "lines")?;
    Ok(Lines { centre: number(o, "centre")?, lcl: number(o, "lcl")?, ucl: number(o, "ucl")? })
}

fn indices(v: &CValue) -> Result<Vec<u32>> {
    let CValue::Arr(items) = v else { return Err(bad("indices")) };
    items.iter().map(|i| whole(i, "indices")).collect()
}

/// The result of `stats.compute_limits@1` as it was stored. Algorithm, kernel version and table of
/// constants are those that computed it.
fn limits(value: &CValue) -> Result<ControlLimits> {
    let o = fields(value, "limits")?;
    let table = fields(get(o, "constants")?, "constants")?;
    let reviews = [ReviewStatus::Unverified, ReviewStatus::ExpertReviewed, ReviewStatus::ClaimedByFile];
    let status = known(string(table, "status")?, reviews.map(|r| (r.as_str(), r)), "status")?;
    let constants = TableRef {
        id: string(table, "id")?.to_owned().into(),
        version: string(table, "version")?.to_owned().into(),
        status,
    };
    let values = match get(o, "values")? {
        CValue::Null => LimitsOrInsufficient::InsufficientData,
        v => {
            let v = fields(v, "values")?;
            LimitsOrInsufficient::Values(LimitValues {
                location: lines(get(v, "location")?)?,
                dispersion: lines(get(v, "dispersion")?)?,
            })
        }
    };
    let excluded = |v: &CValue| {
        let o = fields(v, "subgroups_excluded")?;
        let reasons =
            [SubgroupExclusion::IncompleteSubgroup, SubgroupExclusion::OversizedSubgroup].map(|r| (r.as_str(), r));
        Ok((indices(get(o, "indices")?)?, known(string(o, "reason")?, reasons, "reason")?))
    };
    Ok(ControlLimits {
        characteristic: string(o, "char")?.to_owned(),
        unit: string(o, "unit")?.to_owned(),
        chart: chart(o)?,
        n: u8::try_from(whole(get(o, "n")?, "n")?).map_err(|_| bad("n"))?,
        k_used: whole(get(o, "k_used")?, "k_used")?,
        values,
        constants,
        algorithm: string(o, "algorithm")?.to_owned().into(),
        kernel_version: string(o, "kernel_version")?.to_owned().into(),
        dataset_digest: digest(o, "dataset_digest")?,
        subgroups_used: list(o, "subgroups_used")?.iter().map(indices).collect::<Result<_>>()?,
        subgroups_excluded: list(o, "subgroups_excluded")?.iter().map(excluded).collect::<Result<_>>()?,
    })
}

impl FreezeEvent {
    pub fn to_value(&self) -> CValue {
        match self {
            Self::Freeze { dataset, subgrouping, min_subgroups, expect, record } => obj([
                ("query", record.query.as_deref().map_or(CValue::Null, text)),
                ("dataset", text(dataset)),
                ("subgroup", group_text(*subgrouping)),
                ("min_subgroups", min_subgroups.map_or(CValue::Null, |n| CValue::Num(f64::from(n)))),
                ("expect", expect.map_or(CValue::Null, |d| text(d.as_str()))),
                ("id", text(&record.id.to_string())),
                ("limits", response(&record.limits)),
                ("limits_digest", text(record.limits_digest.as_str())),
                ("by", text(&record.frozen_by)),
                ("supersedes", record.supersedes.map_or(CValue::Null, |id| text(&id.to_string()))),
            ]),
            Self::Unfreeze { id, characteristic, chart, principal } => obj([
                ("id", text(&id.to_string())),
                ("char", text(characteristic)),
                ("chart", text(chart.as_str())),
                ("by", text(principal)),
            ]),
        }
    }

    fn from_value(command: &str, value: &CValue) -> Result<Self> {
        let o = fields(value, "event")?;
        let by = string(o, "by")?.to_owned();
        if command == UNFREEZE_LIMITS {
            return Ok(Self::Unfreeze {
                id: uuid(o, "id")?,
                characteristic: string(o, "char")?.to_owned(),
                chart: chart(o)?,
                principal: by,
            });
        }
        Ok(Self::Freeze {
            dataset: string(o, "dataset")?.to_owned(),
            subgrouping: subgroup_mode(string(o, "subgroup")?).map_err(wrong)?,
            min_subgroups: optional(o, "min_subgroups", || whole(get(o, "min_subgroups")?, "min_subgroups"))?,
            expect: optional(o, "expect", || digest(o, "expect"))?,
            record: Box::new(FrozenLimits {
                id: uuid(o, "id")?,
                query: optional(o, "query", || string(o, "query").map(str::to_owned))?,
                limits: Arc::new(limits(get(o, "limits")?)?),
                limits_digest: digest(o, "limits_digest")?,
                frozen_by: by,
                supersedes: optional(o, "supersedes", || uuid(o, "supersedes"))?,
                active: true,
            }),
        })
    }
}

impl DashboardEvent {
    pub fn to_value(&self) -> CValue {
        obj([
            ("by", text(&self.principal)),
            ("created", CValue::Bool(self.created)),
            ("dashboard", self.dashboard.to_value()),
            ("def_digest", text(self.def_digest.as_str())),
        ])
    }

    fn from_value(value: &CValue) -> Result<Self> {
        let o = fields(value, "event")?;
        let CValue::Bool(created) = get(o, "created")? else { return Err(bad("created")) };
        Ok(Self {
            principal: string(o, "by")?.to_owned(),
            created: *created,
            dashboard: Dashboard::parse(get(o, "dashboard")?).map_err(wrong)?,
            def_digest: digest(o, "def_digest")?,
        })
    }
}

/// How many operations of each kind a session has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark(usize, usize, usize);

impl StatsSession {
    /// Apply a stored event of one of the [`STORED`] commands. The events come in journal order. Each
    /// must give again the digest it was stored with.
    pub fn restore(&mut self, command: &str, event: &CValue) -> Result<()> {
        match command {
            SAVE_DASHBOARD => {
                let event = DashboardEvent::from_value(event)?;
                self.dashboards.restore(event, &self.definitions).map_err(wrong)
            }
            FREEZE_LIMITS | UNFREEZE_LIMITS => {
                self.frozen.restore(FreezeEvent::from_value(command, event)?).map_err(wrong)
            }
            _ if STORED.contains(&command) => {
                self.definitions.restore(&DefinitionEvent::from_value(command, event)?, &Checked).map_err(wrong)
            }
            _ => Err(bad("command")),
        }
    }

    /// To call after the last [`Self::restore`]: the definitions must have the digests of their events.
    pub fn check(&mut self) -> Result<()> {
        self.definitions.check().map_err(wrong)
    }

    pub fn mark(&self) -> Mark {
        Mark(self.definitions.journal().len(), self.frozen.journal().len(), self.dashboards.journal().len())
    }

    /// The operations accepted since `mark`, each with the command that it is stored under.
    pub fn events_since(&self, mark: Mark) -> Vec<(&'static str, CValue)> {
        let definitions = self.definitions.journal().iter().skip(mark.0).map(|e| (e.command(), e.to_value()));
        let frozen = self.frozen.journal().iter().skip(mark.1).map(|e| (e.command(), e.to_value()));
        let dashboards = self.dashboards.journal().iter().skip(mark.2).map(|e| (e.command(), e.to_value()));
        definitions.chain(frozen).chain(dashboards).collect()
    }
}
