//! Stable QIF integer identities and persistent QPIds (IO.QIF.IDS.MAP).
use super::Error;
use fid_canon::CValue;
use fid_io_reg::Position;
use fid_project::{IdService, ReplaySource, Uuid};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Imported(Position),
    Created,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MapEntry {
    pub entity: Uuid,
    pub qpid: Option<Uuid>,
    pub origin: Origin,
}

/// The allocation high-water mark is independent of deletions. Retired QPIds
/// cannot be rebound, even if the old element was removed from the document.
#[derive(Clone, Debug)]
pub struct IdMap {
    doc_qpid: Option<Uuid>,
    namespace: Uuid,
    by_int: BTreeMap<u32, MapEntry>,
    by_entity: BTreeMap<Uuid, u32>,
    pending: BTreeSet<Uuid>,
    removed: BTreeSet<Uuid>,
    last: u32,
    sealed: bool,
}
impl IdMap {
    pub fn new(doc_qpid: Option<Uuid>, source: &Digest) -> Result<Self, Error> {
        let namespace = match doc_qpid {
            Some(u) if u == Uuid::NIL || u == Uuid::MAX => return Err(Error::Invalid("document QPId")),
            Some(u) => u,
            None => {
                let mut empty = ReplaySource::new(vec![]);
                IdService::new(Uuid::NIL, &mut empty, &Vec::new())
                    .derive_v5(&CValue::Str(source.to_string()))
                    .map_err(|_| Error::Invalid("source"))?
            }
        };
        Ok(Self {
            doc_qpid,
            namespace,
            by_int: BTreeMap::new(),
            by_entity: BTreeMap::new(),
            pending: BTreeSet::new(),
            removed: BTreeSet::new(),
            last: 0,
            sealed: false,
        })
    }
    pub fn document(&self) -> Option<Uuid> {
        self.doc_qpid
    }
    pub fn resolve(&self, id: u32) -> Option<Uuid> {
        self.by_int.get(&id).map(|e| e.entity).filter(|e| !self.removed.contains(e))
    }
    pub fn integer(&self, entity: &Uuid) -> Option<u32> {
        if self.removed.contains(entity) {
            return None;
        }
        self.by_entity.get(entity).copied()
    }
    pub fn entries(&self) -> impl Iterator<Item = (u32, &MapEntry)> {
        self.by_int.iter().filter(|(_, e)| !self.removed.contains(&e.entity)).map(|(&id, e)| (id, e))
    }
    pub fn import(&mut self, id: u32, qpid: Option<Uuid>, position: Position) -> Result<Uuid, Error> {
        if self.sealed {
            return Err(Error::Invalid("import complete"));
        }
        let duplicate = |entry: &MapEntry, value: String| match entry.origin {
            Origin::Imported(first) => Error::Duplicate { value, first, second: position },
            Origin::Created => Error::Invalid("import complete"),
        };
        if let Some(old) = self.by_int.get(&id) {
            return Err(duplicate(old, id.to_string()));
        }
        let mut empty = ReplaySource::new(vec![]);
        let existing = Vec::new();
        let service = IdService::new(self.namespace, &mut empty, &existing);
        let entity = match qpid {
            Some(u) => service.import_uuid(u),
            None => service.derive_v5(&CValue::Num(f64::from(id))),
        }
        .map_err(|_| Error::Invalid("entity QPId"))?;
        if let Some(other) = self.by_entity.get(&entity).and_then(|i| self.by_int.get(i)) {
            return Err(duplicate(other, entity.to_string()));
        }
        self.by_int.insert(id, MapEntry { entity, qpid, origin: Origin::Imported(position) });
        self.by_entity.insert(entity, id);
        self.last = self.last.max(id);
        Ok(entity)
    }
    fn queue(&mut self, u: Uuid) -> Result<Uuid, Error> {
        if self.by_entity.contains_key(&u) || self.removed.contains(&u) || !self.pending.insert(u) {
            return Err(Error::Invalid("entity collision"));
        }
        self.sealed = true;
        Ok(u)
    }
    pub fn create(&mut self, service: &mut IdService<'_>) -> Result<Uuid, Error> {
        self.queue(service.new_v7().map_err(|_| Error::Invalid("creation observation"))?)
    }
    pub fn derive(&mut self, service: &IdService<'_>, inputs: &CValue) -> Result<Uuid, Error> {
        self.queue(service.derive_v5(inputs).map_err(|_| Error::Invalid("derivation"))?)
    }
    pub fn remove(&mut self, entity: Uuid) -> bool {
        (self.pending.remove(&entity) || self.by_entity.contains_key(&entity)) && self.removed.insert(entity)
    }
    /// Validate the whole range before assigning a single id.
    pub fn allocate(&mut self) -> Result<(), Error> {
        let n = u32::try_from(self.pending.len()).map_err(|_| Error::Exhausted)?;
        self.last.checked_add(n).ok_or(Error::Exhausted)?;
        self.sealed = true;
        for entity in std::mem::take(&mut self.pending) {
            self.last += 1;
            self.by_entity.insert(entity, self.last);
            self.by_int.insert(self.last, MapEntry { entity, qpid: Some(entity), origin: Origin::Created });
        }
        Ok(())
    }
}
