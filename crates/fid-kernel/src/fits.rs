//! The fits of `fid-fit` as kernel algorithms.
//!
//! One input, a point set ([`crate::points`]), and parameters in the encoding of
//! [`crate::params`]. The output is [`fid_fit::contract::encode`] of the fit's result.

use core::fmt;

use fid_fit::contract::{encode, Fit, FitError, FitParams, Method, PointsView};
use fid_fit::{
    ls_cone, ls_cyl, ls_ell, ls_lin, ls_parab, ls_rect, ls_rnd, ls_slot, ls_torus, mcc_cvx, mcc_cyl, mz_circ, mz_cone,
    mz_cyl, mz_ell, mz_flat, mz_line3, mz_plan, mz_sph,
};
use fid_kci::kci::sha256::sha256_digest;
use fid_kci::{AlgorithmId, InputArity, KernelAlgorithm, KernelCall, KernelError};

use crate::{params, points};

/// Reason for a seed in a call of a fit that has no random part.
pub const SEED_NOT_ACCEPTED: &str = "seed_not_accepted";
/// Reason for a call without a seed of a fit that draws random starts.
pub const SEED_REQUIRED: &str = "seed_required";

/// The crate that registers them.
pub const CRATE: &str = "fid-fit";

/// A registered fit.
#[derive(Clone, Copy)]
pub struct FitAlgorithm {
    fit: &'static dyn Fit,
    method: Method,
    seeded: bool,
}

impl fmt::Debug for FitAlgorithm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FitAlgorithm({})", self.fit.algorithm_id())
    }
}

const fn plain(fit: &'static dyn Fit, method: Method) -> FitAlgorithm {
    FitAlgorithm { fit, method, seeded: false }
}

const fn seeded(fit: &'static dyn Fit, method: Method) -> FitAlgorithm {
    FitAlgorithm { fit, method, seeded: true }
}

const SLOT: ls_slot::SlotLs = ls_slot::SlotLs {
    options: ls_slot::SlotOptions { width: None, min_length_ratio: ls_slot::DEFAULT_MIN_LENGTH_RATIO },
};

const MZ_SLOT: mz_plan::SlotMz = mz_plan::SlotMz { options: SLOT.options };

/// The registered fits. [`seeded`](FitAlgorithm::seeded) are those that draw random starts.
pub const FITS: [FitAlgorithm; 27] = [
    plain(&ls_lin::PointLs, Method::LeastSquares),
    plain(&ls_lin::Line2Ls, Method::LeastSquares),
    plain(&ls_lin::Line3Ls, Method::LeastSquares),
    plain(&ls_lin::PlaneLs, Method::LeastSquares),
    plain(&ls_rnd::Circle2Ls, Method::LeastSquares),
    plain(&ls_rnd::Circle3Ls, Method::LeastSquares),
    plain(&ls_rnd::SphereLs, Method::LeastSquares),
    plain(&ls_ell::EllipseLs, Method::LeastSquares),
    seeded(&ls_cyl::CylinderLs, Method::LeastSquares),
    seeded(&ls_cone::ConeLs, Method::LeastSquares),
    plain(&mz_flat::Line2Mz, Method::MinimumZone),
    plain(&mz_flat::PlaneMz, Method::MinimumZone),
    plain(&mz_line3::Line3Mz, Method::MinimumZone),
    seeded(&mz_circ::Circle2Mz, Method::MinimumZone),
    seeded(&mz_cyl::CylinderMz, Method::MinimumZone),
    seeded(&mcc_cyl::MccCylinderFit, Method::MinimumCircumscribed),
    plain(&mcc_cvx::MccCircle2Fit, Method::MinimumCircumscribed),
    plain(&mcc_cvx::MccSphereFit, Method::MinimumCircumscribed),
    seeded(&mz_sph::SphereMz, Method::MinimumZone),
    plain(&SLOT, Method::LeastSquares),
    plain(&ls_rect::RectangleLs { corner: ls_rect::Corner::Sharp }, Method::LeastSquares),
    seeded(&mz_cone::ConeMz, Method::MinimumZone),
    seeded(&mz_ell::EllipseMz, Method::MinimumZone),
    plain(&MZ_SLOT, Method::MinimumZone),
    seeded(&ls_torus::TorusLs, Method::LeastSquares),
    seeded(&ls_parab::ParaboloidLs, Method::LeastSquares),
    plain(&mz_plan::RectangleMz { corner: ls_rect::Corner::Sharp }, Method::MinimumZone),
];

impl FitAlgorithm {
    /// The fitting method, which the parameters of a call do not repeat.
    pub fn method(&self) -> Method {
        self.method
    }

    /// Whether the fit draws random starts and so takes a seed.
    pub fn seeded(&self) -> bool {
        self.seeded
    }

    /// The fit itself.
    pub fn fit(&self) -> &'static dyn Fit {
        self.fit
    }

    fn check_seed(&self, seed: Option<u64>) -> Result<(), KernelError> {
        match (self.seeded, seed) {
            (true, None) => Err(KernelError::InvalidParams { reason: SEED_REQUIRED }),
            (false, Some(_)) => Err(KernelError::InvalidParams { reason: SEED_NOT_ACCEPTED }),
            _ => Ok(()),
        }
    }

    /// Whether the fit takes these parameters at all, which depends on the constraints. Without
    /// points a fit computes nothing: it refuses the parameters, or else that there are no points.
    fn check_params(&self, params: &FitParams) -> Result<(), KernelError> {
        let none = PointsView::new(&[], None).map_err(|e| points::of_fit(&e))?;
        match self.fit.fit(&none, params, None) {
            Err(FitError::InvalidParams { field }) => Err(KernelError::InvalidParams { reason: field }),
            _ => Ok(()),
        }
    }
}

/// Words of an answer, as `fid-fit-cmd` has them.
const PROVEN: &str = "proven to be the best one";
pub(crate) const NOT_PROVEN: &str = "not proven to be the best one";

impl KernelAlgorithm for FitAlgorithm {
    /// The least-squares point, line and plane have a formula. The other least-squares fits search from a few starts,
    /// and their output has no place to say that this proves nothing; that of a zone or an envelope has a certificate.
    fn optimum(&self) -> Option<&'static str> {
        let id = self.fit.algorithm_id();
        match (self.method, id.feature.as_str()) {
            (Method::LeastSquares, "point" | "line2" | "line3" | "plane") => Some(PROVEN),
            (Method::LeastSquares, _) => Some(NOT_PROVEN),
            _ => None,
        }
    }

    fn id(&self) -> AlgorithmId {
        self.fit.algorithm_id()
    }

    fn input_arity(&self) -> InputArity {
        InputArity::exactly(1)
    }

    fn validate(&self, params: &[u8]) -> Result<(), KernelError> {
        self.check_params(&params::decode(params, self.method)?)
    }

    fn run(&self, params: &[u8], seed: Option<u64>, inputs: &[&[u8]]) -> Result<Vec<u8>, KernelError> {
        self.answer(params, seed, inputs).map(|(output, _)| output)
    }

    /// A result that may be a local optimum only is given, and the answer says so, as the fit commands do.
    fn answer(
        &self,
        params: &[u8],
        seed: Option<u64>,
        inputs: &[&[u8]],
    ) -> Result<(Vec<u8>, Option<&'static str>), KernelError> {
        self.check_seed(seed)?;
        let params = params::decode(params, self.method)?;
        // `evaluate` has checked the number of inputs against the card.
        let [input] = inputs else {
            return Err(KernelError::InputArityMismatch { expected: self.input_arity(), got: inputs.len() });
        };
        let pts = points::decode(input)?;
        let (result, flag) = self.fit.fit_flagged(&pts.view()?, &params, seed).map_err(|e| points::of_fit(&e))?;
        let output = encode(&result).map_err(|e| points::of_fit(&e))?;
        Ok((output, if flag { Some(NOT_PROVEN) } else { self.optimum() }))
    }
}

/// The call of fit `id` with typed arguments. Refused: an ID that is not a registered fit
/// (`unknown_algorithm`), parameters with another method, with weights or with a constraint that
/// the fit does not take, a seed that the fit would not use, and no seed where it needs one.
///
/// `-0.0` becomes `+0.0` in the call. The result of record is that of the call, which can differ
/// from a direct call of the function with the `-0.0`.
pub fn call(
    id: &AlgorithmId,
    pts: &PointsView<'_>,
    params: &FitParams,
    seed: Option<u64>,
) -> Result<KernelCall, KernelError> {
    let Some(fit) = FITS.iter().find(|f| f.id() == *id) else {
        return Err(KernelError::UnknownAlgorithm(id.clone()));
    };
    if params.method != fit.method {
        return Err(KernelError::InvalidParams { reason: "method" });
    }
    fit.check_seed(seed)?;
    let encoded = params::encode(params)?;
    fit.check_params(params)?;
    let input = points::encode(pts)?;
    let digest = sha256_digest(&input);
    Ok(KernelCall { algorithm: id.clone(), params: encoded, seed, inputs: vec![(input, digest)] })
}
