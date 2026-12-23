//! Kernel uncertainty types of Metrology Maven (spec node `UNC`). Pure Rust, no I/O, no
//! `unsafe`; kernel graph, KNP-1 (floating-point work only through `fid-num`).
//!
//! Implemented leaves: `UNC.UEC.STMT` (the [`EvidenceClass`] enumeration and the validated
//! [`UncertaintyStatement`] with its canonical JSON and digest, see [`statement`]),
//! `UNC.UEC.CLASS` (evidence class assignment, rule set `uec-assign@1`, see [`uec`]),
//! `UNC.UEC.QIF` (pure QIF 3.0 uncertainty statement mapping `qif-unc-map@1`, see
//! [`uec::qif_map`]),
//! `UNC.MODEL.DIST` (input distributions, moments, seeded sampling and the correlation check,
//! see [`dist`]), `UNC.MODEL.GRAPH.SCHEMA` (the Uncertainty Model graph types, the
//! `uncertainty-model/v1` document, its canonical form and digest, see [`model`]),
//! `UNC.MODEL.GRAPH.CHECK` (structural validation into a `ValidModel`, see
//! [`model::validate`]),
//! `UNC.PROP.MCM.BLOCK` (trial-block sampling and per-trial kernel evaluation, see
//! [`prop::mcm::block`]), `UNC.PROP.MCM.INTVL` (Monte Carlo coverage intervals and estimate
//! outputs from samples, see [`prop::mcm::interval`]), `UNC.PROP.MCM.ADAPT` (the adaptive
//! stopping rule `mcm-adapt@1` and trial cap, see [`prop::mcm::adapt`]),
//! `UNC.PROP.MCM.SAMP` (retained sample sets `mcm-samples@1` and their digest, see
//! [`prop::mcm::samples`]), `UNC.PROP.VALID` (validation of LPU against Monte Carlo,
//! `unc.prop.validate_lpu@1.0.0`, see [`prop::valid`]) and `UNC.PROP.LPU.TAN` (the operator
//! tangent contract, the tangent table and the `tangent-coverage@1` report, see
//! [`prop::lpu::tan`]; its test-only central-difference harness is `tangent_harness`, behind
//! the `tangent-harness` feature), `UNC.PROP.LPU.COMB` (linear propagation through the model
//! graph with its coverage factor, `unc.prop.lpu@1.0.0`, see [`prop::propagate_lpu`]),
//! `UNC.PROP.NLIN` (whether that linear result can be trusted, see [`prop::nlin`]) and
//! `UNC.PROP.MVAR.PARAM` (the feature covariance type and
//! the `fcov-param@1` parameterisations, see [`prop::mvar::param`]), `UNC.PROP.MVAR.VMCM`
//! (joint Monte Carlo sample covariance and Mahalanobis coverage region of a characteristic
//! group, see [`prop::mvar::vmcm`]), `UNC.PROP.RANK` (contributor ranking,
//! `unc.prop.rank@1.0.0`, see [`prop::rank`]), `UNC.INST.PORT.SPH` (the Cartesian
//! covariance of a spherical tracker or total-station observation, `unc.inst.sph_cov@1.0.0`,
//! see [`inst::sph`]), `UNC.INST.PORT.ARM` (the covariance of an articulated-arm probing
//! point without joint data, `unc.inst.arm_cov@1.0.0`, see [`inst::arm`]) and
//! `UNC.INST.PORT.OPT` (the covariance of an optical scanner point from range and incidence,
//! `unc.inst.opt_cov@1.0.0`, see [`inst::opt`]) and `UNC.INST.WEIGHT` (the weight matrix and
//! whitening factor of an observation covariance, `unc.inst.weights@1.0.0`, see
//! [`inst::weight`]) and `UNC.MODEL.CONTRIB.STYLUS` (the effective stylus tip radius
//! uncertainty from a probe qualification, `unc.contrib.stylus_radius@1.0.0`, see
//! [`contrib::stylus`]) and `UNC.MODEL.CONTRIB.THERM` (the thermal expansion deviation of a
//! length, `unc.contrib.thermal@1.0.0`, see [`contrib::thermal`]) and `UNC.MODEL.CONTRIB.LIN` (the weighted
//! sum of a budget, `unc.op.linear@1.0.0`, see [`contrib::linear`]) and `UNC.MODEL.CONTRIB.PROD`
//! (`unc.op.product@1.0.0`, see [`contrib::product`]), and a circle fitted to the points of a model (`unc.op.fit_circle@1.0.0`, see
//! [`contrib::circle`]).
//!
//! The `statement` module never computes an uncertainty. It holds what other nodes computed
//! or a person declared, and refuses any statement that breaks the invariants.

pub mod cards;
pub mod contrib;
pub mod dist;
pub mod inst;
pub mod model;
pub mod plain;
pub mod prop;
pub mod stack;
pub mod statement;
#[cfg(feature = "tangent-harness")]
pub mod tangent_harness;
pub mod uec;

pub use statement::{
    Contributor, CoverageInterval, EvidenceClass, Expanded, IntervalKind, Mark, Method, ModelRef, NlinVerdict,
    Nonlinearity, PrincipalKind, Provenance, SourceKind, SourceRef, StatementParts, StmtError, Uec0Reason,
    UncertaintyStatement,
};
