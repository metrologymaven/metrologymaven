//! The covariance of one observation under a bound instrument model (`UNC.INST.PORT.EVAL`,
//! `unc.inst.observation_covariance@1.0.0`): the one entry point of networks, transforms and Monte
//! Carlo fields.
//!
//! [`observation_covariance`] reads the parameters of the model's sub-kind, checks the model's
//! range, calls the kernel function of the sub-kind (`fid_kunc::inst`), and verifies what comes
//! back. [`ObservationModel`] keeps the parameters, so [`ObservationModel::batch`] reads them once.
//!
//! | Device class | Observation | Parameters (unit); optional ones in brackets | Axes checked |
//! |---|---|---|---|
//! | `tracker`, `total_station` | [`Observation::Spherical`] | `sigma_r0` (m), `sigma_r1` (1), `sigma_az`, `sigma_el` (rad), \[`rho_r_az`, `rho_r_el`, `rho_az_el` (1): 0\] | `range`, `azimuth`, `elevation` |
//! | `arm` | [`Observation::ArmPoint`] | `sigma_p` (m), `sigma_d1` (1), \[`axial_factor` (1)\] | `reach` |
//! | `scanner` | [`Observation::OpticalPoint`] | `beam_c0`, `lat_c0` (m), `beam_c1`, `lat_c1`, `inc_power` (1), `inc_max` (rad) | `standoff`, `range`, `incidence` |
//!
//! The kernel's `beam_c2` has the unit 1/m, which `instrument-model/v1` does not have, so it is 0.
//!
//! **Order of the checks.** The kind and class of the model (`kind_mismatch`), its parameters
//! (`param_missing`, `param_unit`, and `param_unread` for one that is not in the table or has a
//! distribution, because what it adds must not count as zero), the range axes, the kernel function, the axis `incidence` that
//! only the kernel function computes, then the covariance. Outside the range nothing is evaluated
//! and there is no covariance. Axes the caller adds, for example `temperature`, are checked with
//! the others. An axis of the model that nobody observed does not stop the evaluation: the result
//! carries the verdict `not_checked`, and whoever uses it has to pass that on.
//!
//! **The covariance** is in m², in the instrument frame. It must be symmetric bit for bit, and no
//! eigenvalue may be below `-1e-12 ||S||` (Frobenius norm; `invalid_covariance`). A Cholesky
//! factorisation of `S + 0.5e-12 ||S|| I` proves that, since its rounding is far below the shift;
//! only when it breaks down are the eigenvalues computed (`fid-num`). Correlations that cannot all
//! hold at once are `invalid_covariance` too: the kernel refuses them exactly, before it forms a
//! matrix.
//!
//! A covariance from here is what the model declares, never a measured uncertainty (D-045).

use crate::model::{InstrumentModel, ModelKind, SiUnit};
use crate::range::{check_range, BoundSide, ObservationContext, RangeBound, RangeVerdict};
use fid_kunc::inst::arm::{arm_cov, ArmParams};
use fid_kunc::inst::opt::{opt_cov, OptParams};
use fid_kunc::inst::sph::{sph_cov, SphParams};
use fid_kunc::inst::{Cov3, InstError as KernelError, ValueReason};
use fid_num::la::{sym_eig, Mat};
use fid_types::Digest;
use std::fmt;

/// Algorithm ID.
pub const ALGORITHM_ID: &str = "unc.inst.observation_covariance@1.0.0";
/// Largest accepted negative eigenvalue, relative to the Frobenius norm.
pub const EIG_TOL: f64 = 1e-12;

/// One observation in the instrument frame, in SI units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Observation {
    /// Range (m), azimuth and elevation (rad).
    Spherical { r: f64, az: f64, el: f64 },
    /// A probed point (m) and, if known, the direction of the probe.
    ArmPoint { p: [f64; 3], probe_dir: Option<[f64; 3]> },
    /// A scanned point (m), the direction of the beam and the normal of the surface. The beam
    /// starts at the origin of the instrument frame.
    OpticalPoint { p: [f64; 3], beam_dir: [f64; 3], normal: [f64; 3] },
}

/// A verified covariance.
#[derive(Debug, Clone, PartialEq)]
pub struct ObsCov {
    cov: Cov3,
    model: Digest,
    range: RangeVerdict,
    notes: Vec<&'static str>,
}

impl ObsCov {
    /// The covariance (m², instrument frame).
    pub fn cov(&self) -> &Cov3 {
        &self.cov
    }

    /// Digest of the instrument model it follows from.
    pub fn model(&self) -> Digest {
        self.model
    }

    /// `in_range`, or `not_checked` with the axis nobody observed. Never `out_of_model_range`.
    pub fn range(&self) -> &RangeVerdict {
        &self.range
    }

    /// The notes of the kernel function, for example `range_outside` its validated domain.
    pub fn notes(&self) -> &[&'static str] {
        &self.notes
    }
}

/// What an evaluation gives.
#[derive(Debug, Clone, PartialEq)]
pub enum ObsResult {
    /// A covariance.
    Covariance(ObsCov),
    /// `out_of_model_range`: the axis and its bound. The model says nothing here, so there is no
    /// covariance.
    OutOfModelRange { axis: String, bound: RangeBound },
}

impl ObsResult {
    /// The covariance, if there is one.
    pub fn covariance(&self) -> Option<&ObsCov> {
        match self {
            ObsResult::Covariance(c) => Some(c),
            ObsResult::OutOfModelRange { .. } => None,
        }
    }
}

/// Why nothing was evaluated.
#[derive(Debug, Clone, PartialEq)]
pub enum ObsError {
    /// The model is no observation model of this sub-kind.
    KindMismatch { detail: &'static str },
    /// The model lacks a parameter.
    ParamMissing { name: &'static str },
    /// The model says something the evaluation does not read: a parameter with another name, or the
    /// distribution of one. To leave it out would count what it adds as zero.
    ParamUnread { name: String },
    /// A parameter has another unit.
    ParamUnit { name: &'static str, unit: SiUnit },
    /// A value of the observation is not finite or given twice.
    BadContext { axis: &'static str },
    /// The covariance is not one.
    InvalidCovariance { detail: &'static str },
    /// The kernel function refuses a value.
    Kernel(KernelError),
}

impl ObsError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            ObsError::KindMismatch { .. } => "kind_mismatch",
            ObsError::ParamMissing { .. } => "param_missing",
            ObsError::ParamUnread { .. } => "param_unread",
            ObsError::ParamUnit { .. } => "param_unit",
            ObsError::BadContext { .. } => "bad_context",
            ObsError::InvalidCovariance { .. } => "invalid_covariance",
            ObsError::Kernel(e) => e.code(),
        }
    }
}

impl fmt::Display for ObsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ObsError::KindMismatch { detail: x }
            | ObsError::ParamMissing { name: x }
            | ObsError::BadContext { axis: x }
            | ObsError::InvalidCovariance { detail: x } => write!(f, "{}: {x}", self.code()),
            ObsError::ParamUnread { name } => write!(f, "{}: {name}", self.code()),
            ObsError::ParamUnit { name, unit } => write!(f, "{}: {name} is in {}", self.code(), unit.as_str()),
            ObsError::Kernel(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ObsError {}

fn kernel(e: KernelError) -> ObsError {
    match e {
        // Correlations no covariance can have: one above 1, or three that contradict each other.
        KernelError::InvalidParameter { reason: ValueReason::OutOfRange, .. } => {
            ObsError::InvalidCovariance { detail: "correlation_out_of_range" }
        }
        KernelError::InvalidParameter { reason: ValueReason::NotPositiveSemidefinite, .. } => {
            ObsError::InvalidCovariance { detail: "correlations_contradict" }
        }
        e => ObsError::Kernel(e),
    }
}

fn optional(m: &InstrumentModel, name: &'static str, unit: SiUnit) -> Result<Option<f64>, ObsError> {
    match m.param(name) {
        None => Ok(None),
        Some(p) if p.unit == unit => Ok(Some(p.value)),
        Some(p) => Err(ObsError::ParamUnit { name, unit: p.unit }),
    }
}

fn required(m: &InstrumentModel, name: &'static str, unit: SiUnit) -> Result<f64, ObsError> {
    optional(m, name, unit)?.ok_or(ObsError::ParamMissing { name })
}

/// Refuses what the evaluation of this device class would pass over.
fn all_read(m: &InstrumentModel, names: &[&str]) -> Result<(), ObsError> {
    for p in m.params() {
        if !names.contains(&p.name.as_str()) {
            return Err(ObsError::ParamUnread { name: p.name.clone() });
        }
        if p.dist.is_some() {
            return Err(ObsError::ParamUnread { name: format!("{}.dist", p.name) });
        }
    }
    Ok(())
}

const SPHERICAL: [&str; 7] = ["sigma_r0", "sigma_r1", "sigma_az", "sigma_el", "rho_r_az", "rho_r_el", "rho_az_el"];
const ARM: [&str; 3] = ["sigma_p", "sigma_d1", "axial_factor"];
const OPTICAL: [&str; 6] = ["beam_c0", "beam_c1", "inc_power", "inc_max", "lat_c0", "lat_c1"];

#[derive(Debug, Clone, Copy, PartialEq)]
enum Params {
    Spherical(SphParams),
    Arm(ArmParams),
    Optical(OptParams),
}

impl Params {
    fn of(m: &InstrumentModel) -> Result<Params, ObsError> {
        use SiUnit::{Metre, One, Radian};
        if m.kind() != ModelKind::Observation {
            return Err(ObsError::KindMismatch { detail: "the model is no observation model" });
        }
        let (params, names): (Params, &[&str]) = match m.device_class() {
            "tracker" | "total_station" => (
                Params::Spherical(SphParams {
                    sigma_r0: required(m, "sigma_r0", Metre)?,
                    sigma_r1: required(m, "sigma_r1", One)?,
                    sigma_az: required(m, "sigma_az", Radian)?,
                    sigma_el: required(m, "sigma_el", Radian)?,
                    rho_r_az: optional(m, "rho_r_az", One)?.unwrap_or(0.0),
                    rho_r_el: optional(m, "rho_r_el", One)?.unwrap_or(0.0),
                    rho_az_el: optional(m, "rho_az_el", One)?.unwrap_or(0.0),
                }),
                &SPHERICAL,
            ),
            "arm" => (
                Params::Arm(ArmParams {
                    sigma_p: required(m, "sigma_p", Metre)?,
                    sigma_d1: required(m, "sigma_d1", One)?,
                    axial_factor: optional(m, "axial_factor", One)?,
                }),
                &ARM,
            ),
            "scanner" => (
                Params::Optical(OptParams {
                    beam_c0: required(m, "beam_c0", Metre)?,
                    beam_c1: required(m, "beam_c1", One)?,
                    beam_c2: 0.0,
                    inc_power: required(m, "inc_power", One)?,
                    inc_max: required(m, "inc_max", Radian)?,
                    lat_c0: required(m, "lat_c0", Metre)?,
                    lat_c1: required(m, "lat_c1", One)?,
                }),
                &OPTICAL,
            ),
            _ => return Err(ObsError::KindMismatch { detail: "no observation model for this device class" }),
        };
        all_read(m, names)?;
        Ok(params)
    }
}

fn distance([x, y, z]: [f64; 3]) -> f64 {
    ((x * x + y * y) + z * z).sqrt()
}

/// Whether a symmetric matrix has a Cholesky factorisation: all pivots above zero.
fn factorises(m: [[f64; 3]; 3], shift: f64) -> bool {
    let [[a, b, c], [_, d, e], [_, _, f]] = m;
    let a = a + shift;
    if a.is_nan() || a <= 0.0 {
        return false;
    }
    let d = (d + shift) - b * b / a;
    if d.is_nan() || d <= 0.0 {
        return false;
    }
    let off = e - b * c / a;
    let f = ((f + shift) - c * c / a) - off * off / d;
    !f.is_nan() && f > 0.0
}

/// The check of a covariance (see the module docs).
pub fn verify(rows: [[f64; 3]; 3]) -> Result<(), ObsError> {
    let invalid = |detail| Err(ObsError::InvalidCovariance { detail });
    let [[_, b, c], [d, _, e], [f, g, _]] = rows;
    if [(b, d), (c, f), (e, g)].iter().any(|(x, y)| x.to_bits() != y.to_bits()) {
        return invalid("not_symmetric");
    }
    if rows.iter().flatten().any(|x| !x.is_finite()) {
        return invalid("not_finite");
    }
    // Scaled to a largest entry of 1, so no square leaves the range of the type.
    let big = rows.iter().flatten().fold(0.0_f64, |m, x| m.max(x.abs()));
    if big == 0.0 {
        return Ok(());
    }
    let unit = rows.map(|r| r.map(|x| x / big));
    let norm = unit.iter().flatten().fold(0.0_f64, |s, x| s + x * x).sqrt();
    if factorises(unit, 0.5 * EIG_TOL * norm) {
        return Ok(());
    }
    let failed = ObsError::InvalidCovariance { detail: "eigenvalues" };
    let m = Mat::from_rows(&unit).map_err(|_| failed.clone())?;
    let eig = sym_eig(&m, 0.0).map_err(|_| failed)?;
    if eig.values().iter().any(|v| *v < -EIG_TOL * norm) {
        return invalid("negative_eigenvalue");
    }
    Ok(())
}

/// An observation model with its parameters read.
#[derive(Debug, Clone, Copy)]
pub struct ObservationModel<'m> {
    model: &'m InstrumentModel,
    params: Params,
}

impl<'m> ObservationModel<'m> {
    /// Reads the parameters of `model`.
    pub fn new(model: &'m InstrumentModel) -> Result<ObservationModel<'m>, ObsError> {
        Ok(ObservationModel { model, params: Params::of(model)? })
    }

    /// The covariance of `obs`. `around` gives the axes the observation does not, for example
    /// `temperature`; an axis that both give is `bad_context`.
    pub fn covariance(&self, obs: &Observation, around: &ObservationContext) -> Result<ObsResult, ObsError> {
        match (&self.params, *obs) {
            (Params::Spherical(params), Observation::Spherical { r, az, el }) => {
                let axes =
                    [("range", r, SiUnit::Metre), ("azimuth", az, SiUnit::Radian), ("elevation", el, SiUnit::Radian)];
                self.checked(around, &axes, || {
                    let c = sph_cov(params, r, az, el)?;
                    Ok((*c.cov(), c.notes().codes(), None))
                })
            }
            (Params::Arm(params), Observation::ArmPoint { p, probe_dir }) => {
                self.checked(around, &[("reach", distance(p), SiUnit::Metre)], || {
                    let c = arm_cov(params, p, probe_dir)?;
                    Ok((*c.cov(), c.flags().codes(), None))
                })
            }
            (Params::Optical(params), Observation::OpticalPoint { p, beam_dir, normal }) => {
                let d = distance(p);
                let axes = [("standoff", d, SiUnit::Metre), ("range", d, SiUnit::Metre)];
                self.checked(around, &axes, || {
                    let c = opt_cov(params, p, [0.0; 3], beam_dir, normal)?;
                    Ok((*c.cov(), c.flags().codes(), Some(c.incidence())))
                })
            }
            _ => Err(ObsError::KindMismatch { detail: "the observation is of another kind than the model" }),
        }
    }

    /// Range, kernel function, the axis it computes, covariance.
    #[allow(clippy::type_complexity)]
    fn checked(
        &self,
        around: &ObservationContext,
        axes: &[(&'static str, f64, SiUnit)],
        evaluate: impl FnOnce() -> Result<(Cov3, Vec<&'static str>, Option<f64>), KernelError>,
    ) -> Result<ObsResult, ObsError> {
        let mut ctx = around.clone();
        for (axis, value, unit) in axes {
            ctx = ctx.with(axis, *value, *unit).map_err(|_| ObsError::BadContext { axis })?;
        }
        if let RangeVerdict::OutOfModelRange { axis, bound } = check_range(self.model, &ctx) {
            return Ok(ObsResult::OutOfModelRange { axis, bound });
        }
        let (cov, notes, incidence) = match evaluate() {
            Ok(v) => v,
            Err(KernelError::OutOfModelRange(r)) => {
                let bound = RangeBound { side: BoundSide::Upper, value: r.bound(), unit: SiUnit::Radian };
                return Ok(ObsResult::OutOfModelRange { axis: r.axis().code().to_owned(), bound });
            }
            Err(e) => return Err(kernel(e)),
        };
        if let Some(theta) = incidence {
            let axis = "incidence";
            ctx = ctx.with(axis, theta, SiUnit::Radian).map_err(|_| ObsError::BadContext { axis })?;
        }
        let range = match check_range(self.model, &ctx) {
            RangeVerdict::OutOfModelRange { axis, bound } => return Ok(ObsResult::OutOfModelRange { axis, bound }),
            verdict => verdict,
        };
        verify(cov.rows())?;
        Ok(ObsResult::Covariance(ObsCov { cov, model: self.model.digest(), range, notes }))
    }

    /// [`ObservationModel::covariance`] of each observation, in their order. Each result is that
    /// of the single call, bit for bit: they share nothing but the parameters.
    pub fn batch(&self, obs: &[Observation], around: &ObservationContext) -> Vec<Result<ObsResult, ObsError>> {
        obs.iter().map(|o| self.covariance(o, around)).collect()
    }
}

/// The covariance of one observation under `model` (see the module docs).
pub fn observation_covariance(
    model: &InstrumentModel,
    obs: &Observation,
    around: &ObservationContext,
) -> Result<ObsResult, ObsError> {
    ObservationModel::new(model)?.covariance(obs, around)
}
