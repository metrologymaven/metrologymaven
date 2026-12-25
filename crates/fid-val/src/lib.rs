//! CI validation harness for Metrology Maven reference datasets (spec nodes `KRN.MAN.VAL.RUN` and
//! `KRN.MAN.VAL.RPT`).
//!
//! Outside the kernel graph: performs bounded file I/O and invokes a kernel artifact process
//! speaking the `fid-kernel-wasm` / `fid-xart` stdin/stdout protocol, compares outputs against
//! reference results using versioned mapping and pass-criteria data files (never hardcoded
//! thresholds), and emits deterministic canonical JSON [`run::RunResults`]. Module [`call`] has the
//! bytes of a call and its answer. Module [`frozen`] reads a frozen release of reference data.
//! Module [`rpt`] makes the report of a kernel release and the evidence of its spec cards from the
//! results.

pub mod call;
pub mod frozen;
pub mod rpt;
pub mod run;

pub use run::{
    load_criteria_dir, load_mapping_table, load_release, parse_release_json, run_validation, ArtifactAnswer,
    ArtifactRunner, CaseOutcome, CaseResult, CommandArtifactRunner, CompareRule, Criteria, CriteriaSet, GroupSummary,
    Mapping, MappingTable, NotRunReason, ParamValue, ReferenceParam, Release, ReleaseCase, RunResults, ValError,
    MAX_ANSWER_BYTES, MAX_CONFIG_BYTES, MAX_RELEASE_BYTES, RUN_RESULTS_SCHEMA,
};
