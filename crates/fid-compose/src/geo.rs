//! The reads of `geo.*` over the project state: what an element is (`GEO.TYPES.REG`), which of its points
//! are near (`GEO.INDEX.CMD`), what a selection holds (`GEO.SEL.CMD`), what lies between two frames and what
//! a length is in another unit (`GEO.FRAME.CMD`). Each is an adapter over the function of `fid-geo-cmd`.
//!
//! Those functions look in a tree of geometry. The host supplies one, with the geometry of the CAD document.
//! An element of the project is not in it, so it is put in for the call ([`Elements::entry`]). The frames are
//! those of the host and else those that the alignments of the project make.
//!
//! The index of a point set is built for each call: a process of `fid` ends with it.

use std::collections::BTreeMap;
use std::sync::Arc;

use fid_bus::error::{BusError, Detail, InternalReason, NotFoundReason, ValidationReason};
use fid_bus::handler::{Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_geo_cmd::geometry::bus::{GeometryHost, GeometryState};
use fid_geo_cmd::{ElementTree, GeoCmdError, Surface, TreeEntry};
use fid_geo_frame::FrameTree;
use fid_geo_index::{IndexCache, MemoryBudget};
use fid_project::Uuid;

use crate::compose::invariant;
use crate::inspection::{align::Poses, elements::Elements};
use crate::sources::ProjectParts;

fn refusal(e: GeoCmdError) -> BusError {
    let detail = Detail::new(&e.to_string());
    match e.bus_error() {
        ("not_found", _) => BusError::NotFound(NotFoundReason::UnknownEntity, detail),
        ("validation", "bad_reference") => BusError::Validation(ValidationReason::BadReference, detail),
        ("validation", "literal_syntax") => BusError::Validation(ValidationReason::LiteralSyntax, detail),
        ("validation", "input_limit") => BusError::Validation(ValidationReason::InputLimit, detail),
        ("validation", _) => BusError::Validation(ValidationReason::Schema, detail),
        _ => BusError::Internal(InternalReason::HandlerFailed, detail),
    }
}

fn text<'a>(params: &'a CValue, key: &str) -> Option<&'a str> {
    match params {
        CValue::Obj(o) => match o.get(key) {
            Some(CValue::Str(s)) => Some(s),
            _ => None,
        },
        _ => None,
    }
}

fn needed<'a>(params: &'a CValue, key: &'static str) -> Result<&'a str, BusError> {
    text(params, key)
        .ok_or_else(|| BusError::Validation(ValidationReason::Schema, Detail::new(&format!("{key} is a text"))))
}

/// A project as the reads see it.
struct Scene<'a> {
    view: &'a dyn StateView,
    ctx: &'a HandlerCtx,
    geometry: Arc<GeometryState>,
    elements: &'a Elements,
    poses: &'a Poses,
}

impl Scene<'_> {
    /// The tree that holds the element `id`, and nothing else.
    fn tree(&self, id: &str) -> Result<BTreeMap<Uuid, TreeEntry>, HandlerError> {
        let Ok(id) = Uuid::parse(id) else { return Ok(BTreeMap::new()) };
        Ok(self.elements.entry(self.view, self.ctx, &id)?.map(|entry| (id, entry)).into_iter().collect())
    }
}

type Ask = fn(&Scene<'_>, &CValue) -> Result<CValue, HandlerError>;

fn describe(scene: &Scene<'_>, params: &CValue) -> Result<CValue, HandlerError> {
    let tree = scene.tree(needed(params, "element")?)?;
    let params = fid_geo_cmd::DescribeParams::from_value(params).map_err(refusal)?;
    Ok(fid_geo_cmd::describe_element(&tree, &params).map_err(refusal)?)
}

/// One of the three queries, named by its MCP tool: that is the form of the function that takes the
/// parameters as they came.
fn query(scene: &Scene<'_>, tool: &str, params: &CValue) -> Result<CValue, HandlerError> {
    let tree = scene.tree(needed(params, "element")?)?;
    let bytes = to_canonical_bytes(params).map_err(|e| invariant(&e.to_string()))?;
    // No command of this build makes a selection that could be asked with.
    let (selections, mut cache, mut log) = ((), IndexCache::new(MemoryBudget::UNLIMITED), Vec::new());
    let answer = fid_geo_cmd::invoke_index_mcp(&tree, &selections, &mut cache, &mut log, tool, &bytes);
    Ok(parse(&answer.map_err(refusal)?).map_err(|e| invariant(&e.to_string()))?)
}

fn selection(scene: &Scene<'_>, params: &CValue) -> Result<CValue, HandlerError> {
    let id = needed(params, "selection")?;
    let id = Uuid::parse(id).map_err(|_| refusal(GeoCmdError::BadParams("selection is not a UUID")))?;
    let state = scene.geometry.as_ref();
    let tree: &dyn ElementTree = &state.tree;
    let found = fid_geo_cmd::describe_selection(&state.selections, tree, &mut Vec::new(), Surface::Cli, id);
    Ok(found.map(|r| r.to_value()).map_err(refusal)?)
}

fn transform(scene: &Scene<'_>, params: &CValue) -> Result<CValue, HandlerError> {
    let (from, to) = (needed(params, "from")?, needed(params, "to")?);
    let between = |frames: &FrameTree| fid_geo_cmd::resolve_transform(frames, &mut Vec::new(), Surface::Cli, from, to);
    let found = match between(&scene.geometry.frames) {
        Err(GeoCmdError::UnknownFrame(_)) => between(&scene.poses.frames(scene.view, scene.ctx, [from, to])?),
        found => found,
    };
    Ok(found.map(|r| r.to_value()).map_err(refusal)?)
}

const READS: [(&str, Ask); 6] = [
    (fid_geo_cmd::DESCRIBE_ELEMENT, describe),
    (fid_geo_cmd::QUERY_BOX, |scene, params| query(scene, fid_geo_cmd::MCP_QUERY_BOX, params)),
    (fid_geo_cmd::QUERY_KNN, |scene, params| query(scene, fid_geo_cmd::MCP_QUERY_KNN, params)),
    (fid_geo_cmd::QUERY_RADIUS, |scene, params| query(scene, fid_geo_cmd::MCP_QUERY_RADIUS, params)),
    (fid_geo_cmd::DESCRIBE_SELECTION, selection),
    (fid_geo_cmd::RESOLVE_TRANSFORM, transform),
];

struct GeoRead {
    ask: Ask,
    geometry: Arc<dyn GeometryHost>,
    elements: Elements,
    poses: Poses,
}

impl Handler for GeoRead {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        let geometry = self.geometry.snapshot(view)?;
        let scene = Scene { view, ctx, geometry, elements: &self.elements, poses: &self.poses };
        let answer = (self.ask)(&scene, params.value())?;
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        Ok((Vec::new(), Some(answer)))
    }
}

pub(crate) fn project(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    let defs = fid_geo_cmd::command_defs().map_err(|e| invariant(&e.to_string()))?;
    for (id, ask) in READS {
        let (elements, poses) = (Elements::of(parts), Poses::of(parts));
        let read = GeoRead { ask, geometry: Arc::clone(&parts.geometry), elements, poses };
        set.register(crate::reads::definition(&defs, id)?, Box::new(read))?;
    }
    units(set)
}

/// `geo.convert_units@1`, which needs no project.
pub(crate) fn units(set: &mut HandlerSet) -> Result<(), BusError> {
    let convert: crate::reads::ReadFn = Box::new(|params, _| {
        let digits = match params {
            CValue::Obj(o) => match o.get("digits") {
                None | Some(CValue::Null) => None,
                Some(CValue::Num(n)) if (0.0..=15.0).contains(n) && n.fract() == 0.0 => Some(*n as u8),
                Some(_) => return Err(refusal(GeoCmdError::BadParams("digits is a whole number up to 15"))),
            },
            _ => None,
        };
        let (value, unit) = (needed(params, "text")?, needed(params, "unit")?);
        let to = text(params, "to_unit");
        let found = fid_geo_cmd::convert_units(&mut Vec::new(), Surface::Cli, value, unit, to, digits);
        found.map(|r| r.to_value()).map_err(refusal)
    });
    let defs = fid_geo_cmd::command_defs().map_err(|e| invariant(&e.to_string()))?;
    crate::reads::register(set, defs, vec![(fid_geo_cmd::CONVERT_UNITS, convert)])
}
