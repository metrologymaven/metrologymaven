//! Tier-G Reference Data Library generator foundation (spec node `UNC.RDL.GEN.HPREC`).
//!
//! Provides pure-Rust 256-bit (~77 decimal digits) deterministic floating-point arithmetic
//! ([`hp::Hp`]), exact 16-significant-digit ties-to-even rounding ([`hp::round16`]),
//! high-precision Gauss-Newton refinement with Householder QR ([`hp::hp_refine`]), seeded
//! geometry draws via `fid_num::rng::Cursor` (`KRN.NUM.RNG`), and canonical
//! [`hp::GeneratorRecord`] + [`hp::ReferenceValue`] formatting.
//!
//! Module [`ls`] builds the least-squares null-space families (spec node `UNC.RDL.GEN.LSNULL`);
//! module [`geom`] adds the partial-coverage and extreme-aspect-ratio families on top of it
//! (spec node `UNC.RDL.GEN.GEOM`); module [`stress`] adds the noise-level and outlier stress
//! families (spec node `UNC.RDL.GEN.STRESS`). Module [`make`] and the program `fid-rdl-make` turn
//! their cases into a release candidate (spec node `UNC.RDL.GEN.MAKE`).
//!
//! Intentionally depends on **no** kernel fit or solver crate (REQ-UNC.RDL.GEN.HPREC-004).

pub mod geom;
pub mod hp;
pub mod ls;
pub mod make;
pub mod stress;
pub mod xcheck;

pub use hp::{
    geometry_rng, hp_refine, hp_uniform, round16, Decimal16, GeneratorRecord, Hp, HpCert, HpError, ReferenceValue,
    MAX_REFINE_ITERATIONS, MIN_REFERENCE_DIGITS, PRECISION_BITS,
};
pub use ls::{
    check_batch, generate, generate_case, positive_definite_margin, Family, FamilyParams, GeneratedCase, LsError,
    PdRefusal, FAMILY_VERSION, MAX_CASES, MAX_POINTS, REFERENCE_DIGITS,
};
pub use xcheck::{
    finalize, finalize_from_json, finalize_rdl_datasets, CrossCheck, CrossCheckStatus, OracleResultFile, RecordOutput,
    XCheckError, XCheckRecord, GENERATOR_TOOL_ID, MAX_ORACLE_FILE_BYTES, ORACLE_RESULT_SCHEMA,
};
