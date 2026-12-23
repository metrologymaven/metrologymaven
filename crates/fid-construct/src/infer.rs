//! Which feature a small set of points shows. Spec node `KRN.CONS.AUTO.INFER` (D-029).
//!
//! [`infer`] fits every candidate ([`CANDIDATES`]) by least squares, checks each against the gates of
//! [`InferParams`], and ranks them. It makes no element and decides nothing for a caller that sees
//! `ambiguous`.
//!
//! # Rules (`construct.infer_feature_type.rank@1.0.0`)
//!
//! 1. A candidate with fewer points than its `min_points` is not fitted: `TooFewPoints`. The others are
//!    fitted with the default parameters of the least-squares fits; a fit that fails is an outcome in the
//!    result, not an error of the call.
//! 2. A candidate is eligible when its largest absolute residual is at most `form_limit` and, if the
//!    points have normals, these agree with it.
//! 3. Normals agree with a plane, a circle, a sphere and a cylinder when the angle between each one and
//!    the normal of the feature at its point is at most `normal_gate`, all of them on the same side: the
//!    hits on a bore all point inwards, those on a pin outwards. The normal of a circle is the direction
//!    away from its centre within its plane. A line has no normal of its own; its contacts have to be
//!    square to it within the gate, in any direction. Of a point nothing is asked. A point on the axis
//!    or in the centre, where the feature has no normal, agrees with none.
//! 4. Eligible candidates come first, by the number of their parameters, then by the root mean square of
//!    the residuals, then in the order of [`CANDIDATES`]; the others follow in that order.
//! 5. The first eligible one is selected, and the result is ambiguous when there is another.
//!
//! A feature with fewer parameters comes first even where one with more fits better: points on a line lie
//! on planes too, and without normals nothing in them says which was meant.
//!
//! D0, KNP-1.
use std::fmt::Write as _;

use fid_fit::contract::{Fit, FitError, FitParams, FitResult, FittedFeature, Method, PointsView, Primitive};
use fid_fit::ls_cyl::{fit_any_cylinder, CylinderFit, CylinderLs};
use fid_fit::ls_lin::{Line3Ls, PlaneLs, PointLs};
use fid_fit::ls_rnd::{Circle3Ls, SphereLs};
use fid_kci::kci::sha256_digest;
use fid_num::{f, NumError};
use fid_types::{CommandId, Determinism, Digest};

use crate::compound::{bad, numbers};
use crate::contract::{CommandRow, ConstructAlgorithmId, ConstructError, Field, QuantityKind, ValueType};

/// The algorithm.
pub const ALGORITHM: &str = "construct.infer_feature_type.rank@1.0.0";
/// The command.
pub const COMMAND: &str = "construct.infer_feature_type@1";
/// The candidates in their fixed order, each with the number of its parameters.
pub const CANDIDATES: [(Primitive, u32); 6] = [
    (Primitive::Point, 3),
    (Primitive::Line3, 4),
    (Primitive::Plane, 3),
    (Primitive::Circle3, 6),
    (Primitive::Sphere, 4),
    (Primitive::Cylinder, 5),
];
/// The most points of a call: it is meant for hits, not for scans.
pub const MAX_POINTS: usize = 10_000;

type V3 = [f64; 3];

/// The gates. There are no defaults: they depend on the probe or the arm.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InferParams {
    form_limit: f64,
    normal_gate: f64,
    min_points: [u32; 6],
}

impl InferParams {
    /// `form_limit` in metres, greater than 0; `normal_gate` in radians, greater than 0 and at most a
    /// quarter turn; the least points for each of [`CANDIDATES`], at least 1.
    pub fn new(form_limit: f64, normal_gate: f64, min_points: [u32; 6]) -> Result<Self, ConstructError> {
        if !(form_limit.is_finite() && form_limit > 0.0) {
            return Err(bad("form_limit"));
        }
        if !(normal_gate > 0.0 && normal_gate <= core::f64::consts::FRAC_PI_2) {
            return Err(bad("normal_angle_gate"));
        }
        if min_points.contains(&0) {
            return Err(bad("min_points"));
        }
        Ok(InferParams { form_limit, normal_gate, min_points })
    }

    /// The form limit, metres.
    pub fn form_limit(&self) -> f64 {
        self.form_limit
    }
    /// The gate of the normals, radians.
    pub fn normal_gate(&self) -> f64 {
        self.normal_gate
    }
    /// The least points for each of [`CANDIDATES`].
    pub fn min_points(&self) -> [u32; 6] {
        self.min_points
    }
}

/// Why a candidate is not eligible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ineligible {
    /// It was not fitted, or the fit failed.
    NoFit,
    /// A point lies farther from it than the form limit.
    Form,
    /// A normal of a point does not agree with it.
    Normals,
}

impl Ineligible {
    /// The stable wire string.
    pub fn as_str(self) -> &'static str {
        match self {
            Ineligible::NoFit => "no_fit",
            Ineligible::Form => "form",
            Ineligible::Normals => "normals",
        }
    }
}

/// What the fit of a candidate gave.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// The feature and its residuals.
    Fitted {
        /// The feature.
        feature: FittedFeature,
        /// Root mean square of the residuals, metres.
        rms: f64,
        /// Largest absolute residual, metres.
        max_abs: f64,
        /// The largest angle between a normal and that of the feature, radians, where there are normals
        /// and the feature has one at every point.
        normal_angle: Option<f64>,
    },
    /// There is none.
    Failed(FitError),
}

/// One candidate in the ranking.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// The candidate.
    pub primitive: Primitive,
    /// The number of its parameters.
    pub parameters: u32,
    /// What the fit gave.
    pub outcome: Outcome,
    /// Why it is not eligible; `None` if it is.
    pub ineligible: Option<Ineligible>,
}

/// All six candidates, best first.
#[derive(Debug, Clone, PartialEq)]
pub struct Ranking {
    /// The candidates.
    pub entries: Vec<Entry>,
    /// The first eligible one, if there is one: always the first entry.
    pub selected: Option<Primitive>,
    /// Whether more than one is eligible.
    pub ambiguous: bool,
}

impl Ranking {
    /// The canonical text of the result: every word and every bit.
    pub fn canonical(&self) -> String {
        let mut out = format!("{ALGORITHM};");
        for e in &self.entries {
            let _ = write!(out, "{}:{}:", e.primitive.slug(), e.ineligible.map_or("eligible", Ineligible::as_str));
            match &e.outcome {
                Outcome::Failed(error) => {
                    let _ = write!(out, "{};", error.code());
                }
                Outcome::Fitted { feature, rms, max_abs, normal_angle } => {
                    numbers(&mut out, &[*rms, *max_abs]);
                    if let Some(a) = normal_angle {
                        out.push('n');
                        numbers(&mut out, &[*a]);
                    }
                    out.push(':');
                    numbers(&mut out, &numbers_of(feature));
                    out.push(';');
                }
            }
        }
        out
    }

    /// The digest of [`Ranking::canonical`].
    pub fn digest(&self) -> Digest {
        sha256_digest(self.canonical().as_bytes())
    }
}

/// The numbers of one of the six features.
fn numbers_of(feature: &FittedFeature) -> Vec<f64> {
    match feature {
        FittedFeature::Point { c } => c.to_vec(),
        FittedFeature::Line3 { p, d } => [*p, *d].concat(),
        FittedFeature::Plane { p, n } => [*p, *n].concat(),
        FittedFeature::Circle3 { c, n, r } => [&c[..], &n[..], &[*r]].concat(),
        FittedFeature::Sphere { c, r } => [&c[..], &[*r]].concat(),
        FittedFeature::Cylinder { p, d, r } => [&p[..], &d[..], &[*r]].concat(),
        _ => Vec::new(),
    }
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: V3, b: V3) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn norm(a: V3) -> Result<f64, NumError> {
    f::hypot(f::hypot(a[0], a[1])?, a[2])
}

/// The part of `q` that is square to the unit direction `d`.
fn across(q: V3, d: V3) -> V3 {
    let s = dot(q, d);
    [q[0] - s * d[0], q[1] - s * d[1], q[2] - s * d[2]]
}

/// The largest angle between the normals and the feature, by rule 3. `None` if the feature has no normal
/// at a point; 0 for a point, of which nothing is asked.
fn normal_angle(feature: &FittedFeature, points: &[V3], normals: &[V3]) -> Result<Option<f64>, NumError> {
    // The largest angle with the normals of the feature as they are, and with all of them turned round.
    let (mut same, mut turned) = (0.0f64, 0.0f64);
    for (p, n) in points.iter().zip(normals) {
        let own = match feature {
            FittedFeature::Point { .. } => return Ok(Some(0.0)),
            FittedFeature::Line3 { d, .. } => {
                let off = f::atan2(dot(*n, *d).abs(), norm(cross(*n, *d))?)?;
                if off > same {
                    same = off;
                }
                turned = same;
                continue;
            }
            FittedFeature::Plane { n, .. } => *n,
            FittedFeature::Circle3 { c, n, .. } => across(sub(*p, *c), *n),
            FittedFeature::Sphere { c, .. } => sub(*p, *c),
            FittedFeature::Cylinder { p: q, d, .. } => across(sub(*p, *q), *d),
            _ => return Ok(None),
        };
        let (across, along) = (norm(cross(own, *n))?, dot(own, *n));
        if across == 0.0 && along == 0.0 {
            return Ok(None);
        }
        let (a, b) = (f::atan2(across, along)?, f::atan2(across, -along)?);
        if a > same {
            same = a;
        }
        if b > turned {
            turned = b;
        }
    }
    Ok(Some(if same <= turned { same } else { turned }))
}

// The error is boxed for the caller; the closure is called once.
#[allow(clippy::result_large_err)]
fn fit(primitive: Primitive, points: &PointsView<'_>) -> Result<FitResult, Box<FitError>> {
    let lin = FitParams::new(Method::LeastSquares);
    let rnd = fid_fit::ls_rnd::default_params();
    let any = |e: FitError| match e {
        // The points lie on other cylinders too, or one of a few can be a stray one. For the ranking it counts whether they
        // lie on one.
        FitError::AxisAmbiguous { .. } | FitError::FlaggedFit { .. } => match fit_any_cylinder(points, &lin, None) {
            Ok(CylinderFit { suspect_axis: false, local_optimum_only: false, result, .. }) => Ok(result),
            Ok(CylinderFit { suspect_axis, local_optimum_only, rms_ratio, .. }) => {
                Err(FitError::FlaggedFit { local_optimum_only, suspect_axis, rms_ratio })
            }
            Err(_) => Err(e),
        },
        e => Err(e),
    };
    let made = match primitive {
        Primitive::Point => PointLs.fit(points, &lin, None),
        Primitive::Line3 => Line3Ls.fit(points, &lin, None),
        Primitive::Plane => PlaneLs.fit(points, &lin, None),
        Primitive::Circle3 => Circle3Ls.fit(points, &rnd, None),
        Primitive::Sphere => SphereLs.fit(points, &rnd, None),
        _ => CylinderLs.fit(points, &lin, None).or_else(any),
    };
    made.map_err(Box::new)
}

/// Fits and ranks the candidates (module documentation).
pub fn infer(points: &PointsView<'_>, params: &InferParams) -> Result<Ranking, ConstructError> {
    let n = points.len();
    if n == 0 || n > MAX_POINTS {
        return Err(bad("points"));
    }
    let at: Vec<V3> = (0..n).filter_map(|i| points.point(i)).collect();
    let normals: Option<Vec<V3>> =
        points.normals().map(|all| all.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect());
    let mut entries = Vec::with_capacity(CANDIDATES.len());
    for ((primitive, parameters), need) in CANDIDATES.into_iter().zip(params.min_points) {
        let made = if n < need as usize {
            Err(Box::new(FitError::TooFewPoints { n, need: need as usize }))
        } else {
            fit(primitive, points)
        };
        let (outcome, ineligible) = match made {
            Err(e) => (Outcome::Failed(*e), Some(Ineligible::NoFit)),
            Ok(r) => {
                let max_abs = r.residuals.iter().fold(0.0, |m: f64, x| if x.abs() > m { x.abs() } else { m });
                let angle = match &normals {
                    Some(normals) => normal_angle(&r.feature, &at, normals)?,
                    None => None,
                };
                let reason = if max_abs > params.form_limit {
                    Some(Ineligible::Form)
                } else if normals.is_some() && angle.is_none_or(|a| a > params.normal_gate) {
                    Some(Ineligible::Normals)
                } else {
                    None
                };
                let normal_angle = angle.filter(|_| primitive != Primitive::Point);
                (Outcome::Fitted { feature: r.feature, rms: r.stats.rms, max_abs, normal_angle }, reason)
            }
        };
        entries.push(Entry { primitive, parameters, outcome, ineligible });
    }
    // The sort keeps the fixed order where the keys are the same.
    let key = |e: &Entry| match (&e.outcome, e.ineligible) {
        (Outcome::Fitted { rms, .. }, None) => (false, e.parameters, *rms),
        _ => (true, 0, 0.0),
    };
    entries.sort_by(|a, b| {
        let (a, b) = (key(a), key(b));
        a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.total_cmp(&b.2))
    });
    let mut eligible = entries.iter().filter(|e| e.ineligible.is_none()).map(|e| e.primitive);
    let selected = eligible.next();
    let ambiguous = eligible.next().is_some();
    Ok(Ranking { entries, selected, ambiguous })
}

/// The data row of [`COMMAND`], a read (R1).
pub fn command_row() -> Result<CommandRow, ConstructError> {
    let field = |k, v, q, required| Field::new(k, v, q, required);
    let command = CommandId::parse(COMMAND).map_err(|_| bad("command"))?;
    let row = CommandRow::new(
        command,
        &[ConstructAlgorithmId::parse(ALGORITHM)?],
        Determinism::D0,
        &[
            field("element", ValueType::ElementRef, None, true),
            field("form_limit", ValueType::Number, Some(QuantityKind::Length), true),
            field("normal_angle_gate", ValueType::Number, Some(QuantityKind::Angle), false),
            field("min_points", ValueType::String, None, false),
        ],
        &[field("ranking", ValueType::String, None, true)],
    );
    Ok(row.map_err(|_| bad("row"))?.computed())
}
