//! The fits of `fid-fit` as kernel algorithms.
//!
//! One input, a point set ([`crate::points`]), and parameters in the encoding of
//! [`crate::params`]. The output is [`fid_fit::contract::encode`] of the fit's result.

use core::fmt;

use fid_fit::contract::{encode, Fit, FitParams, Method, PointsView};
use fid_fit::{ls_cone, ls_cyl, ls_ell, ls_lin, ls_rnd, mcc_cyl, mz_circ, mz_cyl, mz_flat, mz_line3};
use fid_kci::kci::sha256::sha256_digest;
use fid_kci::{AlgorithmId, InputArity, KernelAlgorithm, KernelCall, KernelError};

use crate::{params, points};

/// Reason for a seed in a call of a fit that has no random part.
pub const SEED_NOT_ACCEPTED: &str = "seed_not_accepted";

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

/// The registered fits. [`seeded`](FitAlgorithm::seeded) are those that draw random starts.
pub const FITS: [FitAlgorithm; 16] = [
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
}

impl KernelAlgorithm for FitAlgorithm {
    fn id(&self) -> AlgorithmId {
        self.fit.algorithm_id()
    }

    fn input_arity(&self) -> InputArity {
        InputArity::exactly(1)
    }

    fn validate(&self, params: &[u8]) -> Result<(), KernelError> {
        params::decode(params, self.method).map(|_| ())
    }

    fn run(&self, params: &[u8], seed: Option<u64>, inputs: &[&[u8]]) -> Result<Vec<u8>, KernelError> {
        if seed.is_some() && !self.seeded {
            return Err(KernelError::InvalidParams { reason: SEED_NOT_ACCEPTED });
        }
        let params = params::decode(params, self.method)?;
        // `evaluate` has checked the number of inputs against the card.
        let [input] = inputs else {
            return Err(KernelError::InputArityMismatch { expected: self.input_arity(), got: inputs.len() });
        };
        let pts = points::decode(input)?;
        let result = self.fit.fit(&pts.view()?, &params, seed).map_err(|e| points::of_fit(&e))?;
        encode(&result).map_err(|e| points::of_fit(&e))
    }
}

/// The call of fit `id` with typed arguments. Refused: an ID that is not a registered fit
/// (`unknown_algorithm`), parameters with another method or with weights, and a seed that the
/// fit would not use.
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
    if seed.is_some() && !fit.seeded {
        return Err(KernelError::InvalidParams { reason: SEED_NOT_ACCEPTED });
    }
    let input = points::encode(pts)?;
    let digest = sha256_digest(&input);
    Ok(KernelCall { algorithm: id.clone(), params: params::encode(params)?, seed, inputs: vec![(input, digest)] })
}
