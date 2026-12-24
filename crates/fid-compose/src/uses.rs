//! What in the current state of a project needs an element (spec node `CORE.DEP.DELETE.USES`,
//! decision D-114).
//!
//! Two kinds of things need one. What was **made from** it, by the edges that [`crate::depend`]
//! knows: elements, selections, results of scan commands. Those can be deleted together with it.
//! And what **names** it without being made from it: alignments and their groups, CAD groups and
//! layers, saved views, programs, bindings of a characteristic that has no other result. Those have
//! commands of their own, or none.
//!
//! [`NAMES`] says of every event that changes a project where this module looks, or why it need not.

use crate::inspection::align::Poses;
use crate::sources::ProjectParts;
use crate::{compose::invariant, scan, TreeSnapshot};
use fid_bus::error::BusError;
use fid_bus::handler::{EntityId, HandlerCtx, HandlerError, StateView};
use fid_dep::edge::{EdgeIndex, EdgesSet};
use fid_geo_cmd::geometry::bus::{GeometryHost, GeometryState};
use fid_program::interp::links::Elements;
use fid_program::Program;
use fid_program_rec::bus::{state_at, ProgramHost};
use fid_program_rec::life::LifeState;
use fid_project::{Tree, Uuid};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// One thing that needs an element.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Use {
    /// What it is, in the word a user knows.
    pub kind: String,
    pub id: String,
    pub name: Option<String>,
    /// The element it needs.
    pub needs: Uuid,
    /// The stages in which it is current, when the active one is not among them.
    pub stages: Vec<String>,
    /// It is outdated, failed or was never computed.
    pub stale: bool,
    /// Why it cannot be named together with the element, and what to do.
    pub first: Option<&'static str>,
}

/// The answer for a set of IDs, sorted.
#[derive(Debug, Default)]
pub(crate) struct Uses {
    pub blocking: Vec<Use>,
    pub outdated: Vec<Use>,
    /// The smallest larger set that can go as a whole; none when something in the way cannot.
    pub larger: Option<BTreeSet<Uuid>>,
}

const ALIGNMENT: &str = "delete the alignment first with align.delete_alignment@1";
const ALIGNED_GROUP: &str = "take it out of the group first with align.edit_group@1; a group keeps at least one member, so add another before the last";
const CAD_GROUP: &str = "delete the CAD group first with geo.delete_group@1";
const CAD_LAYER: &str = "delete the CAD layer first with geo.delete_layer@1";
const VIEW: &str = "delete the view first with view.delete_view@1";
const DRAFT: &str = "the draft shares it with every run; change the draft first";
const VERSION: &str = "a run of this version needs it; deprecate or unregister the version first";
const BINDING: &str = "nothing else in this plan has it, and it has a rule, a model or a declared uncertainty, \
                       which no command takes back: import another result or a QIF plan that has it, or undo";
const OTHER: &str = "it has no command that deletes it";

/// Where uses are looked for.
pub(crate) struct Reader {
    tree: Option<TreeSnapshot>,
    geometry: Arc<dyn GeometryHost>,
    poses: Poses,
    programs: Arc<dyn ProgramHost>,
    views: Arc<fid_view::named::Store>,
    namespace: Uuid,
}

struct Seen<'a> {
    tree: &'a Tree,
    geometry: &'a GeometryState,
    made: BTreeMap<EntityId, fid_canon::CValue>,
    view: &'a dyn StateView,
}

impl Seen<'_> {
    /// Whether `project.delete_element@1` can take `id` out.
    fn deletable(&self, id: &Uuid) -> bool {
        self.tree.element(id).is_some()
            || self.tree.group(id).is_some()
            || self.geometry.selections.get(id).is_some()
            || EntityId::new(&id.to_string()).is_ok_and(|id| self.made.contains_key(&id))
    }

    /// Whether the project has it. A result can outlive one that it was made from, when that went with
    /// its alignment.
    fn exists(&self, id: &Uuid) -> Result<bool, BusError> {
        Ok(self.deletable(id) || self.view.entity(&EntityId::new(&id.to_string())?).is_some())
    }

    /// `id`, which was made from `needs` or is in the group `needs`.
    fn made_from(&self, id: Uuid, needs: Uuid) -> Result<Use, BusError> {
        let new = |kind: &str, name: Option<String>| Use {
            kind: kind.to_string(),
            id: id.to_string(),
            name,
            needs,
            stages: Vec::new(),
            stale: false,
            first: None,
        };
        if let Some(e) = self.tree.element(&id) {
            let live = self.tree.live_stages();
            let current: Vec<Uuid> = live
                .into_iter()
                .filter(|s| e.slots().get(s).is_some_and(|slot| slot.state.as_str() == "current"))
                .collect();
            let elsewhere = !current.is_empty() && !current.contains(&self.tree.active_stage());
            let label = |s: &Uuid| match self.tree.stage(s) {
                Some(record) => record.label().as_untrusted_str().to_string(),
                None => s.to_string(),
            };
            return Ok(Use {
                stale: current.is_empty(),
                stages: if elsewhere { current.iter().map(label).collect() } else { Vec::new() },
                ..new("element", Some(e.name().as_untrusted_str().to_string()))
            });
        }
        if let Some(group) = self.tree.group(&id) {
            return Ok(new("group", Some(group.name().as_untrusted_str().to_string())));
        }
        if self.geometry.selections.get(&id).is_some() {
            return Ok(new("selection", None));
        }
        let key = EntityId::new(&id.to_string())?;
        if self.made.contains_key(&key) {
            return Ok(new("scan result", None));
        }
        let kind = self.view.entity(&key).map_or("thing", |e| e.kind).replace('_', " ");
        Ok(Use { first: Some(OTHER), ..new(&kind, None) })
    }
}

impl Reader {
    pub(crate) fn of(parts: &ProjectParts) -> Self {
        Self {
            tree: parts.tree.clone(),
            geometry: Arc::clone(&parts.geometry),
            poses: Poses::of(parts),
            programs: crate::programs::host(parts),
            views: Arc::clone(&parts.free.viewport),
            namespace: parts.namespace,
        }
    }

    pub(crate) fn uses(
        &self,
        view: &dyn StateView,
        ctx: &HandlerCtx,
        ids: &BTreeSet<Uuid>,
    ) -> Result<Uses, HandlerError> {
        let tree = self.tree.as_ref().ok_or_else(|| invariant("no element tree"))?(view)?;
        let geometry = self.geometry.snapshot(view)?;
        let seen = Seen { tree: tree.tree(), geometry: &geometry, made: scan::made(view.project_events()), view };
        let mut edges = crate::depend::edges(&geometry, view)?;
        // Beside what is made from something: the results of a record, and the content of a group.
        let mut within = crate::interop::records::members_of(tree.tree(), view, ids)?;
        let mut groups: Vec<Uuid> = ids.iter().filter(|id| tree.tree().group(id).is_some()).copied().collect();
        while let Some(group) = groups.pop() {
            for child in tree.tree().children_of(&group) {
                within.push((*child, group));
                groups.extend(tree.tree().group(child).map(|g| g.id()));
            }
        }
        let known = |e: fid_dep::EdgeError| invariant(&format!("dependencies: {e}"));
        for (id, needs) in within {
            let mut inputs = edges.inputs_of(&id).cloned().unwrap_or_default();
            inputs.insert(needs);
            if !edges.contains(&needs) {
                edges.apply(&[EdgesSet::new(needs, Vec::new()).map_err(known)?]).map_err(known)?;
            }
            edges.apply(&[EdgesSet::from_set(id, &inputs).map_err(known)?]).map_err(known)?;
        }

        let mut out = Uses::default();
        for (id, needs) in dependents(&edges, ids) {
            if !ids.contains(&id) && seen.exists(&id)? {
                let one = seen.made_from(id, needs)?;
                if one.stale { &mut out.outdated } else { &mut out.blocking }.push(one);
            }
        }
        // Everything that was made from them, and from that.
        let mut all = ids.clone();
        let mut next: Vec<Uuid> = ids.iter().copied().collect();
        let mut whole = true;
        while let Some(id) = next.pop() {
            for (made, needs) in dependents(&edges, &BTreeSet::from([id])) {
                if all.contains(&made) || !seen.exists(&made)? {
                    continue;
                }
                if !seen.deletable(&made) {
                    whole = false;
                    if !ids.contains(&needs) {
                        out.blocking.push(seen.made_from(made, needs)?);
                    }
                    continue;
                }
                all.insert(made);
                next.push(made);
            }
        }
        let named = self.named(&seen, view, ctx, &all)?;
        whole &= named.is_empty();
        out.blocking.extend(named);
        out.blocking.sort();
        out.blocking.dedup();
        out.outdated.sort();
        out.larger = whole.then_some(all);
        Ok(out)
    }

    /// What names one of `ids` without being made from it.
    fn named(
        &self,
        seen: &Seen<'_>,
        view: &dyn StateView,
        ctx: &HandlerCtx,
        ids: &BTreeSet<Uuid>,
    ) -> Result<Vec<Use>, HandlerError> {
        let mut out = Vec::new();
        let mut add = |kind: &str, id: String, name: Option<&str>, needs: Uuid, first: &'static str| {
            let name = name.filter(|n| !n.is_empty()).map(str::to_string);
            out.push(Use { kind: kind.into(), id, name, needs, stages: vec![], stale: false, first: Some(first) });
        };
        for held in self.poses.holders(view, ctx)?.iter().filter(|h| ids.contains(&h.element)) {
            let (kind, first) = match held.group {
                Some(_) => ("alignment group", ALIGNED_GROUP),
                None => ("alignment", ALIGNMENT),
            };
            add(kind, held.id.to_string(), held.group.as_deref(), held.element, first);
        }
        let cad = &seen.geometry.document.collections;
        let groups = cad.groups().values().map(|g| ("CAD group", g.id, &g.name, &g.members, CAD_GROUP));
        let layers = cad.layers().values().map(|l| ("CAD layer", l.id, &l.name, &l.members, CAD_LAYER));
        for (kind, id, name, members, first) in groups.chain(layers) {
            let bodies: BTreeSet<Uuid> = members.iter().map(|m| Uuid::from_bytes(m.body.to_bytes())).collect();
            for needs in bodies.intersection(ids) {
                add(kind, id.to_string(), Some(name), *needs, first);
            }
        }
        for saved in crate::views::snapshot(view, &self.views)?.views().values() {
            for needs in ids_in(&saved.payload).intersection(ids) {
                add("saved view", saved.id.to_string(), Some(&saved.name), *needs, VIEW);
            }
        }
        let state = state_at(self.programs.as_ref(), view)?;
        let mut shares = |id: &str, program: &Program, first: &'static str| {
            let Ok(elements) = Elements::read(&program.meta) else { return };
            for needs in ids {
                let name = seen.tree.element(needs).map(|e| e.name().as_untrusted_str());
                if elements.shared.contains(&needs.to_string()) || name.is_some_and(|n| elements.shared.contains(n)) {
                    add("program", id.to_string(), None, *needs, first);
                }
            }
        };
        for (id, draft) in state.drafts() {
            shares(&id.to_string(), draft, DRAFT);
        }
        for artifact in state.life().artifacts() {
            for version in state.life().versions(artifact) {
                if !matches!(version.state, LifeState::Registered | LifeState::Released) {
                    continue;
                }
                let bytes = state.life().frozen_bytes(artifact, version.version);
                if let Some(program) = bytes.and_then(|b| Program::parse(b).ok()) {
                    shares(&format!("{artifact}@{}", version.version), &program, VERSION);
                }
            }
        }
        for (plan, characteristic, needs) in crate::decisions::bound_by_one(seen.tree, view, ctx, self.namespace, ids)?
        {
            add("characteristic", plan.to_string(), Some(&characteristic), needs, BINDING);
        }
        Ok(out)
    }
}

/// Every ID that a canonical document has.
fn ids_in(document: &[u8]) -> BTreeSet<Uuid> {
    let words = document.split(|b| !(b.is_ascii_hexdigit() || *b == b'-')).filter(|word| word.len() == 36);
    words.filter_map(|word| std::str::from_utf8(word).ok().and_then(|word| Uuid::parse(word).ok())).collect()
}

/// What was made from one of `ids` directly, with the first of them it was made from.
fn dependents(edges: &EdgeIndex, ids: &BTreeSet<Uuid>) -> BTreeMap<Uuid, Uuid> {
    let mut out = BTreeMap::new();
    for id in ids {
        for made in edges.dependents_of(id).into_iter().flatten() {
            out.entry(*made).or_insert(*id);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    /// Every event that changes a project, with where a use in it is found, or why there is none.
    const NAMES: &[(&str, &str)] = &[
        ("ContainerCreated", "a part, a revision, a plan or a run has no element"),
        ("ActiveStageSet", "a stage"),
        ("BatchResumed", "a record of what ran"),
        ("BatchRunRecorded", "a record of what ran"),
        ("BatchStarted", "a record of what ran"),
        ("CadCollectionsChanged", "named: the bodies of CAD groups and layers"),
        ("CadNominalsExtracted", "edges"),
        ("ElementsDeleted", "takes out"),
        ("ElementsMoved", "the place in the tree goes with the element"),
        ("FeatureFitted", "edges"),
        ("GroupCreated", "a group is deleted only when empty"),
        ("LabelAdded", "the picture passes over what is gone"),
        ("LabelEdited", "the picture passes over what is gone"),
        ("LabelRemoved", "takes out"),
        ("LabelsLaidOut", "the picture passes over what is gone"),
        ("MetadataSet", "goes with the element"),
        ("NamedViewDeleted", "takes out"),
        ("NamedViewRenamed", "named: saved views"),
        ("NamedViewRestored", "named: saved views"),
        ("NamedViewSaved", "named: saved views"),
        ("OperatorAnswered", "a record of what ran"),
        ("PointSetCreated", "made from nothing"),
        ("ProjectOperation", "edges of the scans, colour maps, alignments and their groups"),
        ("Renamed", "the name goes with the element"),
        ("RunFinished", "a record of what ran"),
        ("RunInputsRecorded", "a record of what ran"),
        ("RunStageOpened", "a stage"),
        ("RunStarted", "a record of what ran"),
        ("SelectionCreated", "edges"),
        ("StageAdded", "a stage"),
        ("StageRemoved", "a stage"),
        ("StagesReordered", "a stage"),
        ("ViewportLayoutSet", "the picture passes over what is gone"),
        ("ViewportStateSet", "the picture passes over what is gone"),
        ("VisibilitySet", "goes with the element"),
    ];

    /// The same for events that are called like their command, by its beginning.
    const COMMANDS: &[(&str, &str)] = &[
        ("construct.", "edges"),
        ("decide.", "named: bindings; the rest is about characteristics"),
        ("export.", "a written file stands for itself"),
        ("fit.select_points", "edges"),
        ("geo.apply_transform", "edges"),
        ("geo.create_frame", "a frame is made from no element"),
        ("geo.delete_frame", "takes out"),
        ("geo.set_transform", "a frame is made from no element"),
        ("import.", "made from a file"),
        ("migrate.", "made from a file"),
        ("program.", "named: drafts and versions"),
        ("rdl.", "a reference data set, frozen with its content"),
        ("report.", "a block shows what the project has when it is filled in; an exported report is stored whole"),
        ("settings.", "a setting names no element"),
        ("sign.", "a written package stands for itself, and a profile names no element"),
        ("script.", "a script has no element of its own"),
        ("unc.", "named: bindings and declarations; a model has inputs of its own"),
    ];

    /// REQ-CORE.DEP.DELETE.USES-006: a new kind of event has to say what it means for a deletion.
    #[test]
    fn every_event_is_known_to_the_answer() {
        let all = crate::compose::every_event();
        assert!(all.len() > 80, "{}", all.len());
        for kind in all {
            let named = NAMES.iter().any(|(k, _)| *k == kind);
            let command = COMMANDS.iter().any(|(k, _)| kind.starts_with(k));
            assert!(named || command, "{kind}: say in NAMES or COMMANDS where a use in it is found");
        }
    }
}
