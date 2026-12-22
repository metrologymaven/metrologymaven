//! `fit.select_points@1` (W2, D0): a new point set with some of the points of another one. Spec node
//! `KRN.OUT.SEL`; the rules are those of [`fid_filter::select`].
//!
//! The result is a point set like any other, so every fit takes it. Its value is that of
//! `GEO.TYPES.GIVEN` with the member `selection` beside it, so that nobody can take it for all that was
//! measured:
//!
//! | member | what |
//! |---|---|
//! | `algorithm` | `filter.select.<method>@1.0.0` |
//! | `input` | the element and the digest of the point set that was selected from |
//! | `params`, `params_digest` | `indices`, `ranges` or `sources` with `tags`, as the call has them, the others null |
//! | `point_count` | the points of the input |
//! | `selected` | their indices in the input, ascending, one for each point of this set |
//! | `excluded`, `excluded_count`, `excluded_digest` | all the others |
//! | `output_digest` | the digest of the selected index set |
//! | `record_digest` | the digest of the record (`fid_filter::disclose::ExclusionRecord::encode`) |
//!
//! A stored value is checked by selecting again. That the points are those of the input is not checked
//! then: the input is another value.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use fid_bus::error::{BusError, Detail};
use fid_bus::handler::{Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_canon::CValue;
use fid_filter::disclose::{DiscloseError, ExclusionRecord};
use fid_filter::policy::{select_algorithm_id, ExclusionMask};
use fid_filter::select::{select_points, Selection, METHODS, VERSION};
use fid_fit::contract::PointsView;
use fid_geo_cmd::given::{point_set_value, points_of, MAX_GIVEN_POINTS, POINT_SET_TYPE, SELECTION};
use fid_geo_cmd::valued::{self, Place};
use fid_project::{value_digest, ElementTypeRegistry, ObservationSource, StageListing, TreeError, TreeEvent, Uuid};
use fid_project_cmd::tree::to_bus_error;
use fid_project_cmd::{BusView, SharedSource};
use fid_registry::{CommandDef, DefError};
use fid_types::Digest;

use crate::defs::{described, digest as digest_schema, id, name_schema, object, strs};
use crate::shape::{digest, exactly, text as text_of, wrong, Members};
use crate::{internal, obj, schema, text};

/// The command, and the type of its event.
pub const SELECT: &str = "fit.select_points@1";
const COMMAND: &str = "fit.select_points";
const LIFECYCLE_SINCE: &str = "2026-12-22";
/// The parameters of a selection.
const PARAMS: [&str; 4] = ["indices", "ranges", "sources", "tags"];
/// The most ranges or tags of one call.
const MAX_LIST: usize = MAX_GIVEN_POINTS;

fn index(i: u32) -> CValue {
    CValue::Num(f64::from(i))
}

fn given<'o>(o: &'o BTreeMap<String, CValue>, key: &str) -> Option<&'o CValue> {
    o.get(key).filter(|v| !matches!(v, CValue::Null))
}

fn whole(v: &CValue) -> Option<u32> {
    match v {
        CValue::Num(x) if *x >= 0.0 && *x <= f64::from(u32::MAX) && x.fract() == 0.0 => Some(*x as u32),
        _ => None,
    }
}

fn list<T>(v: &CValue, what: &str, f: impl Fn(&CValue) -> Option<T>) -> Result<Vec<T>, String> {
    let bad = || format!("{what}, at most {MAX_LIST}");
    let CValue::Arr(a) = v else { return Err(bad()) };
    if a.len() > MAX_LIST {
        return Err(bad());
    }
    a.iter().map(f).collect::<Option<Vec<T>>>().ok_or_else(bad)
}

/// The selection that `o` names, and the tags of the points.
fn read(o: &BTreeMap<String, CValue>) -> Result<(Selection, Option<Vec<u16>>), String> {
    let tag = |v: &CValue| whole(v).and_then(|x| u16::try_from(x).ok());
    let pair = |v: &CValue| match v {
        CValue::Arr(a) => match a.as_slice() {
            [from, to] => Some((whole(from)?, whole(to)?)),
            _ => None,
        },
        _ => None,
    };
    let selection = match (given(o, "indices"), given(o, "ranges"), given(o, "sources")) {
        (Some(v), None, None) => Selection::Indices(list(v, "indices must be a list of whole numbers", whole)?),
        (None, Some(v), None) => {
            Selection::Ranges(list(v, "ranges must be a list of pairs of whole numbers, from and to", pair)?)
        }
        (None, None, Some(v)) => Selection::Sources(list(v, "sources must be a list of tags from 0 to 65535", tag)?),
        _ => return Err("name the points by exactly one of indices, ranges and sources".to_string()),
    };
    let tags = given(o, "tags").map(|v| list(v, "tags must be a list of tags from 0 to 65535", tag)).transpose()?;
    Ok((selection, tags))
}

/// Selects among `n` points: only their number counts.
fn select(n: usize, selection: &Selection, tags: Option<&[u16]>) -> Result<(Vec<u32>, ExclusionRecord), DiscloseError> {
    let xyz = vec![0.0; n.saturating_mul(3)];
    select_points(&PointsView::new(&xyz, None)?, tags, selection)
}

/// The member `selection` of the value.
fn member(
    n: usize,
    selected: &[u32],
    record: &ExclusionRecord,
    params: CValue,
    input: CValue,
) -> Result<CValue, TreeError> {
    let bad = |e: String| wrong(&format!("the selection: {e}"));
    let kept = ExclusionMask::new(n, selected.to_vec()).map_err(|e| bad(e.to_string()))?;
    let encoded = record.encode().map_err(|e| bad(e.to_string()))?;
    let indices = |l: &[u32]| CValue::Arr(l.iter().map(|i| index(*i)).collect());
    Ok(obj([
        ("algorithm", text(&record.algorithm().to_string())),
        ("excluded", indices(record.excluded())),
        ("excluded_count", CValue::Num(record.excluded_count() as f64)),
        ("excluded_digest", text(record.digest().as_str())),
        ("input", input),
        ("output_digest", text(kept.digest().as_str())),
        ("params_digest", text(valued::digest_of(&params)?.as_str())),
        ("params", params),
        ("point_count", CValue::Num(n as f64)),
        ("record_digest", text(value_digest(&encoded).as_str())),
        ("selected", indices(selected)),
    ]))
}

/// Runs the command on the state `view`: the event of the new point set (REQ-KRN.OUT.SEL-001 to -004).
pub fn run_select(
    view: &dyn StateView,
    call: &CValue,
    namespace: Uuid,
    source: &mut dyn ObservationSource,
) -> Result<TreeEvent, BusError> {
    let CValue::Obj(o) = call else { return Err(schema("parameters must be an object")) };
    let element = if let Some(CValue::Str(s)) = o.get("element") { Uuid::parse(s).ok() } else { None };
    let element = element.ok_or_else(|| schema("element must be a UUID"))?;
    let (selection, tags) = read(o).map_err(|e| schema(&e))?;
    let tree_error = |e: TreeError| to_bus_error(&e);
    let stage = StageListing::read(&BusView(view), namespace).map_err(tree_error)?.active_stage;
    let (from, value) = valued::current_value(view, &element, POINT_SET_TYPE, &stage)?;
    let points = points_of(value).map_err(|e| internal(&e.to_string()))?;
    let (selected, record) = select(points.len(), &selection, tags.as_deref()).map_err(|e| schema(&e.to_string()))?;
    let kept: Vec<[f64; 3]> = selected.iter().filter_map(|i| points.get(*i as usize)).copied().collect();
    let params =
        CValue::Obj(PARAMS.iter().map(|k| ((*k).to_string(), given(o, k).cloned().unwrap_or(CValue::Null))).collect());
    let input = obj([("digest", text(from.as_str())), ("element", text(&element.to_string()))]);
    let CValue::Obj(mut value) = point_set_value(&kept) else { return Err(internal("a point set is an object")) };
    let made = member(points.len(), &selected, &record, params, input).map_err(tree_error)?;
    value.insert(SELECTION.to_string(), made);
    let place = Place::of_call(&BusView(view), o, stage, namespace, source).map_err(tree_error)?;
    place.event(SELECT, CValue::Obj(value)).map_err(tree_error)
}

// ------------------------------------------------------------------ what the event means

/// Whether `value` is one that the command can give: the selection is made again.
fn check(value: &CValue) -> Result<(), TreeError> {
    let points = points_of(value).map_err(|e| TreeError::Schema(e.to_string()))?;
    let CValue::Obj(o) = value else { return Err(wrong("it is not an object")) };
    let keys = [
        "algorithm",
        "excluded",
        "excluded_count",
        "excluded_digest",
        "input",
        "output_digest",
        "params",
        "params_digest",
        "point_count",
        "record_digest",
        "selected",
    ];
    let s: &Members = exactly(o.get(SELECTION), "selection", &keys)?;
    let input = exactly(s.get("input"), "input", &["digest", "element"])?;
    digest(input, "digest")?;
    Uuid::parse(text_of(input, "element")?).map_err(|_| wrong("the element of the input is not a UUID"))?;
    let params = exactly(s.get("params"), "params", &PARAMS)?;
    let (selection, tags) = read(params).map_err(|e| wrong(&e))?;
    let n = s.get("point_count").and_then(whole).map(|n| n as usize);
    // Not more than a journal entry can hold, so that a damaged number does not fill the memory.
    let n = n.filter(|n| *n <= 100 * MAX_GIVEN_POINTS).ok_or_else(|| wrong("point_count is not a count"))?;
    let (selected, record) =
        select(n, &selection, tags.as_deref()).map_err(|e| wrong(&format!("the selection: {e}")))?;
    let again = member(n, &selected, &record, CValue::Obj(params.clone()), CValue::Obj(input.clone()))?;
    if o.get(SELECTION) != Some(&again) {
        return Err(wrong("the selection is not the one that its parameters give"));
    }
    if points.len() != selected.len() {
        return Err(wrong("there is not one point for each selected index"));
    }
    Ok(())
}

/// The digest and the value that an event of the command brings.
pub fn value_of(body: &CValue) -> Result<(Digest, &CValue), TreeError> {
    let (digest, value) = valued::read(SELECT, body)?;
    check(value)?;
    Ok((digest, value))
}

/// Registers the event. The element type is that of a point set (`fid_geo_cmd::given::register_types`).
pub(crate) fn register_types(registry: &mut ElementTypeRegistry) -> Result<(), TreeError> {
    registry.register_event(SELECT, |body| {
        value_of(body)?;
        valued::tree_events(SELECT, body, POINT_SET_TYPE)
    })
}

// ------------------------------------------------------------------ bus

struct SelectHandler {
    namespace: Uuid,
    source: SharedSource,
}

impl fmt::Debug for SelectHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SelectHandler").finish_non_exhaustive()
    }
}

/// The result of the command: the selection without its parameters, and where it stands.
fn result_of(body: &CValue) -> Result<CValue, BusError> {
    let (digest, value) = value_of(body).map_err(|e| to_bus_error(&e))?;
    let (CValue::Obj(body), CValue::Obj(value)) = (body, value) else { return Err(internal("not an object")) };
    let Some(CValue::Obj(s)) = value.get(SELECTION) else { return Err(internal("no selection")) };
    let mut out = s.clone();
    out.remove("params");
    out.remove("params_digest");
    out.insert("digest".to_string(), text(digest.as_str()));
    out.insert("element".to_string(), body.get("id").cloned().unwrap_or(CValue::Null));
    Ok(CValue::Obj(out))
}

impl Handler for SelectHandler {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let mut source =
            self.source.lock().map_err(|_| HandlerError::Failed(Detail::new("observation source lock poisoned")))?;
        let made = run_select(view, params.value(), self.namespace, &mut *source)?;
        let result = result_of(&made.body)?;
        Ok((vec![Event::new(EventType::new(&made.event_type)?, made.body)], Some(result)))
    }
}

/// Registers the command with its handler.
pub(crate) fn register(set: &mut HandlerSet, namespace: Uuid, source: &SharedSource) -> Result<(), BusError> {
    let def = command_def().map_err(|e| internal(&format!("selection definition: {e}")))?;
    set.register(def, Box::new(SelectHandler { namespace, source: Arc::clone(source) }))
}

// ------------------------------------------------------------------ the definition

fn array(items: CValue, d: &str) -> CValue {
    obj([
        ("type", text("array")),
        ("items", items),
        ("minItems", CValue::Num(1.0)),
        ("maxItems", CValue::Num(MAX_LIST as f64)),
        ("description", text(d)),
    ])
}

fn integer(d: &str, most: f64) -> CValue {
    obj([
        ("type", text("integer")),
        ("minimum", CValue::Num(0.0)),
        ("maximum", CValue::Num(most)),
        ("description", text(d)),
    ])
}

/// The definition of `fit.select_points@1`.
pub fn command_def() -> Result<CommandDef, DefError> {
    let point = || integer("The index of a point; the first one is 0.", f64::from(u32::MAX));
    let tag = || integer("A tag.", f64::from(u16::MAX));
    let range = obj([
        ("type", text("array")),
        ("items", point()),
        ("minItems", CValue::Num(2.0)),
        ("maxItems", CValue::Num(2.0)),
        ("description", text("From the first index up to, not including, the second one.")),
    ]);
    let params = object(
        &["element", "name"],
        vec![
            ("element", id("The point set to select from, with a current value in the active stage.")),
            ("id", id("Imported ID of the new element, kept unchanged; omit it to get a new UUIDv7.")),
            (
                "indices",
                array(
                    point(),
                    "The points to use, in any order. Exactly one of indices, ranges and sources is needed.",
                ),
            ),
            ("name", name_schema()),
            ("parent", id("Parent group UUID; the root group if omitted.")),
            ("ranges", array(range, "The points to use as ranges of indices. They may overlap.")),
            (
                "sources",
                array(
                    tag(),
                    "The points to use by where they come from: every point with one of these tags. Needs tags.",
                ),
            ),
            (
                "tags",
                array(
                    tag(),
                    "The tag of each point of the set, in their order; only with sources. The set itself has none.",
                ),
            ),
        ],
    );
    let input = object(
        &["digest", "element"],
        vec![("digest", digest_schema("The digest of its value.")), ("element", id("The point set."))],
    );
    let list = |d: &str| obj([("type", text("array")), ("items", point()), ("description", text(d))]);
    let members = vec![
        ("algorithm", described("string", "The algorithm ID; it names the method.")),
        ("digest", digest_schema("The digest of the new point set.")),
        ("element", id("The new point set, which a fit takes like any other.")),
        ("excluded", list("The points that were left out, ascending.")),
        ("excluded_count", described("integer", "Their number.")),
        ("excluded_digest", digest_schema("The digest of the excluded set.")),
        ("input", input),
        ("output_digest", digest_schema("The digest of the selected set.")),
        ("point_count", described("integer", "The points of the input.")),
        ("record_digest", digest_schema("The digest of the record of the exclusion.")),
        ("selected", list("The points that were taken, ascending: point i of the new set is the i-th of these.")),
    ];
    let required: Vec<&str> = members.iter().map(|(k, _)| *k).collect();
    let result = object(&required, members);
    let algorithms = METHODS.map(|m| select_algorithm_id(m, VERSION).map(|a| a.to_string()));
    let algorithms = algorithms.into_iter().collect::<Result<Vec<_>, _>>();
    let algorithms = algorithms.map_err(|e| DefError::BadAlgorithm(e.to_string()))?;
    CommandDef::from_value(obj([
        ("id", text(COMMAND)),
        ("major", CValue::Num(1.0)),
        ("title", text("Select points")),
        ("description", text("Makes a point set of some of the points of another one, named by index, by range or by where they come from. The new set says which points it left out.")),
        ("params_schema", params),
        ("result_schema", result),
        ("side_effect", text("W2")),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D0")),
        ("idempotency", text("none")),
        ("fs_effect", text("none")),
        ("undo", text("head_move")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", strs(&[SELECT])),
        ("algorithms", strs(&algorithms.iter().map(String::as_str).collect::<Vec<_>>())),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text(LIFECYCLE_SINCE))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const ID: &str = "0190a3b2-0000-7000-8000-000000000001";

    fn body(value: CValue) -> CValue {
        obj([
            ("digest", text(valued::digest_of(&value).unwrap().as_str())),
            ("id", text(ID)),
            ("name", text("s")),
            ("parent", text(ID)),
            ("stage", text(ID)),
            ("value", value),
        ])
    }

    /// The value for the points 1, 2 and 4 of five, by the ranges [1, 3) and [4, 5).
    fn value() -> BTreeMap<String, CValue> {
        let ranges = Selection::Ranges(vec![(1, 3), (4, 5)]);
        let (selected, record) = select(5, &ranges, None).unwrap();
        let pair = |a, b| CValue::Arr(vec![index(a), index(b)]);
        let none = CValue::Null;
        let params = obj([
            ("indices", none.clone()),
            ("ranges", CValue::Arr(vec![pair(1, 3), pair(4, 5)])),
            ("sources", none.clone()),
            ("tags", none),
        ]);
        let digest = value_digest(b"input");
        let input = obj([("digest", text(digest.as_str())), ("element", text(ID))]);
        let CValue::Obj(mut v) = point_set_value(&[[1.0; 3], [2.0; 3], [4.0; 3]]) else { panic!() };
        v.insert(SELECTION.into(), member(5, &selected, &record, params, input).unwrap());
        v
    }

    /// REQ-004 on replay: a stored selection is what its parameters give, or the project does not open.
    #[test]
    fn a_changed_selection_is_refused() {
        let good = value();
        let brought = body(CValue::Obj(good.clone()));
        assert_eq!(value_of(&brought).unwrap().1, &CValue::Obj(good.clone()));
        let CValue::Obj(selection) = &good[SELECTION] else { panic!() };
        assert_eq!(selection["selected"], CValue::Arr([1, 2, 4].map(index).to_vec()));
        for key in selection.keys() {
            for change in [None, Some(CValue::Num(2.0)), Some(CValue::Arr(vec![index(1)]))] {
                let mut s = selection.clone();
                match change {
                    None => drop(s.remove(key)),
                    Some(x) => drop(s.insert(key.clone(), x)),
                }
                if s == *selection {
                    continue; // two points are left out indeed
                }
                let mut v = good.clone();
                v.insert(SELECTION.into(), CValue::Obj(s));
                assert!(value_of(&body(CValue::Obj(v))).is_err(), "{key}");
            }
        }
        // A point more or less than selected, no selection, and something else beside it.
        let CValue::Obj(two) = point_set_value(&[[1.0; 3], [2.0; 3]]) else { panic!() };
        let mut v = good.clone();
        v.insert("points".into(), two["points"].clone());
        assert!(value_of(&body(CValue::Obj(v))).is_err());
        let mut v = good.clone();
        v.remove(SELECTION);
        assert!(value_of(&body(CValue::Obj(v))).is_err());
        let mut v = good;
        v.insert("more".into(), CValue::Null);
        assert!(value_of(&body(CValue::Obj(v))).is_err());
        // Neither does a given point set pass with a selection that nobody made.
        assert!(fid_geo_cmd::given::value_of(&brought).is_err());
    }
}
