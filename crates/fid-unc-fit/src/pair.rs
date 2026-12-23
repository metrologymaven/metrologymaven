//! `unc.derive_distance_model@1` and `unc.derive_angle_model@1`: the Uncertainty Model of the distance or the angle
//! between two features of the project. Spec node `UNC.MODEL.CONTRIB.PAIR`; the numbers are in
//! `fid_kunc::contrib::pair`.
//!
//! The caller states how well each feature is known and how their errors are linked. A correlation that nobody stated is
//! not taken for zero: the call is refused. The same goes for the direction of a plane that is used away from the centre
//! of its points.

use crate::sum::{self, Named, Part};
use crate::{internal, member, schema, unmet, DEFAULT_SEMVER};
use fid_bus::error::{BusError, Detail, ValidationReason};
use fid_bus::handler::{EntityId, StateView};
use fid_canon::CValue;
use fid_fit::contract::{AlgorithmId, FittedFeature};
use fid_fit_cmd::{num, obj, shape, text};
use fid_geo_cmd::valued;
use fid_kunc::contrib::pair::{self, clear_of_zero, follows_its_ends, spread, tilt_is_small};
use fid_kunc::dist::UnitCode;
use fid_kunc::model::UncertaintyModel;
use fid_num::{red, NumError};
use fid_project::{StageListing, Uuid};
use fid_project_cmd::BusView;
use std::f64::consts::FRAC_PI_2;

/// The model of a distance.
pub const DERIVE_DISTANCE_MODEL: &str = "unc.derive_distance_model@1";
/// The model of an angle.
pub const DERIVE_ANGLE_MODEL: &str = "unc.derive_angle_model@1";
/// The input for the first feature, which gets the measured value.
pub const FIRST: &str = "first";
/// The input for the second feature.
pub const SECOND: &str = "second";
/// The input for the direction of a plane.
pub const TILT: &str = "tilt";
/// A lever that is only a rounding, in metres.
const NO_LEVER: f64 = 1e-9;

/// Said if the correlation is zero.
pub const INDEPENDENT: &str = "The errors of the two features are taken as independent of each other, as stated.";
/// Said if it is not.
pub const LINKED: &str = "The errors of the two features have the stated correlation along the line between them, or in the plane of the angle.";
/// Said always.
pub const ONLY_FEATURES: &str = "Only the errors of the two features are in this model. The temperature and other effects on the length between them are not.";
/// Said for a plane with a lever.
pub const CENTRE: &str = "The height of the plane at the centre of its points and its tilt are taken as independent, which holds for a least-squares plane whose points have independent errors of one size. The tilt is taken as independent of the other feature too, whatever correlation is stated.";
/// Said if a tilt was given and does not count.
pub const NO_TILT: &str =
    "The tilt of the plane is not in the model, because the plane is used at the centre of its points, where a small one does not change the distance.";
/// Said of two planes.
pub const AT_FIRST: &str = "The distance is that at the centre of the points of the first plane over the second one. With the planes the other way round it is that at the centre of the other one.";
/// The part of the uncertainty that an unknown place of a circle along its axis may have.
const DEPTH: f64 = 0.1;
/// Two planes farther from parallel than this, in radians, have no distance that a model of it could be about.
const PARALLEL: f64 = 1e-2;
/// Said near a right angle.
pub const THROUGH: &str = "The angle is close to 90 degrees. The model is for a value that passes through 90 degrees and is not folded back below it.";
/// The contradiction of a correlation of zero.
pub const SAME_POINTS: &str = "Both features were fitted to the same points, so their errors are not independent, but the correlation is given as 0.";

type V3 = [f64; 3];

/// What a feature is for a distance or an angle.
#[derive(Debug, Clone, PartialEq)]
struct Side {
    id: Uuid,
    digest: String,
    feature: FittedFeature,
    /// The centre of a circle in a plane, in space.
    centre: Option<V3>,
    /// The axis of a circle in a plane, and how far its points lie from the middle one of their planes at most. The
    /// fit does not see where along its axis the circle is, so its centre is no better known than that.
    depth: Option<(V3, f64)>,
    /// The digest of the points that it was fitted to.
    points: Option<String>,
    /// A least-squares feature of all its points alike.
    plain: bool,
}

pub(crate) fn numeric(e: NumError) -> BusError {
    internal(&e.to_string())
}

impl Side {
    fn of(view: &dyn StateView, id: Uuid, stage: &Uuid) -> Result<Side, BusError> {
        let wrong = |e: fid_project::TreeError| fid_project_cmd::tree::to_bus_error(&e);
        let kind = view.entity(&EntityId::new(&id.to_string())?).map(|e| e.kind.to_owned());
        let Some(kind) = kind.filter(|k| k.starts_with("feature.")) else {
            let m = format!("not_a_feature: {id} is not a feature of this project");
            return Err(BusError::Validation(ValidationReason::BadReference, Detail::new(&m)));
        };
        let (digest, value) = valued::current_value(view, &id, &kind, stage)?;
        let feature = shape::feature_of(member(value, &["feature"])).map_err(wrong)?;
        let mut depth = None;
        let centre = match (&feature, member(value, &["frame"])) {
            (FittedFeature::Circle2 { c: [x, y], .. }, Some(CValue::Obj(frame))) => {
                let axis = |key: &str| shape::vector::<3>(frame, key).map_err(wrong);
                let ([ox, oy, oz], [ux, uy, uz], [vx, vy, vz]) = (axis("origin")?, axis("u")?, axis("v")?);
                // The plane of the fit goes through any point, so the points lie beside it by this much.
                let off = |key: &str| match member(value, &["off_plane", key]) {
                    Some(CValue::Num(x)) => Ok(*x),
                    _ => Err(internal("a circle in a plane that does not say how far its points are from it")),
                };
                let (min, max) = (off("min")?, off("max")?);
                let [wx, wy, wz] = [uy * vz - uz * vy, uz * vx - ux * vz, ux * vy - uy * vx];
                depth = Some(([wx, wy, wz], (max - min) / 2.0));
                let h = min + (max - min) / 2.0;
                Some([ox + x * ux + y * vx + h * wx, oy + x * uy + y * vy + h * wy, oz + x * uz + y * vz + h * wz])
            }
            (FittedFeature::Point { c } | FittedFeature::Circle3 { c, .. } | FittedFeature::Sphere { c, .. }, _) => {
                Some(*c)
            }
            _ => None,
        };
        let algorithm = match member(value, &["algorithm"]) {
            Some(CValue::Str(a)) => AlgorithmId::parse(a).map_err(|_| internal("the algorithm of the feature"))?,
            _ => return Err(internal("a feature without an algorithm")),
        };
        let free = match member(value, &["params", "constraints"]) {
            None => true,
            Some(CValue::Obj(o)) => o.is_empty(),
            Some(CValue::Arr(a)) => a.is_empty(),
            Some(_) => false,
        };
        let least_squares = (algorithm.module.as_str(), algorithm.method.as_str()) == ("fit", "ls");
        let plain = least_squares && free && member(value, &["params", "weights"]) == Some(&text("uniform"));
        let points = match member(value, &["input", "digest"]) {
            Some(CValue::Str(d)) => Some(d.clone()),
            _ => None,
        };
        Ok(Side { id, digest: digest.as_str().to_owned(), feature, centre, depth, points, plain })
    }

    /// The centre of the points and the normal of a plane.
    fn plane(&self) -> Result<Option<(V3, V3)>, BusError> {
        let FittedFeature::Plane { p, n } = &self.feature else { return Ok(None) };
        if self.plain {
            return Ok(Some((*p, *n)));
        }
        Err(unmet(&format!(
            "not_least_squares: the plane {} is not a least-squares plane of points that count alike and without \
             constraints, so the centre of its points is not known",
            self.id
        )))
    }

    /// The direction, and whether it is the normal of a plane.
    fn direction(&self) -> Option<(V3, bool)> {
        match &self.feature {
            FittedFeature::Plane { n, .. } => Some((*n, true)),
            FittedFeature::Line3 { d, .. } | FittedFeature::Cylinder { d, .. } => Some((*d, false)),
            _ => None,
        }
    }
}

/// What both commands ask for.
struct Asked {
    first: Uuid,
    second: Uuid,
    name: String,
    semver: String,
    correlation: f64,
}

/// An uncertainty of the call, if it is given.
pub(crate) fn uncertainty(params: &CValue, key: &str) -> Result<Option<f64>, BusError> {
    match member(params, &[key]) {
        Some(CValue::Num(u)) if u.is_finite() && *u > 0.0 => Ok(Some(*u)),
        None | Some(CValue::Null) => Ok(None),
        Some(_) => Err(schema(&format!("bad_uncertainty: {key} must be greater than zero"))),
    }
}

pub(crate) fn needed(params: &CValue, key: &str) -> Result<f64, BusError> {
    uncertainty(params, key)?.ok_or_else(|| schema(&format!("bad_uncertainty: {key} must be given")))
}

impl Asked {
    fn read(params: &CValue) -> Result<Asked, BusError> {
        let said = |key: &str| match member(params, &[key]) {
            Some(CValue::Str(s)) => Ok(Some(s.clone())),
            None | Some(CValue::Null) => Ok(None),
            Some(_) => Err(schema(&format!("{key} must be a text"))),
        };
        let id = |key: &str| {
            said(key)?.and_then(|s| Uuid::parse(&s).ok()).ok_or_else(|| schema(&format!("{key} must be a UUID")))
        };
        let correlation = match member(params, &["correlation"]) {
            Some(CValue::Num(r)) if *r > -1.0 && *r < 1.0 => *r,
            Some(CValue::Num(_)) => {
                return Err(schema("bad_correlation: it must lie between -1 and 1, without the ends"))
            }
            None | Some(CValue::Null) => return Err(schema(
                "correlation_unknown: the uncertainty between two features depends on how much of their errors they \
                     share, for example from the same setup, frame or probe, and the project does not know it. Give \
                     correlation, 0 only if they share nothing",
            )),
            Some(_) => return Err(schema("bad_correlation: it must be a number")),
        };
        let asked = Asked {
            first: id("first")?,
            second: id("second")?,
            name: said("name")?.ok_or_else(|| schema("name must be given"))?,
            semver: said("semver")?.unwrap_or_else(|| DEFAULT_SEMVER.to_owned()),
            correlation,
        };
        if asked.first == asked.second {
            return Err(schema("same_feature: first and second are the same feature"));
        }
        Ok(asked)
    }

    fn sides(&self, view: &dyn StateView, namespace: Uuid) -> Result<(Side, Side), BusError> {
        let stage = StageListing::read(&BusView(view), namespace);
        let stage = stage.map_err(|e| fid_project_cmd::tree::to_bus_error(&e))?.active_stage;
        Ok((Side::of(view, self.first, &stage)?, Side::of(view, self.second, &stage)?))
    }

    /// The model and what both commands answer.
    fn answer(
        &self,
        command: &str,
        author: &str,
        sides: (&Side, &Side),
        parts: &[Part],
        unit: UnitCode,
    ) -> Result<Answer, BusError> {
        let factors = parts.iter().map(|p| obj([("factor", num(p.factor)), ("input", text(p.id)), ("u", num(p.u))]));
        let source = obj([
            ("command", text(command)),
            ("correlation", num(self.correlation)),
            ("first", text(&self.first.to_string())),
            ("first_digest", text(&sides.0.digest)),
            ("parts", CValue::Arr(factors.collect())),
            ("second", text(&self.second.to_string())),
            ("second_digest", text(&sides.1.digest)),
        ]);
        let named = Named { name: &self.name, semver: &self.semver, author, source: &source, operator: "difference" };
        let model = sum::model(&named, parts, unit, self.correlation)?;
        let linked = if self.correlation == 0.0 { INDEPENDENT } else { LINKED };
        let same = sides.0.points.is_some() && sides.0.points == sides.1.points;
        let doubts = if same && self.correlation == 0.0 { vec![SAME_POINTS.to_owned()] } else { Vec::new() };
        let map = parts.iter().map(|p| format!("{}:{}", p.id, if p.id == FIRST { "value" } else { "model" }));
        Ok(Answer {
            map: map.collect(),
            model,
            assumptions: vec![linked.to_owned(), ONLY_FEATURES.to_owned()],
            doubts,
            numbers: Vec::new(),
        })
    }
}

/// The answer of one of the commands.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    /// The model.
    pub model: UncertaintyModel,
    /// What each of its inputs gets.
    pub map: Vec<String>,
    /// What it takes for granted.
    pub assumptions: Vec<String>,
    /// What speaks against what was stated.
    pub doubts: Vec<String>,
    /// The numbers of the answer by their names.
    pub numbers: Vec<(&'static str, f64)>,
}

impl Answer {
    pub(crate) fn to_value(&self) -> Result<CValue, BusError> {
        let model = String::from_utf8(self.model.canonical_json().to_vec()).map_err(|_| internal("the model"))?;
        let mut out = obj([
            ("assumptions", CValue::Arr(self.assumptions.iter().map(|a| text(a)).collect())),
            ("doubts", CValue::Arr(self.doubts.iter().map(|d| text(d)).collect())),
            ("interpretation", text("provisional")),
            ("map", CValue::Arr(self.map.iter().map(|m| text(m)).collect())),
            ("model", text(&model)),
            ("model_digest", text(self.model.digest().as_str())),
            ("reference", text(&format!("{}#{}", self.model.id(), self.model.digest()))),
        ]);
        if let CValue::Obj(o) = &mut out {
            o.extend(self.numbers.iter().map(|(key, x)| ((*key).to_owned(), num(*x))));
        }
        Ok(out)
    }
}

/// The model of the distance that `params` names in the state `view`.
pub fn derive_distance_model(
    view: &dyn StateView,
    params: &CValue,
    author: &str,
    namespace: Uuid,
) -> Result<Answer, BusError> {
    let asked = Asked::read(params)?;
    let (u_first, u_second) = (needed(params, "u_first")?, needed(params, "u_second")?);
    let tilt = uncertainty(params, "tilt")?;
    let (first, second) = asked.sides(view, namespace)?;
    let unsupported = || {
        schema(
            "unsupported_pair: a distance is one between fitted points, centres of circles or spheres, and planes; at \
             least one of the two features is something else",
        )
    };
    let mut between_planes = None;
    let along;
    let foot = match ((&first, first.centre), (&second, second.centre)) {
        ((_, Some(a)), (_, Some(b))) => {
            if tilt.is_some() {
                return Err(schema("bad_uncertainty: tilt is that of a plane, and neither feature is one"));
            }
            along = [0, 1, 2].map(|k| b.get(k).zip(a.get(k)).map_or(0.0, |(b, a)| b - a));
            pair::Foot { distance: pair::between(a, b).map_err(numeric)?, lever: 0.0 }
        }
        ((_, Some(a)), (plane, None)) | ((plane, None), (_, Some(a))) => {
            let (centre, n) = plane.plane()?.ok_or_else(unsupported)?;
            along = n;
            pair::over(a, centre, n).map_err(numeric)?
        }
        ((a, None), (b, None)) => {
            let ((from, m), (centre, n)) = a.plane()?.zip(b.plane()?).ok_or_else(unsupported)?;
            let apart = pair::angle(m, n).map_err(numeric)?;
            if apart > PARALLEL {
                return Err(unmet(&format!(
                    "not_parallel: the planes are {apart:.2e} rad apart, so their distance is another one at every place. \
                     Up to {PARALLEL} rad the distance is taken at the centre of the points of the first one"
                )));
            }
            between_planes = Some(apart);
            along = n;
            pair::over(from, centre, n).map_err(numeric)?
        }
    };
    let to_plane = first.centre.is_none() || second.centre.is_none();
    let lever = if foot.lever > NO_LEVER { foot.lever } else { 0.0 };
    let used = match tilt {
        _ if lever == 0.0 => None,
        Some(t) => Some(t),
        None => {
            return Err(schema(&format!(
                "direction_unknown: the plane is used {lever:.3e} m away from the centre of its points, where the \
                 error of its direction counts as well. Give tilt, the standard uncertainty of the direction of the plane"
            )))
        }
    };
    let part = |id, u, factor| Part { id, kind: "length", u, unit: UnitCode::Metre, factor };
    let mut parts = vec![part(FIRST, u_first, 1.0), part(SECOND, u_second, -1.0)];
    parts.extend(used.map(|u| Part { id: TILT, kind: "angle", u, unit: UnitCode::Radian, factor: lever }));
    let u = spread(u_first, u_second, asked.correlation, lever * used.unwrap_or(0.0)).map_err(numeric)?;
    // Between points an error across the line counts once they are close. The distance from a plane has no such part.
    let loose = if to_plane { 0.0 } else { spread(u_first, u_second, 0.0, 0.0).map_err(numeric)? };
    if !follows_its_ends(foot.distance, u, loose) {
        return Err(unmet(&format!(
            "near_zero: the distance is {:.3e} m and its standard uncertainty would be {u:.2e} m. A distance cannot be \
             negative. This close to zero it does not follow the features in a straight line: it needs {} standard \
             uncertainties, and more if the correlation leaves little of them, because it holds along the line between \
             the features and not across it",
            foot.distance,
            pair::CLEAR
        )));
    }
    if tilt.is_some_and(|t| !tilt_is_small(foot.distance, t, u)) {
        return Err(unmet("not_linear: with this tilt the distance no longer follows the plane in a straight line; check the unit of tilt"));
    }
    for side in [&first, &second] {
        let Some((axis, half)) = side.depth else { continue };
        let part = red::dot(&axis, &along).map_err(numeric)?.abs() / red::norm2(&along).map_err(numeric)?;
        let unknown = half * (part + tilt.unwrap_or(0.0));
        if unknown > DEPTH * u {
            return Err(unmet(&format!(
                "depth_unknown: the points of the circle {} lie up to {half:.2e} m before and behind each other along \
                 its axis, and the fit in a plane does not see where along it the circle is, so this distance is not \
                 known better than {unknown:.1e} m. Fit a circle in space (fit.ls_circle3@1) to points of one height",
                side.id
            )));
        }
    }
    let mut answer = asked.answer(DERIVE_DISTANCE_MODEL, author, (&first, &second), &parts, UnitCode::Metre)?;
    if used.is_some() {
        answer.assumptions.push(CENTRE.to_owned());
    } else if to_plane {
        answer.assumptions.push(NO_TILT.to_owned());
    }
    if let Some(apart) = between_planes {
        answer.assumptions.push(AT_FIRST.to_owned());
        // Over the ten millimetres that the points of the next measurement may lie elsewhere, or between the two
        // places where the two planes were measured.
        let over = if lever > 0.01 { lever } else { 0.01 };
        let change = apart * over;
        if change > u {
            answer.doubts.push(format!(
                "The planes are {apart:.2e} rad apart, so their distance changes by {change:.1e} m over {:.0} mm, more \
                 than its standard uncertainty. It is that at the centre of the points of the first plane, and other \
                 points give another one, also those of the second plane.",
                over * 1e3
            ));
        }
    }
    answer.numbers = vec![("distance", foot.distance), ("u_distance", u)];
    answer.numbers.extend(to_plane.then_some(("lever", foot.lever)));
    Ok(answer)
}

/// The model of the angle that `params` names in the state `view`.
pub fn derive_angle_model(
    view: &dyn StateView,
    params: &CValue,
    author: &str,
    namespace: Uuid,
) -> Result<Answer, BusError> {
    let asked = Asked::read(params)?;
    let (t_first, t_second) = (needed(params, "tilt_first")?, needed(params, "tilt_second")?);
    let (first, second) = asked.sides(view, namespace)?;
    let ((a, a_plane), (b, b_plane)) = first.direction().zip(second.direction()).ok_or_else(|| {
        schema("unsupported_pair: an angle is one between planes, lines and cylinders; at least one of the two features is something else")
    })?;
    let between = pair::angle(a, b).map_err(numeric)?;
    let u = spread(t_first, t_second, asked.correlation, 0.0).map_err(numeric)?;
    let mixed = a_plane != b_plane;
    let angle = if mixed { FRAC_PI_2 - between } else { between };
    let square = !clear_of_zero(FRAC_PI_2 - between, u);
    let loose = spread(t_first, t_second, 0.0, 0.0).map_err(numeric)?;
    if !follows_its_ends(between, u, loose) || (mixed && square) {
        return Err(unmet(&format!(
            "near_parallel: the angle is {angle:.3e} rad and its standard uncertainty would be {u:.2e} rad. Closer than \
             {} standard uncertainties to {}, or more if the correlation leaves little of them, it does not follow the \
             features in a straight line",
            pair::CLEAR,
            if mixed { "0 or 90 degrees between a line and a plane" } else { "0" }
        )));
    }
    let part = |id, u, factor| Part { id, kind: "angle", u, unit: UnitCode::Radian, factor };
    let parts = [part(FIRST, t_first, 1.0), part(SECOND, t_second, -1.0)];
    let mut answer = asked.answer(DERIVE_ANGLE_MODEL, author, (&first, &second), &parts, UnitCode::Radian)?;
    if square {
        answer.doubts.push(THROUGH.to_owned());
    }
    answer.numbers = vec![("angle", angle), ("u_angle", u)];
    Ok(answer)
}
