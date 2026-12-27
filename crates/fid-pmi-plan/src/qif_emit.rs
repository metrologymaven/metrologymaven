#![forbid(unsafe_code)]

//! XSD-verified QIF 3.0 XML emitter and lossless QIF-JSON round-trip verifier.
//!
//! Emits a QIF 3.0 document (`xmlns="http://qifstandards.org/xsd/qif3"`, `versionQIF="3.0.0"`)
//! containing `QPId`, `StandardsDefinitions`, `FileUnits`, `DatumDefinitions`,
//! `DatumTargetDefinitions`, `DatumReferenceFrames`, `Characteristics`, and `Plan`
//! (`OrderedPlanRoot` with `MeasureEvaluateSpecified` steps in exact topological order),
//! then self-verifies the bytes against:
//! 1. `fid_xml::read_slice` (hardened pull reader),
//! 2. `fid_qif::xml::valid::validate_qif_xml` (full QIF 3.0 XSD schema IR, **0 errors**),
//! 3. `fid_qif_model::QIFDocumentType::from_xml_events`,
//! 4. `fid_qif::json::proj::{from_xml, to_json, from_json}` lossless QIF-JSON round-trip, and
//! 5. `fid_qif::norm::normalise` (`qif-norm@1`).

use crate::error::PmiPlanError;
use crate::model::{
    AuthoredScalar, CompiledPmiPlan, DatumCompartment, DatumDefSpec, DatumModifierKind, DatumRefEntry, DatumTargetSpec,
    DimCharacteristicSpec, DimKind, DimTolerance, DrfSpec, GeomCharacteristicSpec, GeomTolKind, InspectionStepKind,
    MaterialCondition, TolModifierKind, ZoneShape,
};
use fid_canon::digest_bytes;
use fid_io_pmi::context::Dialect;
use fid_io_pmi::ValueUnit;
use fid_io_reg::{Budget, Principal};
use fid_io_step::{AngleUnit, StepLengthUnit};
use fid_qif::json::{digest as qif_digest, proj};
use fid_qif::norm;
use fid_qif::xml::valid::validate_qif_xml;
use fid_qif_model::{schema, FromXmlEvents, QIFDocumentType};
use fid_types::Digest;
use std::collections::BTreeSet;
use std::fmt::Write as _;

const QIF_NS: &str = "http://qifstandards.org/xsd/qif3";

/// Verified QIF 3.0 XML & lossless QIF-JSON export artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Qif3Export {
    /// Complete QIF 3.0 XML bytes (`versionQIF="3.0.0"`), verified with 0 XSD errors.
    pub xml_bytes: Vec<u8>,
    /// Canonical `qif-json/lossless@1` bytes produced from the verified QIF model.
    pub canonical_json_bytes: Vec<u8>,
    /// Canonical `qif-norm@1` normalised XML bytes.
    pub normalised_xml_bytes: Vec<u8>,
    /// SHA-256 digest of `xml_bytes`.
    pub xml_digest: Digest,
    /// SHA-256 digest of `canonical_json_bytes`.
    pub canonical_json_digest: Digest,
    /// SHA-256 digest of `normalised_xml_bytes`.
    pub normalised_digest: Digest,
}

/// Emits and self-verifies a QIF 3.0 XML + lossless QIF-JSON document from `plan`.
pub fn emit_qif3(plan: &CompiledPmiPlan) -> Result<Qif3Export, PmiPlanError> {
    let xml = render_qif3_xml(plan)?;
    let xml_bytes = xml.into_bytes();

    // 1. Parse via hardened XML reader and validate against full QIF 3.0 XSD IR.
    let ir = schema().map_err(|e| PmiPlanError::Qif(format!("load QIF 3.0 schema IR: {e}")))?;
    let budget_read = Budget::new(Principal::Script, &Default::default())
        .map_err(|e| PmiPlanError::Budget(format!("XML read budget: {e}")))?;
    let events = fid_xml::read_slice(&xml_bytes, budget_read)
        .map_err(|e| PmiPlanError::Qif(format!("XML pull reader rejected emitted QIF: {e}")))?;

    let mut budget_valid = Budget::new(Principal::Script, &Default::default())
        .map_err(|e| PmiPlanError::Budget(format!("XML validate budget: {e}")))?;
    let report = validate_qif_xml(ir, &events, &mut budget_valid)
        .map_err(|e| PmiPlanError::Qif(format!("QIF 3.0 validator error: {e}")))?;
    if report.total > 0 {
        let first = report
            .listed
            .first()
            .map(|f| format!("{} ({})", f.rule, f.detail))
            .unwrap_or_else(|| "unknown violation".to_string());
        return Err(PmiPlanError::Qif(format!(
            "emitted QIF 3.0 failed XSD validation with {} finding(s); first: {first}",
            report.total
        )));
    }

    // 2. Typed QIFDocumentType check.
    QIFDocumentType::from_xml_events(events).map_err(|e| {
        PmiPlanError::Qif(format!("QIFDocumentType check failed ({}/{}): {}", e.r#type, e.facet, e.code()))
    })?;

    // 3. Lossless QIF-XML -> QIF-JSON -> QIF-XML model round-trip & canonical digest.
    let model = proj::from_xml_with(ir, &xml_bytes)
        .map_err(|e| PmiPlanError::Qif(format!("QIF-JSON from_xml failed: {} {:?}", e.code, e.pointers)))?;
    let json_val = proj::to_json_with(ir, &model)
        .map_err(|e| PmiPlanError::Qif(format!("QIF-JSON to_json failed: {} {:?}", e.code, e.pointers)))?;
    let round_tripped = proj::from_json_with(ir, &json_val)
        .map_err(|e| PmiPlanError::Qif(format!("QIF-JSON from_json failed: {} {:?}", e.code, e.pointers)))?;
    if round_tripped != model {
        let diff = first_node_diff(&model.root, &round_tripped.root, "");
        return Err(PmiPlanError::Qif(format!("QIF-JSON lossless round-trip diverged from source QIF model: {diff}")));
    }
    let canonical_json_bytes = qif_digest::qif_canonical_bytes(&model)
        .map_err(|e| PmiPlanError::Qif(format!("QIF canonical JSON digest failed: {} {:?}", e.code, e.pointers)))?;

    // 4. `qif-norm@1` canonical normalisation.
    let normalised_xml_bytes =
        norm::normalise(&xml_bytes).map_err(|e| PmiPlanError::Qif(format!("qif-norm@1 failed: {e}")))?;

    let xml_digest = Digest::from_bytes(digest_bytes(&xml_bytes).0);
    let canonical_json_digest = Digest::from_bytes(digest_bytes(&canonical_json_bytes).0);
    let normalised_digest = Digest::from_bytes(digest_bytes(&normalised_xml_bytes).0);

    Ok(Qif3Export {
        xml_bytes,
        canonical_json_bytes,
        normalised_xml_bytes,
        xml_digest,
        canonical_json_digest,
        normalised_digest,
    })
}

fn render_qif3_xml(plan: &CompiledPmiPlan) -> Result<String, PmiPlanError> {
    let mut out = String::with_capacity(4096);
    let _ = write!(out, "<QIFDocument xmlns=\"{QIF_NS}\" versionQIF=\"3.0.0\" idMax=\"{}\">", plan.id_max);
    let _ = write!(out, "<QPId>{}</QPId>", plan.document_qpid);

    // Document-level traceability attributes (source digest + proposed-only context status).
    let mut doc_attrs: Vec<(String, String)> = vec![("source_step_sha256".into(), plan.source_digest.to_string())];
    if let Some(ctx) = &plan.proposed_context {
        let dialect = match ctx.dialect {
            Dialect::AsmeY145 => "ASME_Y14_5",
            Dialect::IsoGps => "ISO_GPS",
            Dialect::Unknown => "UNKNOWN",
        };
        doc_attrs.push(("proposed_spec_context_status".into(), ctx.status().to_string()));
        doc_attrs.push(("proposed_spec_dialect".into(), dialect.to_string()));
        if let Some(ed) = &ctx.edition {
            doc_attrs.push(("proposed_spec_edition".into(), ed.clone()));
        }
    }
    doc_attrs.push(("graphic_only_count".into(), plan.graphic_only_entities.len().to_string()));
    doc_attrs.push(("unsupported_count".into(), plan.unsupported.len().to_string()));
    doc_attrs.push(("basic_dimension_count".into(), plan.basic_dimensions.len().to_string()));
    write_str_attributes(&mut out, &doc_attrs);

    // StandardsDefinitions (required target for Characteristics/FormalStandardId).
    let (org_enum, designator, year) = standard_metadata(plan);
    let _ = write!(out, "<StandardsDefinitions n=\"1\"><Standard id=\"{}\">", plan.standard_qif_id);
    write_str_attributes(&mut out, &[("adoption_status".into(), "proposed_not_adopted".into())]);
    if let Some(org) = org_enum {
        let _ = write!(
            out,
            "<Organization><StandardsOrganizationEnum>{org}</StandardsOrganizationEnum></Organization><Designator>{designator}</Designator>"
        );
    } else {
        let _ = write!(
            out,
            "<Organization><OtherStandardsOrganization>UNSPECIFIED</OtherStandardsOrganization></Organization><Designator>{designator}</Designator>"
        );
    }
    if let Some(y) = year {
        let _ = write!(out, "<Year>{}</Year>", escape_xml_text(&y));
    }
    out.push_str("</Standard></StandardsDefinitions>");

    // FileUnits (PrimaryUnits + OtherUnits for any secondary linear/angular units used by
    // multi-context characteristics so QIF 3.0 LinearUnitKeyref / AngularUnitKeyref hold, P2-1).
    let ang_name = angle_unit_qif(plan.angle_unit);
    let len_name = length_unit_qif(plan.length_unit);
    let (other_ang, other_len) = collect_other_units(plan, ang_name, len_name);
    let _ = write!(
        out,
        "<FileUnits><PrimaryUnits><AngularUnit><UnitName>{ang_name}</UnitName></AngularUnit><LinearUnit><UnitName>{len_name}</UnitName></LinearUnit></PrimaryUnits>"
    );
    if !other_ang.is_empty() || !other_len.is_empty() {
        let total_other = other_ang.len() + other_len.len();
        let _ = write!(out, "<OtherUnits n=\"{total_other}\">");
        for u in other_ang {
            let _ = write!(out, "<AngularUnit><UnitName>{u}</UnitName></AngularUnit>");
        }
        for u in other_len {
            let _ = write!(out, "<LinearUnit><UnitName>{u}</UnitName></LinearUnit>");
        }
        out.push_str("</OtherUnits>");
    }
    out.push_str("</FileUnits>");

    // DatumDefinitions.
    if !plan.datums.is_empty() {
        let _ = write!(out, "<DatumDefinitions n=\"{}\">", plan.datums.len());
        for d in &plan.datums {
            write_datum_definition(&mut out, d);
        }
        out.push_str("</DatumDefinitions>");
    }

    // DatumTargetDefinitions.
    if !plan.datum_targets.is_empty() {
        let _ = write!(out, "<DatumTargetDefinitions n=\"{}\">", plan.datum_targets.len());
        for t in &plan.datum_targets {
            write_datum_target(&mut out, t);
        }
        out.push_str("</DatumTargetDefinitions>");
    }

    // DatumReferenceFrames.
    if !plan.drfs.is_empty() {
        let _ = write!(out, "<DatumReferenceFrames n=\"{}\">", plan.drfs.len());
        for drf in &plan.drfs {
            write_drf(&mut out, drf)?;
        }
        out.push_str("</DatumReferenceFrames>");
    }

    // Characteristics & OrderedPlanRoot (emitted when at least 1 characteristic exists).
    let total_chars = plan.characteristic_count();
    if total_chars > 0 {
        enum CharRef<'a> {
            Geom(&'a GeomCharacteristicSpec),
            Dim(&'a DimCharacteristicSpec),
        }
        impl CharRef<'_> {
            fn sort_key(&self) -> (&'static str, u64) {
                match self {
                    Self::Geom(g) => (g.kind.qif_prefix(), g.entity),
                    Self::Dim(d) => (d.kind.qif_prefix(), d.entity),
                }
            }
        }
        let mut ordered_chars: Vec<CharRef<'_>> = Vec::with_capacity(total_chars);
        ordered_chars.extend(plan.geometric_characteristics.iter().map(CharRef::Geom));
        ordered_chars.extend(plan.dimensional_characteristics.iter().map(CharRef::Dim));
        ordered_chars.sort_by_key(CharRef::sort_key);

        let _ = write!(out, "<Characteristics><FormalStandardId>{}</FormalStandardId>", plan.standard_qif_id);

        let _ = write!(out, "<CharacteristicDefinitions n=\"{total_chars}\">");
        for c in &ordered_chars {
            match c {
                CharRef::Geom(g) => write_geom_definition(&mut out, g)?,
                CharRef::Dim(d) => write_dim_definition(&mut out, d)?,
            }
        }
        out.push_str("</CharacteristicDefinitions>");

        let _ = write!(out, "<CharacteristicNominals n=\"{total_chars}\">");
        for c in &ordered_chars {
            match c {
                CharRef::Geom(g) => write_geom_nominal(&mut out, g),
                CharRef::Dim(d) => write_dim_nominal(&mut out, d)?,
            }
        }
        out.push_str("</CharacteristicNominals>");

        let _ = write!(out, "<CharacteristicItems n=\"{total_chars}\">");
        for c in &ordered_chars {
            match c {
                CharRef::Geom(g) => write_geom_item(&mut out, g),
                CharRef::Dim(d) => write_dim_item(&mut out, d),
            }
        }
        out.push_str("</CharacteristicItems></Characteristics>");

        // Plan section: OrderedPlanRoot referencing every characteristic item in topological order.
        let eval_steps: Vec<_> = plan
            .steps
            .iter()
            .filter(|s| !matches!(s.kind, InspectionStepKind::DefineDatum | InspectionStepKind::BuildDrf))
            .collect();
        if !eval_steps.is_empty() {
            let _ = write!(out, "<Plan><OrderedPlanRoot><Steps n=\"{}\">", eval_steps.len());
            for (idx, step) in eval_steps.iter().enumerate() {
                let seq_num = idx + 1;
                let _ = write!(
                    out,
                    "<NumberedPlanElement><SequenceNumber>{seq_num}</SequenceNumber><MeasureEvaluateSpecified><CharacteristicItemIds n=\"1\"><Id>{}</Id></CharacteristicItemIds></MeasureEvaluateSpecified></NumberedPlanElement>",
                    step.qif_id
                );
            }
            out.push_str("</Steps></OrderedPlanRoot></Plan>");
        }
    }

    out.push_str("</QIFDocument>");
    Ok(out)
}

fn standard_metadata(plan: &CompiledPmiPlan) -> (Option<&'static str>, &'static str, Option<String>) {
    let edition = plan.proposed_context.as_ref().and_then(|c| c.edition.clone());
    match plan.proposed_context.as_ref().map(|c| c.dialect) {
        Some(Dialect::AsmeY145) => (Some("ASME"), "Y14.5", edition),
        Some(Dialect::IsoGps) => (Some("ISO"), "1101", edition),
        Some(Dialect::Unknown) | None => (None, "UNSPECIFIED", edition),
    }
}

fn length_unit_qif(u: StepLengthUnit) -> &'static str {
    u.symbol()
}

fn angle_unit_qif(u: AngleUnit) -> &'static str {
    match u {
        AngleUnit::Radian => "radian",
        AngleUnit::Degree => "degree",
    }
}

/// Collects every linear/angular unit referenced by compiled characteristics that differs from
/// `PrimaryUnits`, so `<OtherUnits>` declares them before `LinearUnitKeyref`/`AngularUnitKeyref` (P2-1).
fn collect_other_units(
    plan: &CompiledPmiPlan,
    primary_ang: &str,
    primary_len: &str,
) -> (BTreeSet<&'static str>, BTreeSet<&'static str>) {
    let mut other_ang: BTreeSet<&'static str> = BTreeSet::new();
    let mut other_len: BTreeSet<&'static str> = BTreeSet::new();
    let mut record = |unit: ValueUnit| match unit {
        ValueUnit::Length(u) => {
            let name = length_unit_qif(u);
            if name != primary_len {
                other_len.insert(name);
            }
        }
        ValueUnit::Angle(u) => {
            let name = angle_unit_qif(u);
            if name != primary_ang {
                other_ang.insert(name);
            }
        }
        ValueUnit::Unresolved => {}
    };
    for g in &plan.geometric_characteristics {
        record(g.tolerance_value.unit);
    }
    for d in &plan.dimensional_characteristics {
        if let Some(nom) = &d.nominal {
            record(nom.unit);
        }
        if let DimTolerance::PlusMinus { lower, upper } = &d.tolerance {
            record(lower.unit);
            record(upper.unit);
        }
    }
    (other_ang, other_len)
}

/// Strictly emits a QIF 3.0 `LinearValueType`: refuses any non-`Length` unit instead of
/// silently inheriting `<FileUnits>` linear units (B4).
fn write_linear_value_elem(out: &mut String, tag: &str, sc: &AuthoredScalar) -> Result<(), PmiPlanError> {
    let ValueUnit::Length(u) = sc.unit else {
        return Err(PmiPlanError::Qif(format!(
            "cannot emit {tag} as LinearValueType with non-length unit {}",
            sc.unit_str()
        )));
    };
    let _ = write!(out, "<{tag} linearUnit=\"{}\">{}</{tag}>", length_unit_qif(u), escape_xml_text(&sc.xml_decimal));
    Ok(())
}

/// Strictly emits a QIF 3.0 `AngularValueType`: refuses any non-`Angle` unit (B4).
fn write_angular_value_elem(out: &mut String, tag: &str, sc: &AuthoredScalar) -> Result<(), PmiPlanError> {
    let ValueUnit::Angle(a) = sc.unit else {
        return Err(PmiPlanError::Qif(format!(
            "cannot emit {tag} as AngularValueType with non-angular unit {}",
            sc.unit_str()
        )));
    };
    let _ = write!(out, "<{tag} angularUnit=\"{}\">{}</{tag}>", angle_unit_qif(a), escape_xml_text(&sc.xml_decimal));
    Ok(())
}

fn write_str_attributes(out: &mut String, pairs: &[(String, String)]) {
    if pairs.is_empty() {
        return;
    }
    let _ = write!(out, "<Attributes n=\"{}\">", pairs.len());
    for (k, v) in pairs {
        let _ = write!(out, "<AttributeStr name=\"{}\" value=\"{}\"/>", escape_xml_attr(k), escape_xml_attr(v));
    }
    out.push_str("</Attributes>");
}

fn write_datum_definition(out: &mut String, d: &DatumDefSpec) {
    let _ = write!(out, "<DatumDefinition id=\"{}\">", d.qif_id);
    let mut attrs = vec![("step_entity".into(), d.entity.to_string()), ("fid_qpid".into(), d.qpid.to_string())];
    if !d.face_entities.is_empty() {
        let faces = d.face_entities.iter().map(u64::to_string).collect::<Vec<_>>().join(",");
        attrs.push(("step_faces".into(), faces));
    }
    write_str_attributes(out, &attrs);
    let _ = write!(out, "<DatumLabel>{}</DatumLabel>", escape_xml_text(&d.label));
    out.push_str("</DatumDefinition>");
}

fn write_datum_target(out: &mut String, t: &DatumTargetSpec) {
    let _ = write!(out, "<DatumTarget id=\"{}\">", t.qif_id);
    let mut attrs = vec![("step_entity".into(), t.entity.to_string()), ("fid_qpid".into(), t.qpid.to_string())];
    for (idx, sc) in t.sizes.iter().enumerate() {
        attrs.push((format!("size_{idx}"), format!("{} {}", sc.lexeme, sc.unit_str())));
    }
    write_str_attributes(out, &attrs);
    let _ = write!(out, "<DatumTargetLabel>{}</DatumTargetLabel>", escape_xml_text(&t.label));
    out.push_str("</DatumTarget>");
}

fn write_drf(out: &mut String, drf: &DrfSpec) -> Result<(), PmiPlanError> {
    let _ = write!(out, "<DatumReferenceFrame id=\"{}\">", drf.qif_id);
    write_str_attributes(
        out,
        &[
            ("step_entity".into(), drf.entity.to_string()),
            ("fid_qpid".into(), drf.qpid.to_string()),
            ("drf_callout".into(), drf.display_label.clone()),
        ],
    );
    if !drf.compartments.is_empty() {
        let _ = write!(out, "<Datums n=\"{}\">", drf.compartments.len());
        for comp in &drf.compartments {
            write_compartment(out, comp)?;
        }
        out.push_str("</Datums>");
    }
    let _ = write!(out, "<Name>{}</Name>", escape_xml_text(&drf.display_label));
    out.push_str("</DatumReferenceFrame>");
    Ok(())
}

/// Emits one QIF 3.0 `SimpleDatum` (`DatumType`), preserving every accepted datum modifier
/// in exact XSD element order (B3).
fn write_simple_datum(out: &mut String, e: &DatumRefEntry) -> Result<(), PmiPlanError> {
    for &m in &e.modifiers {
        if !m.is_emittable_in_qif() {
            return Err(PmiPlanError::Qif(format!(
                "datum modifier {} cannot be emitted in QIF 3.0 DatumType",
                m.as_str()
            )));
        }
    }
    let _ = write!(
        out,
        "<SimpleDatum><DatumDefinitionId>{}</DatumDefinitionId><MaterialModifier>{}</MaterialModifier><ReferencedComponent>ACTUAL</ReferencedComponent>",
        e.datum_qif_id,
        e.material_condition.qif_enum()
    );
    if e.modifiers.contains(&DatumModifierKind::Translation) {
        out.push_str("<DatumTranslation><DatumTranslationAllowed>true</DatumTranslationAllowed></DatumTranslation>");
    }
    if let Some(dm) = e.modifiers.iter().find_map(|m| m.qif_diameter_modifier()) {
        let _ = write!(out, "<DiameterModifier>{dm}</DiameterModifier>");
    }
    if let Some(sm) = e.modifiers.iter().find_map(|m| m.qif_section_modifier()) {
        let _ = write!(out, "<SectionModifier>{sm}</SectionModifier>");
    }
    if e.modifiers.contains(&DatumModifierKind::ContactingFeature) {
        out.push_str("<ContactingFeature>true</ContactingFeature>");
    }
    if e.modifiers.contains(&DatumModifierKind::DistanceVariable) {
        out.push_str("<DistanceVariable>true</DistanceVariable>");
    }
    out.push_str("</SimpleDatum>");
    Ok(())
}

fn write_compartment(out: &mut String, comp: &DatumCompartment) -> Result<(), PmiPlanError> {
    out.push_str("<Datum>");
    if comp.is_compound() {
        let _ = write!(out, "<CompoundDatum n=\"{}\">", comp.entries.len());
        for (idx, e) in comp.entries.iter().enumerate() {
            out.push_str("<Datum>");
            write_simple_datum(out, e)?;
            let _ = write!(out, "<SequenceNumber>{}</SequenceNumber></Datum>", idx + 1);
        }
        out.push_str("</CompoundDatum>");
    } else if let Some(e) = comp.entries.first() {
        write_simple_datum(out, e)?;
    }
    let Some(prec) = comp.qif_precedence_enum() else {
        return Err(PmiPlanError::Qif(format!("unsupported DRF precedence {}", comp.precedence)));
    };
    let _ = write!(out, "<Precedence><PrecedenceEnum>{prec}</PrecedenceEnum></Precedence></Datum>");
    Ok(())
}

fn write_geom_definition(out: &mut String, g: &GeomCharacteristicSpec) -> Result<(), PmiPlanError> {
    for &m in &g.modifiers {
        if !m.is_emittable_for(g.kind) {
            return Err(PmiPlanError::Qif(format!(
                "tolerance modifier {} cannot be emitted on {}",
                m.as_str(),
                g.kind.as_str()
            )));
        }
    }

    let prefix = g.kind.qif_prefix();
    let _ = write!(out, "<{prefix}CharacteristicDefinition id=\"{}\">", g.qif_def_id);

    let mut attrs = vec![
        ("step_entity".into(), g.entity.to_string()),
        ("fid_qpid".into(), g.qpid.to_string()),
        ("authored_lexeme".into(), g.tolerance_value.lexeme.clone()),
        ("authored_unit".into(), g.tolerance_value.unit_str().to_string()),
    ];
    if !g.face_entities.is_empty() {
        attrs.push(("step_faces".into(), g.face_entities.iter().map(u64::to_string).collect::<Vec<_>>().join(",")));
    }
    write_str_attributes(out, &attrs);

    let _ = write!(out, "<Name>{}</Name>", escape_xml_text(&format!("{}_{}", g.kind.as_str(), g.entity)));

    // Shared boolean modifier flags (order matches CharacteristicDefinitionBaseType).
    if g.modifiers.contains(&TolModifierKind::FreeState) {
        out.push_str("<FreeState>true</FreeState>");
    }
    if g.modifiers.contains(&TolModifierKind::Statistical) {
        out.push_str("<StatisticalCharacteristic>true</StatisticalCharacteristic>");
    }
    if g.modifiers.contains(&TolModifierKind::CommonZone) {
        out.push_str("<CommonZone>true</CommonZone>");
    }
    if g.modifiers.contains(&TolModifierKind::EnvelopeRequirement) {
        out.push_str("<EnvelopeRequirement>true</EnvelopeRequirement>");
    }
    if g.modifiers.contains(&TolModifierKind::Independency) {
        out.push_str("<Independency>true</Independency>");
    }
    if g.modifiers.contains(&TolModifierKind::SeparateZone) {
        out.push_str("<SeparateZone>true</SeparateZone>");
    }

    match g.kind {
        GeomTolKind::Flatness => {
            write_linear_value_elem(out, "ToleranceValue", &g.tolerance_value)?;
            if g.material_condition != MaterialCondition::None {
                let _ = write!(out, "<MaterialCondition>{}</MaterialCondition>", g.material_condition.qif_enum());
            }
            if g.modifiers.contains(&TolModifierKind::NotConvex) {
                out.push_str("<NotConvex>true</NotConvex>");
            }
        }
        GeomTolKind::Straightness => {
            write_linear_value_elem(out, "ToleranceValue", &g.tolerance_value)?;
            if g.material_condition != MaterialCondition::None {
                let _ = write!(out, "<MaterialCondition>{}</MaterialCondition>", g.material_condition.qif_enum());
            }
            match g.zone_shape {
                ZoneShape::Diametrical => out.push_str("<ZoneShape><DiametricalZone/></ZoneShape>"),
                _ => out.push_str("<ZoneShape><NonDiametricalZone/></ZoneShape>"),
            }
        }
        GeomTolKind::Roundness | GeomTolKind::Cylindricity => {
            write_linear_value_elem(out, "ToleranceValue", &g.tolerance_value)?;
        }
        GeomTolKind::SurfaceProfile | GeomTolKind::LineProfile => {
            write_linear_value_elem(out, "ToleranceValue", &g.tolerance_value)?;
            if let Some(drf_id) = g.drf_qif_id {
                let _ = write!(out, "<DatumReferenceFrameId>{drf_id}</DatumReferenceFrameId>");
            }
        }
        GeomTolKind::Perpendicularity | GeomTolKind::Parallelism | GeomTolKind::Angularity => {
            write_linear_value_elem(out, "ToleranceValue", &g.tolerance_value)?;
            if let Some(drf_id) = g.drf_qif_id {
                let _ = write!(out, "<DatumReferenceFrameId>{drf_id}</DatumReferenceFrameId>");
            }
            let _ = write!(out, "<MaterialCondition>{}</MaterialCondition>", g.material_condition.qif_enum());
            match g.zone_shape {
                ZoneShape::Diametrical => out.push_str("<ZoneShape><DiametricalZone/></ZoneShape>"),
                _ => out.push_str("<ZoneShape><PlanarZone/></ZoneShape>"),
            }
            if g.modifiers.contains(&TolModifierKind::TangentPlane) {
                out.push_str("<TangentPlane>true</TangentPlane>");
            }
        }
        GeomTolKind::Position => {
            write_linear_value_elem(out, "ToleranceValue", &g.tolerance_value)?;
            if let Some(drf_id) = g.drf_qif_id {
                let _ = write!(out, "<DatumReferenceFrameId>{drf_id}</DatumReferenceFrameId>");
            }
            let _ = write!(out, "<MaterialCondition>{}</MaterialCondition>", g.material_condition.qif_enum());
            match g.zone_shape {
                ZoneShape::Spherical => out.push_str("<ZoneShape><SphericalZone/></ZoneShape>"),
                ZoneShape::NonDiametrical | ZoneShape::Planar => {
                    out.push_str("<ZoneShape><NonDiametricalZone/></ZoneShape>")
                }
                ZoneShape::Diametrical | ZoneShape::Default => {
                    out.push_str("<ZoneShape><DiametricalZone/></ZoneShape>")
                }
            }
        }
        GeomTolKind::Concentricity => {
            write_linear_value_elem(out, "ToleranceValue", &g.tolerance_value)?;
            if let Some(drf_id) = g.drf_qif_id {
                let _ = write!(out, "<DatumReferenceFrameId>{drf_id}</DatumReferenceFrameId>");
            }
            match g.zone_shape {
                ZoneShape::Spherical => out.push_str("<ZoneShape><SphericalZone/></ZoneShape>"),
                ZoneShape::NonDiametrical | ZoneShape::Planar => {
                    out.push_str("<ZoneShape><NonDiametricalZone/></ZoneShape>")
                }
                ZoneShape::Diametrical | ZoneShape::Default => {
                    out.push_str("<ZoneShape><DiametricalZone/></ZoneShape>")
                }
            }
        }
        GeomTolKind::Coaxiality => {
            write_linear_value_elem(out, "ToleranceValue", &g.tolerance_value)?;
            if let Some(drf_id) = g.drf_qif_id {
                let _ = write!(out, "<DatumReferenceFrameId>{drf_id}</DatumReferenceFrameId>");
            }
            match g.zone_shape {
                ZoneShape::NonDiametrical | ZoneShape::Planar => {
                    out.push_str("<ZoneShape><NonDiametricalZone/></ZoneShape>")
                }
                ZoneShape::Diametrical | ZoneShape::Default => {
                    out.push_str("<ZoneShape><DiametricalZone/></ZoneShape>")
                }
                ZoneShape::Spherical => {
                    return Err(PmiPlanError::Qif(
                        "CoaxialityZoneShapeType does not support SphericalZone in QIF 3.0".to_string(),
                    ));
                }
            }
        }
        GeomTolKind::Symmetry | GeomTolKind::CircularRunout | GeomTolKind::TotalRunout => {
            write_linear_value_elem(out, "ToleranceValue", &g.tolerance_value)?;
            if let Some(drf_id) = g.drf_qif_id {
                let _ = write!(out, "<DatumReferenceFrameId>{drf_id}</DatumReferenceFrameId>");
            }
        }
    }

    let _ = write!(out, "</{prefix}CharacteristicDefinition>");
    Ok(())
}

fn write_geom_nominal(out: &mut String, g: &GeomCharacteristicSpec) {
    let prefix = g.kind.qif_prefix();
    let _ = write!(out, "<{prefix}CharacteristicNominal id=\"{}\">", g.qif_nom_id);
    if g.kind == GeomTolKind::LineProfile {
        write_str_attributes(out, &[("synthesized_section_vector".into(), "true".into())]);
    }
    let _ = write!(out, "<CharacteristicDefinitionId>{}</CharacteristicDefinitionId>", g.qif_def_id);
    if g.kind == GeomTolKind::LineProfile {
        out.push_str("<Vector>0 0 1</Vector>");
    }
    let _ = write!(out, "</{prefix}CharacteristicNominal>");
}

fn write_geom_item(out: &mut String, g: &GeomCharacteristicSpec) {
    let prefix = g.kind.qif_prefix();
    let _ = write!(out, "<{prefix}CharacteristicItem id=\"{}\">", g.qif_item_id);
    write_str_attributes(out, &[("fid_qpid".into(), g.qpid.to_string()), ("step_entity".into(), g.entity.to_string())]);
    let _ =
        write!(out, "<CharacteristicNominalId>{}</CharacteristicNominalId></{prefix}CharacteristicItem>", g.qif_nom_id);
}

fn write_dim_definition(out: &mut String, d: &DimCharacteristicSpec) -> Result<(), PmiPlanError> {
    let prefix = d.kind.qif_prefix();
    let _ = write!(out, "<{prefix}CharacteristicDefinition id=\"{}\">", d.qif_def_id);
    let mut attrs = vec![("step_entity".into(), d.entity.to_string()), ("fid_qpid".into(), d.qpid.to_string())];
    if let Some(nom) = &d.nominal {
        attrs.push(("authored_nominal_lexeme".into(), nom.lexeme.clone()));
    }
    if !d.face_entities.is_empty() {
        attrs.push(("step_faces".into(), d.face_entities.iter().map(u64::to_string).collect::<Vec<_>>().join(",")));
    }
    if let DimTolerance::LimitsAndFits { form_variance, grade, raw_text, .. } = &d.tolerance {
        attrs.push(("authored_fit_code".into(), format!("{form_variance}{grade}")));
        attrs.push(("authored_fit_raw".into(), raw_text.as_display().to_string()));
    }
    write_str_attributes(out, &attrs);
    let _ = write!(out, "<Name>{}</Name>", escape_xml_text(&format!("{}_{}", d.kind.as_str(), d.entity)));

    match &d.tolerance {
        DimTolerance::PlusMinus { lower, upper } => {
            out.push_str("<Tolerance>");
            if d.kind == DimKind::AngleBetween {
                write_angular_value_elem(out, "MaxValue", upper)?;
                write_angular_value_elem(out, "MinValue", lower)?;
            } else {
                write_linear_value_elem(out, "MaxValue", upper)?;
                write_linear_value_elem(out, "MinValue", lower)?;
            }
            out.push_str("<DefinedAsLimit>false</DefinedAsLimit></Tolerance>");
        }
        DimTolerance::LimitsAndFits { form_variance, zone_variance, grade, .. } => {
            if d.kind != DimKind::Diameter {
                return Err(PmiPlanError::Qif(format!(
                    "LimitsAndFitsSpecification is not supported on {} in QIF 3.0",
                    d.kind.as_str()
                )));
            }
            let _ = write!(
                out,
                "<LimitsAndFitsSpecification zoneVariance=\"{}\"><FormVariance>{}</FormVariance><Grade>{}</Grade></LimitsAndFitsSpecification>",
                escape_xml_attr(zone_variance),
                escape_xml_text(form_variance),
                escape_xml_text(grade)
            );
        }
    }

    let _ = write!(out, "</{prefix}CharacteristicDefinition>");
    Ok(())
}

fn write_dim_nominal(out: &mut String, d: &DimCharacteristicSpec) -> Result<(), PmiPlanError> {
    let prefix = d.kind.qif_prefix();
    let _ = write!(
        out,
        "<{prefix}CharacteristicNominal id=\"{}\"><CharacteristicDefinitionId>{}</CharacteristicDefinitionId>",
        d.qif_nom_id, d.qif_def_id
    );
    if let Some(nom) = &d.nominal {
        if d.kind == DimKind::AngleBetween {
            write_angular_value_elem(out, "TargetValue", nom)?;
        } else {
            write_linear_value_elem(out, "TargetValue", nom)?;
        }
    }
    match d.kind {
        DimKind::DistanceBetween => out.push_str("<AnalysisMode>THREEDIMENSIONAL</AnalysisMode>"),
        DimKind::AngleBetween => out.push_str("<AnalysisMode>TWODIMENSIONAL</AnalysisMode>"),
        _ => {}
    }
    let _ = write!(out, "</{prefix}CharacteristicNominal>");
    Ok(())
}

fn write_dim_item(out: &mut String, d: &DimCharacteristicSpec) {
    let prefix = d.kind.qif_prefix();
    let _ = write!(out, "<{prefix}CharacteristicItem id=\"{}\">", d.qif_item_id);
    write_str_attributes(out, &[("fid_qpid".into(), d.qpid.to_string()), ("step_entity".into(), d.entity.to_string())]);
    let _ =
        write!(out, "<CharacteristicNominalId>{}</CharacteristicNominalId></{prefix}CharacteristicItem>", d.qif_nom_id);
}

fn escape_xml_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\u{FFFE}' | '\u{FFFF}' => {}
            c if c.is_control() && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

fn escape_xml_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' => out.push_str("&#x9;"),
            '\u{FFFE}' | '\u{FFFF}' => {}
            c if c.is_control() && c != ' ' => {}
            c => out.push(c),
        }
    }
    out
}

fn first_node_diff(a: &proj::Node, b: &proj::Node, path: &str) -> String {
    let here = format!("{path}/{}", a.name);
    if a.name != b.name {
        return format!("{here}: name {:?} != {:?}", a.name, b.name);
    }
    if a.ty != b.ty {
        return format!("{here}: ty {:?} != {:?}", a.ty, b.ty);
    }
    if a.explicit != b.explicit {
        return format!("{here}: explicit {} != {}", a.explicit, b.explicit);
    }
    if a.attrs != b.attrs {
        return format!("{here}: attrs {:?} != {:?}", a.attrs, b.attrs);
    }
    if a.text != b.text {
        return format!("{here}: text {:?} != {:?}", a.text, b.text);
    }
    if a.children.len() != b.children.len() {
        return format!("{here}: children len {} != {}", a.children.len(), b.children.len());
    }
    for (i, (ca, cb)) in a.children.iter().zip(&b.children).enumerate() {
        if ca != cb {
            return first_node_diff(ca, cb, &format!("{here}[{i}]"));
        }
    }
    format!("{here}: extensions/blob differ")
}
