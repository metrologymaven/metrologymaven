//! RPT.CATALOG.QUERY.EXEC. Compile a typed query into fixed SQL fragments.
//! Project ID breaks ties when two projects share the same external record ID.
use crate::{
    schema, Catalog, CatalogEntryRow, CatalogText, DecisionOutcome, EntryStatus, EvaluationBasis, RecordStatus,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use fid_types::Digest;
use rusqlite::params_from_iter;
use serde::{Deserialize, Serialize};
pub const COMMAND: &str = "stats.query_results@1";
pub const CLI: &str = "fid stats query-results";
pub const MCP: &str = "stats_query_results";

#[derive(Debug, PartialEq, Eq, Clone)]
pub enum QueryError {
    Invalid(&'static str),
    Mismatch,
    Unavailable,
    NotFound,
    InvalidName,
}
impl QueryError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Invalid(_) => "stats.query_invalid",
            Self::Mismatch => "stats.cursor_mismatch",
            Self::Unavailable => "stats.catalog_unavailable",
            Self::NotFound => "stats.query_not_found",
            Self::InvalidName => "report.text_invalid",
        }
    }
}
impl std::fmt::Display for QueryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(why) => write!(f, "{}: {why}", self.code()),
            _ => f.write_str(self.code()),
        }
    }
}
impl std::error::Error for QueryError {}
impl From<rusqlite::Error> for QueryError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Unavailable
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Filters {
    pub part: Option<String>,
    pub revision: Option<String>,
    pub characteristic: Option<String>,
    pub from: Option<String>,
    pub until: Option<String>,
    pub tag: Option<String>,
    pub stage: Option<String>,
    pub decision_outcome: Option<String>,
    pub evaluation_basis: Option<String>,
    pub record_status: Option<String>,
    pub entry_status: Option<String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortKey {
    Part,
    Revision,
    Characteristic,
    Timestamp,
    Stage,
    DecisionOutcome,
    EvaluationBasis,
    RecordStatus,
    EntryStatus,
}
// UTC dates share a 19-byte whole-second prefix. Remove Z and
// insignificant fractional zeroes so equivalent instants sort together,
// without rounding away precision or changing the source text.
const TIME_KEY: &str = "substr(timestamp,1,19)||rtrim(rtrim(substr(timestamp,20,length(timestamp)-20),'0'),'.')";
fn time_key(s: &str) -> &str {
    let raw = s.strip_suffix('Z').unwrap_or(s);
    if raw.contains('.') {
        raw.trim_end_matches('0').trim_end_matches('.')
    } else {
        raw
    }
}
impl SortKey {
    fn sql(self) -> &'static str {
        match self {
            Self::Part => "part",
            Self::Revision => "coalesce(revision,'')",
            Self::Characteristic => "characteristic",
            Self::Timestamp => TIME_KEY,
            Self::Stage => "stage",
            Self::DecisionOutcome => "decision_outcome",
            Self::EvaluationBasis => "evaluation_basis",
            Self::RecordStatus => "record_status",
            Self::EntryStatus => "entry_status",
        }
    }
    fn value(self, e: &CatalogEntryRow) -> &str {
        match self {
            Self::Part => e.part.raw(),
            Self::Revision => e.revision.as_ref().map_or("", CatalogText::raw),
            Self::Characteristic => e.characteristic.raw(),
            Self::Timestamp => time_key(e.timestamp.raw()),
            Self::Stage => e.stage.raw(),
            Self::DecisionOutcome => e.decision_outcome.as_str(),
            Self::EvaluationBasis => e.evaluation_basis.as_str(),
            Self::RecordStatus => e.record_status.as_str(),
            Self::EntryStatus => e.entry_status.as_str(),
        }
    }
}
const DEFAULT_ORDER: &[SortKey] = &[SortKey::Part, SortKey::Characteristic, SortKey::Timestamp];
fn effective(sort: &[SortKey]) -> &[SortKey] {
    if sort.is_empty() {
        DEFAULT_ORDER
    } else {
        sort
    }
}
pub type SortTuple = Vec<String>;
pub fn sort_tuple(e: &CatalogEntryRow, sort: &[SortKey]) -> SortTuple {
    let mut v: Vec<_> = effective(sort).iter().map(|k| k.value(e).to_owned()).collect();
    v.push(e.record_id.raw().to_owned());
    v.push(e.project_id.to_string());
    v
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    digest: String,
    after: SortTuple,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CatalogQuery {
    pub filters: Filters,
    pub sort: Vec<SortKey>,
    pub page_size: u32,
    pub cursor: Option<String>,
}
impl Default for CatalogQuery {
    fn default() -> Self {
        Self { filters: Filters::default(), sort: vec![], page_size: 500, cursor: None }
    }
}
pub struct Page {
    pub entries: Vec<CatalogEntryRow>,
    pub next: Option<String>,
}
pub(crate) fn canonical<T: Serialize>(value: &T) -> Result<Vec<u8>, QueryError> {
    let json = serde_json::to_vec(value).map_err(|_| QueryError::Invalid("json"))?;
    fid_canon::canonicalize(&json).map_err(|_| QueryError::Invalid("json"))
}
impl CatalogQuery {
    pub fn parse(bytes: &[u8]) -> Result<Self, QueryError> {
        if bytes.len() > 65536 {
            return Err(QueryError::Invalid("length"));
        }
        let q: Self = serde_json::from_slice(bytes).map_err(|_| QueryError::Invalid("query"))?;
        q.validate()?;
        Ok(q)
    }
    pub fn validate(&self) -> Result<(), QueryError> {
        if !(1..=10_000).contains(&self.page_size) {
            return Err(QueryError::Invalid("page_size"));
        }
        if self.sort.len() > 9 || self.sort.iter().enumerate().any(|(i, k)| self.sort[..i].contains(k)) {
            return Err(QueryError::Invalid("sort"));
        }
        let f = &self.filters;
        for (field, x, bound) in [
            ("part", &f.part, 4096),
            ("revision", &f.revision, 256),
            ("characteristic", &f.characteristic, 4096),
            ("tag", &f.tag, 128),
            ("stage", &f.stage, 256),
        ] {
            if x.as_ref().is_some_and(|s| s.is_empty() || s.len() > bound || s.contains('\0')) {
                return Err(QueryError::Invalid(field));
            }
        }
        if f.decision_outcome.as_deref().is_some_and(|v| DecisionOutcome::parse(v).is_none())
            || f.evaluation_basis.as_deref().is_some_and(|v| EvaluationBasis::parse(v).is_none())
            || f.record_status.as_deref().is_some_and(|v| RecordStatus::parse(v).is_none())
            || f.entry_status.as_deref().is_some_and(|v| EntryStatus::parse(v).is_none())
        {
            return Err(QueryError::Invalid("status"));
        }
        if [&f.from, &f.until].into_iter().flatten().any(|s| !schema::is_timestamp(s))
            || matches!((&f.from,&f.until),(Some(a),Some(b)) if time_key(a)>=time_key(b))
        {
            return Err(QueryError::Invalid("window"));
        }
        if self.cursor.as_ref().is_some_and(|s| s.len() > 32768) {
            return Err(QueryError::Invalid("cursor"));
        }
        Ok(())
    }
    pub fn bytes(&self) -> Result<Vec<u8>, QueryError> {
        self.validate()?;
        canonical(&Self { cursor: None, ..self.clone() })
    }
    pub fn digest(&self) -> Result<Digest, QueryError> {
        Ok(Digest::from_bytes(fid_canon::digest_bytes(&self.bytes()?).0))
    }
}
fn compile(q: &CatalogQuery) -> Result<(String, Vec<rusqlite::types::Value>), QueryError> {
    q.validate()?;
    let mut sql = format!("{} WHERE 1", schema::SELECT_ENTRY);
    let mut params = Vec::new();
    let f = &q.filters;
    for (clause,val) in [("part=?",&f.part),("revision=?",&f.revision),("characteristic=?",&f.characteristic),
 ("stage=?",&f.stage),("decision_outcome=?",&f.decision_outcome),
 ("evaluation_basis=?",&f.evaluation_basis),("record_status=?",&f.record_status),("entry_status=?",&f.entry_status),
 ("EXISTS (SELECT 1 FROM entry_tag t WHERE t.project_id=entry.project_id AND t.record_id=entry.record_id AND t.tag=?)",&f.tag)]{
 if let Some(v)=val{sql.push_str(" AND ");sql.push_str(clause);params.push(v.clone().into())}
 }
    for (op, bound) in [(">=", &f.from), ("<", &f.until)] {
        if let Some(value) = bound {
            sql.push_str(&format!(" AND ({TIME_KEY}){op}?"));
            params.push(time_key(value).to_owned().into());
        }
    }
    let mut columns: Vec<_> = effective(&q.sort).iter().map(|k| k.sql()).collect();
    columns.extend(["record_id", "project_id"]);
    let order = columns.join(",");
    if let Some(token) = &q.cursor {
        let bytes = STANDARD.decode(token).map_err(|_| QueryError::Invalid("cursor"))?;
        let cur: Cursor = serde_json::from_slice(&bytes).map_err(|_| QueryError::Invalid("cursor"))?;
        if cur.digest != q.digest()?.as_str() {
            return Err(QueryError::Mismatch);
        }
        if cur.after.len() != columns.len() || cur.after.iter().any(|v| v.len() > 4096) {
            return Err(QueryError::Invalid("cursor"));
        }
        sql.push_str(&format!(" AND ({order}) > ({})", vec!["?"; columns.len()].join(",")));
        params.extend(cur.after.into_iter().map(rusqlite::types::Value::Text));
    }
    sql.push_str(&format!(" ORDER BY {order} LIMIT ?"));
    params.push((i64::from(q.page_size) + 1).into());
    Ok((sql, params))
}
pub fn execute(catalog: &Catalog, q: &CatalogQuery) -> Result<Page, QueryError> {
    let (sql, values) = compile(q)?;
    let mut st = catalog.connection().prepare(&sql)?;
    let mut rs = st.query(params_from_iter(values))?;
    let mut entries = Vec::new();
    while let Some(r) = rs.next()? {
        entries.push(schema::decode_entry(r).map_err(|_| QueryError::Unavailable)?)
    }
    let mut next = None;
    if entries.len() > q.page_size as usize {
        entries.pop();
        if let Some(last) = entries.last() {
            next = Some(
                STANDARD
                    .encode(canonical(&Cursor { digest: q.digest()?.to_string(), after: sort_tuple(last, &q.sort) })?),
            )
        }
    }
    Ok(Page { entries, next })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn values_are_bound() -> Result<(), QueryError> {
        let mut q = CatalogQuery::default();
        let attack = "x' OR 1=1 --";
        q.filters.characteristic = Some(attack.to_string());
        let (sql, p) = compile(&q)?;
        assert!(!sql.contains(attack));
        assert_eq!(p.first(), Some(&rusqlite::types::Value::Text(attack.to_owned())));
        Ok(())
    }
}
