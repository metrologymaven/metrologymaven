//! Cross-document linkage is a derived index. The imported reference never changes.
use super::{map::IdMap, Error};
use fid_project::Uuid;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XRef {
    pub target_doc: Uuid,
    pub xid: u32,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    DocumentAbsent,
    Resolved(Uuid),
    Unresolved(XRef),
}
impl Link {
    pub fn warning(self) -> Option<&'static str> {
        matches!(self, Self::Unresolved(_)).then_some("xref_unresolved")
    }
}
/// Importing a document indexes it once. Resolve on read to avoid a stale
/// cache or a linear rescan of unrelated documents on every import.
#[derive(Default)]
pub struct ProjectIndex {
    docs: BTreeMap<Uuid, IdMap>,
}
impl ProjectIndex {
    pub fn insert(&mut self, map: IdMap) -> Result<(), Error> {
        let id = map.document().ok_or(Error::Invalid("missing document QPId"))?;
        if self.docs.contains_key(&id) {
            return Err(Error::Invalid("document collision"));
        }
        self.docs.insert(id, map);
        Ok(())
    }
    pub fn resolve(&self, r: XRef) -> Link {
        match self.docs.get(&r.target_doc) {
            None => Link::DocumentAbsent,
            Some(target) => target.resolve(r.xid).map_or(Link::Unresolved(r), Link::Resolved),
        }
    }
}
