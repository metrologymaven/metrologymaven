//! Uncertainty Models made from the fitted features of a project. Spec nodes `UNC.MODEL.CONTRIB.FEAT`:
//! `unc.derive_circle_model@1`, the model of the diameter of a least-squares circle, and `UNC.MODEL.CONTRIB.PAIR`: the
//! models of a distance and of an angle between two features ([`pair`]). `UNC.INST.MPE.CMM.MODEL` makes one from the datasheet of a CMM ([`cmm`]).
//! `UNC.XFM.PLACE` makes one of a deviation at one place of a scan ([`place`]).
//! `UNC.PROP.STACK` adds up a chain of tolerances ([`stack`]).
//!
//! A person names the circle and gives the standard uncertainty of one point. The rest is in the project: the points
//! that the circle was fitted to. `fid_kunc::contrib::circle` works out how their errors reach the diameter. The answer
//! is the text of a model for `unc.create_model@1` with the map for `unc.bind_model@1`; nothing is stored.
//!
//! What a model cannot know is said and not assumed in silence: the errors of the points count as independent unless the
//! caller gives a part that they share ([`INDEPENDENT`]), nothing but the points is in the model ([`ONLY_POINTS`]), and
//! points that scatter more than the given uncertainty explains are named ([`Answer::doubts`]).

pub mod cmm;
mod def;
pub mod pair;
pub mod place;
pub mod stack;
mod sum;

use std::collections::BTreeMap;

use fid_bus::error::{BusError, Detail, InternalReason, PreconditionReason, ValidationReason};
use fid_bus::handler::{EntityId, Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_canon::CValue;
use fid_fit::contract::{AlgorithmId, Constraint, FitParams, FittedFeature, Method, Primitive};
use fid_fit::ls_lin::projection_frame;
use fid_fit_cmd::{element_type, num, obj, shape, text};
use fid_geo_cmd::given::points_of;
use fid_geo_cmd::valued;
use fid_kunc::contrib::circle::{arrangement, follows_straight, scatters_more, Arrangement, CircleError, Plane};
use fid_kunc::dist::UnitCode;
use fid_kunc::model::UncertaintyModel;
use fid_project::{StageListing, Uuid};
use fid_project_cmd::BusView;

use cmm::{derive_cmm_model, DERIVE_CMM_MODEL};
pub use def::command_defs;
use pair::{derive_angle_model, derive_distance_model, DERIVE_ANGLE_MODEL, DERIVE_DISTANCE_MODEL};
use place::{derive_place_model, DERIVE_PLACE_MODEL};
use stack::{compute_stack, COMPUTE_STACK};
use sum::{Named, Part};

/// The command.
pub const DERIVE_CIRCLE_MODEL: &str = "unc.derive_circle_model@1";
/// The input for the independent errors of the points, which gets the measured value.
pub const POINTS: &str = "points";
/// The input for the error that all points share.
pub const COMMON: &str = "common";
/// The version of a model if the call gives none.
pub const DEFAULT_SEMVER: &str = "1.0.0";

/// Said if no shared part is given.
pub const INDEPENDENT: &str = "The errors of the points are taken as independent of each other. Points close together, or measured one after the other with the same probe, often share a part of their error, and then this uncertainty is too small. Give that part as u_common.";
/// Said if a shared part is given.
pub const SHARED: &str = "Every point has the same shared error u_common, outwards or inwards for all of them, and besides it an error of its own with u_point that is independent of the others. u_point must not contain the shared part again.";
/// Said always.
pub const ONLY_POINTS: &str = "Only the errors of the points are in this model. The temperature, the size of the stylus and the form of the part between the points are not.";

fn schema(m: &str) -> BusError {
    BusError::Validation(ValidationReason::Schema, Detail::new(m))
}

fn unmet(m: &str) -> BusError {
    BusError::Precondition(PreconditionReason::False, Detail::new(m))
}

fn internal(m: &str) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(m))
}

fn member<'v>(v: &'v CValue, path: &[&str]) -> Option<&'v CValue> {
    path.iter().try_fold(v, |v, key| if let CValue::Obj(o) = v { o.get(*key) } else { None })
}

/// What a call asks for.
#[derive(Debug, Clone, PartialEq)]
struct Asked {
    element: Uuid,
    name: String,
    semver: String,
    u_point: f64,
    u_common: Option<f64>,
}

impl Asked {
    fn read(params: &CValue) -> Result<Asked, BusError> {
        let said = |key: &str| match member(params, &[key]) {
            Some(CValue::Str(s)) => Ok(Some(s.clone())),
            None | Some(CValue::Null) => Ok(None),
            Some(_) => Err(schema(&format!("{key} must be a text"))),
        };
        let uncertainty = |key: &str| match member(params, &[key]) {
            Some(CValue::Num(u)) if u.is_finite() && *u > 0.0 => Ok(Some(*u)),
            None | Some(CValue::Null) => Ok(None),
            Some(_) => Err(schema(&format!("bad_uncertainty: {key} must be a length greater than zero"))),
        };
        let element =
            said("element")?.and_then(|s| Uuid::parse(&s).ok()).ok_or_else(|| schema("element must be a UUID"))?;
        let u_point = uncertainty("u_point")?
            .ok_or_else(|| schema("bad_uncertainty: u_point, the standard uncertainty of one point, must be given"))?;
        Ok(Asked {
            element,
            name: said("name")?.ok_or_else(|| schema("name must be given"))?,
            semver: said("semver")?.unwrap_or_else(|| DEFAULT_SEMVER.to_owned()),
            u_point,
            u_common: uncertainty("u_common")?,
        })
    }
}

/// A fitted circle with its points.
#[derive(Debug, Clone, PartialEq)]
struct Circle {
    /// The digest of the value of the feature.
    digest: String,
    points: Vec<[f64; 3]>,
    plane: Plane,
    centre: [f64; 2],
    radius: f64,
}

impl Circle {
    /// The circle `element` in the active stage, if a least-squares diameter of all its points is what it has.
    fn of(view: &dyn StateView, element: &Uuid, namespace: Uuid) -> Result<Circle, BusError> {
        let tree = |e: fid_project::TreeError| fid_project_cmd::tree::to_bus_error(&e);
        let stage = StageListing::read(&BusView(view), namespace).map_err(tree)?.active_stage;
        let kind = view.entity(&EntityId::new(&element.to_string())?).map(|e| e.kind.to_owned());
        let types = [Primitive::Circle2, Primitive::Circle3].map(element_type);
        let Some(kind) = kind.filter(|k| types.contains(k)) else {
            let m = format!("not_a_circle: {element} is not a fitted circle of this project");
            return Err(BusError::Validation(ValidationReason::BadReference, Detail::new(&m)));
        };
        let (digest, value) = valued::current_value(view, element, &kind, &stage)?;
        let algorithm = match member(value, &["algorithm"]) {
            Some(CValue::Str(a)) => a.as_str(),
            _ => "",
        };
        // A constructed circle has the algorithm of its construction.
        let made = AlgorithmId::parse(algorithm).map_err(|_| internal("the algorithm of the circle"))?;
        if (made.module.as_str(), made.method.as_str()) != ("fit", "ls") {
            return Err(unmet(&format!(
                "not_least_squares: the circle comes from {algorithm}; only the diameter of a least-squares circle follows \
                 from its points in a straight line"
            )));
        }
        shape::check(value).map_err(tree)?;
        if member(value, &["params", "constraints", "radius"]).is_some() {
            return Err(unmet(
                "fixed_radius: the circle was fitted with a given radius, so its points do not decide it",
            ));
        }
        if member(value, &["params", "weights"]) != Some(&text("uniform")) {
            return Err(unmet("weighted: the points of the circle do not count alike"));
        }
        let points = Circle::points(view, value)?;
        if !matches!(member(value, &["residuals"]), Some(CValue::Arr(r)) if r.len() == points.len()) {
            return Err(unmet(
                "points_left_out: the circle was fitted without some of its points, and which ones depends on the \
                 errors that the model is about; fit all points, or the ones to keep as a point set of their own",
            ));
        }

        let feature = shape::feature_of(member(value, &["feature"])).map_err(tree)?;
        let (plane, centre, radius) = match feature {
            FittedFeature::Circle2 { c, r } => {
                let Some(CValue::Obj(frame)) = member(value, &["frame"]) else { return Err(internal("frame")) };
                let axis = |key: &str| shape::vector::<3>(frame, key).map_err(tree);
                (Plane { origin: axis("origin")?, u: axis("u")?, v: axis("v")? }, c, r)
            }
            FittedFeature::Circle3 { c, n, r } => {
                let mut params = FitParams::new(Method::LeastSquares);
                params.constraints.push(Constraint::ProjectionPlane { p: c, n });
                let (origin, u, v) = projection_frame(&params).map_err(|e| fid_fit_cmd::fit_error(&e))?;
                (Plane { origin, u, v }, [0.0; 2], r)
            }
            _ => return Err(internal("a circle that is none")),
        };
        Ok(Circle { digest: digest.as_str().to_owned(), points, plane, centre, radius })
    }

    /// The points that the circle was fitted to, by their digest: the element can have others by now.
    fn points(view: &dyn StateView, value: &CValue) -> Result<Vec<[f64; 3]>, BusError> {
        let Some(CValue::Str(digest)) = member(value, &["input", "digest"]) else { return Err(internal("input")) };
        let stored = view.entity(&EntityId::new(digest)?).map(|e| e.body);
        let stored = stored.ok_or_else(|| internal("the project does not hold the points of the circle"))?;
        points_of(stored).map_err(|e| internal(&e.to_string()))
    }
}

/// The answer of the command.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    /// The model.
    pub model: UncertaintyModel,
    /// How many points the circle has.
    pub points: usize,
    /// What they say.
    pub arrangement: Arrangement,
    /// The standard uncertainty of the diameter that the model gives.
    pub u_diameter: f64,
    /// What the model takes for granted.
    pub assumptions: Vec<&'static str>,
    /// What speaks against the given uncertainty.
    pub doubts: Vec<String>,
    shared: bool,
}

impl Answer {
    fn to_value(&self) -> Result<CValue, BusError> {
        let model = String::from_utf8(self.model.canonical_json().to_vec()).map_err(|_| internal("the model"))?;
        let list = |items: Vec<CValue>| CValue::Arr(items);
        let mut map = vec![text(&format!("{POINTS}:value"))];
        if self.shared {
            map.push(text(&format!("{COMMON}:model")));
        }
        let mut out = obj([
            ("assumptions", list(self.assumptions.iter().map(|a| text(a)).collect())),
            ("doubts", list(self.doubts.iter().map(|d| text(d)).collect())),
            ("factor", num(self.arrangement.factor)),
            ("interpretation", text("provisional")),
            ("largest_gap", num(self.arrangement.largest_gap)),
            ("map", list(map)),
            ("model", text(&model)),
            ("model_digest", text(self.model.digest().as_str())),
            ("points", num(self.points as f64)),
            ("reference", text(&format!("{}#{}", self.model.id(), self.model.digest()))),
            ("u_diameter", num(self.u_diameter)),
        ]);
        if let CValue::Obj(o) = &mut out {
            for (key, s) in [("out_of_plane", self.arrangement.out_of_plane), ("scatter", self.arrangement.scatter)] {
                o.extend(s.map(|s| (key.to_owned(), num(s))));
            }
        }
        Ok(out)
    }
}

/// What a refusal by the kernel is: the points, not the call.
fn circle_error(e: CircleError) -> BusError {
    match e {
        CircleError::Params(why) => unmet(&format!("undetermined: {why}")),
        e => BusError::Internal(InternalReason::HandlerFailed, Detail::new(e.code())),
    }
}

/// Where the model came from: the digest of this stands in it as the source of its inputs.
fn basis(asked: &Asked, circle: &Circle, a: &Arrangement) -> CValue {
    let mut out = BTreeMap::from([
        ("command".to_owned(), text(DERIVE_CIRCLE_MODEL)),
        ("element".to_owned(), text(&asked.element.to_string())),
        ("factor".to_owned(), num(a.factor)),
        ("feature_digest".to_owned(), text(&circle.digest)),
        ("u_point".to_owned(), num(asked.u_point)),
    ]);
    if let Some(u) = asked.u_common {
        out.insert("u_common".to_owned(), num(u));
    }
    CValue::Obj(out)
}

/// `y = points + 2 common`, with the measured value as the mean of `points`.
fn model(asked: &Asked, author: &str, source: &CValue, u_points: f64) -> Result<UncertaintyModel, BusError> {
    let part = |id, u, factor| Part { id, kind: "length", u, unit: UnitCode::Metre, factor };
    let mut parts = vec![part(POINTS, u_points, 1.0)];
    parts.extend(asked.u_common.map(|u| part(COMMON, u, 2.0)));
    let named = Named { name: &asked.name, semver: &asked.semver, author, source, operator: "diameter" };
    sum::model(&named, &parts, UnitCode::Metre, 0.0)
}

/// The model for the circle that `params` names in the state `view`, made for a caller of the kind `author`.
pub fn derive_circle_model(
    view: &dyn StateView,
    params: &CValue,
    author: &str,
    namespace: Uuid,
) -> Result<Answer, BusError> {
    let asked = Asked::read(params)?;
    let circle = Circle::of(view, &asked.element, namespace)?;
    let points = circle.points.len();
    let a = arrangement(&circle.points, &circle.plane, circle.centre, circle.radius).map_err(circle_error)?;
    let u_points = a.factor * asked.u_point;
    let model = model(&asked, author, &basis(&asked, &circle, &a), u_points)?;
    let common = 2.0 * asked.u_common.unwrap_or(0.0);
    let u_diameter = fid_kunc::contrib::circle::together(u_points, common).map_err(circle_error)?;

    if !follows_straight(asked.u_point, u_points, circle.radius) {
        return Err(unmet(&format!(
            "not_linear: with u_point {:.2e} m the diameter would have a standard uncertainty of about {u_points:.2e} m at \
             a radius of {:.2e} m, and it no longer follows the points in a straight line; measure a larger part of the \
             circle, or check the unit of u_point",
            asked.u_point, circle.radius
        )));
    }

    let mut doubts = Vec::new();
    if let Some(s) = a.out_of_plane {
        if scatters_more(s, asked.u_point, points).map_err(circle_error)? {
            doubts.push(format!(
                "The points lie {s:.2e} m out of the plane of the circle, more than independent errors of {:.2e} m \
                 explain. They may not belong to one circle, and the model does not see it.",
                asked.u_point
            ));
        }
    }
    if let Some(s) = a.scatter {
        if scatters_more(s, asked.u_point, points).map_err(circle_error)? {
            doubts.push(format!(
                "The points scatter by {s:.2e} m about the circle, more than independent errors of {:.2e} m explain. \
                 Either u_point is too small, or the part is not round and the diameter depends on where it was measured.",
                asked.u_point
            ));
        }
    }
    let shared = asked.u_common.is_some();
    let assumptions = vec![if shared { SHARED } else { INDEPENDENT }, ONLY_POINTS];
    Ok(Answer { model, points, arrangement: a, u_diameter, assumptions, doubts, shared })
}

struct Derive {
    command: String,
    namespace: Uuid,
}

impl Handler for Derive {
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
        let author = ctx.principal().kind().as_str();
        let (params, space) = (params.value(), self.namespace);
        let answer = match self.command.as_str() {
            DERIVE_CIRCLE_MODEL => derive_circle_model(view, params, author, space)?.to_value()?,
            DERIVE_DISTANCE_MODEL => derive_distance_model(view, params, author, space)?.to_value()?,
            DERIVE_PLACE_MODEL => derive_place_model(params, author)?.to_value()?,
            COMPUTE_STACK => compute_stack(params, &|| !ctx.cancel().is_cancelled())?,
            DERIVE_CMM_MODEL => {
                let (answer, terms) = derive_cmm_model(params, author)?;
                let mut value = answer.to_value()?;
                if let CValue::Obj(o) = &mut value {
                    o.insert("terms".to_owned(), CValue::Arr(terms.iter().map(|t| text(t)).collect()));
                }
                value
            }
            DERIVE_ANGLE_MODEL => derive_angle_model(view, params, author, space)?.to_value()?,
            _ => return Err(internal("a command of another crate").into()),
        };
        Ok((Vec::new(), Some(answer)))
    }
}

/// Registers the commands with their handler.
pub fn register(set: &mut HandlerSet, namespace: Uuid) -> Result<(), BusError> {
    for def in command_defs().map_err(|e| internal(&format!("fid-unc-fit: {e}")))? {
        let command = format!("{}@{}", def.id, def.major);
        set.register(def, Box::new(Derive { command, namespace }))?;
    }
    Ok(())
}
