//! Strict human imports and aggregate-only reads (FLOW.STUDY.RECORD).
use crate::{
    report::UtcTimestamp,
    values::{digest, fields, number, obj, s, signed_value, text, Fields},
};
use fid_canon::CValue as V;
use fid_types::PrincipalKind;
use std::collections::BTreeMap;
pub const IMPORT: &str = "accept.import_timing@1";
pub const SHOW: &str = "accept.show_study@1";
pub const MAX_FILE: usize = 4 * 1024 * 1024;
const KEYS: [&str; 12] = [
    "job_id",
    "release",
    "partner_token",
    "session",
    "profile",
    "journal_start",
    "journal_end",
    "stopwatch_s",
    "success",
    "sus",
    "assisted",
    "incumbent_s",
];
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StudyError {
    pub code: &'static str,
    pub field: String,
}
fn err(code: &'static str, field: &str) -> StudyError {
    StudyError { code, field: field.into() }
}
fn schema(field: &str) -> StudyError {
    err("study.schema", field)
}
fn forbidden(field: &str) -> StudyError {
    err("study.forbidden_content", field)
}
type R<T> = Result<T, StudyError>;
/// Import root capability supplied by the project. The loader must
/// enforce confinement and bound reads to max_bytes.
pub trait ImportRoot {
    fn read(&self, handle: &str, max_bytes: usize) -> R<Vec<u8>>;
}
#[derive(Clone)]
pub struct StudyRecord {
    job: String,
    release: String,
    token: String,
    session: u32,
    task: f64,
    success: bool,
    sus: f64,
    assisted: bool,
    _original: V,
    disagreement: bool,
}
fn value<'a>(o: &'a Fields, key: &str) -> R<&'a V> {
    o.get(key).ok_or_else(|| schema(key))
}
fn string<'a>(o: &'a Fields, k: &str) -> R<&'a str> {
    text(value(o, k)?).filter(|s| !s.is_empty() && !s.chars().any(char::is_control)).ok_or_else(|| schema(k))
}
fn seconds(o: &Fields, k: &str) -> R<f64> {
    number(value(o, k)?).filter(|n| *n >= 0.).ok_or_else(|| schema(k))
}
fn flag(o: &Fields, k: &str) -> R<bool> {
    if let V::Bool(b) = value(o, k)? {
        Ok(*b)
    } else {
        Err(schema(k))
    }
}
impl StudyRecord {
    pub fn parse(v: &V) -> R<Self> {
        let o = fields(v).ok_or_else(|| schema("record"))?;
        for (k, v) in o {
            if !KEYS.contains(&k.as_str())
                || matches!(v, V::Arr(_) | V::Obj(_))
                || text(v).is_some_and(|x| x.chars().count() > 64)
            {
                return Err(forbidden(k));
            }
        }
        let job = string(o, "job_id")?;
        if !crate::package::is_job_id(job) {
            return Err(schema("job_id"));
        }
        let release = string(o, "release")?;
        let token = string(o, "partner_token")?;
        if token.len() != 32 || !token.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(schema("partner_token"));
        }
        let session = seconds(o, "session")?;
        if session.fract() != 0. || session < 1. || session > f64::from(u32::MAX) {
            return Err(schema("session"));
        }
        string(o, "profile")?;
        let stamp = |k| UtcTimestamp::parse(string(o, k)?).ok_or_else(|| schema(k));
        let ns = stamp("journal_end")?.nanos_since(&stamp("journal_start")?);
        if ns < 0 {
            return Err(schema("journal_end"));
        }
        let task = ns as f64 / 1e9;
        let stopwatch = seconds(o, "stopwatch_s")?;
        let sus = seconds(o, "sus")?;
        if sus > 100. {
            return Err(schema("sus"));
        }
        if o.contains_key("incumbent_s") {
            seconds(o, "incumbent_s")?;
        }
        Ok(Self {
            job: job.into(),
            release: release.into(),
            token: token.to_ascii_lowercase(),
            session: session as u32,
            task,
            success: flag(o, "success")?,
            sus,
            assisted: flag(o, "assisted")?,
            _original: v.clone(),
            disagreement: (task - stopwatch).abs() > 0.1 * task,
        })
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub partners: usize,
    pub median_task_s: Option<f64>,
    pub max_partner_median_s: Option<f64>,
    pub success_rate: Option<f64>,
    pub mean_sus: Option<f64>,
}
/// The lower median is used at both levels for even counts.
fn median(values: &mut [f64]) -> Option<f64> {
    values.sort_by(f64::total_cmp);
    values.get(values.len().checked_sub(1)? / 2).copied()
}
fn partition(rows: &[&StudyRecord], assisted: bool) -> Summary {
    let mut sessions: BTreeMap<&str, Vec<&StudyRecord>> = BTreeMap::new();
    for &r in rows.iter().filter(|r| r.assisted == assisted) {
        sessions.entry(&r.token).or_default().push(r);
    }
    let mut medians = Vec::new();
    let mut first_success = 0;
    let mut score = 0.;
    let mut n = 0usize;
    for partner in sessions.values_mut() {
        partner.sort_by_key(|r| r.session);
        if partner.first().is_some_and(|r| r.success) {
            first_success += 1;
        }
        let mut times: Vec<_> = partner.iter().map(|r| r.task).collect();
        medians.extend(median(&mut times));
        for r in partner {
            score += r.sus;
            n += 1;
        }
    }
    let count = sessions.len();
    Summary {
        partners: count,
        median_task_s: median(&mut medians),
        max_partner_median_s: medians.last().copied(),
        success_rate: (count > 0).then(|| f64::from(first_success) / count as f64),
        mean_sus: (n > 0).then_some(score / n as f64),
    }
}
impl Summary {
    fn fields(&self) -> Fields {
        BTreeMap::from([
            ("partners".into(), V::Num(self.partners as f64)),
            ("median_task_s".into(), self.median_task_s.map_or(V::Null, V::Num)),
            ("max_partner_median_s".into(), self.max_partner_median_s.map_or(V::Null, V::Num)),
            ("success_rate".into(), self.success_rate.map_or(V::Null, V::Num)),
            ("mean_sus".into(), self.mean_sus.map_or(V::Null, V::Num)),
        ])
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct StudyAggregate {
    pub job: String,
    pub release: String,
    pub unassisted: Summary,
    pub assisted: Summary,
}
impl StudyAggregate {
    pub fn to_value(&self) -> R<V> {
        let mut o = self.unassisted.fields();
        o.insert("schema".into(), s("study-aggregate@1"));
        o.insert("job".into(), s(&self.job));
        o.insert("release".into(), s(&self.release));
        o.insert("assisted".into(), V::Obj(self.assisted.fields()));
        signed_value(V::Obj(o)).ok_or_else(|| schema("digest"))
    }
}
#[derive(Clone, Default)]
pub struct StudyStore {
    pub(super) directory: Option<std::path::PathBuf>,
    rows: BTreeMap<(String, u32, String), StudyRecord>,
    journal: Vec<Vec<u8>>,
}
impl StudyStore {
    pub fn import_timing(&mut self, principal: PrincipalKind, root: &dyn ImportRoot, handle: &str) -> R<V> {
        if principal != PrincipalKind::Human {
            return Err(err("human_only", "principal"));
        }
        fid_bus::policy::fs::FileHandle::parse(handle).map_err(|_| schema("source"))?;
        if !handle.to_ascii_lowercase().ends_with(".json") {
            return Err(schema("source"));
        }
        let rel = handle.strip_prefix("root:").ok_or_else(|| schema("source"))?;
        if rel.contains(['\\', ':', '\0']) || rel.split('/').any(|v| matches!(v, "" | "." | "..")) {
            return Err(schema("source"));
        }
        let raw = root.read(handle, MAX_FILE)?;
        self.commit(&raw, None)
    }
    /// Exact replay reads the project-held content identified in the event,
    /// never the issuing person's import root.
    pub fn replay(&mut self, raw: &[u8], event: &[u8]) -> R<V> {
        if self.directory.is_some() {
            return Err(err("study.store_invalid", "replay"));
        }
        self.commit(raw, Some(event))
    }
    fn commit(&mut self, raw: &[u8], replay: Option<&[u8]>) -> R<V> {
        let doc = fid_canon::parse_with_limits(raw, MAX_FILE, 16).map_err(|_| schema("file"))?;
        let records = match &doc {
            V::Arr(rows) => rows.as_slice(),
            V::Obj(_) => std::slice::from_ref(&doc),
            _ => return Err(schema("file")),
        };
        if records.is_empty() {
            return Err(schema("file"));
        }
        let mut stage = BTreeMap::new();
        let mut flags = Vec::new();
        for (i, v) in records.iter().enumerate() {
            let r = StudyRecord::parse(v)?;
            if r.disagreement {
                flags.push(obj([("row", V::Num((i + 1) as f64)), ("code", s("time_disagreement"))]))
            }
            let key = (r.token.clone(), r.session, r.job.clone());
            if self.rows.contains_key(&key) || stage.insert(key, r).is_some() {
                return Err(err("study.duplicate", "session"));
            }
        }
        let hash = digest(&doc).ok_or_else(|| schema("digest"))?;
        let result =
            obj([("count", V::Num(stage.len() as f64)), ("flags", V::Arr(flags)), ("digest", s(hash.as_str()))]);
        let event = obj([("command", s(IMPORT)), ("result", result.clone())]);
        let bytes = fid_canon::to_canonical_bytes(&event).map_err(|_| schema("event"))?;
        if replay.is_some_and(|v| v != bytes) {
            return Err(err("replay_mismatch", "event"));
        }
        if let Some(path) = &self.directory {
            super::batches::publish(path, self.journal.len() + 1, &bytes, raw)?;
        }
        self.rows.append(&mut stage);
        self.journal.push(bytes);
        Ok(result)
    }
    pub fn journal(&self) -> &[Vec<u8>] {
        &self.journal
    }
    pub fn aggregates(&self, job: Option<&str>, release: Option<&str>) -> Vec<StudyAggregate> {
        let mut groups: BTreeMap<(&String, &String), Vec<&StudyRecord>> = BTreeMap::new();
        for r in self.rows.values() {
            if job.is_some_and(|j| j != r.job) || release.is_some_and(|v| v != r.release) {
                continue;
            }
            groups.entry((&r.job, &r.release)).or_default().push(r);
        }
        groups
            .into_iter()
            .map(|((j, v), rows)| StudyAggregate {
                job: j.clone(),
                release: v.clone(),
                unassisted: partition(&rows, false),
                assisted: partition(&rows, true),
            })
            .collect()
    }
    pub fn show_study(&self, job: Option<&str>, release: Option<&str>) -> R<V> {
        let aggregates = self.aggregates(job, release).iter().map(StudyAggregate::to_value).collect::<R<_>>()?;
        Ok(obj([("aggregates", V::Arr(aggregates))]))
    }
}
