//! `project.show_value@1` (R0, D0): the value that an element has in a stage. Spec node
//! `CORE.PRJ.TREE.VALUE`.
//!
//! The slot of an element names a value by its digest. The state view holds the value as an entity
//! whose ID is that digest. [`show_value`] follows the slot and gives the value as it is stored, with
//! the state of the slot, so that a reader sees when it is outdated. A removed stage keeps its slots,
//! so the stage has to be a live one, as for a command that writes.
//!
//! What stands beside a value and is no part of it, such as the file it was read from, belongs to
//! crates this one does not know: the composition brings it as [`Beside`].

use std::fmt;
use std::sync::Arc;

use fid_bus::error::{BusError, Detail, InternalReason, PreconditionReason, ValidationReason};
use fid_bus::handler::{EntityId, Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_canon::CValue;
use fid_project::container::ID_PATTERN;
use fid_project::{describe_element, StageListing, TreeError, Uuid};
use fid_registry::{CommandDef, DefError};

use crate::query::DIGEST_PATTERN;
use crate::tree::to_bus_error;
use crate::BusView;

/// Command name without major.
pub const SHOW_VALUE: &str = "project.show_value";

/// What the kind of an entity starts with that is a value.
pub const VALUE_KIND_PREFIX: &str = "value.";

/// What the result says beside the value: members of the result by name, only those that the schema
/// has (`metres_per_unit`, `source`).
pub trait Beside: Send + Sync {
    /// `element` is the element as the state view holds it, `state` that of its slot. An error refuses
    /// the command.
    fn of(
        &self,
        view: &dyn StateView,
        element: &CValue,
        value: &CValue,
        state: &str,
    ) -> Result<Vec<(&'static str, CValue)>, BusError>;
}

const LIFECYCLE_SINCE: &str = "2026-12-15";

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn member<'v>(v: &'v CValue, key: &str) -> Option<&'v CValue> {
    match v {
        CValue::Obj(o) => o.get(key),
        _ => None,
    }
}

fn unmet(m: &str) -> BusError {
    BusError::Precondition(PreconditionReason::False, Detail::new(m))
}

/// What must not be missed of a value, given its kind and the value: for the member `warnings`. This crate knows no type of
/// element, so whoever puts the commands together brings it.
pub type Remarks = fn(&str, &CValue) -> Vec<String>;

/// Evaluates `project.show_value@1` on a state view (REQ-CORE.PRJ.TREE.VALUE-001 to -004).
pub fn show_value(view: &dyn StateView, call: &CValue, namespace: Uuid) -> Result<CValue, BusError> {
    show_value_with(view, call, namespace, None, None)
}

fn show_value_with(
    view: &dyn StateView,
    call: &CValue,
    namespace: Uuid,
    beside: Option<&dyn Beside>,
    remarks: Option<Remarks>,
) -> Result<CValue, BusError> {
    let tree_error = |e: TreeError| to_bus_error(&e);
    let id = member(call, "id").cloned().unwrap_or(CValue::Null);
    let element = describe_element(&BusView(view), &obj([("id", id.clone())])).map_err(tree_error)?;
    let stages = StageListing::read(&BusView(view), namespace).map_err(tree_error)?;
    let active = stages.active_stage.to_string();
    let stage = match member(call, "stage") {
        None | Some(CValue::Null) => active,
        Some(CValue::Str(s)) if *s == active => active,
        Some(CValue::Str(s)) => {
            if !stages.stages.iter().any(|known| !known.removed() && known.id().to_string() == *s) {
                return Err(tree_error(TreeError::StageNotFound(s.clone())));
            }
            s.clone()
        }
        Some(_) => return Err(BusError::Validation(ValidationReason::Schema, Detail::new("stage must be a UUID"))),
    };
    let Some(slot) = member(&element, "slots").and_then(|s| member(s, &stage)) else {
        return Err(tree_error(TreeError::Invariant(format!("the element has no slot for stage {stage}"))));
    };
    let get = |v: &CValue, k: &str| member(v, k).cloned().unwrap_or(CValue::Null);
    let CValue::Str(digest) = get(slot, "digest") else {
        return Err(unmet(&format!("the element has no value in stage {stage}")));
    };
    let value = match view.entity(&EntityId::new(&digest)?) {
        Some(value) if value.kind.starts_with(VALUE_KIND_PREFIX) => value,
        Some(_) => {
            let m = format!("the value {digest} is not a document, so it cannot be shown here; a mesh is such a value");
            return Err(unmet(&m));
        }
        None => return Err(unmet(&format!("the value {digest} is not held in the project state"))),
    };
    let said = remarks.map(|of| of(value.kind, value.body)).unwrap_or_default();
    let state = if let CValue::Str(s) = get(slot, "state") { s } else { String::new() };
    let more = match (beside, &id) {
        (Some(beside), CValue::Str(id)) => match view.entity(&EntityId::new(id)?) {
            Some(element) => beside.of(view, element.body, value.body, &state)?,
            None => Vec::new(),
        },
        _ => Vec::new(),
    };
    let mut shown = obj([
        ("digest", text(&digest)),
        ("id", id),
        ("stage", text(&stage)),
        ("state", get(slot, "state")),
        ("type", get(&element, "type")),
        ("value", value.body.clone()),
    ]);
    if let CValue::Obj(o) = &mut shown {
        o.extend(more.into_iter().map(|(k, v)| (k.to_string(), v)));
    }
    if let (CValue::Obj(o), false) = (&mut shown, said.is_empty()) {
        o.insert("warnings".to_string(), CValue::Arr(said.iter().map(|w| text(w)).collect()));
    }
    Ok(shown)
}

/// The handler of `project.show_value@1`.
pub struct ShowValue {
    namespace: Uuid,
    beside: Option<Arc<dyn Beside>>,
    remarks: Option<Remarks>,
}

impl fmt::Debug for ShowValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShowValue").field("namespace", &self.namespace).finish_non_exhaustive()
    }
}

impl Handler for ShowValue {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.run_with_result(view, params, ctx).map(|(events, _)| events)
    }

    /// No events, and the answer as the result.
    fn run_with_result(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let shown = show_value_with(view, params.value(), self.namespace, self.beside.as_deref(), self.remarks)?;
        Ok((Vec::new(), Some(shown)))
    }
}

/// Registers the handler with its definition.
pub fn register(set: &mut HandlerSet, namespace: Uuid) -> Result<(), BusError> {
    register_with(set, namespace, None, None)
}

/// [`register`], with what the result says beside the value.
pub fn register_with(
    set: &mut HandlerSet,
    namespace: Uuid,
    beside: Option<Arc<dyn Beside>>,
    remarks: Option<Remarks>,
) -> Result<(), BusError> {
    let defs = command_defs().map_err(|e| {
        BusError::Internal(InternalReason::InvariantViolated, Detail::new(&format!("value definition: {e}")))
    })?;
    for def in defs {
        set.register(def, Box::new(ShowValue { namespace, beside: beside.clone(), remarks }))?;
    }
    Ok(())
}

/// The value as an object. The branches are the values that this program makes itself; they are there
/// for the units of their numbers. The last one is any other value, such as an imported result.
fn value_schema() -> CValue {
    let of =
        |kind: &str, unit: &str| obj([("type", text("number")), ("x-quantity", text(kind)), ("x-unit", text(unit))]);
    let (length, angle) = (|| of("length", "m"), || of("angle", "rad"));
    let list = |items: CValue| obj([("type", text("array")), ("items", items)]);
    let some = |names: &[&str], schema: &dyn Fn() -> CValue| {
        names.iter().map(|n| ((*n).to_string(), schema())).collect::<Vec<_>>()
    };
    let with = |members: Vec<(String, CValue)>| {
        obj([("type", text("object")), ("properties", CValue::Obj(members.into_iter().collect()))])
    };
    let branch = |required: &[&str], members: Vec<(String, CValue)>| {
        let required = required.iter().map(|s| text(s)).collect();
        let CValue::Obj(mut o) = with(members) else { return CValue::Null };
        o.insert("required".to_string(), CValue::Arr(required));
        CValue::Obj(o)
    };
    let feature = [
        some(&["a", "b", "focal", "length", "major_r", "minor_r", "r", "width"], &length),
        some(&["apex", "c", "p"], &|| list(length())),
        some(&["control", "vertices"], &|| list(list(length()))),
        some(&["half_angle"], &angle),
    ];
    let distances = [
        "axial",
        "axis_distance",
        "distance",
        "offset",
        "radial",
        "radius",
        "signed_distance",
        "skew_distance",
        "tangency_margin",
    ];
    let measured =
        [some(&distances, &length), some(&["angle", "angle_to_normal"], &angle), some(&["at"], &|| list(length()))];
    let measured = || with(measured.concat());
    // What a call was given stands in the value under other names than in the call.
    let lengths =
        ["chord_tol", "distance", "form_limit", "length", "max_distance", "radius", "topo_tol", "width", "x", "y", "z"];
    let given = [some(&lengths, &length), some(&["dihedral_min", "half_angle", "normal_angle_gate"], &angle)];
    let plane = || with(some(&["point"], &|| list(length())));
    let constraints = [some(&["radius"], &length), some(&["plane"], &plane)];
    let zone = || with(some(&["projected_zone"], &|| list(list(length()))));
    let ends = || with([some(&["first", "last"], &|| list(length())), some(&["order_tol"], &length)].concat());
    let corner = || with(some(&["corner_radius", "width"], &length));
    let thresholds = || {
        with(
            [
                some(&["angular_threshold"], &angle),
                some(&["axis_bound"], &zone),
                some(&["chain"], &ends),
                some(&["curve"], &|| with(some(&["gate"], &length))),
                some(&["dish"], &|| with(some(&["focal"], &length))),
                some(&["radii"], &|| with(some(&["major_r", "minor_r"], &length))),
                some(&["distance_threshold"], &length),
                some(&["constraints"], &|| with(constraints.concat())),
                some(&["outline"], &corner),
                some(&["thresholds"], &|| with(some(&["min_coverage"], &angle))),
                some(&["tangent"], &|| with(some(&["side_tol"], &length))),
                some(&["trust_region"], &|| with(some(&["boundary_tol"], &length))),
                some(&["values"], &|| with(given.concat())),
            ]
            .concat(),
        )
    };
    let points =
        vec![("kind".to_string(), obj([("const", text("point_set"))])), ("points".to_string(), list(list(length())))];
    let stats = || with(some(&["max", "mean", "min", "rms", "std_dev"], &length));
    let of_segments = || list(with(some(&["max", "min", "rms"], &length)));
    let outline = [some(&["corner_radius", "overall_length"], &length), some(&["segments"], &of_segments)];
    let axis_bound = [some(&["projected_shift", "shift"], &length), some(&["tilt"], &angle)];
    let before = || with([some(&["feature"], &|| with(feature.concat())), some(&["stats"], &stats)].concat());
    let impact = || with([some(&["before"], &before), some(&["stats_delta"], &stats)].concat());
    // The objective of the variant with squares is an area.
    let area = || of("area", "m2");
    let tangent = |variants: &[&str], objective: &dyn Fn() -> CValue| {
        let all = variants.iter().map(|v| text(v)).collect();
        let variant = obj([("enum", CValue::Arr(all))]);
        let own = [some(&["max_violation"], &length), some(&["objective"], objective)].concat();
        with([own, vec![("variant".to_string(), variant)]].concat())
    };
    let lengths = tangent(&["external_minimax", "constrained_l1"], &length);
    let tangent = obj([("anyOf", CValue::Arr(vec![lengths, tangent(&["constrained_l2"], &area)]))]);
    let policy = || with(some(&["threshold_m"], &length));
    let chain = [
        some(&["backward", "sigma"], &length),
        some(&["segments"], &of_segments),
        some(&["uncertainty"], &|| list(length())),
    ];
    let place = [some(&["shift"], &|| list(length())), some(&["turn"], &angle)];
    let start = || with(some(&["start"], &|| with(some(&["focal", "major_r", "minor_r", "u", "v", "w"], &length))));
    let uncertainty = [
        some(&["axis"], &angle),
        some(&["centre", "vertex"], &|| list(length())),
        some(&["major_r", "minor_r", "sigma"], &length),
    ];
    let search = [
        some(&["coverage"], &|| with(some(&["sweep", "tube"], &angle))),
        some(&["frame"], &|| with(some(&["point"], &|| list(length())))),
        some(&["plane_rms"], &length),
        some(&["starts"], &|| list(start())),
        some(&["uncertainty"], &|| with(uncertainty.concat())),
    ];
    let made = vec![
        ("axis_bound".to_string(), with(axis_bound.concat())),
        ("certificate".to_string(), with(some(&["gap"], &length))),
        ("chain".to_string(), with(chain.concat())),
        ("curve".to_string(), with(some(&["bending"], &length))),
        ("outline".to_string(), with(outline.concat())),
        ("place".to_string(), with(place.concat())),
        ("search".to_string(), with(search.concat())),
        ("rejection".to_string(), with([some(&["impact"], &impact), some(&["policy"], &policy)].concat())),
        ("tangent".to_string(), tangent),
        ("zone_width".to_string(), length()),
        ("diagnostics".to_string(), measured()),
        ("frame".to_string(), with(some(&["origin"], &|| list(length())))),
        ("off_plane".to_string(), with(some(&["max", "min"], &length))),
        ("params".to_string(), thresholds()),
        ("feature".to_string(), with(feature.concat())),
        ("residuals".to_string(), list(length())),
        ("stats".to_string(), stats()),
    ];
    // Kept as it was typed; who shows it says it in the units of the value beside it too.
    let typed = || obj([("type", text("string")), ("description", text(AS_TYPED))]);
    let target = some(&["lower_deviation", "nominal", "upper_deviation"], &typed);
    let related = vec![
        ("target".to_string(), with(target)),
        ("angle".to_string(), angle()),
        ("params".to_string(), thresholds()),
        ("diagnostics".to_string(), measured()),
        ("length".to_string(), length()),
    ];
    let sampled = vec![
        ("params".to_string(), thresholds()),
        ("points".to_string(), list(with(some(&["c"], &|| list(length()))))),
    ];
    let curve = || with([some(&["chord_error"], &length), some(&["points"], &|| list(list(length())))].concat());
    let curves = vec![("curves".to_string(), list(curve())), ("params".to_string(), thresholds())];
    obj([
        ("type", text("object")),
        (
            "description",
            text(
                "The value as it is stored. Its members depend on the type. Every number that is a length is in \
                 metres, and every angle in radians; what a caller or a file wrote is a text with its unit.",
            ),
        ),
        (
            "anyOf",
            CValue::Arr(vec![
                branch(&["kind", "points"], points),
                branch(&["algorithm", "feature"], made),
                branch(&["algorithm", "target"], related),
                branch(&["algorithm", "points", "undefined"], sampled),
                branch(&["algorithm", "curves"], curves),
                obj([("type", text("object"))]),
            ]),
        ),
    ])
}

/// How the schema says of a text that it is a quantity; the command line goes by its beginning.
const AS_TYPED: &str = "As typed: a length or an angle with its unit.";

/// Where an imported value came from.
fn source_schema() -> CValue {
    let described = |ty: &str, d: &str| obj([("type", text(ty)), ("description", text(d))]);
    obj([
        ("type", text("object")),
        ("additionalProperties", CValue::Bool(false)),
        ("required", CValue::Arr(["file", "format", "sha256"].map(text).to_vec())),
        ("description", text("Only for an imported value: the file it was read from.")),
        (
            "properties",
            obj([
                (
                    "file",
                    obj([
                        ("type", CValue::Arr(vec![text("object"), text("null")])),
                        ("description", text("The name of the file, without its folder; untrusted text.")),
                        ("additionalProperties", CValue::Bool(false)),
                        ("required", CValue::Arr(vec![text("text"), text("untrusted")])),
                        (
                            "properties",
                            obj([
                                ("text", obj([("type", text("string")), ("x-untrusted", CValue::Bool(true))])),
                                ("untrusted", obj([("const", CValue::Bool(true))])),
                            ]),
                        ),
                    ]),
                ),
                ("format", described("string", "The format it was read as.")),
                (
                    "reading",
                    described(
                        "integer",
                        "The how-manieth reading taken from the file, from 1. It is no row: rows that were left out, \
                         and the header, are not counted.",
                    ),
                ),
                (
                    "line",
                    described("integer", "The line of a text file in which the entry begins, from 1, with the header."),
                ),
                ("row", described("integer", "The row of a sheet, from 1, with the header.")),
                (
                    "sha256",
                    obj([
                        ("type", text("string")),
                        ("pattern", text(DIGEST_PATTERN)),
                        ("description", text("The digest of the file.")),
                    ]),
                ),
            ]),
        ),
    ])
}

/// The definition of `project.show_value@1`.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let strs = |items: &[&str]| CValue::Arr(items.iter().map(|s| text(s)).collect());
    let object = |required: &[&str], properties: CValue| {
        obj([
            ("type", text("object")),
            ("additionalProperties", CValue::Bool(false)),
            ("required", strs(required)),
            ("properties", properties),
        ])
    };
    let described = |ty: &str, d: &str| obj([("type", text(ty)), ("description", text(d))]);
    let id = |d: &str| obj([("type", text("string")), ("pattern", text(ID_PATTERN)), ("description", text(d))]);
    let state = obj([
        ("type", text("string")),
        ("enum", strs(&["not_computed", "current", "outdated", "failed"])),
        ("description", text("The state of the element in this stage. The value of one that is not current is old.")),
    ]);
    let result = object(
        &["digest", "id", "stage", "state", "type", "value"],
        obj([
            (
                "digest",
                obj([
                    ("type", text("string")),
                    ("pattern", text(DIGEST_PATTERN)),
                    ("description", text("The SHA-256 of the canonical JSON of `value`.")),
                ]),
            ),
            ("id", id("Element ID.")),
            (
                "metres_per_unit",
                obj([
                    ("type", CValue::Arr(vec![text("string"), text("null")])),
                    ("pattern", text("^[0-9.e+-]{1,32}$")),
                    (
                        "description",
                        text(
                            "Only for a value in a frame: every length in `value` times this decimal is metres. It is \
                             missing when that is 1, and null when nobody knows it: the value is not current, and the \
                             frame may have had another scale when it was made.",
                        ),
                    ),
                ]),
            ),
            ("source", source_schema()),
            ("stage", id("The stage whose value this is.")),
            ("state", state),
            ("type", described("string", "Registered element type ID.")),
            ("value", value_schema()),
            (
                "warnings",
                obj([
                    ("type", text("array")),
                    ("items", obj([("type", text("string"))])),
                    (
                        "description",
                        text("What must not be missed of the value, in words, for example that an older version made it without a check that is made now. Only there when there is something: pass it on with the value."),
                    ),
                ]),
            ),
        ]),
    );
    let call = object(
        &["id"],
        obj([
            (
                "id",
                obj([
                    ("type", text("string")),
                    ("pattern", text(ID_PATTERN)),
                    ("x-ref", text("entity")),
                    ("description", text("Element ID, for example of a point set or a fitted feature.")),
                ]),
            ),
            ("stage", id("Stage ID; the active stage if omitted.")),
        ]),
    );
    Ok(vec![CommandDef::from_value(obj([
        ("id", text(SHOW_VALUE)),
        ("major", CValue::Num(1.0)),
        ("title", text("Show value")),
        (
            "description",
            text("Shows the stored value of an element in one stage, such as the points of a point set, a fitted feature with its residuals or an imported result with its file and row."),
        ),
        ("params_schema", call),
        ("result_schema", result),
        ("side_effect", text("R0")),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D0")),
        ("idempotency", text("none")),
        ("fs_effect", text("none")),
        ("undo", text("not_undoable")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", CValue::Arr(Vec::new())),
        ("algorithms", CValue::Arr(Vec::new())),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text(LIFECYCLE_SINCE))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))?])
}
