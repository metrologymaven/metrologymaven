#![forbid(unsafe_code)]

//! End-to-end STEP AP242 semantic PMI → automated datum hierarchy, GD&T/dimensional
//! inspection plan, canonical `fid-program` v1, and XSD-verified QIF 3.0 compiler (Wave 5.2).
//!
//! # Guarantees
//! - **Zero silent drops:** Every AP242 PMI entity is classified into semantic compiled
//!   datums/DRFs/characteristics, basic nominals, graphic-only annotations, or explicit
//!   [`UnsupportedItem`] records (including cascading `drf_unsupported` propagation).
//! - **Exact authored numerics:** Tolerance values, nominals, plus-minus bounds, and
//!   limits-and-fits codes never pass through `f64` rounding; scientific STEP lexemes are
//!   expanded to exact `xs:decimal` by pure digit shifting.
//! - **Governance boundary (`D-031`):** Dialect cues extracted by `fid-io-pmi` stay strictly
//!   in `proposed_context` (`status == "proposed"`); no governing spec is ever adopted
//!   silently.
//! - **Determinism (`D0`):** `BTreeMap`/`BTreeSet` only, zero wall-clock or random inputs,
//!   deterministic UUIDv5 QPIds, deterministic `Uuid7` step IDs, bit-identical QIF 3.0 XML,
//!   lossless `qif-json/lossless@1`, `qif-norm@1`, and canonical `fid-program` JSON.

pub mod compiler;
pub mod error;
pub mod model;
pub mod program_emit;
pub mod qif_emit;

pub use compiler::{compile_pmi_graph, compile_step_bytes, CompileOptions};
pub use error::PmiPlanError;
pub use model::{
    exact_lexeme_to_xs_decimal, lookup_datum_modifier, lookup_dim_kind, lookup_tol_modifier, lookup_tol_type,
    lookup_zone_form, AuthoredScalar, BasicDimensionSpec, CompiledPmiPlan, DatumCompartment, DatumDefSpec,
    DatumFeatureSpec, DatumModifierKind, DatumRefEntry, DatumTargetSpec, DimCharacteristicSpec, DimKind, DimTolerance,
    DrfSpec, GeomCharacteristicSpec, GeomTolKind, InspectionStep, InspectionStepKind, MaterialCondition,
    TolModifierKind, UnsupportedItem, ZoneShape, DATUM_MODIFIER_TABLE, DIM_KIND_TABLE, TOL_MODIFIER_TABLE,
    TOL_TYPE_TABLE, ZONE_FORM_TABLE,
};
pub use program_emit::{emit_fid_program, CompiledProgram};
pub use qif_emit::{emit_qif3, Qif3Export};

/// Complete end-to-end AP242 PMI compilation bundle: compiled plan IR, XSD-verified QIF 3.0
/// XML + lossless QIF-JSON export, and verified canonical `fid-program` v1.
#[derive(Debug, Clone, PartialEq)]
pub struct PmiPlanBundle {
    pub plan: CompiledPmiPlan,
    pub qif3: Qif3Export,
    pub program: CompiledProgram,
}

/// Compiles raw STEP AP242 bytes all the way through datum hierarchy extraction, topological
/// inspection planning, XSD-verified QIF 3.0 XML + lossless QIF-JSON round-trip, and
/// canonical `fid-program` v1 emission.
pub fn compile_and_export(step_bytes: &[u8], opts: &CompileOptions) -> Result<PmiPlanBundle, PmiPlanError> {
    let plan = compile_step_bytes(step_bytes, opts)?;
    let qif3 = emit_qif3(&plan)?;
    let program = emit_fid_program(&plan)?;
    Ok(PmiPlanBundle { plan, qif3, program })
}
