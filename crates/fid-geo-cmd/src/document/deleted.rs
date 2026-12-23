//! `ElementsDeleted` in the document (spec node `CORE.DEP.DELETE.STATE`): selections and elements
//! lose their edges, their state and their place in a frame. The element tree takes the elements out
//! itself, and the scan project what scan commands made.

use super::{broken, exact, get, uuids, Fields};
use crate::geometry::bus::GeometryState;
use fid_bus::error::BusError;
use fid_canon::CValue;
use fid_project::Uuid;
use std::collections::BTreeSet;

/// What one event deletes, each ID once and in one of the lists.
pub struct Gone {
    /// Elements and groups of the element tree.
    pub elements: BTreeSet<Uuid>,
    /// Results of scan commands.
    pub scans: BTreeSet<Uuid>,
    pub selections: BTreeSet<Uuid>,
}

impl Gone {
    pub fn of(body: &CValue) -> Result<Self, BusError> {
        Self::read(super::fields(body)?)
    }

    fn read(o: &Fields) -> Result<Self, BusError> {
        exact(o, &["elements", "reason", "scans", "selections"])?;
        let mut seen = BTreeSet::new();
        let mut list = |key: &str| -> Result<BTreeSet<Uuid>, BusError> {
            let mut own = BTreeSet::new();
            for id in uuids(get(o, key)?)? {
                if !seen.insert(id) {
                    return Err(broken(format!("{id} is deleted twice by one event")));
                }
                own.insert(id);
            }
            Ok(own)
        };
        let gone = Self { elements: list("elements")?, scans: list("scans")?, selections: list("selections")? };
        if seen.is_empty() {
            return Err(broken("a deletion of nothing"));
        }
        Ok(gone)
    }

    /// All of them.
    pub fn all(&self) -> BTreeSet<Uuid> {
        self.elements.iter().chain(&self.scans).chain(&self.selections).copied().collect()
    }
}

pub(super) fn fold(state: &mut GeometryState, o: &Fields) -> Result<(), BusError> {
    let gone = Gone::read(o)?;
    for id in &gone.selections {
        if state.selections.remove(id).is_none() {
            return Err(broken(format!("the selection {id} that is deleted does not exist")));
        }
        state.queries.remove(id);
        state.sources.remove(id);
        state.remove_entity(id);
    }
    let all = gone.all();
    let used = state.edges.remove_all(&all).map_err(broken)?;
    if let Some(id) = used.first() {
        return Err(broken(format!("{id} is deleted, but something is made from it")));
    }
    for id in &all {
        state.states.remove(id);
        state.placed.remove(id);
    }
    Ok(())
}
