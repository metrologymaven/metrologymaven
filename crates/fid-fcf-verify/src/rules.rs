//! Clean-room ISO 1101 / ASME Y14.5 deterministic FCF grammar, semantic compatibility,
//! composite-frame tightening, and `fid-gps` DMT resolution verifier.
//!
//! Cite standard designators and clause identifiers only (clean-room prose; never pasted
//! copyrighted standards text). All untrusted drawing/OCR tokens interpolated into
//! [`RejectionRecord::detail`] are neutralized through [`UntrustedText::as_display`] (`C6`).

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use fid_gps::dmt::{Dialect, DmtTable};
use fid_gps::resolve::{resolve, Resolution, ResolveInput};
use fid_io_reg::UntrustedText;

use crate::error::{RejectionCode, RejectionRecord};
use crate::model::{
    cmp_exact_length, CertifiedDatumRef, CertifiedFcfSegment, Characteristic, DatumModifier, DatumRefProposal,
    ExactPositiveDecimal, ExtraModifier, FcfProposal, FcfSegmentProposal, LengthUnit, MaterialModifier, ZoneShape,
    MAX_TEXT_CHARS,
};

struct RuleViolation {
    code: RejectionCode,
    citation: &'static str,
    detail: String,
}

fn err(code: RejectionCode, citation: &'static str, detail: impl Into<String>) -> RuleViolation {
    RuleViolation { code, citation, detail: detail.into() }
}

/// Neutralizes an untrusted token via `UntrustedText::as_display` and caps its length (`C6`).
fn esc(raw: &str) -> String {
    let escaped = UntrustedText::new(raw).as_display().to_string();
    escaped.chars().take(MAX_TEXT_CHARS).collect()
}

/// Extracts the 4-digit trailing publication year from an edition label (e.g. `y14.5-2018` -> 2018).
fn edition_year(label: &str) -> Option<u32> {
    let tail = label.rsplit('-').next()?;
    if tail.len() == 4 && tail.bytes().all(|b| b.is_ascii_digit()) {
        tail.parse::<u32>().ok()
    } else {
        None
    }
}

fn is_asme_edition_at_least(editions: &[String], min_year: u32) -> bool {
    editions.iter().any(|e| edition_year(e).is_some_and(|y| y >= min_year))
}

fn is_valid_single_datum_letter(tok: &str) -> bool {
    let b = tok.as_bytes();
    if b.is_empty() || b.len() > 2 {
        return false;
    }
    // ISO 5459 §6.2 / ASME Y14.5-2018 §7.4 exclude I, O, Q across single- and double-letter datum IDs.
    b.iter().all(|&c| c.is_ascii_uppercase() && !matches!(c, b'I' | b'O' | b'Q'))
}

fn validate_datum_compartment(
    d: &DatumRefProposal,
    dialect: Dialect,
    editions: &[String],
    seen_letters: &mut BTreeSet<String>,
) -> Result<CertifiedDatumRef, RuleViolation> {
    let raw_label = d.label.trim();
    if raw_label.is_empty() {
        return Err(err(RejectionCode::InvalidDatumLabel, "ISO 5459 §6.2 / ASME Y14.5-2018 §7.4", "empty datum label"));
    }
    let parts: Vec<&str> = raw_label.split('-').collect();
    if parts.len() > 3 {
        return Err(err(
            RejectionCode::InvalidDatumOrder,
            "ISO 5459 §6.2 / ASME Y14.5-2018 §7.12",
            format!("compound datum '{}' has more than 3 constituent datums", esc(raw_label)),
        ));
    }
    let mut letters = Vec::with_capacity(parts.len());
    let mut local_seen = BTreeSet::new();
    for p in parts {
        if !is_valid_single_datum_letter(p) {
            return Err(err(
                RejectionCode::InvalidDatumLabel,
                "ISO 5459 §6.2 / ASME Y14.5-2018 §7.4",
                format!("invalid datum identifier '{}' (must be 1-2 uppercase ASCII letters, excluding I/O/Q)", esc(p)),
            ));
        }
        if !local_seen.insert(p.to_owned()) {
            return Err(err(
                RejectionCode::DuplicateDatumInDrf,
                "ISO 5459 §6.2 / ASME Y14.5-2018 §7.12",
                format!("compound datum '{}' repeats constituent datum '{}'", esc(raw_label), esc(p)),
            ));
        }
        if !seen_letters.insert(p.to_owned()) {
            return Err(err(
                RejectionCode::DuplicateDatumInDrf,
                "ISO 5459 §6.3 / ASME Y14.5-2018 §7.11",
                format!("datum '{}' is repeated across compartments in the same DRF", esc(p)),
            ));
        }
        letters.push(p.to_owned());
    }

    let modifier = DatumModifier::parse(&d.modifier_raw).ok_or_else(|| {
        err(
            RejectionCode::IncompatibleDatumModifier,
            "ISO 2692 / ASME Y14.5-2018 §7.11",
            format!("unrecognized datum modifier '{}'", esc(&d.modifier_raw)),
        )
    })?;

    match modifier {
        DatumModifier::None => {}
        DatumModifier::Mmb | DatumModifier::Lmb => {
            if !d.is_feature_of_size {
                return Err(err(
                    RejectionCode::IncompatibleDatumModifier,
                    "ISO 2692 §4 / ASME Y14.5-2018 §7.11.3",
                    format!(
                        "datum '{}' applies {} modifier to a non-feature-of-size datum",
                        esc(raw_label),
                        modifier.as_str()
                    ),
                ));
            }
        }
        DatumModifier::Rmb => {
            // Explicit RMB/RFS (S) was removed in ASME Y14.5M-1994 and is forbidden in ISO GPS.
            if dialect == Dialect::Iso || is_asme_edition_at_least(editions, 1994) {
                return Err(err(
                    RejectionCode::DialectRuleViolation,
                    "ISO 5459 / ASME Y14.5-2018 §7.11.3",
                    "explicit RMB (S) datum modifier is omitted by default since ASME Y14.5M-1994 and forbidden in ISO GPS",
                ));
            }
            if !d.is_feature_of_size {
                return Err(err(
                    RejectionCode::IncompatibleDatumModifier,
                    "ASME Y14.5M-1982 §2.8",
                    format!("datum '{}' applies legacy RMB (S) to a non-feature-of-size datum", esc(raw_label)),
                ));
            }
        }
        DatumModifier::Translation => {
            if dialect == Dialect::Iso {
                return Err(err(
                    RejectionCode::DialectRuleViolation,
                    "ASME Y14.5-2018 §7.11.9",
                    "ASME translation modifier (▷) is not permitted in ISO GPS",
                ));
            }
        }
    }

    Ok(CertifiedDatumRef { canonical_label: letters.join("-"), letters, modifier })
}

fn check_zone_shape(ch: Characteristic, zone: ZoneShape, is_fos: bool) -> Result<(), RuleViolation> {
    match ch {
        // Pure form / profile / runout / symmetry characteristics never take a diametrical or
        // spherical diameter prefix (ISO 1101 §17 / ASME Y14.5 §5, §8, §11, §12).
        Characteristic::Flatness
        | Characteristic::Circularity
        | Characteristic::Cylindricity
        | Characteristic::ProfileOfALine
        | Characteristic::ProfileOfASurface
        | Characteristic::CircularRunout
        | Characteristic::TotalRunout
        | Characteristic::Symmetry => {
            if matches!(zone, ZoneShape::Diametrical | ZoneShape::Spherical) {
                return Err(err(
                    RejectionCode::IncompatibleZoneShape,
                    "ISO 1101 §17 / ASME Y14.5-2018 §5-§12",
                    format!("{} cannot take a {} tolerance zone", ch.as_str(), zone.as_str()),
                ));
            }
        }
        Characteristic::Straightness => {
            if zone == ZoneShape::Spherical {
                return Err(err(
                    RejectionCode::IncompatibleZoneShape,
                    "ISO 1101 §17.1 / ASME Y14.5-2018 §8.4.1",
                    "straightness cannot take a spherical tolerance zone",
                ));
            }
            if zone == ZoneShape::Diametrical && !is_fos {
                return Err(err(
                    RejectionCode::IncompatibleZoneShape,
                    "ISO 1101 §17.1 / ASME Y14.5-2018 §8.4.1.2",
                    "diametrical (Ø) straightness applies only to a derived axis of a feature of size",
                ));
            }
        }
        Characteristic::Perpendicularity | Characteristic::Parallelism | Characteristic::Angularity => {
            if zone == ZoneShape::Spherical {
                return Err(err(
                    RejectionCode::IncompatibleZoneShape,
                    "ISO 1101 §17.8-§17.10 / ASME Y14.5-2018 §9",
                    format!("{} cannot take a spherical tolerance zone", ch.as_str()),
                ));
            }
            if zone == ZoneShape::Diametrical && !is_fos {
                return Err(err(
                    RejectionCode::IncompatibleZoneShape,
                    "ISO 1101 §17.8-§17.10 / ASME Y14.5-2018 §9.4",
                    format!("diametrical (Ø) {} applies only to an axis/feature of size", ch.as_str()),
                ));
            }
        }
        Characteristic::Concentricity | Characteristic::Coaxiality => {
            if !matches!(zone, ZoneShape::Diametrical | ZoneShape::Spherical) {
                return Err(err(
                    RejectionCode::IncompatibleZoneShape,
                    "ISO 1101 §17.12 / ASME Y14.5-2009 §7.6.4",
                    format!("{} requires a diametrical (Ø) or spherical (SØ) zone", ch.as_str()),
                ));
            }
        }
        Characteristic::Position => {
            if matches!(zone, ZoneShape::Diametrical | ZoneShape::Spherical) && !is_fos {
                return Err(err(
                    RejectionCode::IncompatibleZoneShape,
                    "ISO 1101 §17.11 / ASME Y14.5-2018 §10.4",
                    format!(
                        "{} position tolerance requires a feature of size (cylindrical or spherical)",
                        zone.as_str()
                    ),
                ));
            }
        }
    }
    Ok(())
}

fn check_material_modifier(
    ch: Characteristic,
    mat: MaterialModifier,
    is_fos: bool,
    dialect: Dialect,
    editions: &[String],
) -> Result<(), RuleViolation> {
    match mat {
        MaterialModifier::None => Ok(()),
        MaterialModifier::Rfs => {
            if dialect == Dialect::Iso || is_asme_edition_at_least(editions, 1994) {
                return Err(err(
                    RejectionCode::DialectRuleViolation,
                    "ASME Y14.5-2018 §5.8 / ISO 1101",
                    "explicit RFS (S) symbol is omitted by default since ASME Y14.5M-1994 and forbidden in ISO GPS",
                ));
            }
            if !is_fos {
                return Err(err(
                    RejectionCode::IncompatibleMaterialModifier,
                    "ASME Y14.5M-1982 §2.8",
                    "legacy RFS (S) modifier applies only to a feature of size",
                ));
            }
            Ok(())
        }
        MaterialModifier::Mmc | MaterialModifier::Lmc => {
            if !is_fos {
                return Err(err(
                    RejectionCode::IncompatibleMaterialModifier,
                    "ISO 2692 §4 / ASME Y14.5-2018 §5.8",
                    format!("{} modifier applies only to a feature of size", mat.as_str()),
                ));
            }
            let allowed = matches!(
                ch,
                Characteristic::Position
                    | Characteristic::Perpendicularity
                    | Characteristic::Parallelism
                    | Characteristic::Angularity
                    | Characteristic::Straightness
                    | Characteristic::Coaxiality
            );
            if !allowed {
                return Err(err(
                    RejectionCode::IncompatibleMaterialModifier,
                    "ISO 2692 §4 / ASME Y14.5-2018 §5.8",
                    format!("{} cannot take {} material-condition modifier", ch.as_str(), mat.as_str()),
                ));
            }
            Ok(())
        }
    }
}

fn check_extra_modifiers(
    ch: Characteristic,
    raw_mods: &[String],
    dialect: Dialect,
) -> Result<Vec<ExtraModifier>, RuleViolation> {
    let mut parsed = Vec::with_capacity(raw_mods.len());
    let mut seen = BTreeSet::new();
    for tok in raw_mods {
        let em = ExtraModifier::parse(tok).ok_or_else(|| {
            err(
                RejectionCode::IncompatibleExtraModifier,
                "ISO 1101 / ASME Y14.5-2018 §3.3",
                format!("unrecognized tolerance modifier '{}'", esc(tok)),
            )
        })?;
        if !seen.insert(em) {
            return Err(err(
                RejectionCode::IncompatibleExtraModifier,
                "ISO 1101 / ASME Y14.5-2018 §3.3",
                format!("duplicate tolerance modifier '{}'", em.dmt_token()),
            ));
        }
        match em {
            ExtraModifier::UnequallyDisposed => {
                if !ch.is_profile() {
                    return Err(err(
                        RejectionCode::IncompatibleExtraModifier,
                        "ISO 1101 §17.6 / ASME Y14.5-2018 §11.3.1",
                        "unequally disposed modifier (U/UZ) is valid only for profile tolerances",
                    ));
                }
            }
            ExtraModifier::TangentPlane => {
                if !matches!(
                    ch,
                    Characteristic::Perpendicularity
                        | Characteristic::Parallelism
                        | Characteristic::Angularity
                        | Characteristic::ProfileOfASurface
                ) {
                    return Err(err(
                        RejectionCode::IncompatibleExtraModifier,
                        "ISO 1101 / ASME Y14.5-2018 §9.5",
                        "tangent plane modifier (T) is valid only for orientation or surface profile tolerances",
                    ));
                }
            }
            ExtraModifier::ProjectedZone => {
                if !matches!(
                    ch,
                    Characteristic::Position
                        | Characteristic::Perpendicularity
                        | Characteristic::Parallelism
                        | Characteristic::Angularity
                ) {
                    return Err(err(
                        RejectionCode::IncompatibleExtraModifier,
                        "ISO 1101 §17.11 / ASME Y14.5-2018 §10.4.1",
                        "projected tolerance zone (P) is valid only for orientation or position tolerances",
                    ));
                }
            }
            ExtraModifier::Envelope => {
                if dialect == Dialect::Asme {
                    return Err(err(
                        RejectionCode::DialectRuleViolation,
                        "ISO 14405-1 / ASME Y14.5-2018 §5.7.1",
                        "envelope symbol (E) is an ISO GPS modifier (ASME Rule #1 applies by default)",
                    ));
                }
            }
            ExtraModifier::Independency => {
                if dialect == Dialect::Iso {
                    return Err(err(
                        RejectionCode::DialectRuleViolation,
                        "ISO 8015 §5.5 / ASME Y14.5-2018 §5.7.3",
                        "explicit independency symbol (I) is an ASME modifier (ISO 8015 applies independency by default)",
                    ));
                }
            }
            ExtraModifier::CommonZone | ExtraModifier::FreeState | ExtraModifier::Statistical => {}
        }
        parsed.push(em);
    }
    parsed.sort();
    Ok(parsed)
}

#[allow(clippy::too_many_arguments)]
fn validate_segment(
    ch: Characteristic,
    seg: &FcfSegmentProposal,
    is_fos: bool,
    is_composite_lower: bool,
    dialect: Dialect,
    editions: &[String],
    dmt_profile: &BTreeMap<String, String>,
    table: &DmtTable,
) -> Result<CertifiedFcfSegment, RuleViolation> {
    let tolerance = ExactPositiveDecimal::parse(seg.tolerance_text.trim()).ok_or_else(|| {
        err(
            RejectionCode::InvalidToleranceValue,
            "ISO 1101 §8.2 / ASME Y14.5-2018 §6.4",
            format!("tolerance '{}' is not a valid positive decimal lexeme", esc(&seg.tolerance_text)),
        )
    })?;
    let unit = LengthUnit::parse(&seg.unit_raw).ok_or_else(|| {
        err(
            RejectionCode::InvalidToleranceValue,
            "ISO 1101 / ASME Y14.5-2018 §4.6",
            format!("unsupported length unit '{}'", esc(&seg.unit_raw)),
        )
    })?;
    let zone_shape = ZoneShape::parse(&seg.zone_shape_raw).ok_or_else(|| {
        err(
            RejectionCode::IncompatibleZoneShape,
            "ISO 1101 §8.2 / ASME Y14.5-2018 §6.4",
            format!("unrecognized zone shape '{}'", esc(&seg.zone_shape_raw)),
        )
    })?;
    check_zone_shape(ch, zone_shape, is_fos)?;

    let material_modifier = MaterialModifier::parse(&seg.material_modifier_raw).ok_or_else(|| {
        err(
            RejectionCode::IncompatibleMaterialModifier,
            "ISO 2692 / ASME Y14.5-2018 §5.8",
            format!("unrecognized material modifier '{}'", esc(&seg.material_modifier_raw)),
        )
    })?;
    check_material_modifier(ch, material_modifier, is_fos, dialect, editions)?;

    let extra_modifiers = check_extra_modifiers(ch, &seg.extra_modifiers_raw, dialect)?;

    // DRF presence & cardinality checks.
    // Note: ASME Y14.5-2018 §10.5.1 permits a zero-datum lower FRTZF tier on composite Position.
    if ch.is_form() && !seg.datums.is_empty() {
        return Err(err(
            RejectionCode::ForbiddenDrf,
            "ISO 1101 §17.1-§17.4 / ASME Y14.5-2018 §8.4",
            format!("form tolerance {} must not reference any datum", ch.as_str()),
        ));
    }
    let allow_empty_composite_lower = is_composite_lower && ch == Characteristic::Position;
    if ch.requires_drf() && !allow_empty_composite_lower && seg.datums.is_empty() {
        return Err(err(
            RejectionCode::MissingRequiredDrf,
            "ISO 1101 §17.8-§17.15 / ASME Y14.5-2018 §9-§12",
            format!("{} requires at least a primary datum reference", ch.as_str()),
        ));
    }
    if seg.datums.len() > 3 {
        return Err(err(
            RejectionCode::InvalidDatumOrder,
            "ISO 5459 §6.3 / ASME Y14.5-2018 §7.11",
            format!(
                "DRF has {} datum compartments; standard FCFs allow at most 3 (primary/secondary/tertiary)",
                seg.datums.len()
            ),
        ));
    }

    let mut seen_letters = BTreeSet::new();
    let mut datums = Vec::with_capacity(seg.datums.len());
    for d in &seg.datums {
        datums.push(validate_datum_compartment(d, dialect, editions, &mut seen_letters)?);
    }

    // Mandatory cross-check against `fid-gps` Dialect Mapping Table (`GDT.RES.RESOLVE`).
    let mut dmt_mods: Vec<&str> = Vec::new();
    if let Some(m) = material_modifier.dmt_token() {
        dmt_mods.push(m);
    }
    for em in &extra_modifiers {
        dmt_mods.push(em.dmt_token());
    }
    let ed_refs: Vec<&str> = editions.iter().map(String::as_str).collect();
    let res_input = ResolveInput::new(dialect, ch.dmt_name(dialect), &dmt_mods, &ed_refs, dmt_profile.clone(), None)
        .map_err(|e| {
            err(RejectionCode::DmtResolveError, "GDT.RES.RESOLVE", format!("invalid DMT resolution input: {e}"))
        })?;

    let resolution = resolve(&res_input, table)
        .map_err(|e| err(RejectionCode::DmtResolveError, "GDT.RES.RESOLVE", format!("DMT resolver failed: {e}")))?;

    match resolution {
        Resolution::Resolved(r) => Ok(CertifiedFcfSegment {
            tolerance,
            unit,
            zone_shape,
            material_modifier,
            extra_modifiers,
            datums,
            dmt_row: r.row().as_str().to_owned(),
            dmt_row_status: r.row_status(),
            dmt_variant: r.variant().to_owned(),
            dmt_chain_digest: r.chain_digest(),
            dmt_limitations: r.limitations().to_vec(),
        }),
        Resolution::Unresolved(u) => Err(err(
            RejectionCode::DmtUnresolved,
            "GDT.RES.RESOLVE",
            format!("derived DMT key '{}' is unresolved in governing table", esc(u.key())),
        )),
        Resolution::Unsupported(u) => Err(err(
            RejectionCode::DmtUnsupported,
            "GDT.RES.RESOLVE",
            format!("matched DMT row '{}' has status unsupported", esc(u.row().as_str())),
        )),
    }
}

/// Verifies a single [`FcfProposal`] against all ISO 1101 / ASME Y14.5 rules and `table`.
/// Returns either `Ok((Characteristic, Vec<CertifiedFcfSegment>))` or a deterministic [`RejectionRecord`].
pub(crate) fn verify_single_proposal(
    idx: usize,
    prop: &FcfProposal,
    dialect: Dialect,
    editions: &[String],
    dmt_profile: &BTreeMap<String, String>,
    table: &DmtTable,
) -> Result<(Characteristic, Vec<CertifiedFcfSegment>), RejectionRecord> {
    let mk_rej = |v: RuleViolation| RejectionRecord {
        proposal_index: idx,
        balloon_id: prop.balloon_id.clone(),
        code: v.code,
        rule_citation: v.citation,
        detail: v.detail,
    };

    // 1. Validate optional 2D drawing provenance (bbox & advisory OCR confidence).
    if let Some(bb) = prop.bbox {
        let ok = bb.x_min.is_finite()
            && bb.y_min.is_finite()
            && bb.x_max.is_finite()
            && bb.y_max.is_finite()
            && bb.x_min >= 0.0
            && bb.y_min >= 0.0
            && bb.x_max <= 1.0
            && bb.y_max <= 1.0
            && bb.x_min < bb.x_max
            && bb.y_min < bb.y_max;
        if !ok {
            return Err(mk_rej(err(
                RejectionCode::InvalidProvenance,
                "CONSTITUTION C6",
                "2D drawing bounding box must be finite and satisfy 0 <= min < max <= 1",
            )));
        }
    }
    if let Some(conf) = prop.ocr_confidence {
        if !conf.is_finite() || !(0.0..=1.0).contains(&conf) {
            return Err(mk_rej(err(
                RejectionCode::InvalidProvenance,
                "CONSTITUTION C6",
                "advisory ocr_confidence must be finite and in [0, 1]",
            )));
        }
    }

    // 2. Closed characteristic vocabulary + dialect-edition rules.
    let ch = Characteristic::parse(&prop.characteristic_raw).ok_or_else(|| {
        mk_rej(err(
            RejectionCode::UnknownCharacteristic,
            "ISO 1101 §17 / ASME Y14.5-2018 §3.3",
            format!("unrecognized or hallucinated characteristic '{}'", esc(&prop.characteristic_raw)),
        ))
    })?;

    if dialect == Dialect::Asme && ch == Characteristic::Coaxiality {
        return Err(mk_rej(err(
            RejectionCode::DialectRuleViolation,
            "ASME Y14.5-2018 §10 / ISO 1101 §17.12",
            "coaxiality is an ISO GPS characteristic (use position or runout in ASME Y14.5)",
        )));
    }
    if dialect == Dialect::Asme
        && is_asme_edition_at_least(editions, 2018)
        && matches!(ch, Characteristic::Concentricity | Characteristic::Symmetry)
    {
        return Err(mk_rej(err(
            RejectionCode::DialectRuleViolation,
            "ASME Y14.5-2018 Foreword",
            format!("{} was removed in ASME Y14.5-2018 (use position or runout)", ch.as_str()),
        )));
    }

    if prop.segments.is_empty() || prop.segments.len() > 2 {
        return Err(mk_rej(err(
            RejectionCode::InvalidCompositeFrame,
            "ASME Y14.5-2018 §10.5 / ISO 5458",
            format!("FCF must have 1 segment (standard) or 2 segments (composite), got {}", prop.segments.len()),
        )));
    }

    // 3. Validate each segment against ISO 1101 / ASME Y14.5 + fid-gps DMT table.
    let mut certified_segs = Vec::with_capacity(prop.segments.len());
    for (seg_idx, seg) in prop.segments.iter().enumerate() {
        let is_composite_lower = prop.segments.len() == 2 && seg_idx == 1;
        let cseg = validate_segment(
            ch,
            seg,
            prop.is_feature_of_size,
            is_composite_lower,
            dialect,
            editions,
            dmt_profile,
            table,
        )
        .map_err(&mk_rej)?;
        certified_segs.push(cseg);
    }

    // 4. Composite (two-tier) FCF cross-segment verification.
    if certified_segs.len() == 2 {
        if !matches!(ch, Characteristic::Position | Characteristic::ProfileOfASurface | Characteristic::ProfileOfALine)
        {
            return Err(mk_rej(err(
                RejectionCode::InvalidCompositeFrame,
                "ASME Y14.5-2018 §10.5.1, §11.6",
                format!("composite FCF is only valid for position or profile tolerances, not {}", ch.as_str()),
            )));
        }
        let upper = &certified_segs[0];
        let lower = &certified_segs[1];
        if lower.zone_shape != upper.zone_shape {
            return Err(mk_rej(err(
                RejectionCode::InvalidCompositeFrame,
                "ASME Y14.5-2018 §10.5.1",
                format!(
                    "lower composite zone shape '{}' must match upper segment zone shape '{}'",
                    lower.zone_shape.as_str(),
                    upper.zone_shape.as_str()
                ),
            )));
        }
        if cmp_exact_length(&lower.tolerance, lower.unit, &upper.tolerance, upper.unit) != Ordering::Less {
            return Err(mk_rej(err(
                RejectionCode::InvalidCompositeFrame,
                "ASME Y14.5-2018 §10.5.1",
                format!(
                    "lower composite segment tolerance ({} {}) must be strictly smaller than upper segment ({} {})",
                    lower.tolerance.as_str(),
                    lower.unit.as_str(),
                    upper.tolerance.as_str(),
                    upper.unit.as_str()
                ),
            )));
        }
        // Lower tier datums must be a prefix of upper tier datums (same labels, same precedence,
        // same datum modifiers per ASME Y14.5-2018 §10.5.1).
        if lower.datums.len() > upper.datums.len() {
            return Err(mk_rej(err(
                RejectionCode::InvalidCompositeFrame,
                "ASME Y14.5-2018 §10.5.1",
                "lower composite segment cannot reference more datums than upper segment",
            )));
        }
        for (i, ld) in lower.datums.iter().enumerate() {
            let ud = &upper.datums[i];
            if ld.canonical_label != ud.canonical_label {
                return Err(mk_rej(err(
                    RejectionCode::InvalidCompositeFrame,
                    "ASME Y14.5-2018 §10.5.1",
                    format!(
                        "lower composite datum '{}' at compartment {} does not match upper datum '{}'",
                        ld.canonical_label,
                        i + 1,
                        ud.canonical_label
                    ),
                )));
            }
            if ld.modifier != ud.modifier {
                return Err(mk_rej(err(
                    RejectionCode::InvalidCompositeFrame,
                    "ASME Y14.5-2018 §10.5.1",
                    format!(
                        "lower composite datum '{}' modifier '{}' must match upper datum modifier '{}'",
                        ld.canonical_label,
                        ld.modifier.as_str(),
                        ud.modifier.as_str()
                    ),
                )));
            }
        }
    }

    Ok((ch, certified_segs))
}
