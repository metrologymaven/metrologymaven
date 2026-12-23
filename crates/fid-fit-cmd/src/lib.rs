//! The least-squares fits as commands: `fit.ls_point@1`, `fit.ls_line2@1`, `fit.ls_line3@1`,
//! `fit.ls_plane@1`, `fit.ls_circle2@1`, `fit.ls_circle3@1` and `fit.ls_sphere@1`. The cylinder, the
//! cone, the ellipse, the minimum-zone fits and the envelopes are in [`more`], and
//! `fit.reject_outliers@1` in [`reject`], and `fit.select_points@1` in [`select`]. Spec node
//! `KRN.LSQ.CMD` (CONSTITUTION C1: every number comes from the kernel, C3: the journal holds what
//! was computed from what, §8 no panics).
//!
//! The fits are in `fid-fit`, which knows neither the bus nor a project. Here is what a command adds:
//!
//! 1. It finds the element, and the point set that its slot in the active stage names.
//! 2. It runs the fit with the default parameters of the algorithm and the constraints of the call.
//! 3. It gives one [`FEATURE_FITTED`] event: a new element of type `feature.<primitive>` whose value
//!    is the result with everything that it was computed from ([`value_of`]).
//!
//! A dry run does the same and commits nothing.
//!
//! # The value
//!
//! An object with these members. Lengths are in metres, angles in radians.
//!
//! | member | what |
//! |---|---|
//! | `algorithm` | the algorithm ID, `fit.plane.ls@1.0.0` |
//! | `input` | the element and the digest of the point set that was fitted |
//! | `params`, `params_digest` | every parameter of the fit, defaults too, and the digest of them |
//! | `seed` | null: none of these fits draws a random number |
//! | `feature` | `kind` and the numbers of the feature (`fid_fit::contract::FittedFeature`) |
//! | `residuals`, `stats`, `diagnostics` | one residual for each point, in their order, and what follows |
//! | `optimum` | whether the answer is proven to be the best one, in words ([`proof`]) |
//! | `output_digest` | the digest of the exact result, every bit of each number (`contract::encode`) |
//!
//! The numbers of a `line2` and a `circle2` are coordinates in the projection plane, which the call
//! has to name. Their values have two members more:
//!
//! | member | what |
//! |---|---|
//! | `frame` | the `origin` and the unit vectors `u` and `v` of those coordinates (`fid_fit::ls_lin::projection_frame`): `[a, b]` is the point `origin + a u + b v` |
//! | `off_plane` | how far the points lie from that plane, `min` to `max`, positive on the side of `u x v`. The fit does not see these distances, so a wrong plane shows here |
//!
//! The stage is not in the value: the slot of the element has it, and the same fit gives the same
//! digest in every stage. [`shape::check`] says what a value has to look like.

mod axis;
mod chain;
mod curve;
pub mod defs;
mod hold;
pub mod more;
mod outline;
pub mod proof;
pub mod reject;
pub mod rules;
mod search;
pub mod select;
pub mod shape;
mod spline;
mod tangent;

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use fid_bus::error::{BusError, Detail, InternalReason, PreconditionReason, ValidationReason};
use fid_bus::handler::{Event, EventType, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_canon::{to_canonical_bytes, CValue};
use fid_fit::contract::{
    encode, Constraint, Fit, FitError, FitParams, FitResult, Method, PointsView, Primitive, Thresholds, Weights,
};
use fid_fit::{ls_lin, ls_rnd};
use fid_geo_cmd::given::{points_of, POINT_SET_TYPE};
use fid_geo_cmd::valued::{self, Place};
use fid_project::{
    value_digest, ElementTypeDef, ElementTypeRegistry, ObservationSource, StageListing, TreeError, TreeEvent, Uuid,
};
use fid_project_cmd::tree::to_bus_error;
use fid_project_cmd::{BusView, SharedSource};
use fid_solv::nlls;
use fid_types::Digest;

pub use defs::command_defs;

/// The event of every command here.
pub const FEATURE_FITTED: &str = "FeatureFitted";
/// The entity kind of a value in the state view.
pub const FEATURE_VALUE_KIND: &str = "value.feature";

/// One fit that is a command.
#[derive(Clone, Copy)]
pub struct FitCommand {
    pub primitive: Primitive,
    pub method: Method,
    fit: Runner,
    defaults: fn() -> FitParams,
    /// `direction` is a parameter.
    pub direction: bool,
    /// `plane_point` and `plane_normal` are parameters.
    pub plane: bool,
    /// `radius` is a parameter.
    pub radius: bool,
    /// The fit draws random starts, and `seed` is a parameter.
    pub seeded: bool,
    /// `min_coverage` is a parameter.
    pub coverage: bool,
}

/// How a fit is run.
#[derive(Clone, Copy)]
enum Runner {
    Plain(&'static (dyn Fit + Sync)),
    /// With the trust region of an inscribed fit.
    Trust(fn(fid_fit::mic_cirsph::MicParams) -> Box<dyn Fit>),
    /// A slot or a rectangle, with its own options and report.
    Outline,
    /// A tangential plane or line, as the outline fits.
    Tangent,
    /// A given curve that is placed.
    Curve,
    /// A polyline with a given number of vertices.
    Chain,
    /// A smooth curve.
    Spline,
}

impl FitCommand {
    /// `near` is a parameter: about where the axis points.
    pub fn near(&self) -> bool {
        self.primitive == Primitive::Cylinder
            && matches!(
                self.method,
                Method::LeastSquares | Method::MinimumCircumscribed | Method::MaximumInscribed | Method::MinimumZone
            )
    }
}

impl fmt::Debug for FitCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("FitCommand").field(&self.method).field(&self.primitive).finish()
    }
}

fn lin_defaults() -> FitParams {
    FitParams::new(Method::LeastSquares)
}

const fn lin(primitive: Primitive, fit: &'static (dyn Fit + Sync), direction: bool, plane: bool) -> FitCommand {
    FitCommand {
        primitive,
        method: Method::LeastSquares,
        fit: Runner::Plain(fit),
        defaults: lin_defaults,
        direction,
        plane,
        radius: false,
        seeded: false,
        coverage: false,
    }
}

const fn rnd(primitive: Primitive, fit: &'static (dyn Fit + Sync), plane: bool) -> FitCommand {
    FitCommand { defaults: ls_rnd::default_params, radius: true, ..lin(primitive, fit, false, plane) }
}

/// The fits of `KRN.LSQ.CMD`, in the order of the rows of `fid-fit`.
pub const FITS: [FitCommand; 7] = [
    lin(Primitive::Point, &ls_lin::PointLs, false, false),
    lin(Primitive::Line2, &ls_lin::Line2Ls, true, true),
    lin(Primitive::Line3, &ls_lin::Line3Ls, true, false),
    lin(Primitive::Plane, &ls_lin::PlaneLs, true, false),
    rnd(Primitive::Circle2, &ls_rnd::Circle2Ls, true),
    rnd(Primitive::Circle3, &ls_rnd::Circle3Ls, false),
    rnd(Primitive::Sphere, &ls_rnd::SphereLs, false),
];

/// Every fit that is a command.
pub fn commands() -> impl Iterator<Item = &'static FitCommand> {
    FITS.iter().chain(&more::MORE)
}

/// The type of the element that a fit of `p` makes. It starts with `feature.`, so that a parameter
/// with `x-ref: feature` takes it.
pub fn element_type(p: Primitive) -> String {
    format!("feature.{}", p.slug())
}

/// A text as a canonical value.
pub fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

/// An object as a canonical value.
pub fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    CValue::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

/// A number as a canonical value, which has no -0.
pub fn num(x: f64) -> CValue {
    CValue::Num(x + 0.0)
}

/// A list of numbers as a canonical value.
pub fn nums(v: &[f64]) -> CValue {
    CValue::Arr(v.iter().map(|x| num(*x)).collect())
}

/// Counts here are at most the number of points or of steps, so a number holds them exactly.
fn count(n: usize) -> CValue {
    CValue::Num(n as f64)
}

// ------------------------------------------------------------------ refusals

fn schema(m: &str) -> BusError {
    BusError::Validation(ValidationReason::Schema, Detail::new(m))
}

/// A refusal by the state of the project: the points, or an element without any.
fn unmet(m: &str) -> BusError {
    BusError::Precondition(PreconditionReason::False, Detail::new(m))
}

fn internal(m: &str) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(m))
}

/// The bus error of a fit that gives no result: a parameter out of range is a fault of the call, points
/// that do not determine the feature are one of the state, and the rest is a fault of the computation.
pub fn fit_error(e: &FitError) -> BusError {
    let m = format!("{}: {e}", e.code());
    match e {
        FitError::IllConditionedMeasure { measure: "u_axis_rad", .. } => unmet(&format!(
            "{m}: this is the standard uncertainty of the direction of the axis, above {:e} rad for a paraboloid and {:e} rad for a torus the points do not hold it; measure more of the feature, or give what is known of it",
            fid_fit::ls_parab::DEFAULT_MAX_AXIS_U_RAD,
            fid_fit::ls_torus::DEFAULT_MAX_AXIS_U_RAD,
        )),
        FitError::MultiStartFailed { .. } => {
            unmet(&format!("{m}: check any value that was given with the call against the points"))
        }
        FitError::InvalidParams { .. } | FitError::InvalidDirection => schema(&m),
        FitError::NonFinite { .. }
        | FitError::Subnormal { .. }
        | FitError::TooLarge { .. }
        | FitError::TooFewPoints { .. }
        | FitError::Collinear { .. }
        | FitError::Coplanar { .. }
        | FitError::InsufficientCoverage { .. }
        | FitError::IllConditioned { .. }
        | FitError::IllConditionedMeasure { .. }
        | FitError::UnderSampled { .. }
        | FitError::NotOrdered { .. }
        | FitError::IllPosedCone { .. }
        | FitError::ImplausibleFit { .. }
        | FitError::UnboundedEnvelope { .. }
        | FitError::Undefined { .. }
        | FitError::FlaggedFit { .. }
        | FitError::AxisAmbiguous { .. }
        | FitError::NotCertifiable { .. }
        | FitError::AmbiguousCandidate { .. }
        | FitError::NotConverged { .. } => unmet(&m),
        _ => BusError::Internal(InternalReason::HandlerFailed, Detail::new(&m)),
    }
}

// ------------------------------------------------------------------ parameters

fn vector(o: &BTreeMap<String, CValue>, key: &str) -> Result<Option<[f64; 3]>, BusError> {
    let bad = || schema(&format!("{key} must be three numbers"));
    match o.get(key) {
        None | Some(CValue::Null) => Ok(None),
        Some(CValue::Arr(v)) => match v[..] {
            [CValue::Num(x), CValue::Num(y), CValue::Num(z)] => Ok(Some([x, y, z])),
            _ => Err(bad()),
        },
        Some(_) => Err(bad()),
    }
}

/// The parameters of the fit: its defaults with the constraints of the call.
fn fit_params(c: &FitCommand, o: &BTreeMap<String, CValue>) -> Result<FitParams, BusError> {
    let mut params = (c.defaults)();
    if c.direction {
        params.constraints.extend(vector(o, "direction")?.map(Constraint::FixedAxisDirection));
    }
    if let Some(near) = vector(o, "near")? {
        if !c.near() {
            return Err(schema("near is only for a cylinder, and not for a tangential one"));
        }
        if c.direction && !matches!(o.get("direction"), None | Some(CValue::Null)) {
            return Err(schema("direction holds the axis, so near must not be given with it"));
        }
        params.constraints.push(Constraint::NearAxisDirection(near));
    }
    if c.may_plane() {
        if let Some(n) = vector(o, "plane_normal")? {
            let p = vector(o, "plane_point")?.unwrap_or([0.0; 3]);
            params.constraints.push(Constraint::ProjectionPlane { p, n });
        }
    }
    if c.plane {
        // A plane that nobody named would give a wrong circle without a word. Without a point of it
        // `rules::level` puts it at the height of the points.
        let n = vector(o, "plane_normal")?.ok_or_else(|| schema("plane_normal must be given"))?;
        let p = vector(o, "plane_point")?.unwrap_or([0.0; 3]);
        params.constraints.push(Constraint::ProjectionPlane { p, n });
    }
    match o.get("radius") {
        None | Some(CValue::Null) => {}
        Some(CValue::Num(r)) if c.radius => params.constraints.push(Constraint::FixedRadius(*r)),
        Some(_) => return Err(schema("radius must be a number")),
    }
    Ok(params)
}

/// Every parameter of the fit. The two patterns name each field, so that a new one cannot go missing.
pub fn params_value(p: &FitParams) -> CValue {
    let FitParams { method, constraints: given, thresholds, weights, nlls } = p;
    let Thresholds { rank_tol, min_coverage, eig_ratio_max, planarity_ratio_min, cond_max } = thresholds;
    let mut constraints = BTreeMap::new();
    for c in given {
        let (key, value) = match c {
            Constraint::FixedRadius(r) => ("radius", num(*r)),
            Constraint::FixedAxisDirection(d) => ("direction", nums(d)),
            Constraint::NearAxisDirection(d) => ("near", nums(d)),
            Constraint::ProjectionPlane { p, n } => ("plane", obj([("normal", nums(n)), ("point", nums(p))])),
        };
        constraints.insert(key.to_string(), value);
    }
    let step = match nlls.method {
        nlls::Method::GaussNewton => "gauss_newton",
        nlls::Method::LevenbergMarquardt => "levenberg_marquardt",
    };
    obj([
        ("constraints", CValue::Obj(constraints)),
        ("method", text(method.slug())),
        (
            "nlls",
            obj([
                ("cond_limit", num(nlls.cond_limit)),
                ("lm_tau", num(nlls.lm_tau)),
                ("max_iter", count(nlls.max_iter)),
                ("method", text(step)),
                ("rank_tol", num(nlls.rank_tol)),
                ("tol_cost", num(nlls.tol_cost)),
                ("tol_grad", num(nlls.tol_grad)),
                ("tol_step", num(nlls.tol_step)),
            ]),
        ),
        (
            "thresholds",
            obj([
                ("cond_max", num(*cond_max)),
                ("eig_ratio_max", num(*eig_ratio_max)),
                ("min_coverage", num(*min_coverage)),
                ("planarity_ratio_min", num(*planarity_ratio_min)),
                ("rank_tol", num(*rank_tol)),
            ]),
        ),
        (
            "weights",
            match weights {
                Weights::Uniform => text("uniform"),
                Weights::PerPoint(w) => nums(w),
            },
        ),
    ])
}

// ------------------------------------------------------------------ the value

fn digest_of(v: &CValue) -> Result<Digest, BusError> {
    let bytes = to_canonical_bytes(v).map_err(|e| internal(&format!("the value is not canonical: {e}")))?;
    Ok(value_digest(&bytes))
}

/// What a fit says beside its feature, as members of a value: `diagnostics`, `residuals` and `stats`.
/// [`shape::check_fit`] checks them.
pub fn fit_members(r: &FitResult) -> [(&'static str, CValue); 3] {
    let (s, d) = (&r.stats, &r.diagnostics);
    [
        (
            "diagnostics",
            obj([
                ("cond", num(d.cond)),
                ("grad_norm", num(d.grad_norm)),
                ("iterations", count(d.iterations)),
                ("rank", count(d.rank)),
                ("stop", text(d.stop.as_str())),
            ]),
        ),
        ("residuals", nums(&r.residuals)),
        (
            "stats",
            obj([
                ("max", num(s.max)),
                ("mean", num(s.mean)),
                ("min", num(s.min)),
                ("n", count(s.n)),
                ("rms", num(s.rms)),
                ("std_dev", num(s.std_dev)),
            ]),
        ),
    ]
}

fn result_value(
    c: &FitCommand,
    pts: &PointsView<'_>,
    found: &more::Found,
    (params, extra, o): (&FitParams, &more::Extra, &BTreeMap<String, CValue>),
    element: &Uuid,
    input: &Digest,
) -> Result<CValue, BusError> {
    let rules = rules::value(o, params);
    let r = &found.result;
    let no_form = || internal("a fit gave a feature that no command here makes");
    let exact = encode(r).map_err(|e| fit_error(&e))?;
    let mut projection = Vec::new();
    if params.constraints.iter().any(|c| matches!(c, Constraint::ProjectionPlane { .. })) {
        let (origin, u, v) = ls_lin::projection_frame(params).map_err(|e| fit_error(&e))?;
        projection.push(("frame", obj([("origin", nums(&origin)), ("u", nums(&u)), ("v", nums(&v))])));
        let (min, max) = ls_lin::off_plane(pts, params).map_err(|e| fit_error(&e))?;
        projection.push(("off_plane", obj([("max", num(max)), ("min", num(min))])));
    }
    let mut params = params_value(params);
    extra.add_params(c, &mut params);
    let mut value = obj([
        ("algorithm", text(&r.algorithm.to_string())),
        ("feature", shape::feature_value(&r.feature).ok_or_else(no_form)?),
        ("input", obj([("digest", text(input.as_str())), ("element", text(&element.to_string()))])),
        ("output_digest", text(value_digest(&exact).as_str())),
        ("params_digest", text(digest_of(&params)?.as_str())),
        ("params", params),
        (rules::KEY, rules),
        ("seed", extra.seed_value()),
    ]);
    if let CValue::Obj(o) = &mut value {
        o.extend(
            projection
                .into_iter()
                .chain(fit_members(r))
                .chain(more::members(c, found).ok_or_else(no_form)?)
                .chain(found.hold.iter().cloned())
                .map(|(k, v)| (k.to_string(), v)),
        );
    }
    Ok(value)
}

// ------------------------------------------------------------------ the command

/// Why [`fit_points`] gave no value.
#[derive(Debug, Clone, PartialEq)]
pub enum PointsError {
    /// The fit itself refused, for example too few points.
    Fit(Box<FitError>),
    /// A parameter of the call is wrong, or the result has no value form.
    Call(BusError),
}

impl From<PointsError> for BusError {
    fn from(e: PointsError) -> BusError {
        match e {
            PointsError::Fit(e) => fit_error(&e),
            PointsError::Call(e) => e,
        }
    }
}

/// The computation of the command `c` on points another element holds, for example a cloud slice
/// (SCAN.SECT.SLICE): the same parameters, fit and value as [`run_fit`], which calls it. `element`
/// and `input` are recorded as what was fitted.
pub fn fit_points(
    c: &FitCommand,
    points: &[[f64; 3]],
    call: &CValue,
    element: &Uuid,
    input: &Digest,
) -> Result<CValue, PointsError> {
    let CValue::Obj(o) = call else { return Err(PointsError::Call(schema("parameters must be an object"))) };
    let mut params = fit_params(c, o).map_err(PointsError::Call)?;
    let extra = more::read(c, o, &mut params).map_err(PointsError::Call)?;
    let xyz: Vec<f64> = points.iter().flatten().copied().collect();
    let pts = PointsView::new(&xyz, None).map_err(|e| PointsError::Fit(Box::new(e)))?;
    rules::level(o, &mut params, &pts).map_err(PointsError::Fit)?;
    let found = c.run(&pts, &params, &extra).map_err(|e| PointsError::Fit(Box::new(e)))?;
    result_value(c, &pts, &found, (&params, &extra, o), element, input).map_err(PointsError::Call)
}

/// Runs one fit on the state `view`: the event of the new element (REQ-KRN.LSQ.CMD-001 to -004).
pub fn run_fit(
    c: &FitCommand,
    view: &dyn StateView,
    call: &CValue,
    namespace: Uuid,
    source: &mut dyn ObservationSource,
) -> Result<TreeEvent, BusError> {
    let made = run_until(c, view, call, namespace, source, &|| false)?;
    made.ok_or_else(|| internal("a fit was cancelled that nobody can cancel"))
}

/// [`run_fit`] that ends early with `None` soon after `cancelled` says so.
pub fn run_until(
    c: &FitCommand,
    view: &dyn StateView,
    call: &CValue,
    namespace: Uuid,
    source: &mut dyn ObservationSource,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Option<TreeEvent>, BusError> {
    run_with(c, None, view, members_of(call)?, (namespace, source), cancelled)
}

/// Runs the fit that `call` names under its outlier policy ([`reject`]); `None` when `cancelled` said so.
pub fn run_rejecting(
    view: &dyn StateView,
    call: &CValue,
    namespace: Uuid,
    source: &mut dyn ObservationSource,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Option<TreeEvent>, BusError> {
    let o = members_of(call)?;
    let (c, rejection) = reject::read(o)?;
    run_with(c, Some(&rejection), view, o, (namespace, source), cancelled)
}

fn members_of(call: &CValue) -> Result<&BTreeMap<String, CValue>, BusError> {
    match call {
        CValue::Obj(o) => Ok(o),
        _ => Err(schema("parameters must be an object")),
    }
}

fn run_with(
    c: &FitCommand,
    rejection: Option<&reject::Rejection>,
    view: &dyn StateView,
    o: &BTreeMap<String, CValue>,
    (namespace, source): (Uuid, &mut dyn ObservationSource),
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Option<TreeEvent>, BusError> {
    let Some(CValue::Str(element)) = o.get("element") else { return Err(schema("element must be a UUID")) };
    let element = Uuid::parse(element).map_err(|_| schema("element must be a UUID"))?;
    let mut params = fit_params(c, o)?;
    let mut extra = more::read(c, o, &mut params)?;
    let tree_error = |e: TreeError| to_bus_error(&e);

    let stage = StageListing::read(&BusView(view), namespace).map_err(tree_error)?.active_stage;
    if c.curve() {
        extra.curve = Some(curve::Profile::read(view, o, &stage)?);
    }
    let (input, value) = valued::current_value(view, &element, POINT_SET_TYPE, &stage)?;
    let points = points_of(value).map_err(|e| internal(&e.to_string()))?;
    let xyz: Vec<f64> = points.iter().flatten().copied().collect();
    let pts = PointsView::new(&xyz, None).map_err(|e| fit_error(&e))?.asking(cancelled);
    rules::level(o, &mut params, &pts).map_err(|e| fit_error(&e))?;
    let (found, rejected) = match rejection {
        None => match c.run(&pts, &params, &extra) {
            Err(FitError::Cancelled) => return Ok(None),
            made => (made.map_err(|e| fit_error(&e))?, None),
        },
        // Under a policy the points of the last round decide, and the bound is not wired to them.
        Some(_) if extra.axis.is_some() => {
            return Err(schema("axis_bound and projected_zone are not for a fit with an outlier policy"))
        }
        Some(r) => match r.run(c, &pts, &params, &extra, cancelled)? {
            Some((found, v)) => (found, Some(v)),
            None => return Ok(None),
        },
    };
    let mut value = result_value(c, &pts, &found, (&params, &extra, o), &element, &input)?;
    if let (CValue::Obj(all), Some(v)) = (&mut value, rejected) {
        all.insert("rejection".to_string(), v);
    }
    if let CValue::Obj(all) = &mut value {
        let words = proof::words(all);
        all.insert("optimum".to_string(), words);
    }

    let place = Place::of_call(&BusView(view), o, stage, namespace, source).map_err(tree_error)?;
    place.event(FEATURE_FITTED, value).map(Some).map_err(tree_error)
}

// ------------------------------------------------------------------ what the event means

/// The digest and the value that a [`FEATURE_FITTED`] event brings. `schema` when the digest is not
/// that of the value, or when the value is not that of one of the features here ([`shape::check`]).
pub fn value_of(body: &CValue) -> Result<(Digest, &CValue), TreeError> {
    let (digest, value) = valued::read(FEATURE_FITTED, body)?;
    shape::check(value)?;
    Ok((digest, value))
}

fn translate(body: &CValue) -> Result<Vec<TreeEvent>, TreeError> {
    let (_, value) = valued::read(FEATURE_FITTED, body)?;
    valued::tree_events(FEATURE_FITTED, body, &element_type(shape::check(value)?))
}

/// Registers the element types and the event with the element tree.
pub fn register_types(registry: &mut ElementTypeRegistry) -> Result<(), TreeError> {
    let more = [
        Primitive::Cylinder,
        Primitive::Cone,
        Primitive::Ellipse,
        Primitive::Slot,
        Primitive::Rectangle,
        Primitive::Polyline,
        Primitive::Torus,
        Primitive::Paraboloid,
        Primitive::Spline,
    ];
    for p in FITS.iter().map(|c| c.primitive).chain(more) {
        let schema = obj([("type", text("object")), ("description", text("The value of KRN.LSQ.CMD."))]);
        registry.register(ElementTypeDef::new(&element_type(p), schema, p.slug())?)?;
    }
    registry.register_event(FEATURE_FITTED, translate)?;
    select::register_types(registry)
}

// ------------------------------------------------------------------ bus

/// The handler of one fit command, or of `fit.reject_outliers@1` when it has none.
pub struct FitHandler {
    command: Option<FitCommand>,
    namespace: Uuid,
    source: SharedSource,
}

impl fmt::Debug for FitHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FitHandler").field("command", &self.command).finish_non_exhaustive()
    }
}

/// What a person must not miss in the value of a fit: that it is not proven to be the best one, that its plane does not
/// suit the points, and that an older version made it and did not look at something.
pub fn warnings(value: &BTreeMap<String, CValue>) -> Vec<String> {
    let doubt = hold::range(value).or_else(|| proof::warning(value));
    doubt.into_iter().chain(hold::remarks(value)).chain(rules::remarks(value)).collect()
}

/// The result of the command: the value without the residuals and the parameters, which can be long
/// and stand in the project.
fn result_of(body: &CValue) -> Result<CValue, BusError> {
    let (digest, value) = value_of(body).map_err(|e| to_bus_error(&e))?;
    let (CValue::Obj(body), CValue::Obj(value)) = (body, value) else { return Err(internal("not an object")) };
    let get = |o: &BTreeMap<String, CValue>, k: &str| o.get(k).cloned().unwrap_or(CValue::Null);
    let mut out = BTreeMap::new();
    for k in ["algorithm", "diagnostics", "feature", "output_digest", "stats"] {
        out.insert(k.to_string(), get(value, k));
    }
    for k in [
        "axis_bound",
        "certificate",
        "chain",
        "curve",
        "frame",
        "local_optimum_only",
        "off_plane",
        "outline",
        "place",
        "search",
        "tangent",
        "zone_width",
    ] {
        if let Some(v) = value.get(k) {
            out.insert(k.to_string(), v.clone());
        }
    }
    if let Some(CValue::Obj(r)) = value.get("rejection") {
        out.insert("rejection".to_string(), reject::shown(r));
    }
    out.insert("optimum".to_string(), proof::words(value));
    let said = warnings(value);
    if !said.is_empty() {
        out.insert("warnings".to_string(), CValue::Arr(said.iter().map(|w| text(w)).collect()));
    }
    out.insert("digest".to_string(), text(digest.as_str()));
    out.insert("element".to_string(), get(body, "id"));
    Ok(CValue::Obj(out))
}

impl Handler for FitHandler {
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
        let mut source = fid_project_cmd::lock_source(&self.source);
        let cancelled = || ctx.cancel().is_cancelled();
        let made = match &self.command {
            Some(c) => run_until(c, view, params.value(), self.namespace, &mut *source, &cancelled)?,
            None => run_rejecting(view, params.value(), self.namespace, &mut *source, &cancelled)?,
        }
        .ok_or(HandlerError::Cancelled)?;
        let result = result_of(&made.body)?;
        Ok((vec![Event::new(EventType::new(&made.event_type)?, made.body)], Some(result)))
    }
}

/// Registers every command with its handler.
pub fn register(set: &mut HandlerSet, namespace: Uuid, source: &SharedSource) -> Result<(), BusError> {
    let defs = command_defs().map_err(|e| internal(&format!("fit definitions: {e}")))?;
    // After the fits comes the definition of `fit.reject_outliers@1`, and the last one is that of [`select`].
    for (command, def) in commands().copied().map(Some).chain([None]).zip(defs) {
        set.register(def, Box::new(FitHandler { command, namespace, source: Arc::clone(source) }))?;
    }
    select::register(set, namespace, source)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use fid_fit::contract::NotConvergedReason;

    /// REQ-005: whose fault a refusal is.
    #[test]
    fn each_fit_error_has_its_class() {
        let reason = NotConvergedReason::MaxIter;
        for (e, code, class) in [
            (FitError::InvalidDirection, "invalid_direction", "schema"),
            (FitError::InvalidParams { field: "x" }, "invalid_params", "schema"),
            (FitError::NonFinite { index: 0 }, "non_finite", "false"),
            (FitError::Subnormal { index: 0 }, "subnormal", "false"),
            (FitError::TooLarge { n: 2, max: 1 }, "too_large", "false"),
            (FitError::TooFewPoints { n: 1, need: 2 }, "too_few_points", "false"),
            (FitError::Collinear { n: 3, rank: 1, cond: 1e20 }, "collinear", "false"),
            (FitError::Coplanar { n: 4, rank: 2, cond: 1e20 }, "coplanar", "false"),
            (FitError::InsufficientCoverage { n: 4, coverage: 0.1, need: 0.5 }, "insufficient_coverage", "false"),
            (FitError::IllConditioned { cond: None }, "ill_conditioned", "false"),
            (FitError::UnderSampled { segment: 1, required: 3, actual: 0 }, "under_sampled", "false"),
            (FitError::NotOrdered { index: 7 }, "not_ordered", "false"),
            (FitError::NotConverged { iterations: 200, reason, last: None }, "not_converged", "false"),
            (FitError::BadLength { len: 2 }, "bad_length", "handler_failed"),
            (FitError::SeqFailed { cause: "cert", starts: 1 }, "solver", "handler_failed"),
        ] {
            let b = fit_error(&e);
            assert_eq!(b.reason(), class, "{code}");
            assert!(b.detail().as_untrusted_str().starts_with(&format!("{code}: ")), "{b:?}");
        }
    }
}
