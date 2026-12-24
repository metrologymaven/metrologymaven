#![forbid(unsafe_code)]

//! STEP AP242 semantic PMI → deterministic inspection plan compiler.
//!
//! Walks [`PmiGraph`] (from `fid-io-pmi`) and [`P21File`] (from `fid-io-step`) in ascending
//! entity order, strictly fail-closed on unsupported DRFs, modifiers, zone forms, per-unit
//! refinements, unresolved/mismatched units, and malformed tolerances.

use crate::error::PmiPlanError;
use crate::model::{
    lookup_datum_modifier, lookup_dim_kind, lookup_tol_modifier, lookup_tol_type, lookup_zone_form, AuthoredScalar,
    BasicDimensionSpec, CompiledPmiPlan, DatumCompartment, DatumDefSpec, DatumFeatureSpec, DatumModifierKind,
    DatumRefEntry, DatumTargetSpec, DimCharacteristicSpec, DimKind, DimTolerance, DrfSpec, GeomCharacteristicSpec,
    InspectionStep, InspectionStepKind, MaterialCondition, TolModifierKind, UnsupportedItem, ZoneShape,
};
use fid_canon::{digest_bytes, CValue};
use fid_io_pmi::{read_pmi_with, PmiClass, PmiGraph, PmiItem, PmiKind, PmiOptions, ValueUnit};
use fid_io_reg::{Budget, LimitRequest, Limits, Principal, UntrustedText};
use fid_io_step::{
    parse_with, resolve_header, AngleUnit, HeaderOptions, P21File, Param, ParseOptions, StepHeaderInfo, StepLengthUnit,
};
use fid_project::{IdService, ReplaySource, Uuid};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

const MAX_PARAM_DEPTH: u8 = 8;

/// Options controlling bounded STEP parsing, header resolution, and AP242 PMI compilation.
#[derive(Debug, Clone)]
pub struct CompileOptions {
    pub parse: ParseOptions,
    pub header: HeaderOptions,
    pub pmi: PmiOptions,
    pub io_limits: Limits,
}

impl Default for CompileOptions {
    fn default() -> Self {
        Self {
            parse: ParseOptions::default(),
            header: HeaderOptions::default(),
            pmi: PmiOptions::default(),
            io_limits: Limits::DEFAULT,
        }
    }
}

/// Parses raw ISO 10303-21 STEP AP242 bytes under bounded limits and compiles all semantic
/// PMI into a deterministic [`CompiledPmiPlan`].
pub fn compile_step_bytes(step_bytes: &[u8], opts: &CompileOptions) -> Result<CompiledPmiPlan, PmiPlanError> {
    let source_digest = Digest::from_bytes(digest_bytes(step_bytes).0);
    let req = LimitRequest {
        bytes: Some(opts.io_limits.bytes()),
        elements: Some(opts.io_limits.elements()),
        depth: Some(opts.io_limits.depth()),
        alloc: Some(opts.io_limits.alloc()),
        wall_ms: Some(opts.io_limits.wall_ms()),
    };
    let mut budget =
        Budget::new(Principal::Human, &req).map_err(|e| PmiPlanError::Budget(format!("STEP budget: {e}")))?;
    let file = parse_with(step_bytes, &mut budget, &opts.parse)
        .map_err(|e| PmiPlanError::StepParse(format!("STEP Part-21 parse: {e}")))?;
    let header = resolve_header(&file, &opts.header)
        .map_err(|e| PmiPlanError::Header(format!("STEP header resolution: {e}")))?;
    let graph = read_pmi_with(&file, &header, &opts.pmi)
        .map_err(|e| PmiPlanError::Pmi(format!("AP242 PMI extraction: {e}")))?;
    compile_pmi_graph(source_digest, &file, &header, &graph)
}

/// Compiles an already-parsed [`P21File`], [`StepHeaderInfo`], and [`PmiGraph`] into a
/// deterministic [`CompiledPmiPlan`].
pub fn compile_pmi_graph(
    source_digest: Digest,
    file: &P21File,
    header: &StepHeaderInfo,
    graph: &PmiGraph,
) -> Result<CompiledPmiPlan, PmiPlanError> {
    let mut ids = DeterministicIds::new(&source_digest)?;
    let document_qpid = ids.document_qpid();
    let standard_qif_id = ids.next_qif_id()?;

    let (length_unit, angle_unit) = primary_units(header);
    let mut unsupported: Vec<UnsupportedItem> = Vec::new();
    let mut graphic_only_entities: Vec<u64> = Vec::new();
    let mut unresolved_entities: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    let mut rejected_drfs: BTreeSet<u64> = BTreeSet::new();

    // Index helper relationships in the STEP file (iterating BTreeMap in deterministic order).
    let aspect_rels = collect_shape_aspect_relationships(file);
    let zones = collect_tolerance_zone_shapes(file, graph);
    let zone_shapes = zones.shapes;
    let rejected_zone_tols = zones.rejected_tols;
    let consumed_zone_entities = zones.consumed;
    let dim_reps = collect_dim_representations(file, graph);
    let dim_tols = collect_dim_tolerances(file, graph);

    for (&ent, item) in &graph.items {
        if !item.link_unresolved.is_empty() {
            unresolved_entities.insert(ent, item.link_unresolved.clone());
        }
        match item.class {
            PmiClass::GraphicOnly => graphic_only_entities.push(ent),
            PmiClass::Unsupported => {
                if item.kind == PmiKind::DatumSystem || item.types.iter().any(|t| t.as_str() == "DATUM_SYSTEM") {
                    rejected_drfs.insert(ent);
                }
                if consumed_zone_entities.contains(&ent) {
                    continue;
                }
                let reason = item.unsupported.map_or("unsupported", |r| r.as_str());
                let types = item.types.iter().map(|t| t.as_str()).collect::<Vec<_>>().join("+");
                unsupported.push(UnsupportedItem {
                    entity: ent,
                    kind: item.kind.as_str().to_string(),
                    cause: reason.to_string(),
                    detail: types,
                });
            }
            PmiClass::Semantic => {}
        }
    }

    // 1. Datum features (`DATUM_FEATURE`).
    let mut datum_features: Vec<DatumFeatureSpec> = Vec::new();
    let mut datum_feature_map: BTreeMap<u64, usize> = BTreeMap::new();
    for (&ent, item) in &graph.items {
        if item.class != PmiClass::Semantic || item.kind != PmiKind::DatumFeature {
            continue;
        }
        let name = extract_step_text(item, &["DATUM_FEATURE", "SHAPE_ASPECT"], 0)
            .unwrap_or_else(|| UntrustedText::from_string(format!("DF_{ent}")));
        let qif_id = ids.next_qif_id()?;
        let qpid = ids.derive_qpid(ent, "datum_feature")?;
        datum_feature_map.insert(ent, datum_features.len());
        datum_features.push(DatumFeatureSpec { entity: ent, name, face_entities: item.links.clone(), qif_id, qpid });
    }

    // 2. Datum targets (`DATUM_TARGET`).
    let mut datum_targets: Vec<DatumTargetSpec> = Vec::new();
    let mut valid_datum_target_ids: BTreeSet<u64> = BTreeSet::new();
    for (&ent, item) in &graph.items {
        if item.class != PmiClass::Semantic || item.kind != PmiKind::DatumTarget {
            continue;
        }
        let raw_name = extract_step_string(item, &["DATUM_TARGET", "SHAPE_ASPECT"], 0).unwrap_or_default();
        let target_id_raw = extract_step_string(item, &["DATUM_TARGET"], 4).unwrap_or_default();
        let candidate_label = if !raw_name.trim().is_empty() {
            raw_name.trim().to_string()
        } else if !target_id_raw.trim().is_empty() {
            format!("T{}", target_id_raw.trim())
        } else {
            format!("DT_{ent}")
        };
        let label = sanitize_xml_token(&candidate_label).unwrap_or_else(|| format!("DT_{ent}"));
        let target_id =
            extract_step_text(item, &["DATUM_TARGET"], 4).unwrap_or_else(|| UntrustedText::from_string(String::new()));
        let mut sizes = Vec::with_capacity(item.values.len());
        let mut target_err: Option<UnsupportedItem> = None;
        for v in &item.values {
            let Some(lex) = v.lexeme.as_deref() else {
                target_err = Some(UnsupportedItem {
                    entity: ent,
                    kind: "datum_target".to_string(),
                    cause: "invalid_datum_target_size".to_string(),
                    detail: format!("datum target measure #{} missing authored lexeme", v.measure),
                });
                break;
            };
            let Some(s) = AuthoredScalar::from_lexeme(lex, v.unit) else {
                target_err = Some(UnsupportedItem {
                    entity: ent,
                    kind: "datum_target".to_string(),
                    cause: "invalid_datum_target_size".to_string(),
                    detail: format!("datum target measure #{} has invalid lexeme", v.measure),
                });
                break;
            };
            match s.unit {
                ValueUnit::Length(_) => sizes.push(s),
                ValueUnit::Unresolved => {
                    target_err = Some(UnsupportedItem {
                        entity: ent,
                        kind: "datum_target".to_string(),
                        cause: "unresolved_unit".to_string(),
                        detail: format!("datum target measure #{} unit is unresolved", v.measure),
                    });
                    break;
                }
                ValueUnit::Angle(a) => {
                    target_err = Some(UnsupportedItem {
                        entity: ent,
                        kind: "datum_target".to_string(),
                        cause: "incompatible_unit_kind".to_string(),
                        detail: format!("datum target size requires length unit, got {}", a.as_str()),
                    });
                    break;
                }
            }
        }
        if let Some(unsup) = target_err {
            unsupported.push(unsup);
            continue;
        }
        let qif_id = ids.next_qif_id()?;
        let qpid = ids.derive_qpid(ent, "datum_target")?;
        valid_datum_target_ids.insert(ent);
        datum_targets.push(DatumTargetSpec {
            entity: ent,
            label,
            target_id,
            sizes,
            face_entities: item.links.clone(),
            qif_id,
            qpid,
        });
    }

    // 3. Datums (`DATUM`).
    let mut datums: Vec<DatumDefSpec> = Vec::new();
    let mut datum_by_entity: BTreeMap<u64, usize> = BTreeMap::new();
    let mut feature_to_datum: BTreeMap<u64, u64> = BTreeMap::new();
    for (&ent, item) in &graph.items {
        if item.class != PmiClass::Semantic || item.kind != PmiKind::Datum {
            continue;
        }
        let raw_label = extract_datum_label(item);
        let Some(label) = validate_nmtoken(&raw_label) else {
            unsupported.push(UnsupportedItem {
                entity: ent,
                kind: "datum".to_string(),
                cause: "invalid_datum_label".to_string(),
                detail: format!("datum label {raw_label:?} is not a valid QIF NMTOKEN"),
            });
            continue;
        };
        let mut feature_entities: BTreeSet<u64> = BTreeSet::new();
        let mut face_entities: BTreeSet<u64> = item.links.iter().copied().collect();
        let mut target_entities: BTreeSet<u64> = BTreeSet::new();
        if let Some(peers) = aspect_rels.get(&ent) {
            for &peer in peers {
                if let Some(&df_idx) = datum_feature_map.get(&peer) {
                    if let Some(df) = datum_features.get(df_idx) {
                        feature_entities.insert(peer);
                        feature_to_datum.entry(peer).or_insert(ent);
                        face_entities.extend(df.face_entities.iter().copied());
                    }
                } else if valid_datum_target_ids.contains(&peer) {
                    target_entities.insert(peer);
                    if let Some(ti) = graph.items.get(&peer) {
                        face_entities.extend(ti.links.iter().copied());
                    }
                }
            }
        }
        let qif_id = ids.next_qif_id()?;
        let qpid = ids.derive_qpid(ent, "datum_definition")?;
        datum_by_entity.insert(ent, datums.len());
        datums.push(DatumDefSpec {
            entity: ent,
            label,
            feature_entities: feature_entities.into_iter().collect(),
            face_entities: face_entities.into_iter().collect(),
            target_entities: target_entities.into_iter().collect(),
            qif_id,
            qpid,
        });
    }

    // 4. Datum Reference Frames (`DATUM_SYSTEM`).
    let mut drfs: Vec<DrfSpec> = Vec::new();
    let mut drf_by_entity: BTreeMap<u64, usize> = BTreeMap::new();

    for (&ent, item) in &graph.items {
        if item.class != PmiClass::Semantic || item.kind != PmiKind::DatumSystem {
            continue;
        }
        match build_drf(ent, item, file, graph, &datums, &datum_by_entity, &feature_to_datum, &mut ids) {
            Ok(drf) => {
                drf_by_entity.insert(ent, drfs.len());
                drfs.push(drf);
            }
            Err(unsup) => {
                rejected_drfs.insert(ent);
                unsupported.push(unsup);
            }
        }
    }

    // 5. Geometric Tolerances (`PmiKind::Tolerance`).
    let mut geometric_characteristics: Vec<GeomCharacteristicSpec> = Vec::new();
    for (&ent, item) in &graph.items {
        if item.class != PmiClass::Semantic || item.kind != PmiKind::Tolerance {
            continue;
        }
        match build_geom_tolerance(
            ent,
            item,
            file,
            &zone_shapes,
            &rejected_zone_tols,
            &drfs,
            &drf_by_entity,
            &rejected_drfs,
            &mut ids,
        ) {
            Ok(spec) => geometric_characteristics.push(spec),
            Err(unsup) => unsupported.push(unsup),
        }
    }

    // 6. Semantic Dimensions (`DIMENSIONAL_SIZE` / `DIMENSIONAL_LOCATION`).
    let mut dimensional_characteristics: Vec<DimCharacteristicSpec> = Vec::new();
    let mut basic_dimensions: Vec<BasicDimensionSpec> = Vec::new();
    for (&ent, item) in &graph.items {
        if item.class != PmiClass::Semantic || item.kind != PmiKind::Dimension {
            continue;
        }
        match build_dimension(ent, item, file, graph, &dim_reps, &dim_tols, &mut ids)? {
            DimBuildOut::Characteristic(spec) => dimensional_characteristics.push(spec),
            DimBuildOut::Basic(spec) => basic_dimensions.push(spec),
            DimBuildOut::Unsupported(unsup) => unsupported.push(unsup),
        }
    }

    // Sort unsupported items deterministically by (entity, cause, detail).
    unsupported.sort_by(|a, b| (a.entity, &a.cause, &a.detail).cmp(&(b.entity, &b.cause, &b.detail)));

    // 7. Build topologically ordered inspection plan schedule.
    let steps = schedule_inspection_steps(&datums, &drfs, &geometric_characteristics, &dimensional_characteristics)?;

    Ok(CompiledPmiPlan {
        source_digest,
        document_qpid,
        proposed_context: graph.proposed_context.clone(),
        length_unit,
        angle_unit,
        id_max: ids.id_max(),
        standard_qif_id,
        datum_features,
        datums,
        datum_targets,
        drfs,
        geometric_characteristics,
        dimensional_characteristics,
        basic_dimensions,
        unsupported,
        graphic_only_entities,
        unresolved_entities,
        steps,
    })
}

struct DeterministicIds {
    namespace: Uuid,
    next_id: u32,
    doc_qpid: Uuid,
}

impl DeterministicIds {
    fn new(source_digest: &Digest) -> Result<Self, PmiPlanError> {
        let mut empty = ReplaySource::new(Vec::new());
        let existing = Vec::new();
        let svc = IdService::new(Uuid::NIL, &mut empty, &existing);
        let namespace = svc
            .derive_v5(&CValue::Str(format!("fid-pmi-plan:{source_digest}")))
            .map_err(|e| PmiPlanError::Canonical(format!("derive namespace UUIDv5: {e}")))?;
        let doc_svc = IdService::new(namespace, &mut empty, &existing);
        let doc_qpid = doc_svc
            .derive_v5(&CValue::Str("qif:document".to_string()))
            .map_err(|e| PmiPlanError::Canonical(format!("derive document QPId: {e}")))?;
        Ok(Self { namespace, next_id: 0, doc_qpid })
    }

    fn document_qpid(&self) -> Uuid {
        self.doc_qpid
    }

    fn next_qif_id(&mut self) -> Result<u32, PmiPlanError> {
        self.next_id = self.next_id.checked_add(1).ok_or_else(|| PmiPlanError::Canonical("QIF ID overflow".into()))?;
        Ok(self.next_id)
    }

    fn id_max(&self) -> u32 {
        self.next_id.max(1)
    }

    fn derive_qpid(&self, entity: u64, role: &str) -> Result<Uuid, PmiPlanError> {
        let mut empty = ReplaySource::new(Vec::new());
        let existing = Vec::new();
        let svc = IdService::new(self.namespace, &mut empty, &existing);
        svc.derive_v5(&CValue::Str(format!("{role}:#{entity}")))
            .map_err(|e| PmiPlanError::Canonical(format!("derive QPId for #{entity}/{role}: {e}")))
    }
}

fn primary_units(header: &StepHeaderInfo) -> (StepLengthUnit, AngleUnit) {
    let mut len = StepLengthUnit::Mm;
    let mut ang = AngleUnit::Radian;
    if let Some((_, ctx)) = header.contexts.iter().next() {
        len = ctx.length_unit;
        if let Some(a) = ctx.angle {
            ang = a;
        }
    }
    (len, ang)
}

fn part_params<'a>(item: &'a PmiItem, names: &[&str]) -> Option<&'a [Param]> {
    for &wanted in names {
        if let Some((_, params)) = item.raw.iter().find(|(n, _)| n.as_str() == wanted) {
            return Some(params.as_slice());
        }
    }
    if item.raw.len() == 1 {
        return Some(item.raw[0].1.as_slice());
    }
    None
}

fn extract_step_string(item: &PmiItem, names: &[&str], idx: usize) -> Option<String> {
    extract_step_text(item, names, idx).map(|t| t.as_display().to_string())
}

fn extract_step_text(item: &PmiItem, names: &[&str], idx: usize) -> Option<UntrustedText> {
    for &wanted in names {
        if let Some((_, params)) = item.raw.iter().find(|(n, _)| n.as_str() == wanted) {
            if let Some(Param::Str(s)) = params.get(idx) {
                return Some(s.to_untrusted());
            }
        }
    }
    if item.raw.len() == 1 {
        if let Some(Param::Str(s)) = item.raw[0].1.get(idx) {
            return Some(s.to_untrusted());
        }
    }
    None
}

fn extract_datum_label(item: &PmiItem) -> String {
    if let Some((_, params)) = item.raw.iter().find(|(n, _)| n.as_str() == "DATUM") {
        if let Some(Param::Str(s)) = params.get(4) {
            let txt = s.to_untrusted().as_display().to_string().trim().to_string();
            if !txt.is_empty() {
                return txt;
            }
        }
        if let Some(Param::Str(s)) = params.first() {
            let txt = s.to_untrusted().as_display().to_string().trim().to_string();
            if !txt.is_empty() {
                return txt;
            }
        }
    }
    extract_step_string(item, &["SHAPE_ASPECT"], 0).unwrap_or_default().trim().to_string()
}

/// Validates an XML Schema 1.1 `NMTOKEN` restricted to ASCII metrology datum labels.
pub(crate) fn validate_nmtoken(s: &str) -> Option<String> {
    let t = s.trim();
    if t.is_empty() || t.len() > 64 {
        return None;
    }
    if t.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':')) {
        Some(t.to_string())
    } else {
        None
    }
}

/// Normalizes an XML `token` (collapses whitespace, rejects control chars and XML 1.0 non-chars).
pub(crate) fn sanitize_xml_token(s: &str) -> Option<String> {
    let mut out = String::new();
    let mut prev_space = true;
    for ch in s.chars() {
        if matches!(ch, '\u{FFFE}' | '\u{FFFF}') || (ch.is_control() && !matches!(ch, ' ' | '\t' | '\n' | '\r')) {
            return None;
        }
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    let trimmed = out.trim();
    if trimmed.is_empty() || trimmed.len() > 256 {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn collect_shape_aspect_relationships(file: &P21File) -> BTreeMap<u64, Vec<u64>> {
    let mut adj: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
    for inst in file.data.values() {
        // Exclude DIMENSIONAL_LOCATION complex entities which also carry a SHAPE_ASPECT_RELATIONSHIP subtype.
        if inst.parts.iter().any(|(n, _)| n.as_str() == "DIMENSIONAL_LOCATION") {
            continue;
        }
        if let Some((_, params)) = inst.parts.iter().find(|(n, _)| n.as_str() == "SHAPE_ASPECT_RELATIONSHIP") {
            if let (Some(Param::Ref(a)), Some(Param::Ref(b))) = (params.get(2), params.get(3)) {
                adj.entry(*a).or_default().insert(*b);
                adj.entry(*b).or_default().insert(*a);
            }
        }
    }
    adj.into_iter().map(|(k, v)| (k, v.into_iter().collect())).collect()
}

fn collect_param_refs_flat(p: &Param, out: &mut Vec<u64>, depth: u8) {
    if depth > MAX_PARAM_DEPTH {
        return;
    }
    match p {
        Param::Ref(r) => out.push(*r),
        Param::List(xs) => {
            for x in xs {
                collect_param_refs_flat(x, out, depth + 1);
            }
        }
        Param::Typed(_, inner) => collect_param_refs_flat(inner, out, depth + 1),
        _ => {}
    }
}

fn is_zone_modifier_part(part_name: &str) -> bool {
    part_name.ends_with("_ZONE_DEFINITION")
        || part_name.contains("PROJECTED_ZONE")
        || part_name.contains("RUNOUT_ZONE")
        || part_name.contains("ORIENTED_TOLERANCE_ZONE")
        || part_name.contains("NON_UNIFORM_ZONE")
        || (part_name != "TOLERANCE_ZONE" && part_name != "TOLERANCE_ZONE_FORM" && part_name.contains("TOLERANCE_ZONE"))
}

struct ZoneCollection {
    shapes: BTreeMap<u64, ZoneShape>,
    rejected_tols: BTreeMap<u64, (u64, &'static str)>,
    consumed: BTreeSet<u64>,
}

/// Scans every `TOLERANCE_ZONE` and zone-definition modifier in `file.data` fail-closed (B-1, P2-2).
///
/// - `rejected_tols` maps every tolerance entity touched by an unsupported, projected,
///   runout, directed, malformed, incompatible, or conflicting zone to `(zone_entity, reason)`;
/// - `consumed` contains only pure `TOLERANCE_ZONE` / `TOLERANCE_ZONE_FORM`
///   entities whose targets ALL compiled cleanly without conflict.
fn collect_tolerance_zone_shapes(file: &P21File, graph: &PmiGraph) -> ZoneCollection {
    let mut form_by_entity: BTreeMap<u64, ZoneShape> = BTreeMap::new();
    for (&n, inst) in &file.data {
        // Require pure TOLERANCE_ZONE_FORM entity (no extra unrecognized complex subtypes).
        if !inst.parts.iter().all(|(k, _)| k.as_str() == "TOLERANCE_ZONE_FORM") {
            continue;
        }
        if let Some((_, params)) = inst.parts.first() {
            if let Some(Param::Str(s)) = params.first() {
                let raw = s.to_untrusted().as_display().to_string();
                if let Some(sh) = lookup_zone_form(&raw) {
                    form_by_entity.insert(n, sh);
                }
            }
        }
    }

    // Track any TOLERANCE_ZONE or tolerance directly referenced by standalone
    // PROJECTED_ZONE_DEFINITION, RUNOUT_ZONE_DEFINITION, DIRECTED_TOLERANCE_ZONE, etc. (B-1.3, P2-2a).
    let mut modified_zone_entities: BTreeSet<u64> = BTreeSet::new();
    let mut rejected_zone_tols: BTreeMap<u64, (u64, &'static str)> = BTreeMap::new();
    for (&def_ent, inst) in &file.data {
        if inst.parts.iter().any(|(k, _)| is_zone_modifier_part(k.as_str())) {
            for (_, params) in &inst.parts {
                for p in params {
                    let mut refs = Vec::new();
                    collect_param_refs_flat(p, &mut refs, 0);
                    for r in refs {
                        if let Some(target_inst) = file.data.get(&r) {
                            if target_inst.parts.iter().any(|(k, _)| k.as_str() == "TOLERANCE_ZONE") {
                                modified_zone_entities.insert(r);
                            }
                        }
                        if graph.items.get(&r).is_some_and(|i| i.kind == PmiKind::Tolerance) {
                            rejected_zone_tols.entry(r).or_insert((def_ent, "modified_by_zone_definition"));
                        }
                    }
                }
            }
        }
    }

    let mut valid_zones: Vec<(u64, u64, ZoneShape, Vec<u64>)> = Vec::new();

    for (&zone_ent, inst) in &file.data {
        let Some((_, params)) = inst.parts.iter().find(|(k, _)| k.as_str() == "TOLERANCE_ZONE") else {
            continue;
        };

        // P2-2b: extract ALL referenced tolerance IDs across every parameter of this entity
        // (so even a truncated 3..=5-param TOLERANCE_ZONE still fails closed its target tolerances!).
        let mut raw_target_set: BTreeSet<u64> = BTreeSet::new();
        for (_, part_params) in &inst.parts {
            for p in part_params {
                let mut refs = Vec::new();
                collect_param_refs_flat(p, &mut refs, 0);
                for r in refs {
                    if graph.items.get(&r).is_some_and(|i| i.kind == PmiKind::Tolerance) {
                        raw_target_set.insert(r);
                    }
                }
            }
        }

        let is_pure_zone = inst.parts.iter().all(|(k, _)| matches!(k.as_str(), "TOLERANCE_ZONE" | "SHAPE_ASPECT"));
        if !is_pure_zone {
            for tid in raw_target_set {
                rejected_zone_tols.entry(tid).or_insert((zone_ent, "unsupported_complex_tolerance_zone"));
            }
            continue;
        }
        if modified_zone_entities.contains(&zone_ent) {
            for tid in raw_target_set {
                rejected_zone_tols.entry(tid).or_insert((zone_ent, "modified_by_zone_definition"));
            }
            continue;
        }

        // Standard AP242 TOLERANCE_ZONE has either 6 attributes (standalone) or 2 attributes (complex with SHAPE_ASPECT).
        let (tols_param, form_param) = if params.len() == 6 {
            (params.get(4), params.get(5))
        } else if params.len() == 2 {
            (params.first(), params.get(1))
        } else {
            for tid in raw_target_set {
                rejected_zone_tols.entry(tid).or_insert((zone_ent, "malformed_tolerance_zone_arity"));
            }
            continue;
        };
        if let Some(tp) = tols_param {
            let mut refs = Vec::new();
            collect_param_refs_flat(tp, &mut refs, 0);
            raw_target_set.extend(refs);
        }
        let raw_target_refs: Vec<u64> = raw_target_set.into_iter().collect();

        let Some(Param::Ref(form_id)) = form_param else {
            for tid in raw_target_refs {
                rejected_zone_tols.entry(tid).or_insert((zone_ent, "missing_tolerance_zone_form"));
            }
            continue;
        };
        let Some(&shape) = form_by_entity.get(form_id) else {
            for tid in raw_target_refs {
                rejected_zone_tols.entry(tid).or_insert((zone_ent, "unsupported_tolerance_zone_form"));
            }
            continue;
        };
        let Some(Param::List(list)) = tols_param else {
            for tid in raw_target_refs {
                rejected_zone_tols.entry(tid).or_insert((zone_ent, "malformed_tolerance_zone_targets"));
            }
            continue;
        };
        if list.is_empty() {
            continue;
        }

        let mut targets: Vec<u64> = Vec::with_capacity(list.len());
        let mut reject_reason: Option<&'static str> = None;
        for p in list {
            let Param::Ref(tol_id) = p else {
                reject_reason = Some("malformed_tolerance_zone_targets");
                break;
            };
            let Some(tol_item) = graph.items.get(tol_id) else {
                reject_reason = Some("unresolved_tolerance_zone_target");
                break;
            };
            if tol_item.class != PmiClass::Semantic || tol_item.kind != PmiKind::Tolerance {
                reject_reason = Some("non_semantic_tolerance_zone_target");
                break;
            }
            let Some(tol_kind) = tol_item.types.iter().find_map(|t| lookup_tol_type(t.as_str())) else {
                reject_reason = Some("unsupported_tolerance_zone_target");
                break;
            };
            if !tol_kind.supports_zone_shape(shape) {
                reject_reason = Some("incompatible_tolerance_zone_shape");
                break;
            }
            targets.push(*tol_id);
        }

        if let Some(reason) = reject_reason {
            for tid in raw_target_refs {
                rejected_zone_tols.entry(tid).or_insert((zone_ent, reason));
            }
        } else {
            valid_zones.push((zone_ent, *form_id, shape, targets));
        }
    }

    // Detect conflicting zone shapes across multiple valid TOLERANCE_ZONEs targeting the same tolerance (B-1.2).
    let mut tol_to_shape: BTreeMap<u64, ZoneShape> = BTreeMap::new();
    for &(zone_ent, _, shape, ref targets) in &valid_zones {
        for &tid in targets {
            if let Some(&prev) = tol_to_shape.get(&tid) {
                if prev != shape {
                    rejected_zone_tols.insert(tid, (zone_ent, "conflicting_tolerance_zone_shapes"));
                }
            } else {
                tol_to_shape.insert(tid, shape);
            }
        }
    }
    for &tid in rejected_zone_tols.keys() {
        tol_to_shape.remove(&tid);
    }

    // Only mark TOLERANCE_ZONE and TOLERANCE_ZONE_FORM as consumed when ALL targets survive unrejected.
    let mut consumed: BTreeSet<u64> = BTreeSet::new();
    let mut unconsumed_forms: BTreeSet<u64> = BTreeSet::new();
    for (zone_ent, form_id, _, targets) in valid_zones {
        if targets.iter().all(|tid| !rejected_zone_tols.contains_key(tid)) {
            consumed.insert(zone_ent);
            consumed.insert(form_id);
        } else {
            unconsumed_forms.insert(form_id);
        }
    }
    for fid in unconsumed_forms {
        consumed.remove(&fid);
    }

    ZoneCollection { shapes: tol_to_shape, rejected_tols: rejected_zone_tols, consumed }
}

/// Indexes ALL `DIMENSIONAL_CHARACTERISTIC_REPRESENTATION` entities referencing a dimension,
/// including `PmiClass::Unsupported` entities so broken/complex representations fail closed (B-4).
fn collect_dim_representations(file: &P21File, graph: &PmiGraph) -> BTreeMap<u64, Vec<u64>> {
    let mut map: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
    for (&ent, item) in &graph.items {
        if item.kind == PmiKind::DimensionRepresentation
            || item.types.iter().any(|t| t.as_str() == "DIMENSIONAL_CHARACTERISTIC_REPRESENTATION")
        {
            if let Some(params) = part_params(item, &["DIMENSIONAL_CHARACTERISTIC_REPRESENTATION"]) {
                if let Some(Param::Ref(dim_ent)) = params.first() {
                    map.entry(*dim_ent).or_default().insert(ent);
                }
            }
        }
    }
    for (&ent, inst) in &file.data {
        if let Some((_, params)) =
            inst.parts.iter().find(|(n, _)| n.as_str() == "DIMENSIONAL_CHARACTERISTIC_REPRESENTATION")
        {
            if let Some(Param::Ref(dim_ent)) = params.first() {
                map.entry(*dim_ent).or_default().insert(ent);
            }
        }
    }
    map.into_iter().map(|(k, v)| (k, v.into_iter().collect())).collect()
}

/// Indexes ALL `PLUS_MINUS_TOLERANCE` entities referencing a dimension — regardless of `PmiClass` —
/// so an unsupported/complex `PLUS_MINUS_TOLERANCE` NEVER silently demotes a dimension to Basic (B-2).
fn collect_dim_tolerances(file: &P21File, graph: &PmiGraph) -> BTreeMap<u64, Vec<u64>> {
    let mut map: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
    for (&ent, item) in &graph.items {
        if item.kind == PmiKind::PlusMinus || item.types.iter().any(|t| t.as_str() == "PLUS_MINUS_TOLERANCE") {
            if let Some(params) = part_params(item, &["PLUS_MINUS_TOLERANCE"]) {
                if let Some(Param::Ref(dim_ent)) = params.get(1) {
                    map.entry(*dim_ent).or_default().insert(ent);
                }
            }
        }
    }
    for (&ent, inst) in &file.data {
        if let Some((_, params)) = inst.parts.iter().find(|(n, _)| n.as_str() == "PLUS_MINUS_TOLERANCE") {
            if let Some(Param::Ref(dim_ent)) = params.get(1) {
                map.entry(*dim_ent).or_default().insert(ent);
            }
        }
    }
    map.into_iter().map(|(k, v)| (k, v.into_iter().collect())).collect()
}

#[allow(clippy::too_many_arguments)]
fn build_drf(
    ent: u64,
    item: &PmiItem,
    file: &P21File,
    graph: &PmiGraph,
    datums: &[DatumDefSpec],
    datum_by_entity: &BTreeMap<u64, usize>,
    feature_to_datum: &BTreeMap<u64, u64>,
    ids: &mut DeterministicIds,
) -> Result<DrfSpec, UnsupportedItem> {
    let name = extract_step_text(item, &["DATUM_SYSTEM", "SHAPE_ASPECT"], 0)
        .unwrap_or_else(|| UntrustedText::from_string(format!("DRF_{ent}")));

    let constituent_refs = extract_datum_system_constituents(ent, item)?;
    if constituent_refs.is_empty() {
        return Err(UnsupportedItem {
            entity: ent,
            kind: "datum_system".to_string(),
            cause: "empty_datum_system".to_string(),
            detail: "DATUM_SYSTEM has no constituent datum reference compartments".to_string(),
        });
    }
    if constituent_refs.len() > 5 {
        return Err(UnsupportedItem {
            entity: ent,
            kind: "datum_system".to_string(),
            cause: "too_many_compartments".to_string(),
            detail: format!("QIF DatumsType supports at most 5 compartments, found {}", constituent_refs.len()),
        });
    }

    let mut compartments = Vec::with_capacity(constituent_refs.len());
    for (idx, comp_ref) in constituent_refs.into_iter().enumerate() {
        let Some(comp_item) = graph.items.get(&comp_ref) else {
            return Err(UnsupportedItem {
                entity: ent,
                kind: "datum_system".to_string(),
                cause: "unresolved_compartment".to_string(),
                detail: format!("datum reference compartment #{comp_ref} missing from PMI graph"),
            });
        };
        if comp_item.class != PmiClass::Semantic || comp_item.kind != PmiKind::DatumReference {
            return Err(UnsupportedItem {
                entity: ent,
                kind: "datum_system".to_string(),
                cause: "unsupported_compartment".to_string(),
                detail: format!("constituent #{comp_ref} is not a semantic datum reference"),
            });
        }
        let entries =
            parse_datum_reference_entries(ent, comp_item, file, graph, datums, datum_by_entity, feature_to_datum, 0)?;
        if entries.is_empty() {
            return Err(UnsupportedItem {
                entity: ent,
                kind: "datum_system".to_string(),
                cause: "empty_compartment".to_string(),
                detail: format!("compartment #{comp_ref} resolved zero datums"),
            });
        }
        let precedence = u8::try_from(idx + 1).map_err(|_| UnsupportedItem {
            entity: ent,
            kind: "datum_system".to_string(),
            cause: "too_many_compartments".to_string(),
            detail: "compartment precedence overflow".to_string(),
        })?;
        compartments.push(DatumCompartment { precedence, entries });
    }

    let display_label = compartments
        .iter()
        .map(|c| {
            c.entries
                .iter()
                .map(|e| format!("{}{}", e.datum_label, e.material_condition.callout_suffix()))
                .collect::<Vec<_>>()
                .join("-")
        })
        .collect::<Vec<_>>()
        .join("|");

    let qif_id = ids.next_qif_id().map_err(|e| UnsupportedItem {
        entity: ent,
        kind: "datum_system".to_string(),
        cause: "id_exhausted".to_string(),
        detail: e.to_string(),
    })?;
    let qpid = ids.derive_qpid(ent, "datum_reference_frame").map_err(|e| UnsupportedItem {
        entity: ent,
        kind: "datum_system".to_string(),
        cause: "qpid_error".to_string(),
        detail: e.to_string(),
    })?;

    Ok(DrfSpec { entity: ent, name, compartments, display_label, qif_id, qpid })
}

fn extract_datum_system_constituents(ent: u64, item: &PmiItem) -> Result<Vec<u64>, UnsupportedItem> {
    if let Some((_, params)) = item.raw.iter().find(|(n, _)| n.as_str() == "DATUM_SYSTEM") {
        let candidate = if params.len() >= 5 { params.get(4) } else { params.first() };
        if let Some(Param::List(xs)) = candidate {
            let mut refs = Vec::with_capacity(xs.len());
            for p in xs {
                match p {
                    Param::Ref(r) => refs.push(*r),
                    _ => {
                        return Err(UnsupportedItem {
                            entity: ent,
                            kind: "datum_system".to_string(),
                            cause: "malformed_constituent_list".to_string(),
                            detail: "DATUM_SYSTEM constituent list contains non-reference element".to_string(),
                        });
                    }
                }
            }
            return Ok(refs);
        }
    }
    Ok(Vec::new())
}

#[allow(clippy::too_many_arguments)]
fn parse_datum_reference_entries(
    drf_ent: u64,
    comp_item: &PmiItem,
    file: &P21File,
    graph: &PmiGraph,
    datums: &[DatumDefSpec],
    datum_by_entity: &BTreeMap<u64, usize>,
    feature_to_datum: &BTreeMap<u64, u64>,
    depth: u8,
) -> Result<Vec<DatumRefEntry>, UnsupportedItem> {
    if depth > MAX_PARAM_DEPTH {
        return Err(UnsupportedItem {
            entity: drf_ent,
            kind: "datum_system".to_string(),
            cause: "cyclic_datum_reference".to_string(),
            detail: format!("datum reference nesting exceeded limit at #{}", comp_item.entity),
        });
    }

    let (base_param, modifiers_param) = extract_general_datum_ref_fields(comp_item);
    let comp_modifiers = parse_datum_modifiers(drf_ent, modifiers_param, file)?;

    let Some(base) = base_param else {
        return Err(UnsupportedItem {
            entity: drf_ent,
            kind: "datum_system".to_string(),
            cause: "missing_datum_base".to_string(),
            detail: format!("datum reference #{} has no base datum", comp_item.entity),
        });
    };

    let base_refs: Vec<u64> = match base {
        Param::Ref(r) => vec![*r],
        Param::List(xs) => {
            let mut v = Vec::with_capacity(xs.len());
            for p in xs {
                match p {
                    Param::Ref(r) => v.push(*r),
                    _ => {
                        return Err(UnsupportedItem {
                            entity: drf_ent,
                            kind: "datum_system".to_string(),
                            cause: "malformed_datum_base_list".to_string(),
                            detail: format!("datum reference #{} base list has non-reference", comp_item.entity),
                        });
                    }
                }
            }
            v
        }
        _ => {
            return Err(UnsupportedItem {
                entity: drf_ent,
                kind: "datum_system".to_string(),
                cause: "malformed_datum_base".to_string(),
                detail: format!("datum reference #{} has unexpected base parameter", comp_item.entity),
            });
        }
    };

    // B-7: never silently drop an empty nested DATUM_REFERENCE_ELEMENT inside a compound compartment!
    if base_refs.is_empty() {
        return Err(UnsupportedItem {
            entity: drf_ent,
            kind: "datum_system".to_string(),
            cause: "empty_datum_base".to_string(),
            detail: format!("datum reference #{} has an empty base list", comp_item.entity),
        });
    }

    let mut out = Vec::new();
    for r in base_refs {
        // Common datum via nested DATUM_REFERENCE_ELEMENT(s).
        if let Some(sub) = graph.items.get(&r) {
            if sub.class == PmiClass::Semantic && sub.kind == PmiKind::DatumReference {
                let mut sub_entries = parse_datum_reference_entries(
                    drf_ent,
                    sub,
                    file,
                    graph,
                    datums,
                    datum_by_entity,
                    feature_to_datum,
                    depth + 1,
                )?;
                if sub_entries.is_empty() {
                    return Err(UnsupportedItem {
                        entity: drf_ent,
                        kind: "datum_system".to_string(),
                        cause: "empty_datum_base".to_string(),
                        detail: format!("nested datum reference element #{r} resolved zero datums"),
                    });
                }
                for entry in &mut sub_entries {
                    for &m in &comp_modifiers {
                        if !entry.modifiers.contains(&m) {
                            entry.modifiers.push(m);
                        }
                    }
                    entry.material_condition = validate_datum_modifiers(drf_ent, &entry.modifiers)?;
                }
                out.extend(sub_entries);
                continue;
            }
        }

        let resolved_datum_ent =
            if datum_by_entity.contains_key(&r) { Some(r) } else { feature_to_datum.get(&r).copied() };

        let Some(datum_ent) = resolved_datum_ent else {
            return Err(UnsupportedItem {
                entity: drf_ent,
                kind: "datum_system".to_string(),
                cause: "unresolved_datum".to_string(),
                detail: format!("datum reference #{} points to unknown or invalid datum #{r}", comp_item.entity),
            });
        };
        let Some(&d_idx) = datum_by_entity.get(&datum_ent) else {
            return Err(UnsupportedItem {
                entity: drf_ent,
                kind: "datum_system".to_string(),
                cause: "unresolved_datum".to_string(),
                detail: format!("datum #{datum_ent} missing from table"),
            });
        };
        let Some(datum) = datums.get(d_idx) else {
            return Err(UnsupportedItem {
                entity: drf_ent,
                kind: "datum_system".to_string(),
                cause: "unresolved_datum".to_string(),
                detail: format!("datum index {d_idx} out of bounds"),
            });
        };
        let material_condition = validate_datum_modifiers(drf_ent, &comp_modifiers)?;
        out.push(DatumRefEntry {
            datum_entity: datum.entity,
            datum_qif_id: datum.qif_id,
            datum_label: datum.label.clone(),
            material_condition,
            modifiers: comp_modifiers.clone(),
        });
    }
    Ok(out)
}

fn extract_general_datum_ref_fields(item: &PmiItem) -> (Option<&Param>, Option<&Param>) {
    for part_name in ["GENERAL_DATUM_REFERENCE", "DATUM_REFERENCE_COMPARTMENT", "DATUM_REFERENCE_ELEMENT"] {
        if let Some((_, params)) = item.raw.iter().find(|(n, _)| n.as_str() == part_name) {
            if params.len() >= 6 {
                return (params.get(4), params.get(5));
            }
            if params.len() >= 2 {
                return (params.first(), params.get(1));
            }
        }
    }
    (None, None)
}

fn parse_datum_modifiers(
    drf_ent: u64,
    param: Option<&Param>,
    file: &P21File,
) -> Result<Vec<DatumModifierKind>, UnsupportedItem> {
    let Some(p) = param else {
        return Ok(Vec::new());
    };
    let mut raw_names: Vec<String> = Vec::new();
    collect_modifier_names(drf_ent, "datum_system", p, file, &mut raw_names, 0)?;

    let mut out = Vec::with_capacity(raw_names.len());
    for name in raw_names {
        let Some(mapped) = lookup_datum_modifier(&name) else {
            return Err(UnsupportedItem {
                entity: drf_ent,
                kind: "datum_system".to_string(),
                cause: "unsupported_datum_modifier".to_string(),
                detail: name,
            });
        };
        if !mapped.is_emittable_in_qif() {
            return Err(UnsupportedItem {
                entity: drf_ent,
                kind: "datum_system".to_string(),
                cause: "unsupported_datum_modifier_emission".to_string(),
                detail: name,
            });
        }
        if !out.contains(&mapped) {
            out.push(mapped);
        }
    }
    let _ = validate_datum_modifiers(drf_ent, &out)?;
    Ok(out)
}

/// Validates that a datum reference's modifier set contains no contradictory material,
/// diameter, or section modifiers and returns its QIF material condition.
fn validate_datum_modifiers(drf_ent: u64, mods: &[DatumModifierKind]) -> Result<MaterialCondition, UnsupportedItem> {
    let has_max = mods.contains(&DatumModifierKind::MaximumMaterial);
    let has_min = mods.contains(&DatumModifierKind::LeastMaterial);
    let has_rfs = mods.contains(&DatumModifierKind::Regardless);
    if usize::from(has_max) + usize::from(has_min) + usize::from(has_rfs) > 1 {
        return Err(UnsupportedItem {
            entity: drf_ent,
            kind: "datum_system".to_string(),
            cause: "contradictory_material_condition".to_string(),
            detail: "datum reference specifies multiple material conditions".to_string(),
        });
    }
    let diam_count = mods.iter().filter(|m| m.qif_diameter_modifier().is_some()).count();
    if diam_count > 1 {
        return Err(UnsupportedItem {
            entity: drf_ent,
            kind: "datum_system".to_string(),
            cause: "contradictory_diameter_modifier".to_string(),
            detail: "datum reference specifies multiple diameter modifiers".to_string(),
        });
    }
    let sect_count = mods.iter().filter(|m| m.qif_section_modifier().is_some()).count();
    if sect_count > 1 {
        return Err(UnsupportedItem {
            entity: drf_ent,
            kind: "datum_system".to_string(),
            cause: "contradictory_section_modifier".to_string(),
            detail: "datum reference specifies multiple section modifiers".to_string(),
        });
    }
    Ok(if has_max {
        MaterialCondition::Maximum
    } else if has_min {
        MaterialCondition::Least
    } else if has_rfs {
        MaterialCondition::Regardless
    } else {
        MaterialCondition::None
    })
}

/// Strictly fail-closed modifier extractor: rejects depth overflow, unresolved/non-modifier
/// references, value-carrying `*_WITH_VALUE` modifiers (which would drop their measure),
/// and unexpected non-omitted parameters.
fn collect_modifier_names(
    owner_ent: u64,
    owner_kind: &str,
    p: &Param,
    file: &P21File,
    out: &mut Vec<String>,
    depth: u8,
) -> Result<(), UnsupportedItem> {
    if depth > MAX_PARAM_DEPTH {
        return Err(UnsupportedItem {
            entity: owner_ent,
            kind: owner_kind.to_string(),
            cause: "modifier_depth_exceeded".to_string(),
            detail: "modifier parameter nesting exceeded limit".to_string(),
        });
    }
    match p {
        Param::Unset => Ok(()),
        Param::Enum(e) => {
            out.push(e.as_str().to_string());
            Ok(())
        }
        Param::Typed(_, inner) => match inner.as_ref() {
            Param::Enum(e) => {
                out.push(e.as_str().to_string());
                Ok(())
            }
            other => collect_modifier_names(owner_ent, owner_kind, other, file, out, depth + 1),
        },
        Param::List(xs) => {
            for x in xs {
                collect_modifier_names(owner_ent, owner_kind, x, file, out, depth + 1)?;
            }
            Ok(())
        }
        Param::Ref(r) => {
            let Some(inst) = file.data.get(r) else {
                return Err(UnsupportedItem {
                    entity: owner_ent,
                    kind: owner_kind.to_string(),
                    cause: "unresolved_modifier_ref".to_string(),
                    detail: format!("modifier entity #{r} is not defined"),
                });
            };
            // Value-carrying modifiers (e.g. DATUM_REFERENCE_MODIFIER_WITH_VALUE) carry a numeric
            // measure that cannot be reduced to a bare enum without data loss -> fail closed!
            if inst.parts.iter().any(|(name, _)| name.as_str().contains("WITH_VALUE")) {
                let names = inst.parts.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join("+");
                return Err(UnsupportedItem {
                    entity: owner_ent,
                    kind: owner_kind.to_string(),
                    cause: "unsupported_valued_modifier".to_string(),
                    detail: format!("#{r} ({names})"),
                });
            }
            if !inst.parts.iter().all(|(name, _)| name.as_str().contains("MODIFIER")) {
                let names = inst.parts.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join("+");
                return Err(UnsupportedItem {
                    entity: owner_ent,
                    kind: owner_kind.to_string(),
                    cause: "unsupported_modifier_entity".to_string(),
                    detail: format!("#{r} ({names})"),
                });
            }
            for (_, params) in &inst.parts {
                for mp in params {
                    collect_modifier_names(owner_ent, owner_kind, mp, file, out, depth + 1)?;
                }
            }
            Ok(())
        }
        other => Err(UnsupportedItem {
            entity: owner_ent,
            kind: owner_kind.to_string(),
            cause: "unsupported_modifier_param".to_string(),
            detail: format!("unexpected modifier parameter kind: {}", param_kind_name(other)),
        }),
    }
}

fn param_kind_name(p: &Param) -> &'static str {
    match p {
        Param::Int(_) => "int",
        Param::Real(..) => "real",
        Param::Str(_) => "string",
        Param::Enum(_) => "enum",
        Param::Ref(_) => "ref",
        Param::List(_) => "list",
        Param::Typed(_, _) => "typed",
        Param::Unset => "unset",
        Param::Derived => "derived",
        Param::Bin(_) => "binary",
    }
}

fn validate_tol_material_condition(
    ent: u64,
    kind_str: &str,
    mods: &[TolModifierKind],
) -> Result<MaterialCondition, UnsupportedItem> {
    let has_max = mods.contains(&TolModifierKind::MaximumMaterial);
    let has_min = mods.contains(&TolModifierKind::LeastMaterial);
    let has_rfs = mods.contains(&TolModifierKind::Regardless);
    if usize::from(has_max) + usize::from(has_min) + usize::from(has_rfs) > 1 {
        return Err(UnsupportedItem {
            entity: ent,
            kind: kind_str.to_string(),
            cause: "contradictory_material_condition".to_string(),
            detail: "tolerance specifies multiple material conditions".to_string(),
        });
    }
    Ok(if has_max {
        MaterialCondition::Maximum
    } else if has_min {
        MaterialCondition::Least
    } else if has_rfs {
        MaterialCondition::Regardless
    } else {
        MaterialCondition::None
    })
}

#[allow(clippy::too_many_arguments)]
fn build_geom_tolerance(
    ent: u64,
    item: &PmiItem,
    file: &P21File,
    zone_shapes: &BTreeMap<u64, ZoneShape>,
    rejected_zone_tols: &BTreeMap<u64, (u64, &'static str)>,
    drfs: &[DrfSpec],
    drf_by_entity: &BTreeMap<u64, usize>,
    rejected_drfs: &BTreeSet<u64>,
    ids: &mut DeterministicIds,
) -> Result<GeomCharacteristicSpec, UnsupportedItem> {
    let Some(kind) = item.types.iter().find_map(|t| lookup_tol_type(t.as_str())) else {
        let names = item.types.iter().map(|t| t.as_str()).collect::<Vec<_>>().join("+");
        return Err(UnsupportedItem {
            entity: ent,
            kind: "tolerance".to_string(),
            cause: "unsupported_tolerance_type".to_string(),
            detail: names,
        });
    };

    // B-1: fail closed whenever an unsupported, projected, runout, incompatible, or conflicting
    // TOLERANCE_ZONE references this tolerance (never silently downgrade to ZoneShape::Default!).
    if let Some(&(zone_ent, reason)) = rejected_zone_tols.get(&ent) {
        return Err(UnsupportedItem {
            entity: ent,
            kind: kind.as_str().to_string(),
            cause: "unsupported_tolerance_zone".to_string(),
            detail: format!("tolerance zone #{zone_ent}: {reason}"),
        });
    }

    // Fail closed on per-unit-length / per-unit-area refinement parts so they are never
    // silently downgraded to overall tolerances (B2).
    for (part_name, _) in &item.raw {
        if matches!(
            part_name.as_str(),
            "GEOMETRIC_TOLERANCE_WITH_DEFINED_UNIT" | "GEOMETRIC_TOLERANCE_WITH_DEFINED_AREA_UNIT"
        ) {
            return Err(UnsupportedItem {
                entity: ent,
                kind: kind.as_str().to_string(),
                cause: "unsupported_per_unit_refinement".to_string(),
                detail: part_name.as_str().to_string(),
            });
        }
    }

    // Modifiers from GEOMETRIC_TOLERANCE_WITH_MODIFIERS (strictly fail-closed on unknown or unemittable).
    let mut modifiers: Vec<TolModifierKind> = Vec::new();
    if let Some((_, params)) = item.raw.iter().find(|(n, _)| n.as_str() == "GEOMETRIC_TOLERANCE_WITH_MODIFIERS") {
        let mut raw_mods = Vec::new();
        for p in params {
            collect_modifier_names(ent, kind.as_str(), p, file, &mut raw_mods, 0)?;
        }
        for name in raw_mods {
            let Some(m) = lookup_tol_modifier(&name) else {
                return Err(UnsupportedItem {
                    entity: ent,
                    kind: kind.as_str().to_string(),
                    cause: "unsupported_tolerance_modifier".to_string(),
                    detail: name,
                });
            };
            if !m.is_emittable_for(kind) {
                return Err(UnsupportedItem {
                    entity: ent,
                    kind: kind.as_str().to_string(),
                    cause: "unsupported_tolerance_modifier_for_kind".to_string(),
                    detail: format!("{name} on {}", kind.as_str()),
                });
            }
            if !modifiers.contains(&m) {
                modifiers.push(m);
            }
        }
    }
    let material_condition = validate_tol_material_condition(ent, kind.as_str(), &modifiers)?;

    // DRF binding from GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE (strictly fail-closed, B1 & B5).
    let mut drf_entity = None;
    let mut drf_qif_id = None;
    let mut drf_label = None;
    if let Some((_, params)) = item.raw.iter().find(|(n, _)| n.as_str() == "GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE") {
        // B-5: form tolerances cannot carry a DRF in QIF 3.0 XML or topological form scheduling; fail closed!
        if kind.is_form() {
            return Err(UnsupportedItem {
                entity: ent,
                kind: kind.as_str().to_string(),
                cause: "drf_not_allowed_on_form_tolerance".to_string(),
                detail: format!("form tolerance {} cannot carry a datum reference", kind.as_str()),
            });
        }
        let mut drf_refs = Vec::new();
        for p in params {
            collect_refs_bounded(ent, kind.as_str(), p, &mut drf_refs, 0)?;
        }
        if drf_refs.is_empty() {
            return Err(UnsupportedItem {
                entity: ent,
                kind: kind.as_str().to_string(),
                cause: "missing_drf_ref".to_string(),
                detail: "GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE has no datum system reference".to_string(),
            });
        }
        if drf_refs.len() > 1 {
            return Err(UnsupportedItem {
                entity: ent,
                kind: kind.as_str().to_string(),
                cause: "multiple_drf_refs".to_string(),
                detail: format!("expected 1 datum system reference, found {}", drf_refs.len()),
            });
        }
        let r = drf_refs[0];
        if rejected_drfs.contains(&r) {
            return Err(UnsupportedItem {
                entity: ent,
                kind: kind.as_str().to_string(),
                cause: "drf_unsupported".to_string(),
                detail: format!("referenced datum system #{r} was unsupported"),
            });
        }
        let Some(&idx) = drf_by_entity.get(&r) else {
            return Err(UnsupportedItem {
                entity: ent,
                kind: kind.as_str().to_string(),
                cause: "unresolved_drf".to_string(),
                detail: format!("referenced datum system #{r} is not a compiled DRF"),
            });
        };
        let Some(drf) = drfs.get(idx) else {
            return Err(UnsupportedItem {
                entity: ent,
                kind: kind.as_str().to_string(),
                cause: "unresolved_drf".to_string(),
                detail: format!("DRF index {idx} out of bounds"),
            });
        };
        drf_entity = Some(r);
        drf_qif_id = Some(drf.qif_id);
        drf_label = Some(drf.display_label.clone());
    }

    // Magnitude: exact authored lexeme AND strictly ValueUnit::Length(_) (B4: never emit angle as linear mm!).
    if item.values.len() > 1 {
        return Err(UnsupportedItem {
            entity: ent,
            kind: kind.as_str().to_string(),
            cause: "multiple_tolerance_values".to_string(),
            detail: format!("geometric tolerance has {} measure values, expected 1", item.values.len()),
        });
    }
    let Some(first_val) = item.values.first() else {
        return Err(UnsupportedItem {
            entity: ent,
            kind: kind.as_str().to_string(),
            cause: "missing_tolerance_value".to_string(),
            detail: "geometric tolerance has no resolved measure value".to_string(),
        });
    };
    let Some(lex) = first_val.lexeme.as_deref() else {
        return Err(UnsupportedItem {
            entity: ent,
            kind: kind.as_str().to_string(),
            cause: "missing_tolerance_lexeme".to_string(),
            detail: "geometric tolerance measure has no authored lexeme".to_string(),
        });
    };
    let Some(tolerance_value) = AuthoredScalar::from_lexeme(lex, first_val.unit) else {
        return Err(UnsupportedItem {
            entity: ent,
            kind: kind.as_str().to_string(),
            cause: "invalid_tolerance_lexeme".to_string(),
            detail: lex.to_string(),
        });
    };
    match tolerance_value.unit {
        ValueUnit::Length(_) => {}
        ValueUnit::Unresolved => {
            return Err(UnsupportedItem {
                entity: ent,
                kind: kind.as_str().to_string(),
                cause: "unresolved_unit".to_string(),
                detail: format!("measure #{} unit is unresolved", first_val.measure),
            });
        }
        ValueUnit::Angle(a) => {
            return Err(UnsupportedItem {
                entity: ent,
                kind: kind.as_str().to_string(),
                cause: "incompatible_unit_kind".to_string(),
                detail: format!("geometric tolerance zone requires a length unit, got angular unit {}", a.as_str()),
            });
        }
    }

    let name = extract_step_text(item, &["GEOMETRIC_TOLERANCE"], 0)
        .or_else(|| {
            item.raw.first().and_then(|(_, ps)| match ps.first() {
                Some(Param::Str(s)) => Some(s.to_untrusted()),
                _ => None,
            })
        })
        .unwrap_or_else(|| UntrustedText::from_string(format!("{}_{ent}", kind.as_str())));

    let zone_shape = zone_shapes.get(&ent).copied().unwrap_or(ZoneShape::Default);

    let qif_def_id = ids.next_qif_id().map_err(|e| UnsupportedItem {
        entity: ent,
        kind: kind.as_str().to_string(),
        cause: "id_exhausted".to_string(),
        detail: e.to_string(),
    })?;
    let qif_nom_id = ids.next_qif_id().map_err(|e| UnsupportedItem {
        entity: ent,
        kind: kind.as_str().to_string(),
        cause: "id_exhausted".to_string(),
        detail: e.to_string(),
    })?;
    let qif_item_id = ids.next_qif_id().map_err(|e| UnsupportedItem {
        entity: ent,
        kind: kind.as_str().to_string(),
        cause: "id_exhausted".to_string(),
        detail: e.to_string(),
    })?;
    let qpid = ids.derive_qpid(ent, "geometric_characteristic").map_err(|e| UnsupportedItem {
        entity: ent,
        kind: kind.as_str().to_string(),
        cause: "qpid_error".to_string(),
        detail: e.to_string(),
    })?;

    Ok(GeomCharacteristicSpec {
        entity: ent,
        kind,
        name,
        tolerance_value,
        material_condition,
        zone_shape,
        modifiers,
        drf_entity,
        drf_qif_id,
        drf_label,
        face_entities: item.links.clone(),
        qif_def_id,
        qif_nom_id,
        qif_item_id,
        qpid,
    })
}

fn collect_refs_bounded(
    owner_ent: u64,
    owner_kind: &str,
    p: &Param,
    out: &mut Vec<u64>,
    depth: u8,
) -> Result<(), UnsupportedItem> {
    if depth > MAX_PARAM_DEPTH {
        return Err(UnsupportedItem {
            entity: owner_ent,
            kind: owner_kind.to_string(),
            cause: "ref_depth_exceeded".to_string(),
            detail: "reference parameter nesting exceeded limit".to_string(),
        });
    }
    match p {
        Param::Ref(r) => {
            out.push(*r);
            Ok(())
        }
        Param::List(xs) => {
            for x in xs {
                collect_refs_bounded(owner_ent, owner_kind, x, out, depth + 1)?;
            }
            Ok(())
        }
        Param::Typed(_, inner) => collect_refs_bounded(owner_ent, owner_kind, inner, out, depth + 1),
        Param::Unset => Ok(()),
        other => Err(UnsupportedItem {
            entity: owner_ent,
            kind: owner_kind.to_string(),
            cause: "malformed_drf_ref".to_string(),
            detail: format!("unexpected parameter kind in datum reference list: {}", param_kind_name(other)),
        }),
    }
}

enum DimBuildOut {
    Characteristic(DimCharacteristicSpec),
    Basic(BasicDimensionSpec),
    Unsupported(UnsupportedItem),
}

fn check_dim_scalar_unit(ent: u64, kind: DimKind, role: &str, sc: &AuthoredScalar) -> Result<(), UnsupportedItem> {
    if sc.unit == ValueUnit::Unresolved {
        return Err(UnsupportedItem {
            entity: ent,
            kind: kind.as_str().to_string(),
            cause: "unresolved_unit".to_string(),
            detail: format!("dimension {role} unit is unresolved"),
        });
    }
    if !kind.accepts_unit(sc.unit) {
        return Err(UnsupportedItem {
            entity: ent,
            kind: kind.as_str().to_string(),
            cause: "incompatible_unit_kind".to_string(),
            detail: format!("dimension {} ({role}) cannot use unit {}", kind.as_str(), sc.unit_str()),
        });
    }
    Ok(())
}

/// Strictly parses ISO 10303-47 `LIMITS_AND_FITS(form_variance, zone_variance, grade, source)` (B-6).
fn parse_limits_and_fits(
    ent: u64,
    kind: DimKind,
    range_id: u64,
    range_item: &PmiItem,
) -> Result<DimTolerance, UnsupportedItem> {
    let form_v = extract_step_string(range_item, &["LIMITS_AND_FITS"], 0).unwrap_or_default();
    let zone_v = extract_step_string(range_item, &["LIMITS_AND_FITS"], 1).unwrap_or_default();
    let grade_v = extract_step_string(range_item, &["LIMITS_AND_FITS"], 2).unwrap_or_default();
    let source_v = extract_step_string(range_item, &["LIMITS_AND_FITS"], 3).unwrap_or_default();

    let Some(form_tok) = sanitize_xml_token(&form_v) else {
        return Err(UnsupportedItem {
            entity: ent,
            kind: kind.as_str().to_string(),
            cause: "invalid_limits_and_fits".to_string(),
            detail: format!("LIMITS_AND_FITS #{range_id} missing form variance"),
        });
    };
    if !form_tok.bytes().all(|b| b.is_ascii_alphabetic()) {
        return Err(UnsupportedItem {
            entity: ent,
            kind: kind.as_str().to_string(),
            cause: "invalid_limits_and_fits_form".to_string(),
            detail: format!("LIMITS_AND_FITS #{range_id} form variance must be ASCII letters"),
        });
    }
    let derived_zone_variance = if form_tok.bytes().all(|b| b.is_ascii_uppercase()) {
        "HOLE"
    } else if form_tok.bytes().all(|b| b.is_ascii_lowercase()) {
        "SHAFT"
    } else {
        return Err(UnsupportedItem {
            entity: ent,
            kind: kind.as_str().to_string(),
            cause: "invalid_limits_and_fits_form".to_string(),
            detail: format!("LIMITS_AND_FITS #{range_id} form variance has mixed case"),
        });
    };

    let zone_trimmed = zone_v.trim();
    let grade_trimmed = grade_v.trim();
    let grade_tok = if !grade_trimmed.is_empty() {
        // Explicit grade in slot 2: validate optional zone_v in slot 1 agrees with form case!
        if !zone_trimmed.is_empty() {
            let zone_ok = (derived_zone_variance == "HOLE" && zone_trimmed.eq_ignore_ascii_case("hole"))
                || (derived_zone_variance == "SHAFT" && zone_trimmed.eq_ignore_ascii_case("shaft"));
            if !zone_ok {
                return Err(UnsupportedItem {
                    entity: ent,
                    kind: kind.as_str().to_string(),
                    cause: "contradictory_limits_and_fits".to_string(),
                    detail: format!(
                        "LIMITS_AND_FITS #{range_id} zone_variance contradicts form_variance ({derived_zone_variance})"
                    ),
                });
            }
        }
        let Some(gt) = sanitize_xml_token(grade_trimmed) else {
            return Err(UnsupportedItem {
                entity: ent,
                kind: kind.as_str().to_string(),
                cause: "invalid_limits_and_fits_grade".to_string(),
                detail: format!("LIMITS_AND_FITS #{range_id} invalid grade token"),
            });
        };
        if !gt.bytes().all(|b| b.is_ascii_digit()) {
            return Err(UnsupportedItem {
                entity: ent,
                kind: kind.as_str().to_string(),
                cause: "invalid_limits_and_fits_grade".to_string(),
                detail: format!("LIMITS_AND_FITS #{range_id} grade must be ASCII digits"),
            });
        }
        gt
    } else if !zone_trimmed.is_empty() && zone_trimmed.bytes().all(|b| b.is_ascii_digit()) {
        // Legacy shorthand: numeric IT grade placed in slot 1 (e.g. LIMITS_AND_FITS('H','7','','')).
        zone_trimmed.to_string()
    } else {
        return Err(UnsupportedItem {
            entity: ent,
            kind: kind.as_str().to_string(),
            cause: "missing_limits_and_fits_grade".to_string(),
            detail: format!("LIMITS_AND_FITS #{range_id} has no IT numeric grade"),
        });
    };

    let raw_authored = format!("{form_v}|{zone_v}|{grade_v}|{source_v}");
    Ok(DimTolerance::LimitsAndFits {
        form_variance: form_tok,
        zone_variance: derived_zone_variance.to_string(),
        grade: grade_tok,
        raw_text: UntrustedText::from_string(raw_authored),
    })
}

fn is_non_nominal_rep_item_name(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    lower.contains("upper limit")
        || lower.contains("lower limit")
        || lower.contains("max limit")
        || lower.contains("min limit")
        || lower.contains("maximum")
        || lower.contains("minimum")
        || lower == "reference"
        || lower.contains("reference value")
        || lower.contains("auxiliary")
}

/// Validates the underlying `SHAPE_DIMENSION_REPRESENTATION` in `file.data` (P2-3):
/// fails closed on unresolved links, extra/non-measure items (`VALUE_RANGE`,
/// `DESCRIPTIVE_REPRESENTATION_ITEM`), `QUALIFIED_REPRESENTATION_ITEM`, or limit/reference names.
fn validate_dimension_representation_in_file(
    dim_ent: u64,
    kind: DimKind,
    rep_id: u64,
    rep_item: &PmiItem,
    file: &P21File,
) -> Result<(), UnsupportedItem> {
    if !rep_item.link_unresolved.is_empty() {
        return Err(UnsupportedItem {
            entity: dim_ent,
            kind: kind.as_str().to_string(),
            cause: "unresolved_dimension_representation".to_string(),
            detail: format!("representation #{rep_id} has unresolved item reference(s)"),
        });
    }
    let Some(params) = part_params(rep_item, &["DIMENSIONAL_CHARACTERISTIC_REPRESENTATION"]) else {
        return Err(UnsupportedItem {
            entity: dim_ent,
            kind: kind.as_str().to_string(),
            cause: "unsupported_dimension_representation".to_string(),
            detail: format!("representation #{rep_id} missing parameters"),
        });
    };
    let Some(Param::Ref(shape_rep_id)) = params.get(1) else {
        return Err(UnsupportedItem {
            entity: dim_ent,
            kind: kind.as_str().to_string(),
            cause: "unsupported_dimension_representation".to_string(),
            detail: format!("representation #{rep_id} missing SHAPE_DIMENSION_REPRESENTATION ref"),
        });
    };
    let Some(shape_rep_inst) = file.data.get(shape_rep_id) else {
        return Err(UnsupportedItem {
            entity: dim_ent,
            kind: kind.as_str().to_string(),
            cause: "unresolved_dimension_representation".to_string(),
            detail: format!("SHAPE_DIMENSION_REPRESENTATION #{shape_rep_id} missing from file"),
        });
    };

    // Locate the representation items list on REPRESENTATION or SHAPE_DIMENSION_REPRESENTATION.
    let items_list = shape_rep_inst.parts.iter().find_map(|(name, ps)| {
        if matches!(name.as_str(), "SHAPE_DIMENSION_REPRESENTATION" | "REPRESENTATION") {
            if let Some(Param::List(xs)) = ps.get(1) {
                return Some(xs);
            }
        }
        None
    });
    let Some(items) = items_list else {
        return Err(UnsupportedItem {
            entity: dim_ent,
            kind: kind.as_str().to_string(),
            cause: "unsupported_dimension_representation".to_string(),
            detail: format!("SHAPE_DIMENSION_REPRESENTATION #{shape_rep_id} has no items list"),
        });
    };
    if items.len() != 1 {
        return Err(UnsupportedItem {
            entity: dim_ent,
            kind: kind.as_str().to_string(),
            cause: "unsupported_dimension_representation_items".to_string(),
            detail: format!(
                "SHAPE_DIMENSION_REPRESENTATION #{shape_rep_id} has {} items (sibling ranges/modifiers not silently dropped)",
                items.len()
            ),
        });
    }
    let Param::Ref(meas_id) = &items[0] else {
        return Err(UnsupportedItem {
            entity: dim_ent,
            kind: kind.as_str().to_string(),
            cause: "unsupported_dimension_representation_items".to_string(),
            detail: format!("SHAPE_DIMENSION_REPRESENTATION #{shape_rep_id} item is not an entity reference"),
        });
    };
    let Some(meas_inst) = file.data.get(meas_id) else {
        return Err(UnsupportedItem {
            entity: dim_ent,
            kind: kind.as_str().to_string(),
            cause: "unresolved_dimension_representation".to_string(),
            detail: format!("representation item #{meas_id} missing from file"),
        });
    };
    for (part_name, part_params) in &meas_inst.parts {
        let pn = part_name.as_str();
        if pn == "QUALIFIED_REPRESENTATION_ITEM" || pn.contains("QUALIFIED") || pn.contains("VALUE_RANGE") {
            return Err(UnsupportedItem {
                entity: dim_ent,
                kind: kind.as_str().to_string(),
                cause: "qualified_dimension_representation".to_string(),
                detail: format!("representation item #{meas_id} carries {pn}"),
            });
        }
        if pn == "REPRESENTATION_ITEM" || pn.ends_with("_REPRESENTATION_ITEM") {
            if let Some(Param::Str(s)) = part_params.first() {
                let txt = s.to_untrusted().as_display().to_string();
                if is_non_nominal_rep_item_name(&txt) {
                    return Err(UnsupportedItem {
                        entity: dim_ent,
                        kind: kind.as_str().to_string(),
                        cause: "non_nominal_dimension_representation".to_string(),
                        detail: format!("representation item #{meas_id} is not a plain nominal value"),
                    });
                }
            }
        }
    }
    Ok(())
}

fn build_dimension(
    ent: u64,
    item: &PmiItem,
    file: &P21File,
    graph: &PmiGraph,
    dim_reps: &BTreeMap<u64, Vec<u64>>,
    dim_tols: &BTreeMap<u64, Vec<u64>>,
    ids: &mut DeterministicIds,
) -> Result<DimBuildOut, PmiPlanError> {
    let is_size = item.types.iter().any(|t| t.as_str() == "DIMENSIONAL_SIZE");
    let is_loc = item.types.iter().any(|t| t.as_str() == "DIMENSIONAL_LOCATION");

    let (raw_kind, name_text) = if is_size {
        (
            extract_step_string(item, &["DIMENSIONAL_SIZE"], 1).unwrap_or_default(),
            extract_step_text(item, &["DIMENSIONAL_SIZE"], 1),
        )
    } else if is_loc {
        (
            extract_step_string(item, &["DIMENSIONAL_LOCATION", "SHAPE_ASPECT_RELATIONSHIP"], 0).unwrap_or_default(),
            extract_step_text(item, &["DIMENSIONAL_LOCATION", "SHAPE_ASPECT_RELATIONSHIP"], 0),
        )
    } else {
        (String::new(), None)
    };

    let kind = if let Some(k) = lookup_dim_kind(&raw_kind) {
        k
    } else if is_loc && raw_kind.trim().is_empty() {
        DimKind::DistanceBetween
    } else {
        return Ok(DimBuildOut::Unsupported(UnsupportedItem {
            entity: ent,
            kind: "dimension".to_string(),
            cause: "unsupported_dimension_kind".to_string(),
            detail: raw_kind,
        }));
    };

    let name = name_text.unwrap_or_else(|| UntrustedText::from_string(format!("{}_{ent}", kind.as_str())));

    // Resolve nominal value from DIMENSIONAL_CHARACTERISTIC_REPRESENTATION fail-closed (B-4.2, P2-3):
    // reject multiple representations, unsupported representations, unresolved items, sibling
    // VALUE_RANGE/DESCRIPTIVE items, qualified/limit items, or multi-value representations!
    let mut nominal: Option<AuthoredScalar> = None;
    if let Some(rep_ids) = dim_reps.get(&ent) {
        if rep_ids.len() > 1 {
            return Ok(DimBuildOut::Unsupported(UnsupportedItem {
                entity: ent,
                kind: kind.as_str().to_string(),
                cause: "multiple_dimension_representations".to_string(),
                detail: format!("dimension #{ent} has {} representations", rep_ids.len()),
            }));
        }
        if let Some(&rep_id) = rep_ids.first() {
            let Some(rep_item) = graph.items.get(&rep_id) else {
                return Ok(DimBuildOut::Unsupported(UnsupportedItem {
                    entity: ent,
                    kind: kind.as_str().to_string(),
                    cause: "unsupported_dimension_representation".to_string(),
                    detail: format!("representation #{rep_id} missing from PMI graph"),
                }));
            };
            if rep_item.class != PmiClass::Semantic || rep_item.kind != PmiKind::DimensionRepresentation {
                return Ok(DimBuildOut::Unsupported(UnsupportedItem {
                    entity: ent,
                    kind: kind.as_str().to_string(),
                    cause: "unsupported_dimension_representation".to_string(),
                    detail: format!("representation #{rep_id} is not a semantic dimension representation"),
                }));
            }
            if rep_item.values.is_empty() {
                return Ok(DimBuildOut::Unsupported(UnsupportedItem {
                    entity: ent,
                    kind: kind.as_str().to_string(),
                    cause: "empty_dimension_representation".to_string(),
                    detail: format!("representation #{rep_id} contains no measure value"),
                }));
            }
            if rep_item.values.len() > 1 {
                return Ok(DimBuildOut::Unsupported(UnsupportedItem {
                    entity: ent,
                    kind: kind.as_str().to_string(),
                    cause: "multi_value_dimension_representation".to_string(),
                    detail: format!(
                        "representation #{rep_id} carries {} values (direct-limit dimensions not silently truncated)",
                        rep_item.values.len()
                    ),
                }));
            }
            if let Err(unsup) = validate_dimension_representation_in_file(ent, kind, rep_id, rep_item, file) {
                return Ok(DimBuildOut::Unsupported(unsup));
            }
            let v = &rep_item.values[0];
            let Some(lex) = v.lexeme.as_deref() else {
                return Ok(DimBuildOut::Unsupported(UnsupportedItem {
                    entity: ent,
                    kind: kind.as_str().to_string(),
                    cause: "invalid_dimension_nominal".to_string(),
                    detail: format!("representation #{rep_id} nominal has no lexeme"),
                }));
            };
            let Some(sc) = AuthoredScalar::from_lexeme(lex, v.unit) else {
                return Ok(DimBuildOut::Unsupported(UnsupportedItem {
                    entity: ent,
                    kind: kind.as_str().to_string(),
                    cause: "invalid_dimension_nominal".to_string(),
                    detail: lex.to_string(),
                }));
            };
            if let Err(unsup) = check_dim_scalar_unit(ent, kind, "nominal", &sc) {
                return Ok(DimBuildOut::Unsupported(unsup));
            }
            nominal = Some(sc);
        }
    }

    // Resolve tolerance from PLUS_MINUS_TOLERANCE strictly fail-closed (B-2, B-3, B-4.1, B-6):
    // if ANY PLUS_MINUS_TOLERANCE references this dimension (semantic OR unsupported), NEVER demote
    // to BasicDimensionSpec, NEVER ignore sibling attachments, and NEVER compile Unsupported ranges!
    if let Some(pm_ids) = dim_tols.get(&ent) {
        if pm_ids.len() > 1 {
            return Ok(DimBuildOut::Unsupported(UnsupportedItem {
                entity: ent,
                kind: kind.as_str().to_string(),
                cause: "multiple_plus_minus_tolerances".to_string(),
                detail: format!("dimension #{ent} has {} PLUS_MINUS_TOLERANCE attachments", pm_ids.len()),
            }));
        }
        let Some(&pm_id) = pm_ids.first() else {
            return Ok(DimBuildOut::Unsupported(UnsupportedItem {
                entity: ent,
                kind: kind.as_str().to_string(),
                cause: "invalid_plus_minus_tolerance".to_string(),
                detail: "empty PLUS_MINUS_TOLERANCE attachment list".to_string(),
            }));
        };
        let Some(pm_item) = graph.items.get(&pm_id) else {
            return Ok(DimBuildOut::Unsupported(UnsupportedItem {
                entity: ent,
                kind: kind.as_str().to_string(),
                cause: "unsupported_plus_minus_tolerance".to_string(),
                detail: format!("PLUS_MINUS_TOLERANCE #{pm_id} missing from PMI graph"),
            }));
        };
        if pm_item.class != PmiClass::Semantic || pm_item.kind != PmiKind::PlusMinus {
            return Ok(DimBuildOut::Unsupported(UnsupportedItem {
                entity: ent,
                kind: kind.as_str().to_string(),
                cause: "unsupported_plus_minus_tolerance".to_string(),
                detail: format!("PLUS_MINUS_TOLERANCE #{pm_id} is unsupported"),
            }));
        }
        let Some(params) = part_params(pm_item, &["PLUS_MINUS_TOLERANCE"]) else {
            return Ok(DimBuildOut::Unsupported(UnsupportedItem {
                entity: ent,
                kind: kind.as_str().to_string(),
                cause: "malformed_plus_minus".to_string(),
                detail: format!("PLUS_MINUS_TOLERANCE #{pm_id} missing parameters"),
            }));
        };
        let Some(Param::Ref(range_id)) = params.first() else {
            return Ok(DimBuildOut::Unsupported(UnsupportedItem {
                entity: ent,
                kind: kind.as_str().to_string(),
                cause: "malformed_plus_minus".to_string(),
                detail: format!("PLUS_MINUS_TOLERANCE #{pm_id} missing range ref"),
            }));
        };
        let Some(range_item) = graph.items.get(range_id) else {
            return Ok(DimBuildOut::Unsupported(UnsupportedItem {
                entity: ent,
                kind: kind.as_str().to_string(),
                cause: "unresolved_tolerance_range".to_string(),
                detail: format!("tolerance range #{range_id} missing from PMI graph"),
            }));
        };
        // B-3: require semantic classification on the range entity (never compile Unsupported LIMITS_AND_FITS!).
        if range_item.class != PmiClass::Semantic {
            return Ok(DimBuildOut::Unsupported(UnsupportedItem {
                entity: ent,
                kind: kind.as_str().to_string(),
                cause: "unsupported_tolerance_range".to_string(),
                detail: format!("tolerance range #{range_id} is unsupported"),
            }));
        }

        let tol = if range_item.kind == PmiKind::ToleranceValue {
            if range_item.values.len() != 2 {
                return Ok(DimBuildOut::Unsupported(UnsupportedItem {
                    entity: ent,
                    kind: kind.as_str().to_string(),
                    cause: "incomplete_tolerance_value".to_string(),
                    detail: format!("TOLERANCE_VALUE #{range_id} expected 2 bounds, got {}", range_item.values.len()),
                }));
            }
            let lo = range_item.values[0]
                .lexeme
                .as_deref()
                .and_then(|l| AuthoredScalar::from_lexeme(l, range_item.values[0].unit));
            let hi = range_item.values[1]
                .lexeme
                .as_deref()
                .and_then(|l| AuthoredScalar::from_lexeme(l, range_item.values[1].unit));
            let (Some(lower), Some(upper)) = (lo, hi) else {
                return Ok(DimBuildOut::Unsupported(UnsupportedItem {
                    entity: ent,
                    kind: kind.as_str().to_string(),
                    cause: "invalid_tolerance_bound_lexeme".to_string(),
                    detail: format!("TOLERANCE_VALUE #{range_id} has invalid bound lexeme"),
                }));
            };
            if let Err(u) = check_dim_scalar_unit(ent, kind, "lower_bound", &lower) {
                return Ok(DimBuildOut::Unsupported(u));
            }
            if let Err(u) = check_dim_scalar_unit(ent, kind, "upper_bound", &upper) {
                return Ok(DimBuildOut::Unsupported(u));
            }
            DimTolerance::PlusMinus { lower, upper }
        } else if range_item.kind == PmiKind::LimitsAndFits {
            if kind != DimKind::Diameter {
                return Ok(DimBuildOut::Unsupported(UnsupportedItem {
                    entity: ent,
                    kind: kind.as_str().to_string(),
                    cause: "unsupported_limits_and_fits_kind".to_string(),
                    detail: format!("LIMITS_AND_FITS #{range_id} not supported on {}", kind.as_str()),
                }));
            }
            match parse_limits_and_fits(ent, kind, *range_id, range_item) {
                Ok(t) => t,
                Err(u) => return Ok(DimBuildOut::Unsupported(u)),
            }
        } else {
            return Ok(DimBuildOut::Unsupported(UnsupportedItem {
                entity: ent,
                kind: kind.as_str().to_string(),
                cause: "unsupported_tolerance_range".to_string(),
                detail: format!("PLUS_MINUS_TOLERANCE #{pm_id} points to {:?}", range_item.kind),
            }));
        };

        let qif_def_id = ids.next_qif_id()?;
        let qif_nom_id = ids.next_qif_id()?;
        let qif_item_id = ids.next_qif_id()?;
        let qpid = ids.derive_qpid(ent, "dimensional_characteristic")?;

        return Ok(DimBuildOut::Characteristic(DimCharacteristicSpec {
            entity: ent,
            kind,
            name,
            nominal,
            tolerance: tol,
            face_entities: item.links.clone(),
            qif_def_id,
            qif_nom_id,
            qif_item_id,
            qpid,
        }));
    }

    // Truly untoleranced dimension (no PLUS_MINUS_TOLERANCE references it) -> Basic nominal!
    if let Some(nom) = nominal {
        Ok(DimBuildOut::Basic(BasicDimensionSpec {
            entity: ent,
            kind,
            name,
            nominal: nom,
            face_entities: item.links.clone(),
        }))
    } else {
        Ok(DimBuildOut::Unsupported(UnsupportedItem {
            entity: ent,
            kind: kind.as_str().to_string(),
            cause: "missing_dimension_value".to_string(),
            detail: "dimension has neither tolerance nor nominal value".to_string(),
        }))
    }
}

fn next_step_seq(steps: &[InspectionStep]) -> Result<u32, PmiPlanError> {
    u32::try_from(steps.len())
        .ok()
        .and_then(|n| n.checked_add(1))
        .ok_or_else(|| PmiPlanError::Canonical("inspection step sequence overflow".into()))
}

fn schedule_inspection_steps(
    datums: &[DatumDefSpec],
    drfs: &[DrfSpec],
    geoms: &[GeomCharacteristicSpec],
    dims: &[DimCharacteristicSpec],
) -> Result<Vec<InspectionStep>, PmiPlanError> {
    let mut steps: Vec<InspectionStep> = Vec::new();
    let mut datum_step_seq: BTreeMap<u64, u32> = BTreeMap::new();
    let mut drf_step_seq: BTreeMap<u64, u32> = BTreeMap::new();

    // Phase 1: Define Datums sorted by (label, entity).
    let mut datum_order: Vec<&DatumDefSpec> = datums.iter().collect();
    datum_order.sort_by(|a, b| (&a.label, a.entity).cmp(&(&b.label, b.entity)));
    for d in datum_order {
        let seq = next_step_seq(&steps)?;
        datum_step_seq.insert(d.entity, seq);
        steps.push(InspectionStep {
            sequence: seq,
            kind: InspectionStepKind::DefineDatum,
            source_entity: d.entity,
            qif_id: d.qif_id,
            command: "gdt.define_datum".to_string(),
            summary: format!("DATUM {} (#{}, {} faces)", d.label, d.entity, d.face_entities.len()),
            depends_on_steps: Vec::new(),
        });
    }

    // Phase 2: Build DRFs sorted by (compartment_count, entity), depending on their datums.
    let mut drf_order: Vec<&DrfSpec> = drfs.iter().collect();
    drf_order.sort_by_key(|r| (r.compartments.len(), r.entity));
    for r in drf_order {
        let seq = next_step_seq(&steps)?;
        drf_step_seq.insert(r.entity, seq);
        let mut deps: BTreeSet<u32> = BTreeSet::new();
        for c in &r.compartments {
            for e in &c.entries {
                if let Some(&dseq) = datum_step_seq.get(&e.datum_entity) {
                    deps.insert(dseq);
                }
            }
        }
        steps.push(InspectionStep {
            sequence: seq,
            kind: InspectionStepKind::BuildDrf,
            source_entity: r.entity,
            qif_id: r.qif_id,
            command: "gdt.build_drf".to_string(),
            summary: format!("DRF {} (#{})", r.display_label, r.entity),
            depends_on_steps: deps.into_iter().collect(),
        });
    }

    // Phase 3: Form tolerances (datum-independent), ascending entity.
    for g in geoms.iter().filter(|g| g.kind.is_form()) {
        let seq = next_step_seq(&steps)?;
        steps.push(InspectionStep {
            sequence: seq,
            kind: g.kind.step_category(),
            source_entity: g.entity,
            qif_id: g.qif_item_id,
            command: g.kind.eval_command().to_string(),
            summary: format!("{} {} {}", g.kind.as_str(), g.tolerance_value.lexeme, g.tolerance_value.unit_str()),
            depends_on_steps: Vec::new(),
        });
    }

    // Phase 4: Dimensional characteristics, ascending entity.
    for d in dims {
        let seq = next_step_seq(&steps)?;
        let nom_str = d
            .nominal
            .as_ref()
            .map(|n| format!("{} {}", n.lexeme, n.unit_str()))
            .unwrap_or_else(|| "unspecified".to_string());
        let tol_str = match &d.tolerance {
            DimTolerance::PlusMinus { lower, upper } => format!("[{}, {}]", lower.lexeme, upper.lexeme),
            DimTolerance::LimitsAndFits { form_variance, grade, .. } => format!("{form_variance}{grade}"),
        };
        steps.push(InspectionStep {
            sequence: seq,
            kind: InspectionStepKind::EvaluateDimension,
            source_entity: d.entity,
            qif_id: d.qif_item_id,
            command: d.kind.eval_command().to_string(),
            summary: format!("{} {nom_str} {tol_str}", d.kind.as_str()),
            depends_on_steps: Vec::new(),
        });
    }

    // Phase 5: Orientation, Profile, Location, Runout grouped by (category, drf_seq, entity).
    let mut dependent_geoms: Vec<&GeomCharacteristicSpec> = geoms.iter().filter(|g| !g.kind.is_form()).collect();
    dependent_geoms.sort_by_key(|g| {
        let drf_seq = g.drf_entity.and_then(|e| drf_step_seq.get(&e).copied()).unwrap_or(0);
        (g.kind.step_category(), drf_seq, g.entity)
    });
    for g in dependent_geoms {
        let seq = next_step_seq(&steps)?;
        let mut deps = Vec::new();
        if let Some(drf_ent) = g.drf_entity {
            if let Some(&dseq) = drf_step_seq.get(&drf_ent) {
                deps.push(dseq);
            }
        }
        let drf_tag = g.drf_label.as_deref().map(|l| format!(" [{l}]")).unwrap_or_default();
        steps.push(InspectionStep {
            sequence: seq,
            kind: g.kind.step_category(),
            source_entity: g.entity,
            qif_id: g.qif_item_id,
            command: g.kind.eval_command().to_string(),
            summary: format!(
                "{} {} {}{drf_tag}",
                g.kind.as_str(),
                g.tolerance_value.lexeme,
                g.tolerance_value.unit_str()
            ),
            depends_on_steps: deps,
        });
    }

    Ok(steps)
}
