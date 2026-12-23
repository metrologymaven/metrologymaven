//! Registration and command boundary. Catch-up runs before the command body.
use crate::{
    index::{self, Indexed, Sources},
    query::{self, CatalogQuery, Page, QueryError},
    saved::SavedQueries,
    Availability, Catalog, CatalogError, CatalogText, ProjectRow,
};
use fid_io_reg::{Principal, RootHandle};
use fid_project::{ObservationSource, Uuid};
pub const REGISTER: &str = "stats.register_catalog@1";
pub const UNREGISTER: &str = "stats.unregister_catalog@1";
pub const COMMANDS: [(&str, &str); 2] =
    [(REGISTER, "fid stats register-catalog"), (UNREGISTER, "fid stats unregister-catalog")];
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Registered { project: Uuid, handle: CatalogText },
    Unregistered { project: Uuid },
    Reindexed { only: Option<Uuid> },
}
#[derive(Debug, PartialEq, Eq)]
pub enum Registration {
    Registered(Uuid),
    AlreadyRegistered(Uuid),
}
impl Registration {
    pub fn status(&self) -> &'static str {
        match self {
            Self::Registered(_) => "registered",
            Self::AlreadyRegistered(_) => "already_registered",
        }
    }
}
#[derive(Debug)]
pub enum Error {
    Catalog(CatalogError),
    Query(QueryError),
    Unavailable,
    NotRegistered,
    Forbidden,
}
impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Catalog(e) => e.code(),
            Self::Query(e) => e.code(),
            Self::Unavailable => "stats.project_unavailable",
            Self::NotRegistered => "stats.not_registered",
            Self::Forbidden => "raw_path_forbidden",
        }
    }
}
/// The code, and what the user can do about it where there is more to say.
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Query(e) => e.fmt(f),
            Self::Catalog(e) => e.fmt(f),
            _ => f.write_str(self.code()),
        }
    }
}
impl From<CatalogError> for Error {
    fn from(e: CatalogError) -> Self {
        Self::Catalog(e)
    }
}
impl From<QueryError> for Error {
    fn from(e: QueryError) -> Self {
        Self::Query(e)
    }
}
#[derive(Default)]
pub struct UserSettings {
    pub events: Vec<Event>,
    pub saved_queries: SavedQueries,
}
pub struct Commands<'a> {
    pub catalog: &'a mut Catalog,
    pub sources: &'a dyn Sources,
    pub settings: &'a mut UserSettings,
}
impl Commands<'_> {
    fn refresh(&mut self) -> Result<(), Error> {
        index::catch_up(self.catalog, self.sources)?;
        Ok(())
    }
    pub fn register(&mut self, principal: Principal, handle: &str) -> Result<Registration, Error> {
        // The file policy writes a handle `root:id/...`, and the catalog keeps `root://id/...`.
        let kept = handle.strip_prefix("root:").filter(|rest| !rest.starts_with("//")).map(|r| format!("root://{r}"));
        let handle = kept.as_deref().unwrap_or(handle);
        if handle.starts_with("root://") {
            let h = RootHandle::parse(handle).map_err(|_| Error::Forbidden)?;
            if h.rel.is_empty() {
                return Err(Error::Forbidden);
            }
        } else if principal != Principal::Human {
            return Err(Error::Forbidden);
        }
        if handle.is_empty() || handle.len() > 256 || handle.contains('\0') {
            return Err(Error::Forbidden);
        }
        let id = self.sources.open_approved(handle).ok_or(Error::Unavailable)?.project_id();
        // A repeat registration must remain a strict no-op even if this new
        // project has records that have never been indexed.
        if self.catalog.project(&id)?.is_some() {
            return Ok(Registration::AlreadyRegistered(id));
        }
        self.refresh()?;
        let handle = CatalogText::new(handle);
        self.catalog.insert_project(&ProjectRow {
            project_id: id,
            handle: handle.clone(),
            indexed: None,
            availability: Availability::Available,
        })?;
        self.settings.events.push(Event::Registered { project: id, handle });
        Ok(Registration::Registered(id))
    }
    pub fn unregister(&mut self, project: Uuid) -> Result<u64, Error> {
        self.refresh()?;
        let tx = self.catalog.connection_mut().transaction()?;
        let id = project.to_string();
        let count = tx.query_row("SELECT count(*) FROM entry WHERE project_id=?", [&id], |r| r.get::<_, i64>(0))?;
        if tx.execute("DELETE FROM project WHERE project_id=?", [id]).map_err(CatalogError::from)? != 1 {
            return Err(Error::NotRegistered);
        }
        tx.commit()?;
        self.settings.events.push(Event::Unregistered { project });
        Ok(count as u64)
    }
    pub fn reindex(&mut self, only: Option<Uuid>) -> Result<Vec<Indexed>, Error> {
        let result = index::reindex(self.catalog, self.sources, only)?;
        self.settings.events.push(Event::Reindexed { only });
        Ok(result)
    }
    pub fn query(&mut self, q: &CatalogQuery) -> Result<Page, Error> {
        q.validate()?;
        self.refresh()?;
        Ok(query::execute(self.catalog, q)?)
    }
    pub fn save(
        &mut self,
        id: Option<Uuid>,
        name: &str,
        q: &CatalogQuery,
        source: &mut dyn ObservationSource,
    ) -> Result<&crate::saved::SavedQuery, Error> {
        self.refresh()?;
        Ok(self.settings.saved_queries.save(id, name, q, source)?)
    }
}
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Self::Catalog(e.into())
    }
}
