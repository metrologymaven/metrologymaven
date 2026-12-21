//! Versioned, user-scoped query setting. The journal is the replayable list of saves.
use crate::query::{CatalogQuery, QueryError};
use crate::CatalogText;
use fid_project::{IdService, ObservationSource, Uuid};
use fid_types::Digest;
use std::collections::BTreeMap;

pub const SETTING: &str = "stats.saved_queries";
pub const COMMAND: &str = "stats.save_query_catalog@1";
pub const CLI: &str = "fid stats save-query-catalog";
pub const MCP: &str = "stats_save_query_catalog";
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedQuery {
    pub id: Uuid,
    pub version: u32,
    pub name: CatalogText,
    pub query: Vec<u8>,
    pub digest: Digest,
}
#[derive(Default, Debug, PartialEq, Eq)]
pub struct SavedQueries {
    versions: BTreeMap<Uuid, u32>,
    events: Vec<SavedQuery>,
}
impl SavedQueries {
    pub fn journal(&self) -> &[SavedQuery] {
        &self.events
    }
    pub fn resolve(&self, id: Uuid, version: u32) -> Result<&SavedQuery, QueryError> {
        self.events.iter().find(|q| q.id == id && q.version == version).ok_or(QueryError::NotFound)
    }
    pub fn save(
        &mut self,
        id: Option<Uuid>,
        name: &str,
        q: &CatalogQuery,
        source: &mut dyn ObservationSource,
    ) -> Result<&SavedQuery, QueryError> {
        let (name, query, digest) = validate(name, q)?;
        let (id, version) = match id {
            Some(id) => (
                id,
                self.versions
                    .get(&id)
                    .ok_or(QueryError::NotFound)?
                    .checked_add(1)
                    .ok_or(QueryError::Invalid("version"))?,
            ),
            None => {
                let ids: Vec<_> = self.versions.keys().copied().collect();
                (IdService::new(Uuid::NIL, source, &ids).new_v7().map_err(|_| QueryError::Invalid("id"))?, 1)
            }
        };
        self.append(SavedQuery { id, version, name, query, digest });
        self.events.last().ok_or(QueryError::NotFound)
    }
    fn append(&mut self, v: SavedQuery) {
        self.versions.insert(v.id, v.version);
        self.events.push(v)
    }
    pub fn replay(events: &[SavedQuery]) -> Result<Self, QueryError> {
        let mut saved = Self::default();
        for ev in events {
            let q = CatalogQuery::parse(&ev.query)?;
            let (_, canonical, digest) = validate(ev.name.raw(), &q)?;
            if digest != ev.digest
                || ev.query != canonical
                || ev.id.as_bytes()[6] >> 4 != 7
                || ev.version.checked_sub(1) != Some(saved.versions.get(&ev.id).copied().unwrap_or(0))
            {
                return Err(QueryError::Invalid("event"));
            }
            saved.append(ev.clone())
        }
        Ok(saved)
    }
}
fn validate(name: &str, q: &CatalogQuery) -> Result<(CatalogText, Vec<u8>, Digest), QueryError> {
    if q.cursor.is_some() {
        return Err(QueryError::Invalid("cursor"));
    }
    if name.is_empty() || name.len() > 128 || name.contains('\0') {
        return Err(QueryError::InvalidName);
    }
    Ok((CatalogText::new(name), q.bytes()?, q.digest()?))
}
