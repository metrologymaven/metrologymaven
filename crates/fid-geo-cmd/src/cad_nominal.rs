//! Atomic extraction of derived nominal elements (GEO.CAD.NOMINAL.CMD).
use crate::{
    adapter::*,
    cad_topo::{id_value, load_body, lookup, BodySource},
    derive_id, Derivation, GeoCmdError, GeoTx, SelectionRegistry,
};
use fid_dep::{EdgesSet, ElementState};
use fid_geo_cad::{
    map_vertex,
    nominal::{MAX_GRID, MIN_GRID},
    propose_merges, recognise_edge, Body, DirectResult, EntityIx, EntityKind, MergeParams, NominalElement, RecogParams,
    Recogniser, Recognition, TopologyId,
};
use fid_geo_sel::{apply_with_count, Domain, SelectionBody};
use fid_geo_types::GeometryElement;
use std::collections::{BTreeMap, BTreeSet};

pub const EXTRACT_NOMINAL: &str = "geo.extract_nominal";
#[derive(Debug, Clone, PartialEq)]
pub struct DerivedNominal {
    pub body: Uuid,
    pub element: NominalElement,
    pub derivation: Derivation,
}
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Nominals(BTreeMap<Uuid, DerivedNominal>);
impl Nominals {
    pub fn elements(&self) -> &BTreeMap<Uuid, DerivedNominal> {
        &self.0
    }
}

fn entities(body: &Body, m: &Fields) -> Result<BTreeMap<TopologyId, EntityIx>> {
    let mut inputs = BTreeMap::new();
    for (key, kind) in [("faces", EntityKind::Face), ("edges", EntityKind::Edge), ("vertices", EntityKind::Vertex)] {
        let Some(v) = m.get(key) else { continue };
        // The schema has a list, so `--faces all` arrives as `["all"]`; `Project::cli` sends the word.
        let word = if let V::Arr(list) = v { list.as_slice() } else { std::slice::from_ref(v) };
        if matches!(word, [V::Str(s)] if s == "all" || s == "<all>") {
            inputs.extend(body.ids().iter().filter(|(_, ix)| ix.kind() == kind).map(|(id, ix)| (id.clone(), *ix)));
            continue;
        }
        for item in array(v)? {
            let raw = string(item)?;
            let (id, ix) = lookup(body, raw)
                .filter(|(_, ix)| ix.kind() == kind)
                .ok_or_else(|| error("unknown_entity", crate::error::kept(raw)))?;
            inputs.insert(id, ix);
        }
    }
    Ok(inputs)
}

fn selection(
    body: &Body,
    reference: &GeometryElement,
    id: Uuid,
    selections: &SelectionRegistry,
    sid: Uuid,
    inputs: &mut BTreeMap<TopologyId, EntityIx>,
) -> Result<()> {
    let sel = &selections.get(&sid).ok_or_else(|| error("not_found", sid))?.selection;
    if sel.target().to_bytes() != *id.as_bytes() {
        return Err(error("unknown_entity", sid));
    }
    let SelectionBody::IndexSet(set) = sel.body() else {
        return Err(error("stale_selection", sid));
    };
    let n = match set.domain() {
        Domain::Faces => body.faces().len(),
        Domain::Edges => body.edges().len(),
        _ => return Err(error("unknown_entity", sid)),
    };
    apply_with_count(sel, reference, n as u64).map_err(|_| error("stale_selection", sid))?;
    for i in set.iter() {
        let key = if set.domain() == Domain::Faces {
            body.faces().get(i as usize).map(|f| f.id())
        } else {
            body.edges().get(i as usize).map(|e| e.id())
        }
        .ok_or_else(|| error("unknown_entity", i))?;
        inputs.insert(key.clone(), body.lookup(key).ok_or_else(|| error("unknown_entity", i))?);
    }
    Ok(())
}

fn parameters(m: &Fields) -> Result<(RecogParams, Option<MergeParams>)> {
    let mut recognition = RecogParams::default();
    let mut merge = MergeParams::default();
    if let Some(v) = m.get("grid") {
        recognition.grid = u32::try_from(uint(v)?).map_err(bad)?;
    }
    if let Some(v) = m.get("tolerance") {
        recognition.tol_m = length(v)?.metres;
    }
    if let Some(v) = m.get("merge_tolerance") {
        merge.len_tol_m = length(v)?.metres;
    }
    if let Some(v) = m.get("merge_angle") {
        merge.ang_tol_rad = crate::frame_cmds::parse_angle_str(string(v)?)?;
    }
    if !(MIN_GRID..=MAX_GRID).contains(&recognition.grid)
        || recognition.tol_m <= 0.0
        || merge.len_tol_m <= 0.0
        || merge.ang_tol_rad <= 0.0
    {
        return Err(bad("invalid recognition grid or nonpositive tolerance"));
    }
    Ok((recognition, m.get("merge").map(flag).transpose()?.unwrap_or(false).then_some(merge)))
}

fn recognise(
    body: &Body,
    inputs: BTreeMap<TopologyId, EntityIx>,
    params: RecogParams,
) -> Result<(Vec<NominalElement>, Vec<V>)> {
    let mut found = vec![];
    let mut unrecognised = vec![];
    let recogniser = Recogniser::new(body).map_err(bad)?;
    for (id, ix) in inputs {
        let r = match ix {
            EntityIx::Face(f) => recogniser.recognise_face(f, params).map_err(bad)?,
            EntityIx::Edge(e) => recognise_edge(body, e, params.tol_m).map_err(bad)?,
            EntityIx::Vertex(v) => Recognition::Direct(map_vertex(body, v).map_err(bad)?),
            _ => return Err(error("unknown_entity", id)),
        };
        let deviation = match r {
            Recognition::Direct(DirectResult::Element(el)) | Recognition::Recognised { element: el, .. } => {
                found.push(el);
                continue;
            }
            Recognition::NotRecognised { best_deviation_m, .. } => best_deviation_m,
            Recognition::Direct(_) => None,
        };
        unrecognised.push(obj([("entity", id_value(&id)), ("best_deviation_m", deviation.map_or(V::Null, V::Num))]));
    }
    if found.is_empty() {
        return Err(error("nothing_recognised", "no requested entity was recognised").with_items(unrecognised));
    }
    Ok((found, unrecognised))
}
fn sources(n: &NominalElement) -> V {
    V::Arr(n.sources().iter().map(id_value).collect())
}

impl Nominals {
    pub(crate) fn extract(
        &mut self,
        tx: &mut GeoTx<'_>,
        source: &dyn BodySource,
        selections: &SelectionRegistry,
        args: &V,
    ) -> Result<V> {
        let m = only(
            args,
            &[
                "body",
                "faces",
                "edges",
                "vertices",
                "selection",
                "tolerance",
                "grid",
                "merge",
                "merge_tolerance",
                "merge_angle",
                "dry_run",
            ],
        )?;
        let dry = m.get("dry_run").map(flag).transpose()?.unwrap_or(false);
        let (params, merge) = parameters(m)?;
        let id = uuid(get(m, "body")?)?;
        let (reference, body) = load_body(tx.tree, source, id)?;
        let element = GeometryElement::CadBody(*reference);
        let mut inputs = entities(&body, m)?;
        if let Some(sid) = m.get("selection") {
            selection(&body, &element, id, selections, uuid(sid)?, &mut inputs)?;
        }
        let (mut found, unrecognised) = recognise(&body, inputs, params)?;
        let mut merged = vec![];
        if let Some(tolerances) = merge {
            let report = propose_merges(&found, tolerances).map_err(bad)?;
            let taken: BTreeSet<_> = report.proposals().iter().flat_map(|p| p.members()).collect();
            found.retain(|el| !el.sources().iter().any(|id| taken.contains(id)));
            for proposal in report.proposals() {
                merged.push(sources(proposal.element()));
                found.push(proposal.element().clone());
            }
            found.sort_by(|a, b| a.sources().cmp(b.sources()));
        }
        let mut pending = BTreeMap::new();
        let digest = fid_geo_types::digest(&element).to_digest();
        let mut edges = vec![];
        let mut created = vec![];
        for el in found {
            let key = obj([
                ("sources", sources(&el)),
                ("grid", V::Num(params.grid.into())),
                ("tolerance_m", V::Num(params.tol_m)),
                ("merge_tolerance_m", merge.map_or(V::Null, |p| V::Num(p.len_tol_m))),
                ("merge_angle_rad", merge.map_or(V::Null, |p| V::Num(p.ang_tol_rad))),
            ]);
            let derivation = Derivation {
                command: fid_types::CommandId::parse("geo.extract_nominal@1").map_err(bad)?,
                params: fid_project::value_digest(&json(&key)?),
                output: el.kind().as_str().into(),
                inputs: vec![(id, digest)],
            };
            let output = derive_id(tx.namespace, &derivation)?;
            let nominal = DerivedNominal { body: id, element: el, derivation };
            if (tx.edges.contains(&output) && self.0.get(&output) != Some(&nominal))
                || (tx.tree.get(&output).is_some() && self.0.get(&output) != Some(&nominal))
                || pending.insert(output, nominal).is_some()
            {
                return Err(error("id_collision", output));
            }
            created.push(text(output));
            edges.push(EdgesSet::new(output, vec![id]).map_err(GeoCmdError::Edge)?);
        }
        // CORE.DEP validates the complete batch before applying any edge.
        let mut dependencies = tx.edges.clone();
        dependencies.apply(&edges).map_err(GeoCmdError::Edge)?;
        if !dry {
            let edits =
                pending.keys().filter(|k| !self.0.contains_key(*k)).map(|k| (*k, Some("cad_nominal"))).collect();
            tx.tree.document_edits(edits)?;
            *tx.edges = dependencies;
            for key in pending.keys() {
                tx.states.insert(*key, ElementState::Current);
            }
            self.0.extend(pending);
        }
        Ok(obj([("created", V::Arr(created)), ("merged", V::Arr(merged)), ("not_recognised", V::Arr(unrecognised))]))
    }
}

pub fn command_defs() -> std::result::Result<Vec<CommandDef>, DefError> {
    let ids = array_of(ty("string"));
    let deviation = obj([("oneOf", V::Arr(vec![length_schema(), ty("null")]))]);
    let unrecognised =
        schema(&["best_deviation_m", "entity"], obj([("best_deviation_m", deviation), ("entity", ty("string"))]));
    let picked = |what: &str| {
        let words = format!("IDs of {what} in the body, or the one word all for every one of them.");
        obj([("type", text("array")), ("items", ty("string")), ("description", text(words))])
    };
    let call = schema(
        &["body"],
        obj([
            ("body", entity()),
            ("faces", picked("faces")),
            ("edges", picked("edges")),
            ("vertices", picked("vertices")),
            ("selection", ty("string")),
            ("tolerance", ty("string")),
            ("grid", ty("integer")),
            ("merge", ty("boolean")),
            ("merge_tolerance", ty("string")),
            ("merge_angle", ty("string")),
            ("dry_run", ty("boolean")),
        ]),
    );
    let result = schema(
        &["created", "merged", "not_recognised"],
        obj([("created", ids.clone()), ("merged", array_of(ids)), ("not_recognised", array_of(unrecognised))]),
    );
    Ok(vec![build_cmd(
        EXTRACT_NOMINAL,
        "Extract nominal elements",
        "Recognise selected CAD entities, optionally merging split primitives. Preview IDs with dry_run.",
        "W2",
        "head_move",
        &["CadNominalsExtracted"],
        call,
        result,
    )?])
}
