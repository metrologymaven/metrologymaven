#![forbid(unsafe_code)]

//! Deterministic `fid-program` v1 emitter for compiled AP242 PMI inspection plans.
//!
//! Emits a canonical RFC 8785 `fid-program` JSON document whose steps invoke Metrology Maven
//! GD&T and dimensional commands in exact topological dependency order, preserves all
//! accepted datum/tolerance modifiers and lossless 64-bit STEP entity IDs (`CValue::U64`),
//! and self-verifies the output through [`fid_program::Program::parse`] and
//! [`fid_program::analyse_flow`].
//!
//! Governance boundary (`D-031`): if `plan.proposed_context` carries dialect evidence from
//! the STEP file, it is emitted strictly as a non-executing comment step — NEVER as an
//! automatic `gdt.set_governing_spec@1` adoption!

use crate::error::PmiPlanError;
use crate::model::{CompiledPmiPlan, DimTolerance, InspectionStepKind};
use fid_canon::{digest_bytes, CValue};
use fid_program::{analyse_flow, Arg, Program, Severity, Step, StepKind, TypeReport, Uuid7, FORMAT_VERSION};
use fid_types::Digest;
use std::collections::BTreeMap;

/// Fixed deterministic epoch (`2026-01-01T00:00:00Z` in ms) used when synthesizing
/// `D0` reproducible `Uuid7` IDs from `(source_digest, tag, index)`.
const DETERMINISTIC_UUID7_MS: u64 = 1_767_225_600_000;

/// Verified canonical `fid-program` v1 artifact compiled from a [`CompiledPmiPlan`].
#[derive(Debug, Clone, PartialEq)]
pub struct CompiledProgram {
    /// Parsed and verified `fid-program` v1 structure.
    pub program: Program,
    /// RFC 8785 canonical JSON bytes (accepted by [`Program::parse`]).
    pub canonical_bytes: Vec<u8>,
    /// Canonical SHA-256 digest of `canonical_bytes`.
    pub digest: Digest,
}

/// Emits and self-verifies a canonical `fid-program` v1 inspection program for `plan`.
pub fn emit_fid_program(plan: &CompiledPmiPlan) -> Result<CompiledProgram, PmiPlanError> {
    let program_id = derive_uuid7(&plan.source_digest, "program", 0);

    let mut meta: BTreeMap<String, CValue> = BTreeMap::new();
    meta.insert("generator".to_string(), CValue::Str("fid-pmi-plan/1".to_string()));
    meta.insert("source_step_sha256".to_string(), CValue::Str(plan.source_digest.to_string()));
    meta.insert("document_qpid".to_string(), CValue::Str(plan.document_qpid.to_string()));
    meta.insert("length_unit".to_string(), CValue::Str(plan.length_unit.symbol().to_string()));
    meta.insert("angle_unit".to_string(), CValue::Str(plan.angle_unit.as_str().to_string()));

    let mut main: Vec<Step> = Vec::new();
    let mut step_nonce: u64 = 1;

    // Non-executing provenance & proposed-context comment (D-031: never auto-adopt dialect).
    let proposal_note = match &plan.proposed_context {
        Some(ctx) => format!(
            "Auto-compiled from STEP AP242 ({}). Proposed spec context (NOT adopted; operator confirmation required): {:?} {:?}.",
            plan.source_digest, ctx.dialect, ctx.edition
        ),
        None => format!(
            "Auto-compiled from STEP AP242 ({}). No governing spec dialect proposed; operator must set governing spec before evaluation.",
            plan.source_digest
        ),
    };
    main.push(Step {
        step_id: derive_uuid7(&plan.source_digest, "step", step_nonce),
        kind: StepKind::Comment { text: proposal_note },
    });
    step_nonce = step_nonce.checked_add(1).ok_or_else(|| PmiPlanError::Program("step nonce overflow".to_string()))?;

    let datum_by_ent: BTreeMap<u64, _> = plan.datums.iter().map(|d| (d.entity, d)).collect();
    let drf_by_ent: BTreeMap<u64, _> = plan.drfs.iter().map(|r| (r.entity, r)).collect();
    let geom_by_ent: BTreeMap<u64, _> = plan.geometric_characteristics.iter().map(|g| (g.entity, g)).collect();
    let dim_by_ent: BTreeMap<u64, _> = plan.dimensional_characteristics.iter().map(|d| (d.entity, d)).collect();

    for step in &plan.steps {
        let mut args: BTreeMap<String, Arg> = BTreeMap::new();
        args.insert("source_step_entity".to_string(), Arg::Literal(CValue::U64(step.source_entity)));
        args.insert("qif_id".to_string(), Arg::Literal(CValue::Num(f64::from(step.qif_id))));

        match step.kind {
            InspectionStepKind::DefineDatum => {
                if let Some(d) = datum_by_ent.get(&step.source_entity) {
                    args.insert("label".to_string(), Arg::Literal(CValue::Str(d.label.clone())));
                    args.insert("qpid".to_string(), Arg::Literal(CValue::Str(d.qpid.to_string())));
                    args.insert(
                        "face_entities".to_string(),
                        Arg::Literal(CValue::Arr(d.face_entities.iter().map(|&f| CValue::U64(f)).collect())),
                    );
                }
            }
            InspectionStepKind::BuildDrf => {
                if let Some(r) = drf_by_ent.get(&step.source_entity) {
                    args.insert("callout".to_string(), Arg::Literal(CValue::Str(r.display_label.clone())));
                    args.insert("qpid".to_string(), Arg::Literal(CValue::Str(r.qpid.to_string())));
                    let comps = r
                        .compartments
                        .iter()
                        .map(|c| {
                            let mut obj = BTreeMap::new();
                            obj.insert("precedence".to_string(), CValue::Num(f64::from(c.precedence)));
                            obj.insert("compound".to_string(), CValue::Bool(c.is_compound()));
                            let entries = c
                                .entries
                                .iter()
                                .map(|e| {
                                    let mut eo = BTreeMap::new();
                                    eo.insert("datum_label".to_string(), CValue::Str(e.datum_label.clone()));
                                    eo.insert("datum_qif_id".to_string(), CValue::Num(f64::from(e.datum_qif_id)));
                                    eo.insert(
                                        "material_condition".to_string(),
                                        CValue::Str(e.material_condition.qif_enum().to_string()),
                                    );
                                    eo.insert(
                                        "modifiers".to_string(),
                                        CValue::Arr(
                                            e.modifiers.iter().map(|m| CValue::Str(m.as_str().into())).collect(),
                                        ),
                                    );
                                    CValue::Obj(eo)
                                })
                                .collect();
                            obj.insert("datums".to_string(), CValue::Arr(entries));
                            CValue::Obj(obj)
                        })
                        .collect();
                    args.insert("compartments".to_string(), Arg::Literal(CValue::Arr(comps)));
                }
            }
            InspectionStepKind::EvaluateDimension => {
                if let Some(d) = dim_by_ent.get(&step.source_entity) {
                    args.insert("characteristic_kind".to_string(), Arg::Literal(CValue::Str(d.kind.as_str().into())));
                    args.insert("qpid".to_string(), Arg::Literal(CValue::Str(d.qpid.to_string())));
                    if let Some(nom) = &d.nominal {
                        args.insert("nominal_lexeme".to_string(), Arg::Literal(CValue::Str(nom.lexeme.clone())));
                        args.insert("unit".to_string(), Arg::Literal(CValue::Str(nom.unit_str().into())));
                    }
                    match &d.tolerance {
                        DimTolerance::PlusMinus { lower, upper } => {
                            args.insert("lower_lexeme".to_string(), Arg::Literal(CValue::Str(lower.lexeme.clone())));
                            args.insert("lower_unit".to_string(), Arg::Literal(CValue::Str(lower.unit_str().into())));
                            args.insert("upper_lexeme".to_string(), Arg::Literal(CValue::Str(upper.lexeme.clone())));
                            args.insert("upper_unit".to_string(), Arg::Literal(CValue::Str(upper.unit_str().into())));
                            if d.nominal.is_none() {
                                args.insert("unit".to_string(), Arg::Literal(CValue::Str(upper.unit_str().into())));
                            }
                        }
                        DimTolerance::LimitsAndFits { form_variance, zone_variance, grade, raw_text } => {
                            args.insert(
                                "fit_code".to_string(),
                                Arg::Literal(CValue::Str(format!("{form_variance}{grade}"))),
                            );
                            args.insert(
                                "fit_zone_variance".to_string(),
                                Arg::Literal(CValue::Str(zone_variance.clone())),
                            );
                            args.insert(
                                "fit_raw_text".to_string(),
                                Arg::Literal(CValue::Str(raw_text.as_display().to_string())),
                            );
                        }
                    }
                    args.insert(
                        "face_entities".to_string(),
                        Arg::Literal(CValue::Arr(d.face_entities.iter().map(|&f| CValue::U64(f)).collect())),
                    );
                }
            }
            InspectionStepKind::EvaluateForm
            | InspectionStepKind::EvaluateOrientation
            | InspectionStepKind::EvaluateProfile
            | InspectionStepKind::EvaluateLocation
            | InspectionStepKind::EvaluateRunout => {
                if let Some(g) = geom_by_ent.get(&step.source_entity) {
                    args.insert("characteristic_kind".to_string(), Arg::Literal(CValue::Str(g.kind.as_str().into())));
                    args.insert("qpid".to_string(), Arg::Literal(CValue::Str(g.qpid.to_string())));
                    args.insert(
                        "tolerance_lexeme".to_string(),
                        Arg::Literal(CValue::Str(g.tolerance_value.lexeme.clone())),
                    );
                    args.insert("unit".to_string(), Arg::Literal(CValue::Str(g.tolerance_value.unit_str().into())));
                    args.insert(
                        "material_condition".to_string(),
                        Arg::Literal(CValue::Str(g.material_condition.qif_enum().into())),
                    );
                    args.insert("zone_shape".to_string(), Arg::Literal(CValue::Str(g.zone_shape.as_str().into())));
                    args.insert(
                        "modifiers".to_string(),
                        Arg::Literal(CValue::Arr(g.modifiers.iter().map(|m| CValue::Str(m.as_str().into())).collect())),
                    );
                    if let Some(drf_id) = g.drf_qif_id {
                        args.insert("drf_qif_id".to_string(), Arg::Literal(CValue::Num(f64::from(drf_id))));
                    }
                    if let Some(drf_lbl) = &g.drf_label {
                        args.insert("drf_callout".to_string(), Arg::Literal(CValue::Str(drf_lbl.clone())));
                    }
                    args.insert(
                        "face_entities".to_string(),
                        Arg::Literal(CValue::Arr(g.face_entities.iter().map(|&f| CValue::U64(f)).collect())),
                    );
                }
            }
        }

        main.push(Step {
            step_id: derive_uuid7(&plan.source_digest, "step", step_nonce),
            kind: StepKind::Invoke { command: step.command.clone(), major: 1, args, bind: None },
        });
        step_nonce =
            step_nonce.checked_add(1).ok_or_else(|| PmiPlanError::Program("step nonce overflow".to_string()))?;
    }

    let program = Program {
        format_version: FORMAT_VERSION,
        program_id,
        meta,
        params: Vec::new(),
        variants: None,
        variables: Vec::new(),
        subroutines: Vec::new(),
        main,
    };

    let canonical_bytes =
        program.to_canonical().map_err(|e| PmiPlanError::Program(format!("serialize fid-program: {e}")))?;
    let reparsed = Program::parse(&canonical_bytes)
        .map_err(|e| PmiPlanError::Program(format!("self-verify fid-program parse: {e}")))?;
    let flow = analyse_flow(&reparsed, &TypeReport::default());
    if let Some(err) = flow.diagnostics.iter().find(|d| d.severity() == Severity::Error) {
        return Err(PmiPlanError::Program(format!("fid-program flow error: {:?}", err.code)));
    }
    let digest = reparsed.digest().map_err(|e| PmiPlanError::Program(format!("fid-program digest: {e}")))?;

    Ok(CompiledProgram { program: reparsed, canonical_bytes, digest })
}

fn derive_uuid7(source_digest: &Digest, tag: &str, index: u64) -> Uuid7 {
    let payload = format!("fid-pmi-plan:{source_digest}:{tag}:{index}");
    let hash = digest_bytes(payload.as_bytes()).0;
    let mut rand = [0u8; 10];
    rand.copy_from_slice(&hash[..10]);
    Uuid7::from_parts(DETERMINISTIC_UUID7_MS.saturating_add(index), rand)
}
