//! `project.show_value@1` (R0, D0): the value that an element has in a stage. Spec node
//! `CORE.PRJ.TREE.VALUE`.
//!
//! The slot of an element names a value by its digest. The state view holds the value as an entity
//! whose ID is that digest. [`show_value`] follows the slot and gives the value as it is stored, with
//! the state of the slot, so that a reader sees when it is outdated. A removed stage keeps its slots,
//! so the stage has to be a live one, as for a command that writes.

use std::fmt;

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
    show_with(view, call, namespace, None)
}

fn show_with(
    view: &dyn StateView,
    call: &CValue,
    namespace: Uuid,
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
    let Some(value) = view.entity(&EntityId::new(&digest)?).filter(|e| e.kind.starts_with(VALUE_KIND_PREFIX)) else {
        return Err(unmet(&format!("the value {digest} is not held in the project state")));
    };
    let said = remarks.map(|of| of(value.kind, value.body)).unwrap_or_default();
    let mut out = obj([
        ("digest", text(&digest)),
        ("id", id),
        ("stage", text(&stage)),
        ("state", get(slot, "state")),
        ("type", get(&element, "type")),
        ("value", value.body.clone()),
    ]);
    if let (CValue::Obj(o), false) = (&mut out, said.is_empty()) {
        o.insert("warnings".to_string(), CValue::Arr(said.iter().map(|w| text(w)).collect()));
    }
    Ok(out)
}

/// The handler of `project.show_value@1`.
pub struct ShowValue {
    namespace: Uuid,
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
        Ok((Vec::new(), Some(show_with(view, params.value(), self.namespace, self.remarks)?)))
    }
}

/// Registers the handler with its definition.
pub fn register(set: &mut HandlerSet, namespace: Uuid, remarks: Option<Remarks>) -> Result<(), BusError> {
    let defs = command_defs().map_err(|e| {
        BusError::Internal(InternalReason::InvariantViolated, Detail::new(&format!("value definition: {e}")))
    })?;
    for def in defs {
        set.register(def, Box::new(ShowValue { namespace, remarks }))?;
    }
    Ok(())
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
            ("stage", id("The stage whose value this is.")),
            ("state", state),
            ("type", described("string", "Registered element type ID.")),
            (
                "value",
                described(
                    "object",
                    "The value as it is stored. Its members depend on the type. Every number that is a length is in metres; what a caller wrote is a text with its unit.",
                ),
            ),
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
            ("id", id("Element ID, for example of a point set or a fitted feature.")),
            ("stage", id("Stage ID; the active stage if omitted.")),
        ]),
    );
    Ok(vec![CommandDef::from_value(obj([
        ("id", text(SHOW_VALUE)),
        ("major", CValue::Num(1.0)),
        ("title", text("Show value")),
        (
            "description",
            text("Shows the stored value of an element in one stage, such as the points of a point set or a fitted feature with its residuals."),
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
