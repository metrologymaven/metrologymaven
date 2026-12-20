//! Document-owned CAD groups and layers (GEO.CAD.GROUP). Shared membership
//! types allow GEO.SEL.QUERY.CAD to consume this state without translation.
use crate::{
    adapter::*,
    cad_topo::{id_value, lookup},
    GeoCmdError, GeoTx,
};
use fid_dep::{EdgeIndex, EdgesSet, ElementState, ElementStates};
use fid_geo_cad::{Body, EntityIx, TopologyId};
pub use fid_geo_sel::query::Member;
use fid_geo_sel::{
    query::{CadMembership, Unresolved},
    EntityId,
};
use fid_project::{IdIndex, IdService};
use std::collections::{BTreeMap, BTreeSet};

pub const COMMANDS: [&str; 10] = [
    "geo.create_group",
    "geo.rename_group",
    "geo.delete_group",
    "geo.assign_group",
    "geo.create_layer",
    "geo.rename_layer",
    "geo.delete_layer",
    "geo.assign_layer",
    "geo.show_layer",
    "geo.hide_layer",
];

/// Body/face validation provided by the document or an import transaction.
pub trait TopologyLookup {
    fn body_exists(&self, id: Uuid) -> bool;
    fn face(&self, body: Uuid, label: &str) -> Option<TopologyId>;
    /// A bare face label in CLI input is usable only if unambiguous.
    fn unique_face(&self, _label: &str) -> Option<(Uuid, TopologyId)> {
        None
    }
}
impl TopologyLookup for BTreeMap<Uuid, Body> {
    fn body_exists(&self, id: Uuid) -> bool {
        self.contains_key(&id)
    }
    fn face(&self, body: Uuid, label: &str) -> Option<TopologyId> {
        let (id, EntityIx::Face(_)) = lookup(self.get(&body)?, label)? else { return None };
        Some(id)
    }
    fn unique_face(&self, label: &str) -> Option<(Uuid, TopologyId)> {
        let mut hits = self.keys().filter_map(|id| self.face(*id, label).map(|f| (*id, f)));
        let first = hits.next()?;
        hits.next().is_none().then_some(first)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CadGroup {
    pub id: Uuid,
    pub name: String,
    pub members: BTreeSet<Member>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CadLayer {
    pub id: Uuid,
    pub name: String,
    pub members: BTreeSet<Member>,
    pub visible: bool,
}
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Collections {
    groups: BTreeMap<Uuid, CadGroup>,
    layers: BTreeMap<Uuid, CadLayer>,
}
impl CadMembership for Collections {
    fn group(&self, id: EntityId) -> std::result::Result<Vec<Member>, Unresolved> {
        self.groups.get(&Uuid::from_bytes(id.to_bytes())).map(|g| g.members.iter().cloned().collect()).ok_or(Unresolved)
    }
    fn layer(&self, id: EntityId) -> std::result::Result<Vec<Member>, Unresolved> {
        self.layers.get(&Uuid::from_bytes(id.to_bytes())).map(|g| g.members.iter().cloned().collect()).ok_or(Unresolved)
    }
}

fn member(topo: &dyn TopologyLookup, v: &V) -> Result<Member> {
    let missing = |name: &str| error("unknown_member", crate::error::kept(name));
    let (body, face) = if let V::Str(s) = v {
        match Uuid::parse(s) {
            Ok(id) if topo.body_exists(id) => (id, None),
            _ => {
                let (id, f) = topo.unique_face(s).ok_or_else(|| missing(s))?;
                (id, Some(f))
            }
        }
    } else {
        let o = only(v, &["body", "face"])?;
        let raw = string(get(o, "body")?)?;
        let id = Uuid::parse(raw).map_err(|_| missing(raw))?;
        if !topo.body_exists(id) {
            return Err(missing(raw));
        }
        let face = match o.get("face") {
            None | Some(V::Null) => None,
            Some(v) => {
                let label = string(v)?;
                Some(topo.face(id, label).ok_or_else(|| missing(label))?)
            }
        };
        (id, face)
    };
    Ok(Member { body: EntityId::from_bytes(*body.as_bytes()), face })
}
fn member_values(members: &BTreeSet<Member>) -> V {
    V::Arr(
        members
            .iter()
            .map(|m| {
                obj([
                    ("body", text(Uuid::from_bytes(m.body.to_bytes()))),
                    ("face", m.face.as_ref().map_or(V::Null, id_value)),
                ])
            })
            .collect(),
    )
}
struct Existing<'a>(&'a EdgeIndex);
impl IdIndex for Existing<'_> {
    fn contains_id(&self, id: &Uuid) -> bool {
        self.0.contains(id)
    }
}

impl Collections {
    pub fn groups(&self) -> &BTreeMap<Uuid, CadGroup> {
        &self.groups
    }
    pub fn layers(&self) -> &BTreeMap<Uuid, CadLayer> {
        &self.layers
    }

    fn resolve(&self, layer: bool, name: &str) -> Option<Uuid> {
        let id = Uuid::parse(name).ok();
        if layer {
            self.layers
                .values()
                .find(|g| g.name == name)
                .map(|g| g.id)
                .or_else(|| id.filter(|id| self.layers.contains_key(id)))
        } else {
            self.groups
                .values()
                .find(|g| g.name == name)
                .map(|g| g.id)
                .or_else(|| id.filter(|id| self.groups.contains_key(id)))
        }
    }
    fn value(&self) -> V {
        let groups = self
            .groups
            .values()
            .map(|g| obj([("id", text(g.id)), ("name", text(&g.name)), ("members", member_values(&g.members))]))
            .collect();
        let layers = self
            .layers
            .values()
            .map(|g| {
                obj([
                    ("id", text(g.id)),
                    ("name", text(&g.name)),
                    ("members", member_values(&g.members)),
                    ("visible", V::Bool(g.visible)),
                ])
            })
            .collect();
        obj([("groups", V::Arr(groups)), ("layers", V::Arr(layers))])
    }
    fn name(&self, m: &Fields, current: Option<Uuid>) -> Result<String> {
        let name = string(get(m, "name")?)?;
        if !(1..=128).contains(&name.chars().count()) {
            return Err(error("bad_name", "expected 1 to 128 Unicode scalar values"));
        }
        if self.groups.values().any(|g| g.name == name && Some(g.id) != current)
            || self.layers.values().any(|l| l.name == name && Some(l.id) != current)
        {
            return Err(error("name_taken", name));
        }
        Ok(name.into())
    }

    /// Work against a staged copy. No fallible member lookup, name check or
    /// dependency update can leave a partially transferred layer membership.
    pub(crate) fn change(
        &mut self,
        tx: &mut GeoTx<'_>,
        topo: &dyn TopologyLookup,
        cmd: &str,
        args: &V,
        recorded: Option<Uuid>,
    ) -> Result<V> {
        if !COMMANDS.contains(&cmd) {
            return Err(error("unknown_command", cmd));
        }
        let layer = cmd.ends_with("_layer");
        let key = if layer { "layer" } else { "group" };
        let creating = cmd.starts_with("geo.create_");
        let deleting = cmd.starts_with("geo.delete_");
        let mut staged = self.clone();
        let mut edges = tx.edges.clone();
        let id = if creating {
            let name = self.name(only(args, &["name"])?, None)?;
            let id = match recorded {
                Some(id) => id,
                None => IdService::new(tx.namespace, tx.source, &Existing(&edges)).new_v7().map_err(GeoCmdError::Id)?,
            };
            if edges.contains(&id) || tx.tree.get(&id).is_some() {
                return Err(error("id_collision", id));
            }
            if layer {
                staged.layers.insert(id, CadLayer { id, name, members: BTreeSet::new(), visible: true });
            } else {
                staged.groups.insert(id, CadGroup { id, name, members: BTreeSet::new() });
            }
            edges.apply(&[EdgesSet::new(id, vec![]).map_err(GeoCmdError::Edge)?]).map_err(GeoCmdError::Edge)?;
            id
        } else {
            let target = string(get(object(args)?, key)?)?;
            let not_found = || error("not_found", crate::error::kept(target));
            let id = self.resolve(layer, target).ok_or_else(not_found)?;
            if deleting {
                only(args, &[key])?;
                if let Some(deps) = edges.dependents_of(&id).filter(|d| !d.is_empty()) {
                    let items = deps.iter().take(20).map(text).collect();
                    return Err(error("in_use", id).with_items(items));
                }
                edges.remove_leaf(&id).map_err(GeoCmdError::Edge)?;
                staged.layers.remove(&id);
                staged.groups.remove(&id);
            } else if cmd.starts_with("geo.rename_") {
                let name = self.name(only(args, &[key, "name"])?, Some(id))?;
                if layer {
                    staged.layers.get_mut(&id).ok_or_else(not_found)?.name = name;
                } else {
                    staged.groups.get_mut(&id).ok_or_else(not_found)?.name = name;
                }
            } else if cmd.starts_with("geo.assign_") {
                let m = only(args, &[key, "add", "remove"])?;
                let members = |k: &str| -> Result<BTreeSet<Member>> {
                    m.get(k).map(array).transpose()?.unwrap_or_default().iter().map(|v| member(topo, v)).collect()
                };
                let add = members("add")?;
                let remove = members("remove")?;
                if !add.is_disjoint(&remove) {
                    return Err(bad("a member cannot be both added and removed"));
                }
                let dest = if layer {
                    for l in staged.layers.values_mut() {
                        l.members.retain(|x| !add.contains(x));
                    }
                    &mut staged.layers.get_mut(&id).ok_or_else(not_found)?.members
                } else {
                    &mut staged.groups.get_mut(&id).ok_or_else(not_found)?.members
                };
                dest.retain(|x| !remove.contains(x));
                dest.extend(add);
            } else {
                only(args, &[key])?;
                staged.layers.get_mut(&id).ok_or_else(not_found)?.visible = cmd == "geo.show_layer";
            }
            id
        };
        let digest = fid_project::value_digest(&json(&staged.value())?);
        if creating || deleting {
            let kind = if layer { "cad_layer" } else { "cad_group" };
            tx.tree.document_edits(BTreeMap::from([(id, creating.then_some(kind))]))?;
        }
        if deleting {
            let mut states = ElementStates::new();
            for (&key, &state) in tx.states.iter().filter(|(key, _)| **key != id) {
                states.insert(key, state);
            }
            *tx.states = states;
        } else {
            tx.states.insert(id, ElementState::Current);
        }
        *tx.edges = edges;
        *self = staged;
        Ok(obj([("id", text(id)), ("digest", text(digest))]))
    }
}

pub fn command_defs() -> std::result::Result<Vec<CommandDef>, DefError> {
    let mut defs = vec![];
    let name = obj([
        ("type", text("string")),
        ("x-untrusted", V::Bool(true)),
        ("minLength", V::Num(1.0)),
        ("maxLength", V::Num(128.0)),
    ]);
    let members = array_of(schema(&["body"], obj([("body", ty("string")), ("face", ty("string"))])));
    for cmd in COMMANDS {
        let key = if cmd.ends_with("_layer") { "layer" } else { "group" };
        let call = if cmd.starts_with("geo.create_") {
            schema(&["name"], obj([("name", name.clone())]))
        } else if cmd.starts_with("geo.rename_") {
            schema(&[key, "name"], obj([(key, ty("string")), ("name", name.clone())]))
        } else if cmd.starts_with("geo.assign_") {
            schema(&[key], obj([(key, ty("string")), ("add", members.clone()), ("remove", members.clone())]))
        } else {
            schema(&[key], obj([(key, ty("string"))]))
        };
        let title = cmd.trim_start_matches("geo.").replace('_', " ");
        let desc = format!("Modify CAD document organisation ({title}) and return the ID and resulting state digest.");
        defs.push(build_cmd(
            cmd,
            &title,
            &desc,
            "W2",
            "head_move",
            &["CadCollectionsChanged"],
            call,
            schema(&["id", "digest"], obj([("id", ty("string")), ("digest", ty("string"))])),
        )?);
    }
    Ok(defs)
}
