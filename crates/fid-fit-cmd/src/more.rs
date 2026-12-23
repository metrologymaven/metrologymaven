//! The fits beside the seven of `KRN.LSQ.CMD`: the least-squares cylinder, cone and ellipse, the
//! minimum-zone fits, and the circumscribed and inscribed ones. They are commands of the same kind,
//! with the same event, and their values have what a seeded and certified fit says more:
//!
//! | member | what |
//! |---|---|
//! | `seed` | the seed of the random starts, for a fit that draws them; null for the others |
//! | `certificate` | `support`, the numbers of the points that decide the result (the contacts, or the critical points of a zone), and `gap`, how far the result can be from the best one: small when that is proven, else the most that it can be, such as the whole width or the radius of the searched region; null when it is exact or a least-squares fit |
//! | `local_optimum_only` | whether some starts ended at another result; false is no proof. Fits that do not give such an answer refuse it (`flagged_fit`); the others say it here and in `optimum` |
//! | `zone_width` | of a minimum-zone fit: the width of the zone, for a line in space its diameter |
//! | `chain` and others | of a polyline: [`crate::chain`] |
//! | `curve` and others | of a spline: [`crate::spline`] |
//! | `search` | of a torus and a paraboloid: starts, coverage and uncertainties ([`crate::search`]) |
//! | `params.dish` | of a paraboloid: the given `focal` and `axis`, or null, and `focal_cond_limit` |
//! | `params.radii` | of a torus: the given `major_r` and `minor_r`, or null |
//! | `params.half_angle` | of a minimum-zone cone: the given half-angle, or null |
//! | `params.trust_region` | of an inscribed fit: `tr_fraction` and `boundary_tol` |
//!
//! The slot and the rectangle say what stands in [`crate::outline`] besides, the curve what stands in
//! [`crate::curve`], the tangential plane and
//! line what stands in [`crate::tangent`], and an envelope cylinder, when asked, what stands in [`crate::axis`].
//!
//! Spec nodes `KRN.LSQ.AXIS.CYL`, `.CONE`, `.TORUS`, `KRN.LSQ.CURVE.PARAB`, `KRN.LSQ.PLAN2D.ELL`, `KRN.MZ.LIN.FLAT`, `.LINE3`,
//! `KRN.MZ.RND.CIRC`, `.SPH`, `.CYL`, `KRN.MZ.EXT.CONE`, `.ELL`, `.PLAN`, `.CURVE`, `KRN.ENV.MCC.CVX`, `.CYL`, `KRN.ENV.MIC.CIRSPH`, `.CYL`.

// `FitError` is returned at most once per call, as in `fid-fit`.
#![allow(clippy::result_large_err)]

use std::collections::BTreeMap;

use fid_bus::error::BusError;
use fid_canon::CValue;
use fid_fit::axis_span::AxisSpan;
use fid_fit::contract::{
    CommandRow, Fit, FitError, FitParams, FitResult, Method, PointsView, Primitive, ResidualStats, CURVE2D, TWO_PI,
};
use fid_fit::ls_parab::{ParabOptions, DEFAULT_FOCAL_COND_LIMIT};
use fid_fit::ls_poly::PolyOptions;
use fid_fit::ls_spline::SplineOptions;
use fid_fit::ls_torus::TorusOptions;
use fid_fit::mic_cirsph::{self, MicCircle2Fit, MicParams, MicSphereFit};
use fid_fit::mic_cyl::{self, MicCylinderFit};
use fid_fit::mz_cone::MzConeOptions;
use fid_fit::{
    ls_cone, ls_cyl, ls_ell, ls_parab, ls_poly, ls_rect, ls_slot, ls_spline, ls_torus, mcc_cvx, mcc_cyl, mz_circ,
    mz_cone, mz_curve, mz_cyl, mz_ell, mz_flat, mz_line3, mz_plan, mz_sph, tan_cyl, tan_line, tan_plane,
};
use fid_project::TreeError;

use crate::axis::{self, AxisBound};
use crate::chain;
use crate::curve::{self, Profile};
use crate::defs::{angle, described, length, limited, object, ratio, saying, three};
use crate::outline::{self, Outline};
use crate::search::{self, Search};
use crate::shape::{exactly, number, vector, wrong, Members};
use crate::spline;
use crate::tangent::{self, Tangent};
use crate::{num, nums, obj, schema, FitCommand, Runner};

/// Largest seed of a call: every integer up to it is a number of JSON.
pub const MAX_SEED: f64 = 9_007_199_254_740_991.0;
/// Seed of a call that names none.
pub const DEFAULT_SEED: u64 = 0;
/// `boundary_tol` of a call that names none, metres.
pub const DEFAULT_BOUNDARY_TOL: f64 = 1e-9;
/// Largest `tr_fraction`: a centre more than a radius away from the least-squares one is outside the
/// points.
pub const MAX_TR_FRACTION: f64 = 1.0;

const NONE: FitCommand = FitCommand {
    primitive: Primitive::Cylinder,
    method: Method::LeastSquares,
    fit: Runner::Plain(&ls_cyl::CylinderLs),
    defaults: crate::lin_defaults,
    direction: false,
    plane: false,
    radius: false,
    seeded: false,
    coverage: false,
};

const fn ls(primitive: Primitive, fit: &'static (dyn Fit + Sync)) -> FitCommand {
    FitCommand { primitive, fit: Runner::Plain(fit), ..NONE }
}

const fn mz(primitive: Primitive, fit: &'static (dyn Fit + Sync)) -> FitCommand {
    FitCommand {
        primitive,
        method: Method::MinimumZone,
        fit: Runner::Plain(fit),
        defaults: || FitParams::new(Method::MinimumZone),
        ..NONE
    }
}

const fn mc(primitive: Primitive, fit: &'static (dyn Fit + Sync)) -> FitCommand {
    FitCommand {
        primitive,
        method: Method::MinimumCircumscribed,
        fit: Runner::Plain(fit),
        defaults: || FitParams::new(Method::MinimumCircumscribed),
        ..NONE
    }
}

const fn mi(primitive: Primitive, fit: fn(MicParams) -> Box<dyn Fit>) -> FitCommand {
    FitCommand {
        primitive,
        method: Method::MaximumInscribed,
        fit: Runner::Trust(fit),
        defaults: || FitParams::new(Method::MaximumInscribed),
        seeded: true,
        ..NONE
    }
}

const fn tan(primitive: Primitive) -> FitCommand {
    FitCommand {
        primitive,
        method: Method::Tangential,
        fit: Runner::Tangent,
        defaults: || FitParams::new(Method::Tangential),
        ..NONE
    }
}

/// The fits of this module, by method.
pub const MORE: [FitCommand; 29] = [
    FitCommand { direction: true, radius: true, seeded: true, ..ls(Primitive::Cylinder, &ls_cyl::CylinderLs) },
    FitCommand { seeded: true, ..ls(Primitive::Cone, &ls_cone::ConeLs) },
    FitCommand { seeded: true, coverage: true, ..ls(Primitive::Torus, &ls_torus::TorusLs) },
    FitCommand { seeded: true, ..ls(Primitive::Paraboloid, &ls_parab::ParaboloidLs) },
    FitCommand { fit: Runner::Chain, ..ls(Primitive::Polyline, &ls_parab::ParaboloidLs) },
    FitCommand { fit: Runner::Spline, ..ls(Primitive::Spline, &ls_parab::ParaboloidLs) },
    FitCommand { plane: true, ..ls(Primitive::Ellipse, &ls_ell::EllipseLs) },
    FitCommand { fit: Runner::Outline, plane: true, ..ls(Primitive::Slot, &ls_cyl::CylinderLs) },
    FitCommand { fit: Runner::Outline, plane: true, ..ls(Primitive::Rectangle, &ls_cyl::CylinderLs) },
    FitCommand { direction: true, plane: true, ..mz(Primitive::Line2, &mz_flat::Line2Mz) },
    FitCommand { direction: true, ..mz(Primitive::Line3, &mz_line3::Line3Mz) },
    FitCommand { direction: true, ..mz(Primitive::Plane, &mz_flat::PlaneMz) },
    FitCommand { plane: true, seeded: true, coverage: true, ..mz(Primitive::Circle2, &mz_circ::Circle2Mz) },
    FitCommand { seeded: true, coverage: true, ..mz(Primitive::Sphere, &mz_sph::SphereMz) },
    FitCommand { seeded: true, coverage: true, ..mz(Primitive::Cylinder, &mz_cyl::CylinderMz) },
    FitCommand { seeded: true, coverage: true, ..mz(Primitive::Cone, &mz_cone::ConeMz) },
    FitCommand { plane: true, seeded: true, coverage: true, ..mz(Primitive::Ellipse, &mz_ell::EllipseMz) },
    FitCommand { fit: Runner::Outline, plane: true, ..mz(Primitive::Slot, &mz_cone::ConeMz) },
    FitCommand { fit: Runner::Outline, plane: true, ..mz(Primitive::Rectangle, &mz_cone::ConeMz) },
    FitCommand { fit: Runner::Curve, plane: true, seeded: true, ..mz(Primitive::Polyline, &mz_cone::ConeMz) },
    FitCommand { plane: true, ..mc(Primitive::Circle2, &mcc_cvx::MccCircle2Fit) },
    mc(Primitive::Sphere, &mcc_cvx::MccSphereFit),
    FitCommand { direction: true, seeded: true, ..mc(Primitive::Cylinder, &mcc_cyl::MccCylinderFit) },
    FitCommand { plane: true, ..mi(Primitive::Circle2, |mic| Box::new(MicCircle2Fit { mic })) },
    mi(Primitive::Sphere, |mic| Box::new(MicSphereFit { mic })),
    FitCommand { direction: true, seeded: true, ..tan(Primitive::Plane) },
    FitCommand { direction: true, plane: true, ..tan(Primitive::Line2) },
    FitCommand { direction: true, radius: true, seeded: true, ..tan(Primitive::Cylinder) },
    FitCommand { direction: true, ..mi(Primitive::Cylinder, |mic| Box::new(MicCylinderFit { mic })) },
];

/// The data rows of [`MORE`] in the kernel, in no order.
pub(crate) fn rows() -> Result<Vec<CommandRow>, FitError> {
    let mut rows = vec![
        ls_cyl::cylinder_command_row()?,
        ls_cone::cone_command_row()?,
        ls_torus::torus_command_row()?,
        ls_parab::paraboloid_command_row()?,
        ls_poly::polyline_command_row()?,
        ls_spline::spline_command_row()?,
        ls_ell::ellipse_command_row()?,
        ls_slot::slot_command_row()?,
        ls_rect::rectangle_command_row()?,
        mz_line3::command_row()?,
        mz_circ::command_row()?,
        mz_sph::command_row()?,
        mz_cyl::mz_cylinder_command_row()?,
        mz_cone::mz_cone_command_row()?,
        mz_ell::mz_ellipse_command_row()?,
        mz_curve::mz_curve_command_row()?,
        mz_plan::mz_slot_command_row()?,
        mz_plan::mz_rectangle_command_row()?,
        mcc_cyl::mcc_command_row()?,
        mic_cyl::mic_command_row()?,
        tan_plane::command_row()?,
        tan_line::command_row()?,
        tan_cyl::command_row()?,
    ];
    rows.extend(mz_flat::command_rows()?);
    rows.extend(mcc_cvx::command_rows()?);
    rows.extend(mic_cirsph::command_rows()?);
    Ok(rows)
}

/// What a call says beside the [`FitParams`].
#[derive(Debug, Clone)]
pub(crate) struct Extra {
    pub seed: Option<u64>,
    pub trust: Option<MicParams>,
    pub outline: Option<Outline>,
    pub tangent: Option<Tangent>,
    pub axis: Option<AxisBound>,
    /// The given half-angle of a minimum-zone cone.
    pub half_angle: Option<f64>,
    /// The options of a paraboloid.
    pub dish: Option<ParabOptions>,
    /// The given major and minor radius of a torus.
    pub radii: [Option<f64>; 2],
    /// The options of a polyline.
    pub chain: Option<PolyOptions>,
    /// The options of a spline.
    pub spline: Option<SplineOptions>,
    /// The curve of a call, which stands in the project.
    pub curve: Option<Profile>,
}

pub(crate) fn given(o: &BTreeMap<String, CValue>, key: &str) -> Result<Option<f64>, BusError> {
    match o.get(key) {
        None | Some(CValue::Null) => Ok(None),
        Some(CValue::Num(x)) => Ok(Some(*x)),
        Some(_) => Err(schema(&format!("{key} must be a number"))),
    }
}

/// Reads the parameters of this module from a call; `min_coverage` goes to `params`.
pub(crate) fn read(c: &FitCommand, o: &BTreeMap<String, CValue>, params: &mut FitParams) -> Result<Extra, BusError> {
    if let Some(x) = given(o, "min_coverage")? {
        // A setting without effect is not taken in silence.
        if !c.coverage {
            return Err(schema("min_coverage has no effect on this fit"));
        }
        params.thresholds.min_coverage = x;
    }
    let seed = match given(o, "seed")? {
        None => DEFAULT_SEED,
        // In range and whole, so the conversion is exact.
        Some(x) if (0.0..=MAX_SEED).contains(&x) && x.fract() == 0.0 => x as u64,
        Some(_) => return Err(schema("seed must be a whole number from 0 to 2^53 - 1")),
    };
    let trust = match (c.trust(), given(o, "tr_fraction")?) {
        (false, _) => None,
        (true, None) => return Err(schema("tr_fraction must be given")),
        (true, Some(f)) => Some(MicParams::new(f, given(o, "boundary_tol")?.unwrap_or(DEFAULT_BOUNDARY_TOL))),
    };
    let outline = if c.outline() { Outline::read(c.primitive, o)? } else { None };
    let tangent = if c.tangent() { Some(Tangent::read(c.primitive, o)?) } else { None };
    let dish = if c.dish() {
        let focal_cond_limit = given(o, "focal_cond_limit")?.unwrap_or(DEFAULT_FOCAL_COND_LIMIT);
        if given(o, "focal")?.is_some() && given(o, "focal_cond_limit")?.is_some() {
            return Err(schema("focal_cond_limit is for a focal length that is fitted, not for a given one"));
        }
        let options = ParabOptions {
            focal: given(o, "focal")?,
            axis: crate::vector(o, "axis")?,
            focal_cond_limit,
            ..ParabOptions::default()
        };
        options.validate().map_err(|e| crate::fit_error(&e))?;
        Some(options)
    } else {
        None
    };
    let radii = if c.torus() { [given(o, "major_r")?, given(o, "minor_r")?] } else { [None; 2] };
    let half_angle = if c.half_angle() { given(o, "half_angle")? } else { None };
    Ok(Extra {
        seed: c.seeded.then_some(seed),
        trust,
        outline,
        tangent,
        axis: AxisBound::read(c, o)?,
        half_angle,
        dish,
        radii,
        chain: if c.chain() { Some(chain::read(o)?) } else { None },
        spline: if c.spline() { Some(spline::read(o)?) } else { None },
        curve: None,
    })
}

impl Extra {
    /// The members of `params` in the value.
    pub(crate) fn add_params(&self, c: &FitCommand, params: &mut CValue) {
        let CValue::Obj(o) = params else { return };
        if let Some(t) = self.trust {
            let v = obj([("boundary_tol", num(t.boundary_tol)), ("tr_fraction", num(t.tr_fraction))]);
            o.insert("trust_region".to_string(), v);
        }
        if let Some(l) = self.outline {
            o.insert("outline".to_string(), l.value());
        }
        if c.half_angle() {
            o.insert("half_angle".to_string(), self.half_angle.map_or(CValue::Null, num));
        }
        if let Some(d) = &self.dish {
            o.insert("dish".to_string(), dish_value(d));
        }
        if c.torus() {
            let [major, minor] = self.radii.map(|r| r.map_or(CValue::Null, num));
            o.insert("radii".to_string(), obj([("major_r", major), ("minor_r", minor)]));
        }
        if let Some(p) = &self.chain {
            o.insert("chain".to_string(), chain::value(p));
        }
        if let Some(p) = &self.spline {
            o.insert("spline".to_string(), spline::value(p));
        }
        if let Some(p) = &self.curve {
            o.insert("curve".to_string(), p.value());
        }
        if let Some(t) = self.tangent {
            o.insert("tangent".to_string(), t.value());
        }
        if let Some(a) = self.axis {
            o.insert("axis_bound".to_string(), a.value());
        }
    }

    pub(crate) fn seed_value(&self) -> CValue {
        // At most `MAX_SEED`, so exact.
        self.seed.map_or(CValue::Null, |s| CValue::Num(s as f64))
    }
}

/// What a fit gave: the result, whether it may be a local optimum only, and what it says of an outline.
pub(crate) struct Found {
    pub result: FitResult,
    pub flag: bool,
    pub outline: Option<outline::Report>,
    pub tangent: Option<tangent::Touch>,
    pub axis: Option<AxisSpan>,
    pub place: Option<curve::Place>,
    pub search: Option<Search>,
    pub chain: Option<chain::Report>,
    pub spline: Option<spline::Report>,
    /// [`crate::hold`].
    pub hold: Vec<(&'static str, CValue)>,
}

impl Found {
    /// Nothing but the result.
    pub(crate) fn of(result: FitResult) -> Found {
        Found {
            result,
            flag: false,
            outline: None,
            tangent: None,
            axis: None,
            place: None,
            search: None,
            chain: None,
            spline: None,
            hold: Vec::new(),
        }
    }
}

impl FitCommand {
    /// The value has the members of this module: every fit but the seven of `KRN.LSQ.CMD`.
    pub(crate) fn says_more(&self) -> bool {
        self.method != Method::LeastSquares
            || matches!(
                self.primitive,
                Primitive::Cylinder | Primitive::Cone | Primitive::Torus | Primitive::Paraboloid | Primitive::Ellipse
            )
            || self.outline()
            || self.may_plane()
    }

    /// The fit is one of [`crate::outline`].
    pub fn outline(&self) -> bool {
        matches!(self.fit, Runner::Outline)
    }

    /// The fit is one of [`crate::tangent`].
    pub fn tangent(&self) -> bool {
        matches!(self.fit, Runner::Tangent)
    }

    /// The fit is that of [`crate::chain`].
    pub fn chain(&self) -> bool {
        matches!(self.fit, Runner::Chain)
    }

    /// The fit is that of [`crate::spline`].
    pub fn spline(&self) -> bool {
        matches!(self.fit, Runner::Spline)
    }

    /// `plane_normal` and `plane_point` are parameters that can be left out.
    pub fn may_plane(&self) -> bool {
        self.chain() || self.spline()
    }

    /// The fit is that of [`crate::curve`].
    pub fn curve(&self) -> bool {
        matches!(self.fit, Runner::Curve)
    }

    /// The feature segment of the algorithm and of the command.
    pub fn feature(&self) -> &'static str {
        if self.curve() {
            CURVE2D
        } else {
            self.primitive.slug()
        }
    }

    /// `focal`, `axis` and `focal_cond_limit` are parameters.
    pub fn dish(&self) -> bool {
        self.primitive == Primitive::Paraboloid
    }

    /// `major_r` and `minor_r` are parameters.
    pub fn torus(&self) -> bool {
        self.primitive == Primitive::Torus
    }

    /// `half_angle` is a parameter.
    pub fn half_angle(&self) -> bool {
        (self.method, self.primitive) == (Method::MinimumZone, Primitive::Cone)
    }

    /// `tr_fraction` and `boundary_tol` are parameters.
    pub fn trust(&self) -> bool {
        matches!(self.fit, Runner::Trust(_))
    }

    pub(crate) fn run(&self, pts: &PointsView<'_>, params: &FitParams, extra: &Extra) -> Result<Found, FitError> {
        if let Some(a) = extra.axis {
            let (result, flag, span) = a.run(pts, params, extra.trust.as_ref(), extra.seed)?;
            return Ok(Found { flag, axis: Some(span), ..Found::of(result) });
        }
        if let Some(options) = &extra.dish {
            let made = ls_parab::fit_paraboloid(pts, params, options, extra.seed)?;
            let search = Some(Search::of_dish(&made));
            let (result, flag) = ls_parab::with_flag(made)?;
            return Ok(Found { flag, search, ..Found::of(result) });
        }
        if self.torus() {
            let [major_r, minor_r] = extra.radii;
            let options = TorusOptions { major_r, minor_r, ..TorusOptions::default() };
            let made = ls_torus::fit_torus(pts, params, &options, extra.seed)?;
            let search = Some(Search::of_torus(&made));
            let (result, flag) = ls_torus::with_flag(made)?;
            return Ok(Found { flag, search, ..Found::of(result) });
        }
        if self.half_angle() {
            let options = MzConeOptions { fixed_half_angle: extra.half_angle, ..MzConeOptions::default() };
            let (result, flag) = mz_cone::with_flag(mz_cone::fit_mz_cone(pts, params, &options, extra.seed)?)?;
            return Ok(Found { flag, ..Found::of(result) });
        }
        let (result, flag) = match (self.fit, extra.trust, extra.outline) {
            (Runner::Plain(f), _, _) => f.fit_flagged(pts, params, extra.seed)?,
            (Runner::Trust(f), Some(t), _) => f(t).fit_flagged(pts, params, extra.seed)?,
            (Runner::Trust(_), None, _) => return Err(FitError::InvalidParams { field: "tr_fraction" }),
            (Runner::Outline, _, Some(o)) => {
                let (result, flag, report) = o.run(pts, params)?;
                return Ok(Found { flag, outline: Some(report), ..Found::of(result) });
            }
            (Runner::Tangent, _, _) => {
                let t = extra.tangent.ok_or(FitError::InvalidParams { field: "variant" })?;
                let (result, flag, touch) = t.run(pts, params, extra.seed)?;
                return Ok(Found { flag, tangent: Some(touch), ..Found::of(result) });
            }
            (Runner::Curve, _, _) => {
                let p = extra.curve.as_ref().ok_or(FitError::InvalidParams { field: "curve.nominal" })?;
                let (result, flag, place) = p.run(pts, params, extra.seed)?;
                return Ok(Found { place: Some(place), flag, ..Found::of(result) });
            }
            (Runner::Chain, _, _) => {
                let p = extra.chain.as_ref().ok_or(FitError::InvalidParams { field: "polyline.vertices" })?;
                let (result, flag, report) = chain::run(p, pts, params)?;
                return Ok(Found { chain: Some(report), flag, ..Found::of(result) });
            }
            (Runner::Spline, _, _) => {
                let p = extra.spline.as_ref().ok_or(FitError::InvalidParams { field: "spline.degree" })?;
                let (result, report) = spline::run(p, pts, params)?;
                return Ok(Found { spline: Some(report), ..Found::of(result) });
            }
            (Runner::Outline, _, None) => return Err(FitError::InvalidParams { field: "outline" }),
        };
        let hold = crate::hold::members(pts, params, &result, flag)?;
        Ok(Found { flag, hold, ..Found::of(result) })
    }
}

/// The names of the members that [`members`] gives.
pub(crate) fn keys(c: &FitCommand) -> Vec<&'static str> {
    match (c.says_more(), c.method) {
        (false, _) => vec![],
        (true, Method::Tangential) => vec!["certificate", "local_optimum_only", "tangent"],
        (true, Method::MinimumZone) if c.curve() => vec!["certificate", "local_optimum_only", "place", "zone_width"],
        (true, Method::MinimumZone) if c.outline() => {
            vec!["certificate", "local_optimum_only", "outline", "segment_of", "zone_width"]
        }
        (true, Method::MinimumZone) => vec!["certificate", "local_optimum_only", "zone_width"],
        (true, _) if c.chain() => vec!["certificate", "chain", "local_optimum_only", "segment_of"],
        (true, _) if c.spline() => vec!["certificate", "curve", "local_optimum_only", "parameters"],
        (true, _) if c.outline() => vec!["certificate", "local_optimum_only", "outline", "segment_of"],
        (true, _) if search::has(c) => vec!["certificate", "local_optimum_only", search::KEY],
        (true, _) => vec!["certificate", "local_optimum_only"],
    }
}

/// What the value of such a fit has more; `None` when the kernel gave an outline of another form.
pub(crate) fn members(c: &FitCommand, found: &Found) -> Option<Vec<(&'static str, CValue)>> {
    let r = &found.result;
    let certificate = r.certificate.as_ref().map_or(CValue::Null, |k| {
        let support: Vec<f64> = k.support.iter().map(|&i| i as f64).collect();
        obj([("gap", num(k.gap)), ("support", nums(&support))])
    });
    let all = [
        ("certificate", certificate),
        ("local_optimum_only", CValue::Bool(found.flag)),
        ("zone_width", num(r.stats.zone_width(c.primitive))),
    ];
    let keys = keys(c);
    let mut out: Vec<_> = all.into_iter().filter(|(k, _)| keys.contains(k)).collect();
    if let Some(o) = &found.outline {
        out.extend(outline::members(c.primitive, r, o)?);
    }
    if let Some(p) = &found.chain {
        out.extend(chain::members(r, p)?);
    }
    if let Some(p) = &found.spline {
        out.extend(spline::members(p));
    }
    if let Some(p) = &found.place {
        out.push(("place", curve::member(p)));
    }
    if let Some(t) = &found.tangent {
        out.push(("tangent", tangent::member(t)));
    }
    if let Some(s) = &found.search {
        out.push((search::KEY, s.value()));
    }
    if let Some(a) = &found.axis {
        out.push(("axis_bound", axis::member(a)));
    }
    Some(out)
}

/// Checks those members in a stored value: `n` points, and their statistics.
pub(crate) fn check(c: &FitCommand, o: &Members, n: usize, stats: &ResidualStats) -> Result<(), TreeError> {
    match (c.seeded, o.get("seed")) {
        (false, Some(CValue::Null)) => {}
        (false, _) => return Err(wrong("seed is not null")),
        (true, _) => {
            let s = number(o, "seed")?;
            if !(0.0..=MAX_SEED).contains(&s) || s.fract() != 0.0 {
                return Err(wrong("seed is not a seed"));
            }
        }
    }
    if !c.says_more() {
        return Ok(());
    }
    if !matches!(o.get("local_optimum_only"), Some(CValue::Bool(_))) {
        return Err(wrong("local_optimum_only is not true or false"));
    }
    if c.method == Method::MinimumZone && number(o, "zone_width")? != stats.zone_width(c.primitive) {
        return Err(wrong("zone_width is not that of the residuals"));
    }
    if o.get("certificate") == Some(&CValue::Null) {
        return Ok(());
    }
    let k = exactly(o.get("certificate"), "certificate", &["gap", "support"])?;
    if number(k, "gap")? < 0.0 {
        return Err(wrong("gap is negative"));
    }
    let Some(CValue::Arr(support)) = k.get("support") else { return Err(wrong("support is not a list")) };
    let is_point = |x: &CValue| matches!(x, CValue::Num(x) if *x >= 0.0 && *x < n as f64 && x.fract() == 0.0);
    if support.is_empty() || !support.iter().all(is_point) {
        return Err(wrong("support does not name points"));
    }
    Ok(())
}

/// Checks `params.trust_region`.
pub(crate) fn check_trust(params: &Members) -> Result<(), TreeError> {
    let t = exactly(params.get("trust_region"), "trust_region", &["boundary_tol", "tr_fraction"])?;
    if number(t, "tr_fraction")? <= 0.0 || number(t, "boundary_tol")? <= 0.0 {
        return Err(wrong("the trust region is not positive"));
    }
    Ok(())
}

// ------------------------------------------------------------------ definitions

/// Title and description of a command.
pub(crate) fn words(c: &FitCommand) -> (&'static str, &'static str) {
    use Primitive as P;
    match (c.method, c.primitive) {
        (Method::Tangential, p) => tangent::words(p),
        (Method::LeastSquares, P::Cone) => {
            ("Fit cone", "Fits a cone to a point set by least squares of the distances from its surface.")
        }
        (Method::LeastSquares, P::Polyline) => chain::words(),
        (Method::LeastSquares, P::Spline) => spline::words(),
        (Method::LeastSquares, P::Paraboloid) => (
            "Fit paraboloid",
            "Fits a paraboloid of revolution, such as an antenna dish or a mirror, to a point set by least squares of the distances from its surface.",
        ),
        (Method::LeastSquares, P::Torus) => (
            "Fit torus",
            "Fits a torus, such as the fillet of a shaft or the groove of an O-ring, to a point set by least squares of the distances from its surface.",
        ),
        (Method::LeastSquares, P::Ellipse) => (
            "Fit ellipse in a plane",
            "Projects a point set onto a plane and fits an ellipse in it by least squares of the distances.",
        ),
        (Method::LeastSquares, P::Slot | P::Rectangle) => outline::words(c.primitive, c.method),
        (Method::LeastSquares, _) => {
            ("Fit cylinder", "Fits a cylinder to a point set by least squares of the distances from its surface.")
        }
        (Method::MinimumZone, P::Line2) => (
            "Minimum-zone line in a plane",
            "Projects a point set onto a plane and finds the narrowest strip that holds it: `zone_width`, about the middle line.",
        ),
        (Method::MinimumZone, P::Line3) => (
            "Minimum-zone line",
            "Finds the thinnest cylinder that holds a point set: `zone_width` is its diameter, the line its axis.",
        ),
        (Method::MinimumZone, P::Plane) => (
            "Minimum-zone plane",
            "Finds the two parallel planes closest together that hold a point set between them: `zone_width`, about the middle plane.",
        ),
        (Method::MinimumZone, P::Circle2) => (
            "Minimum-zone circle in a plane",
            "Projects a point set onto a plane and finds the two concentric circles closest together that hold it between them: `zone_width`, about the mean circle.",
        ),
        (Method::MinimumZone, P::Sphere) => (
            "Minimum-zone sphere",
            "Finds the two concentric spheres closest together that hold a point set between them: `zone_width`, about the mean sphere.",
        ),
        (Method::MinimumZone, P::Cone) => (
            "Minimum-zone cone",
            "Finds the two coaxial cones of one half-angle closest together that hold a point set between them: `zone_width`, along the normal of the surface, about the cone halfway.",
        ),
        (Method::MinimumZone, P::Polyline) => curve::words(),
        (Method::MinimumZone, P::Ellipse) => (
            "Minimum-zone ellipse in a plane",
            "Projects a point set onto a plane and finds the ellipse whose narrowest even band holds it: `zone_width`.",
        ),
        (Method::MinimumZone, P::Slot | P::Rectangle) => outline::words(c.primitive, c.method),
        (Method::MinimumZone, _) => (
            "Minimum-zone cylinder",
            "Finds the two coaxial cylinders closest together that hold a point set between them: `zone_width`, about the mean cylinder.",
        ),
        (Method::MinimumCircumscribed, P::Circle2) => (
            "Smallest circle around points",
            "Projects a point set onto a plane and finds the smallest circle that holds it: the envelope of a shaft section.",
        ),
        (Method::MinimumCircumscribed, P::Sphere) => {
            ("Smallest sphere around points", "Finds the smallest sphere that holds a point set: the envelope of a ball.")
        }
        (Method::MinimumCircumscribed, _) => (
            "Smallest cylinder around points",
            "Finds the smallest cylinder that holds a point set: the envelope of a shaft.",
        ),
        (_, P::Circle2) => (
            "Largest circle inside points",
            "Projects a point set onto a plane and finds the largest circle that holds none of it, near the least-squares circle: the envelope of a hole section.",
        ),
        (_, P::Sphere) => (
            "Largest sphere inside points",
            "Finds the largest sphere that holds none of a point set, near the least-squares sphere: the envelope of a socket.",
        ),
        _ => (
            "Largest cylinder inside points",
            "Finds the largest cylinder that holds none of a point set, near the least-squares cylinder: the envelope of a bore.",
        ),
    }
}

pub(crate) fn within(schema: CValue, lo: f64, hi: f64) -> CValue {
    match schema {
        CValue::Obj(mut o) => {
            o.insert("minimum".to_string(), CValue::Num(lo));
            o.insert("maximum".to_string(), CValue::Num(hi));
            CValue::Obj(o)
        }
        other => other,
    }
}

fn dish_value(d: &ParabOptions) -> CValue {
    obj([
        ("axis", d.axis.map_or(CValue::Null, |a| crate::nums(&a))),
        ("focal", d.focal.map_or(CValue::Null, num)),
        ("focal_cond_limit", num(d.focal_cond_limit)),
    ])
}

/// Whether what the call gave of a paraboloid is in the feature.
pub(crate) fn check_dish(feature: &fid_fit::contract::FittedFeature, params: &Members) -> Result<(), TreeError> {
    let fid_fit::contract::FittedFeature::Paraboloid { d, focal, .. } = feature else {
        return Err(wrong("it is no paraboloid"));
    };
    let given = exactly(params.get("dish"), "params.dish", &["axis", "focal", "focal_cond_limit"])?;
    let limit = number(given, "focal_cond_limit")?;
    if limit <= 0.0 || limit > 1.0 || given.get("focal") != Some(&CValue::Null) && limit != DEFAULT_FOCAL_COND_LIMIT {
        return Err(wrong("focal_cond_limit is out of its range, or not for a given focal length"));
    }
    if given.get("focal") != Some(&CValue::Null) && number(given, "focal")? != *focal {
        return Err(wrong("the focal length is not the given one"));
    }
    if given.get("axis") != Some(&CValue::Null) {
        let axis = fid_fit::contract::unit_direction(vector(given, "axis")?).map_err(|_| wrong("no direction"))?;
        // The feature has it normalised once more, which can move the last bit.
        let off = |sign: f64| axis.iter().zip(d).any(|(a, d)| (sign * a - d).abs() > 1e-15);
        if off(1.0) && off(-1.0) {
            return Err(wrong("the axis is not the given one"));
        }
    }
    Ok(())
}

/// The parameters of this module, and whether they are required.
pub(crate) fn params(c: &FitCommand) -> Vec<(&'static str, CValue, bool)> {
    let mut out = Vec::new();
    if c.seeded {
        let d = "Seed of the random starts, 0 if omitted. The same seed gives the same result, bit for bit.";
        out.push(("seed", within(described("integer", d), 0.0, MAX_SEED), false));
    }
    if c.coverage {
        let d = match c.primitive {
            Primitive::Sphere => "Least coverage: a half turn less the half-angle of the largest cap without points, seen from the least-squares centre. 20 degrees if omitted; with less the fit is refused.",
            Primitive::Torus => "Least coverage of the tube: a full turn less the largest gap between neighbouring points, seen in the section of the tube from its centre. 20 degrees if omitted; with less the fit is refused, because the minor radius would be noise.",
            _ => "Least coverage: a full turn less the largest gap between neighbouring points, seen from the centre or axis. 20 degrees if omitted; with less the fit is refused.",
        };
        out.push(("min_coverage", saying(within(angle(), 0.0, TWO_PI), d), false));
    }
    if c.trust() {
        let d = "How far the centre or the axis may be from the least-squares one, as a fraction of its radius. An optimum on that limit is refused (unbounded_envelope): the points do not surround it.";
        out.push(("tr_fraction", saying(within(ratio(), 1e-6, MAX_TR_FRACTION), d), true));
        let d = "Distance from that limit at which an optimum counts as on it; 1 nm if omitted.";
        out.push(("boundary_tol", saying(within(length(), 0.0, 1.0), d), false));
    }
    if c.curve() {
        out.extend(curve::params());
    }
    if c.dish() {
        out.extend([
            ("focal", saying(limited(length()), "Given focal length; fitted too if omitted."), false),
            ("axis", three(ratio(), "Given direction of the axis, of any length and either sign; fitted too if omitted."), false),
            ("focal_cond_limit", saying(within(ratio(), 0.0, 1.0), "Largest standard uncertainty of a fitted focal length relative to itself, from the noise of the points; 0.05 if omitted. Above it the fit is refused (ill_conditioned): a small or shallow part of a dish says little of its focal length."), false),
        ]);
    }
    if c.torus() {
        for (key, d) in [
            ("major_r", "Given radius of the circle of tube centres; fitted too if omitted."),
            ("minor_r", "Given radius of the tube; fitted too if omitted. Less than the major radius."),
        ] {
            out.push((key, saying(limited(length()), d), false));
        }
    }
    if c.half_angle() {
        let d = "Given half-angle; fitted too if omitted.";
        out.push(("half_angle", saying(within(angle(), 0.0, 0.5 * core::f64::consts::PI), d), false));
    }
    if c.chain() {
        out.extend(chain::params());
    }
    if c.spline() {
        out.extend(spline::params());
    }
    if c.outline() {
        out.extend(outline::params(c.primitive));
    }
    if c.tangent() {
        out.extend(tangent::params(c.primitive));
    }
    if axis::has(c) {
        out.extend(axis::params());
    }
    out
}

/// The schemas of the members of the result that this module adds.
pub(crate) fn result(c: &FitCommand) -> Vec<(&'static str, CValue)> {
    let index = described("integer", "Number of a point, from 0.");
    let list = "The points that decide the result: those that touch the feature or the limits of the zone.";
    let support = saying(obj([("type", crate::text("array")), ("items", index)]), list);
    let gap = saying(
        length(),
        "How far the result can be from the best one: small where `optimum` says proven, else the most that it can be.",
    );
    let CValue::Obj(mut certificate) = object(&["gap", "support"], vec![("gap", gap), ("support", support)]) else {
        return Vec::new();
    };
    certificate.insert("type".to_string(), crate::defs::strs(&["object", "null"]));
    let about = "What proves the result; null for a least-squares fit and for a result that is exact or was proven by a search.";
    let all = [
        ("certificate", saying(CValue::Obj(certificate), about)),
        ("local_optimum_only", described("boolean", "Some starts of the search ended at another result, or a place was left out: doubt this one. False is no proof; `optimum` says whether there is one.")),
        ("zone_width", saying(length(), "Width of the zone; for a line in space its diameter.")),
    ];
    let keys = keys(c);
    let outline = c.outline().then(|| outline::result(c.primitive, c.method));
    let tangent = c.tangent().then(|| tangent::result(c.primitive));
    let place = match c.fit {
        Runner::Chain => Some(chain::result()),
        Runner::Spline => Some(spline::result()),
        Runner::Curve => Some(curve::result()),
        _ => None,
    };
    let axis = axis::has(c).then(axis::result);
    all.into_iter()
        .filter(|(k, _)| keys.contains(k))
        .chain(outline)
        .chain(place)
        .chain(tangent)
        .chain(axis)
        .chain(search::has(c).then(|| search::result(c)))
        .collect()
}
