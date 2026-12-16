//! `geo.create_point_set@1`: a point set whose coordinates stand in the call. Spec node
//! `GEO.TYPES.GIVEN` (CONSTITUTION C3, C6 untrusted names, §5 stable IDs, §8 no panics).
//!
//! The command is for the few points that a person or a program has at hand, such as the contacts
//! of a touch probe: at most [`MAX_GIVEN_POINTS`]. Larger sets come from a file, through import.
//!
//! - [`create_point_set`] checks the parameters and gives one [`POINT_SET_CREATED`] event. The
//!   event holds the coordinates, so the journal alone gives the element back.
//! - [`register_types`] tells the element tree about the type [`POINT_SET_TYPE`] and what the event
//!   means to it: a new element whose slot in one stage is `current`.
//! - [`value_of`] gives the value that the event brings, for the state view. A value is an entity of
//!   kind [`POINT_SET_VALUE_KIND`] whose ID is its digest, which is the digest in the slot.
//! - [`register`] puts the handler on the bus.
//!
//! # The value
//!
//! The canonical JSON of `{"frame": <uuid>, "kind": "point_set", "points": [[x, y, z], ...]}` with
//! the coordinates in metres, in the order given. Its SHA-256 is the digest in the slot. The frame
//! is the world frame ([`FrameId::WORLD`]): a project has no other frame yet. A minus before a zero
//! is dropped, since the canonical form does not have it.
//!
//! # Coordinates as text
//!
//! One point per line or per `;`, each three decimals with a point, `12.5 0 -3e-2`, all in `unit`.
//! Blanks and tabs stand between them, also after a comma: `1, 2, 3`. A comma without a blank after
//! it is refused, because `1,5` may mean one and a half. Other white space is refused too: a narrow
//! or a no-break space may stand inside of a number, as in `1 000`. Each decimal is converted with one
//! rounding (`fid_geo_frame::units`), and one that is not zero but would become zero is refused.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use fid_bus::error::{BusError, Detail, InternalReason, ValidationReason};
use fid_bus::handler::{Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_canon::{to_canonical_bytes, CValue};
use fid_geo_frame::units::{to_si, LengthUnit, Unit};
use fid_geo_frame::FrameId;
use fid_project::container::ID_PATTERN;
use fid_project::{
    tree_root_id, value_digest, ContainerView, ElementName, ElementTypeDef, ElementTypeRegistry, IdIndex, IdService,
    ObservationSource, StageListing, TreeError, TreeEvent, Uuid, ELEMENT_CREATED, ELEMENT_SLOT_SET, GROUP_KIND,
};
use fid_project_cmd::tree::to_bus_error;
use fid_project_cmd::{BusView, SharedSource};
use fid_registry::{CommandDef, DefError};
use fid_types::Digest;

/// Command name without major.
pub const CREATE_POINT_SET: &str = "geo.create_point_set";
/// The event of the command.
pub const POINT_SET_CREATED: &str = "PointSetCreated";
/// The element type. It starts with `element.`, so that a parameter with `x-ref: element` takes it
/// (`CORE.BUS.PIPE.VALID`).
pub const POINT_SET_TYPE: &str = "element.point_set";
/// The entity kind of a value in the state view.
pub const POINT_SET_VALUE_KIND: &str = "value.point_set";
/// Most points of one call.
pub const MAX_GIVEN_POINTS: usize = 10_000;
/// Most bytes of a text with coordinates: over 100 for each of [`MAX_GIVEN_POINTS`].
pub const MAX_COORDINATES_BYTES: usize = 1024 * 1024;

const LIFECYCLE_SINCE: &str = "2026-12-15";

/// Why a call is refused.
#[derive(Debug, Clone, PartialEq)]
pub enum GivenError {
    /// The parameters do not have the right form.
    Params(String),
    /// A coordinate in a text is no decimal, or does not fit. Points and axes count from 1 and `x`.
    Coordinate { point: usize, axis: char, why: &'static str },
    /// A refusal of the element tree.
    Tree(TreeError),
}

impl fmt::Display for GivenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GivenError::Params(m) => f.write_str(m),
            GivenError::Coordinate { point, axis, why } => write!(f, "{axis} of point {point}: {why}"),
            GivenError::Tree(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for GivenError {}

impl From<TreeError> for GivenError {
    fn from(e: TreeError) -> GivenError {
        GivenError::Tree(e)
    }
}

impl From<GivenError> for BusError {
    fn from(e: GivenError) -> BusError {
        let detail = Detail::new(&e.to_string());
        match e {
            GivenError::Params(_) => BusError::Validation(ValidationReason::Schema, detail),
            GivenError::Coordinate { .. } => BusError::Validation(ValidationReason::LiteralSyntax, detail),
            GivenError::Tree(e) => to_bus_error(&e),
        }
    }
}

fn params(m: impl Into<String>) -> GivenError {
    GivenError::Params(m.into())
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

// ------------------------------------------------------------------ coordinates

const AXES: [char; 3] = ['x', 'y', 'z'];

/// The points in a text, in metres (module docs).
pub fn parse_coordinates(s: &str, unit: LengthUnit) -> Result<Vec<[f64; 3]>, GivenError> {
    if s.len() > MAX_COORDINATES_BYTES {
        return Err(params(format!("coordinates are longer than {MAX_COORDINATES_BYTES} bytes")));
    }
    let mut out = Vec::new();
    for line in s.split(['\n', ';']) {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let words: Vec<&str> = line.split([' ', '\t']).filter(|w| !w.is_empty()).collect();
        if words.is_empty() {
            continue;
        }
        let point = out.len() + 1;
        if point > MAX_GIVEN_POINTS {
            return Err(params(format!("more than {MAX_GIVEN_POINTS} points; import a file instead")));
        }
        let [x, y, z] = words[..] else {
            return Err(params(format!("point {point} has {} values, not 3 with blanks between them", words.len())));
        };
        let decimal = |axis: usize, word: &str| {
            let word = if axis < 2 { word.strip_suffix(',').unwrap_or(word) } else { word };
            let wrong = |why| GivenError::Coordinate { point, axis: AXES[axis % 3], why };
            let si = to_si(word, Unit::Length(unit)).map_err(|e| wrong(e.code()))?;
            let digits = word.split(['e', 'E']).next().unwrap_or(word);
            if si == 0.0 && digits.contains(|c| matches!(c, '1'..='9')) {
                return Err(wrong("rounds_to_zero"));
            }
            Ok(si + 0.0) // -0 becomes 0
        };
        out.push([decimal(0, x)?, decimal(1, y)?, decimal(2, z)?]);
    }
    Ok(out)
}

/// The points of a JSON array, in metres.
fn read_points(v: &CValue) -> Result<Vec<[f64; 3]>, GivenError> {
    let CValue::Arr(rows) = v else { return Err(params("points must be an array of [x, y, z]")) };
    let mut out = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        match row {
            CValue::Arr(c) => match c[..] {
                [CValue::Num(x), CValue::Num(y), CValue::Num(z)] if x.is_finite() && y.is_finite() && z.is_finite() => {
                    out.push([x + 0.0, y + 0.0, z + 0.0]);
                }
                _ => return Err(params(format!("point {} must be three numbers", i + 1))),
            },
            _ => return Err(params(format!("point {} must be three numbers", i + 1))),
        }
    }
    Ok(out)
}

fn some(points: Vec<[f64; 3]>) -> Result<Vec<[f64; 3]>, GivenError> {
    if points.is_empty() {
        return Err(params("a point set needs at least one point"));
    }
    Ok(points)
}

fn counted(points: Vec<[f64; 3]>) -> Result<Vec<[f64; 3]>, GivenError> {
    match points.len() {
        n if n > MAX_GIVEN_POINTS => {
            Err(params(format!("{n} points, but at most {MAX_GIVEN_POINTS}; import a file instead")))
        }
        _ => some(points),
    }
}

// ------------------------------------------------------------------ the value

/// The value of a point set (module docs).
pub fn point_set_value(points: &[[f64; 3]]) -> CValue {
    let rows = points.iter().map(|p| CValue::Arr(p.iter().map(|c| CValue::Num(*c)).collect())).collect();
    obj([
        ("frame", text(&Uuid::from_bytes(FrameId::WORLD.to_bytes()).to_string())),
        ("kind", text("point_set")),
        ("points", CValue::Arr(rows)),
    ])
}

/// The points of a value, in metres. `Err` when it is not exactly what [`point_set_value`] gives.
/// [`MAX_GIVEN_POINTS`] is a rule for calls and not checked here, so that a project opens also when a
/// later version allows fewer.
pub fn points_of(value: &CValue) -> Result<Vec<[f64; 3]>, GivenError> {
    let CValue::Obj(o) = value else { return Err(params("the value is not an object")) };
    let points = some(read_points(o.get("points").unwrap_or(&CValue::Null))?)?;
    if point_set_value(&points) != *value {
        return Err(params("the value is not a point set in the world frame"));
    }
    Ok(points)
}

fn digest_of(value: &CValue) -> Result<Digest, GivenError> {
    let bytes = to_canonical_bytes(value).map_err(|e| params(format!("the value is not canonical: {e}")))?;
    Ok(value_digest(&bytes))
}

// ------------------------------------------------------------------ the command

struct ViewIndex<'a>(&'a dyn ContainerView);

impl IdIndex for ViewIndex<'_> {
    fn contains_id(&self, id: &Uuid) -> bool {
        self.0.entity(id).is_some()
    }
}

fn opt_uuid(o: &BTreeMap<String, CValue>, key: &str) -> Result<Option<Uuid>, GivenError> {
    match o.get(key) {
        None | Some(CValue::Null) => Ok(None),
        Some(CValue::Str(s)) => Uuid::parse(s).map(Some).map_err(|_| params(format!("{key} is not a UUID"))),
        Some(_) => Err(params(format!("{key} is not a UUID"))),
    }
}

fn given(o: &BTreeMap<String, CValue>) -> Result<Vec<[f64; 3]>, GivenError> {
    let points = match (o.get("points"), o.get("coordinates"), o.get("unit")) {
        (Some(v), None, None) => read_points(v)?,
        (None, Some(CValue::Str(s)), Some(CValue::Str(u))) => {
            let Some(Unit::Length(unit)) = Unit::from_symbol(u) else {
                return Err(params("unit is not a unit of length"));
            };
            parse_coordinates(s, unit)?
        }
        (None, Some(_), None) => return Err(params("coordinates need a unit")),
        (Some(_), None, Some(_)) => return Err(params("unit belongs to coordinates; points are in metres")),
        _ => return Err(params("give either points, or coordinates with a unit")),
    };
    counted(points)
}

/// `geo.create_point_set@1` (REQ-GEO.TYPES.GIVEN-001 to -004): the event of a new point set in the
/// active stage. `parent` is the root group when it is left out.
pub fn create_point_set(
    view: &dyn ContainerView,
    call: &CValue,
    namespace: Uuid,
    source: &mut dyn ObservationSource,
) -> Result<TreeEvent, GivenError> {
    let CValue::Obj(o) = call else { return Err(params("parameters must be an object")) };
    if let Some(k) =
        o.keys().find(|k| !matches!(k.as_str(), "coordinates" | "id" | "name" | "parent" | "points" | "unit"))
    {
        return Err(params(format!("unknown parameter {k:?}")));
    }
    let Some(CValue::Str(name)) = o.get("name") else { return Err(params("name must be a text")) };
    let name = ElementName::new(name)?;
    let parent = match opt_uuid(o, "parent")? {
        Some(p) => p,
        None => tree_root_id(namespace)?,
    };
    if !matches!(view.entity(&parent), Some((GROUP_KIND, _))) {
        return Err(TreeError::BadReference(format!("parent {parent} is not a group of this project")).into());
    }
    let value = point_set_value(&given(o)?);
    let stage = StageListing::read(view, namespace)?.active_stage;
    let imported = opt_uuid(o, "id")?;
    let index = ViewIndex(view);
    let mut ids = IdService::new(namespace, source, &index);
    let id = match imported {
        Some(id) => ids.import_uuid(id),
        None => ids.new_v7(),
    }
    .map_err(TreeError::from)?;
    Ok(TreeEvent::new(
        POINT_SET_CREATED,
        obj([
            ("digest", text(digest_of(&value)?.as_str())),
            ("id", text(&id.to_string())),
            ("name", text(name.as_untrusted_str())),
            ("parent", text(&parent.to_string())),
            ("stage", text(&stage.to_string())),
            ("value", value),
        ]),
    ))
}

// ------------------------------------------------------------------ what the event means

const EVENT_KEYS: [&str; 6] = ["digest", "id", "name", "parent", "stage", "value"];

fn event_body(body: &CValue) -> Result<&BTreeMap<String, CValue>, TreeError> {
    match body {
        CValue::Obj(o) if o.keys().map(String::as_str).eq(EVENT_KEYS) => Ok(o),
        _ => Err(TreeError::Schema(format!("{POINT_SET_CREATED} body must have exactly the keys {EVENT_KEYS:?}"))),
    }
}

/// The digest and the value that a [`POINT_SET_CREATED`] event brings. `schema` when the value is no
/// point set or the digest is not its own.
pub fn value_of(body: &CValue) -> Result<(Digest, &CValue), TreeError> {
    let o = event_body(body)?;
    let value = o.get("value").unwrap_or(&CValue::Null);
    let bad = |e: GivenError| TreeError::Schema(e.to_string());
    points_of(value).map_err(bad)?;
    let digest = digest_of(value).map_err(bad)?;
    if o.get("digest") != Some(&text(digest.as_str())) {
        return Err(TreeError::Schema("the digest is not that of the value".to_string()));
    }
    Ok((digest, value))
}

/// The tree events of a [`POINT_SET_CREATED`] event: the element, and its slot.
fn translate(body: &CValue) -> Result<Vec<TreeEvent>, TreeError> {
    let (digest, _) = value_of(body)?;
    let o = event_body(body)?;
    let get = |k: &str| o.get(k).cloned().unwrap_or(CValue::Null);
    Ok(vec![
        TreeEvent::new(
            ELEMENT_CREATED,
            obj([
                ("id", get("id")),
                ("meta", obj([])),
                ("name", get("name")),
                ("parent", get("parent")),
                ("type", text(POINT_SET_TYPE)),
                ("visible", CValue::Bool(true)),
            ]),
        ),
        TreeEvent::new(
            ELEMENT_SLOT_SET,
            obj([
                ("digest", text(digest.as_str())),
                ("element", get("id")),
                ("stage", get("stage")),
                ("state", text("current")),
            ]),
        ),
    ])
}

/// Registers the element type and the event with the element tree.
pub fn register_types(registry: &mut ElementTypeRegistry) -> Result<(), TreeError> {
    let schema = obj([("type", text("object")), ("description", text("The value of GEO.TYPES.GIVEN."))]);
    registry.register(ElementTypeDef::new(POINT_SET_TYPE, schema, "point_set")?)?;
    registry.register_event(POINT_SET_CREATED, translate)
}

// ------------------------------------------------------------------ bus

/// The handler of `geo.create_point_set@1`.
pub struct CreatePointSet {
    namespace: Uuid,
    source: SharedSource,
}

impl fmt::Debug for CreatePointSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CreatePointSet").field("namespace", &self.namespace).finish_non_exhaustive()
    }
}

fn result_of(body: &CValue) -> Result<CValue, BusError> {
    let o = event_body(body).map_err(|e| to_bus_error(&e))?;
    let count = match o.get("value") {
        Some(CValue::Obj(v)) => match v.get("points") {
            Some(CValue::Arr(p)) => p.len(),
            _ => 0,
        },
        _ => 0,
    };
    let get = |k: &str| o.get(k).cloned().unwrap_or(CValue::Null);
    // At most MAX_GIVEN_POINTS, so exact.
    Ok(obj([("digest", get("digest")), ("element", get("id")), ("points", CValue::Num(count as f64))]))
}

impl Handler for CreatePointSet {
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
        let made =
            create_point_set(&BusView(view), params.value(), self.namespace, &mut *source).map_err(BusError::from)?;
        let result = result_of(&made.body)?;
        Ok((vec![Event::new(EventType::new(&made.event_type)?, made.body)], Some(result)))
    }
}

/// Registers the handler with its definition.
pub fn register(set: &mut HandlerSet, namespace: Uuid, source: &SharedSource) -> Result<(), BusError> {
    let defs = command_defs().map_err(|e| {
        BusError::Internal(InternalReason::InvariantViolated, Detail::new(&format!("point set definition: {e}")))
    })?;
    for def in defs {
        set.register(def, Box::new(CreatePointSet { namespace, source: Arc::clone(source) }))?;
    }
    Ok(())
}

/// The definition of `geo.create_point_set@1`.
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
    let length = obj([("type", text("number")), ("x-quantity", text("length")), ("x-unit", text("m"))]);
    let point = obj([
        ("type", text("array")),
        ("items", length),
        ("minItems", CValue::Num(3.0)),
        ("maxItems", CValue::Num(3.0)),
    ]);
    let points = obj([
        ("type", text("array")),
        ("items", point),
        ("minItems", CValue::Num(1.0)),
        ("maxItems", CValue::Num(MAX_GIVEN_POINTS as f64)),
        ("description", text("The points as [x, y, z] in metres. Give either this or coordinates.")),
    ]);
    let units: Vec<&str> = LengthUnit::ALL.into_iter().map(LengthUnit::symbol).collect();
    let call = object(
        &["name"],
        obj([
            (
                "coordinates",
                obj([
                    ("type", text("string")),
                    ("maxLength", CValue::Num(MAX_COORDINATES_BYTES as f64)),
                    (
                        "description",
                        text(
                            "The points as text: one per line or semicolon, each x y z with blanks between them, \
                             decimals with a point, all in unit. Example: 0 0 0.012; 50 0 0.009",
                        ),
                    ),
                ]),
            ),
            ("id", id("Imported ID, kept unchanged; omit it to get a new UUIDv7.")),
            (
                "name",
                obj([
                    ("type", text("string")),
                    ("x-untrusted", CValue::Bool(true)),
                    (
                        "description",
                        text("Untrusted name, 0 to 256 characters, no control or bidi control, NFC (else validation/name). Need not be unique."),
                    ),
                ]),
            ),
            ("parent", id("Parent group UUID; the root group if omitted.")),
            ("points", points),
            (
                "unit",
                obj([
                    ("type", text("string")),
                    ("enum", strs(&units)),
                    ("description", text("The unit of coordinates. Not used with points.")),
                ]),
            ),
        ]),
    );
    let result = object(
        &["digest", "element", "points"],
        obj([
            ("digest", described("string", "The digest of the value.")),
            ("element", id("The new element's ID.")),
            ("points", described("integer", "How many points it has.")),
        ]),
    );
    Ok(vec![CommandDef::from_value(obj([
        ("id", text(CREATE_POINT_SET)),
        ("major", CValue::Num(1.0)),
        ("title", text("Create point set")),
        (
            "description",
            text("Stores up to 10,000 given points, such as probe contacts, as a new element in the active stage."),
        ),
        ("params_schema", call),
        ("result_schema", result),
        ("side_effect", text("W2")),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D0")),
        ("idempotency", text("none")),
        ("fs_effect", text("none")),
        ("undo", text("head_move")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", strs(&[POINT_SET_CREATED])),
        ("algorithms", CValue::Arr(Vec::new())),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text(LIFECYCLE_SINCE))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))?])
}
