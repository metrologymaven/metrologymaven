//! Propagation engine functions. Spec node `UNC.PROP`.
//!
//! Only the kernel-side (L0) engine functions live here: pure, single-threaded and I/O-free
//! (KNP-1). Scheduling, storage and commands are in the L2 command crate.
//!
//! Implemented leaves: `UNC.PROP.MCM.BLOCK` ([`mcm::block`]), `UNC.PROP.MCM.INTVL`
//! ([`mcm::interval`]), `UNC.PROP.MCM.ADAPT` ([`mcm::adapt`]), `UNC.PROP.MCM.SAMP`
//! ([`mcm::samples`]), `UNC.PROP.VALID` ([`valid`], [`validate_lpu`]), `UNC.PROP.LPU.TAN`
//! (the operator tangent contract, [`lpu::tan`]), `UNC.PROP.LPU.COMB` (linear propagation,
//! [`propagate_lpu`], rules in [`lpu::comb`]), `UNC.PROP.NLIN` (whether that is good enough,
//! [`nlin`]), `UNC.PROP.MVAR.PARAM` (feature
//! covariances in `fcov-param@1`, [`mvar::param`]), `UNC.PROP.MVAR.VMCM` (joint Monte Carlo
//! covariance and coverage region of a group, [`mvar::vmcm`]) and `UNC.PROP.RANK` (contributor
//! ranking, [`rank`]).

pub mod estimates;
pub mod lpu;
pub mod mcm;
pub mod mvar;
pub mod nlin;
pub mod propagate;
pub mod rank;
pub mod valid;

pub use estimates::{EstimateError, Estimates};
pub use nlin::assess_nonlinearity;
pub use propagate::{propagate_lpu, propagate_lpu_at, Engine, LpuError};
pub use valid::{
    delta_for_u, validate_lpu, ValidateError, ValidateInput, ValidateOutput, ALGORITHM_ID as VALIDATE_LPU_ALGORITHM_ID,
    DEFAULT_N_DIG,
};
