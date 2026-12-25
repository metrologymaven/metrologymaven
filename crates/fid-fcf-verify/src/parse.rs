//! Bounded JSON (`fid.fcf-proposal/1`) and structured FCF shorthand (`[POS | Ø0.05 M | A | B M]`)
//! parsers for untrusted 2D drawing / VLM / OCR proposals.
//!
//! All free-text drawing fields stay wrapped in [`UntrustedText`] (`CONSTITUTION C6`), every
//! JSON object rejects unknown fields and duplicate keys, and payload size / depth / element
//! counts are strictly bounded.

use std::collections::BTreeMap;

use fid_canon::{parse_with_budget, CValue};
use fid_gps::dmt::Dialect;
use fid_io_reg::UntrustedText;
use fid_types::Digest;

use crate::error::FcfVerifyError;
use crate::model::{
    DatumRefProposal, DrawingBBox, FcfProposal, FcfSegmentProposal, ProposalEnvelope, MAX_JSON_DEPTH,
    MAX_PAYLOAD_BYTES, MAX_PROPOSALS, MAX_TEXT_CHARS,
};

/// Schema identifier of a 2D drawing FCF proposal envelope.
pub const PROPOSAL_SCHEMA: &str = "fid.fcf-proposal/1";
/// Maximum total JSON nodes allowed in one envelope.
pub const MAX_JSON_ELEMENTS: usize = 32_768;
/// Maximum editions listed on an envelope (matches `fid-gps`).
pub const MAX_EDITIONS: usize = 16;
/// Maximum segments allowed in one FCF proposal (upper + lower for composite).
pub const MAX_SEGMENTS_PER_FCF: usize = 4;
/// Maximum datum compartments parsed per segment (rules enforce `<= 3`).
pub const MAX_DATUMS_PER_SEGMENT: usize = 8;
/// Maximum extra modifiers parsed per segment.
pub const MAX_EXTRA_MODIFIERS: usize = 8;

const ENVELOPE_KEYS: [&str; 7] =
    ["dialect", "editions", "proposals", "schema", "source_client", "source_drawing_digest", "source_model"];

const PROPOSAL_KEYS: [&str; 8] = [
    "balloon_id",
    "bbox",
    "characteristic",
    "feature_label",
    "is_feature_of_size",
    "ocr_confidence",
    "raw_ocr_text",
    "segments",
];

const SEGMENT_KEYS: [&str; 6] = ["datums", "extra_modifiers", "material_modifier", "tolerance", "unit", "zone_shape"];

const DATUM_KEYS: [&str; 3] = ["is_feature_of_size", "label", "modifier"];
const BBOX_KEYS: [&str; 5] = ["page", "x_max", "x_min", "y_max", "y_min"];

fn schema_err(field: impl Into<String>, reason: impl Into<String>) -> FcfVerifyError {
    FcfVerifyError::SchemaInvalid { field: field.into(), reason: reason.into() }
}

fn check_allowed_keys(obj: &BTreeMap<String, CValue>, allowed: &[&str], ctx: &str) -> Result<(), FcfVerifyError> {
    for k in obj.keys() {
        if !allowed.contains(&k.as_str()) {
            return Err(schema_err(format!("{ctx}.{k}"), "unknown field"));
        }
    }
    Ok(())
}

fn req_str<'a>(
    obj: &'a BTreeMap<String, CValue>,
    key: &str,
    ctx: &str,
    max_chars: usize,
) -> Result<&'a str, FcfVerifyError> {
    match obj.get(key) {
        Some(CValue::Str(s)) => {
            if s.chars().count() > max_chars {
                return Err(schema_err(format!("{ctx}.{key}"), format!("exceeds {max_chars} chars")));
            }
            Ok(s.as_str())
        }
        Some(_) => Err(schema_err(format!("{ctx}.{key}"), "expected string")),
        None => Err(schema_err(format!("{ctx}.{key}"), "missing required field")),
    }
}

fn opt_str<'a>(
    obj: &'a BTreeMap<String, CValue>,
    key: &str,
    ctx: &str,
    max_chars: usize,
) -> Result<Option<&'a str>, FcfVerifyError> {
    match obj.get(key) {
        None | Some(CValue::Null) => Ok(None),
        Some(CValue::Str(s)) => {
            if s.chars().count() > max_chars {
                return Err(schema_err(format!("{ctx}.{key}"), format!("exceeds {max_chars} chars")));
            }
            Ok(Some(s.as_str()))
        }
        Some(_) => Err(schema_err(format!("{ctx}.{key}"), "expected string or null")),
    }
}

fn opt_bool(obj: &BTreeMap<String, CValue>, key: &str, ctx: &str, default: bool) -> Result<bool, FcfVerifyError> {
    match obj.get(key) {
        None | Some(CValue::Null) => Ok(default),
        Some(CValue::Bool(b)) => Ok(*b),
        Some(_) => Err(schema_err(format!("{ctx}.{key}"), "expected boolean")),
    }
}

fn req_num(obj: &BTreeMap<String, CValue>, key: &str, ctx: &str) -> Result<f64, FcfVerifyError> {
    match obj.get(key) {
        Some(CValue::Num(v)) => Ok(*v),
        Some(CValue::I64(v)) => Ok(*v as f64),
        Some(CValue::U64(v)) => Ok(*v as f64),
        Some(_) => Err(schema_err(format!("{ctx}.{key}"), "expected number")),
        None => Err(schema_err(format!("{ctx}.{key}"), "missing required field")),
    }
}

fn parse_bbox(v: &CValue, ctx: &str) -> Result<DrawingBBox, FcfVerifyError> {
    let CValue::Obj(o) = v else {
        return Err(schema_err(ctx, "expected object"));
    };
    check_allowed_keys(o, &BBOX_KEYS, ctx)?;
    let page_f = req_num(o, "page", ctx)?;
    if !page_f.is_finite() || page_f < 0.0 || page_f.fract() != 0.0 || page_f > f64::from(u32::MAX) {
        return Err(schema_err(format!("{ctx}.page"), "must be a non-negative integer page number"));
    }
    Ok(DrawingBBox {
        page: page_f as u32,
        x_min: req_num(o, "x_min", ctx)?,
        y_min: req_num(o, "y_min", ctx)?,
        x_max: req_num(o, "x_max", ctx)?,
        y_max: req_num(o, "y_max", ctx)?,
    })
}

fn parse_datum(v: &CValue, ctx: &str) -> Result<DatumRefProposal, FcfVerifyError> {
    let CValue::Obj(o) = v else {
        return Err(schema_err(ctx, "expected object"));
    };
    check_allowed_keys(o, &DATUM_KEYS, ctx)?;
    let label = req_str(o, "label", ctx, 32)?.to_owned();
    let modifier_raw = opt_str(o, "modifier", ctx, 32)?.unwrap_or("").to_owned();
    let is_feature_of_size = opt_bool(o, "is_feature_of_size", ctx, false)?;
    Ok(DatumRefProposal { label, modifier_raw, is_feature_of_size })
}

fn parse_segment(v: &CValue, ctx: &str) -> Result<FcfSegmentProposal, FcfVerifyError> {
    let CValue::Obj(o) = v else {
        return Err(schema_err(ctx, "expected object"));
    };
    check_allowed_keys(o, &SEGMENT_KEYS, ctx)?;
    // Tolerance MUST be a JSON string (exact authored decimal lexeme, never f64 rounded!).
    let tolerance_text = req_str(o, "tolerance", ctx, 64)?.to_owned();
    let unit_raw = opt_str(o, "unit", ctx, 32)?.unwrap_or("mm").to_owned();
    let zone_shape_raw = opt_str(o, "zone_shape", ctx, 32)?.unwrap_or("planar").to_owned();
    let material_modifier_raw = opt_str(o, "material_modifier", ctx, 32)?.unwrap_or("").to_owned();

    let mut extra_modifiers_raw = Vec::new();
    if let Some(em_v) = o.get("extra_modifiers") {
        let CValue::Arr(arr) = em_v else {
            return Err(schema_err(format!("{ctx}.extra_modifiers"), "expected array of strings"));
        };
        if arr.len() > MAX_EXTRA_MODIFIERS {
            return Err(schema_err(format!("{ctx}.extra_modifiers"), "exceeds modifier cap"));
        }
        for (i, item) in arr.iter().enumerate() {
            let CValue::Str(s) = item else {
                return Err(schema_err(format!("{ctx}.extra_modifiers[{i}]"), "expected string"));
            };
            if s.chars().count() > 32 {
                return Err(schema_err(format!("{ctx}.extra_modifiers[{i}]"), "modifier token too long"));
            }
            extra_modifiers_raw.push(s.clone());
        }
    }

    let mut datums = Vec::new();
    if let Some(d_v) = o.get("datums") {
        let CValue::Arr(arr) = d_v else {
            return Err(schema_err(format!("{ctx}.datums"), "expected array"));
        };
        if arr.len() > MAX_DATUMS_PER_SEGMENT {
            return Err(schema_err(format!("{ctx}.datums"), "exceeds datum compartment cap"));
        }
        for (i, item) in arr.iter().enumerate() {
            datums.push(parse_datum(item, &format!("{ctx}.datums[{i}]"))?);
        }
    }

    Ok(FcfSegmentProposal {
        tolerance_text,
        unit_raw,
        zone_shape_raw,
        material_modifier_raw,
        extra_modifiers_raw,
        datums,
    })
}

fn parse_proposal(v: &CValue, idx: usize) -> Result<FcfProposal, FcfVerifyError> {
    let ctx = format!("proposals[{idx}]");
    let CValue::Obj(o) = v else {
        return Err(schema_err(&ctx, "expected object"));
    };
    check_allowed_keys(o, &PROPOSAL_KEYS, &ctx)?;

    let balloon_id = UntrustedText::new(req_str(o, "balloon_id", &ctx, MAX_TEXT_CHARS)?);
    let feature_label = UntrustedText::new(opt_str(o, "feature_label", &ctx, MAX_TEXT_CHARS)?.unwrap_or(""));
    let raw_ocr_text = UntrustedText::new(opt_str(o, "raw_ocr_text", &ctx, MAX_TEXT_CHARS)?.unwrap_or(""));
    let characteristic_raw = req_str(o, "characteristic", &ctx, 64)?.to_owned();
    let is_feature_of_size = opt_bool(o, "is_feature_of_size", &ctx, false)?;

    let bbox = match o.get("bbox") {
        None | Some(CValue::Null) => None,
        Some(bv) => Some(parse_bbox(bv, &format!("{ctx}.bbox"))?),
    };

    let ocr_confidence = match o.get("ocr_confidence") {
        None | Some(CValue::Null) => None,
        Some(CValue::Num(c)) => Some(*c),
        Some(CValue::I64(c)) => Some(*c as f64),
        Some(CValue::U64(c)) => Some(*c as f64),
        Some(_) => return Err(schema_err(format!("{ctx}.ocr_confidence"), "expected number or null")),
    };

    let segs_v = o.get("segments").ok_or_else(|| schema_err(format!("{ctx}.segments"), "missing required field"))?;
    let CValue::Arr(seg_arr) = segs_v else {
        return Err(schema_err(format!("{ctx}.segments"), "expected array"));
    };
    if seg_arr.is_empty() || seg_arr.len() > MAX_SEGMENTS_PER_FCF {
        return Err(schema_err(format!("{ctx}.segments"), "must have 1..=4 segments"));
    }
    let mut segments = Vec::with_capacity(seg_arr.len());
    for (si, sv) in seg_arr.iter().enumerate() {
        segments.push(parse_segment(sv, &format!("{ctx}.segments[{si}]"))?);
    }

    Ok(FcfProposal {
        balloon_id,
        feature_label,
        raw_ocr_text,
        bbox,
        characteristic_raw,
        is_feature_of_size,
        segments,
        ocr_confidence,
    })
}

/// Parses a bounded `fid.fcf-proposal/1` JSON payload into a [`ProposalEnvelope`].
pub fn parse_proposal_envelope_json(bytes: &[u8]) -> Result<ProposalEnvelope, FcfVerifyError> {
    if bytes.len() > MAX_PAYLOAD_BYTES {
        return Err(FcfVerifyError::PayloadTooLarge { bytes: bytes.len(), max: MAX_PAYLOAD_BYTES });
    }
    let root = parse_with_budget(bytes, MAX_PAYLOAD_BYTES, MAX_JSON_DEPTH, MAX_JSON_ELEMENTS)
        .map_err(|e| FcfVerifyError::InvalidJson { code: e.code() })?;
    let CValue::Obj(o) = &root else {
        return Err(schema_err("$", "root must be a JSON object"));
    };
    check_allowed_keys(o, &ENVELOPE_KEYS, "$")?;

    let schema = req_str(o, "schema", "$", 64)?;
    if schema != PROPOSAL_SCHEMA {
        return Err(schema_err("$.schema", format!("expected {PROPOSAL_SCHEMA:?}")));
    }

    let source_model = UntrustedText::new(req_str(o, "source_model", "$", MAX_TEXT_CHARS)?);
    let source_client = UntrustedText::new(opt_str(o, "source_client", "$", MAX_TEXT_CHARS)?.unwrap_or("local-vlm"));

    let digest_str = req_str(o, "source_drawing_digest", "$", 80)?;
    let source_drawing_digest =
        Digest::parse(digest_str).map_err(|_| schema_err("$.source_drawing_digest", "expected sha256:<64-hex>"))?;

    let dialect_str = req_str(o, "dialect", "$", 16)?;
    let dialect = Dialect::parse(dialect_str).ok_or_else(|| schema_err("$.dialect", "must be 'asme' or 'iso'"))?;

    let ed_v = o.get("editions").ok_or_else(|| schema_err("$.editions", "missing required field"))?;
    let CValue::Arr(ed_arr) = ed_v else {
        return Err(schema_err("$.editions", "expected array of edition labels"));
    };
    if ed_arr.is_empty() || ed_arr.len() > MAX_EDITIONS {
        return Err(schema_err("$.editions", "must contain 1..=16 edition labels"));
    }
    let mut editions = Vec::with_capacity(ed_arr.len());
    let mut seen_editions = std::collections::BTreeSet::new();
    for (i, ev) in ed_arr.iter().enumerate() {
        let CValue::Str(s) = ev else {
            return Err(schema_err(format!("$.editions[{i}]"), "expected string"));
        };
        if !fid_gps::dmt::ident::is_label(s, fid_gps::dmt::row::MAX_LABEL_LEN) {
            return Err(schema_err(
                format!("$.editions[{i}]"),
                "edition label must match DMT label grammar ([a-z0-9.-], 1..=32 bytes)",
            ));
        }
        if !seen_editions.insert(s.clone()) {
            return Err(schema_err(format!("$.editions[{i}]"), "duplicate edition label"));
        }
        editions.push(s.clone());
    }

    let prop_v = o.get("proposals").ok_or_else(|| schema_err("$.proposals", "missing required field"))?;
    let CValue::Arr(prop_arr) = prop_v else {
        return Err(schema_err("$.proposals", "expected array"));
    };
    if prop_arr.len() > MAX_PROPOSALS {
        return Err(FcfVerifyError::TooManyProposals { count: prop_arr.len(), max: MAX_PROPOSALS });
    }
    let mut proposals = Vec::with_capacity(prop_arr.len());
    for (i, pv) in prop_arr.iter().enumerate() {
        proposals.push(parse_proposal(pv, i)?);
    }

    Ok(ProposalEnvelope { source_model, source_client, source_drawing_digest, dialect, editions, proposals })
}

/// Parses a structured single-tier FCF shorthand callout string such as
/// `"[POS | Ø0.050 M | A | B M | C]"` or `"[FLAT | 0.025]"` into `(characteristic_raw,
/// FcfSegmentProposal)` for local OCR pipelines.
///
/// Fails closed on mismatched brackets, duplicate/conflicting units or material modifiers,
/// empty datum compartments, or trailing unparsed datum tokens. The parsed result is still
/// strictly untrusted and MUST pass through [`crate::verify_envelope`].
pub fn parse_fcf_shorthand(
    raw: &str,
    default_unit: &str,
    datum_fos_flags: &[bool],
) -> Result<(String, FcfSegmentProposal), FcfVerifyError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_TEXT_CHARS {
        return Err(schema_err("shorthand", "empty or exceeds length limit"));
    }
    let starts_br = trimmed.starts_with('[');
    let ends_br = trimmed.ends_with(']');
    if starts_br != ends_br {
        return Err(schema_err("shorthand", "mismatched outer '[' and ']' brackets"));
    }
    let inner = if starts_br { &trimmed[1..trimmed.len() - 1] } else { trimmed }.trim();
    let parts: Vec<&str> = inner.split('|').map(str::trim).collect();
    if parts.len() < 2 {
        return Err(schema_err("shorthand", "expected at least 'CHAR | TOL' separated by '|'"));
    }
    if parts[0].is_empty() {
        return Err(schema_err("shorthand.characteristic", "empty characteristic compartment"));
    }
    let characteristic_raw = parts[0].to_owned();
    let tol_comp = parts[1];
    let mut tokens: Vec<&str> = tol_comp.split_whitespace().collect();
    if tokens.is_empty() {
        return Err(schema_err("shorthand.tolerance", "empty tolerance compartment"));
    }

    // Extract optional zone prefix (`SØ`/`sØ`/`Sø`/`sø`/`S⌀`/`s⌀` or `Ø`/`ø`/`⌀`).
    let mut zone_shape_raw = "planar".to_owned();
    let first = tokens[0];
    if let Some(rest) = first
        .strip_prefix("SØ")
        .or_else(|| first.strip_prefix("sØ"))
        .or_else(|| first.strip_prefix("Sø"))
        .or_else(|| first.strip_prefix("sø"))
        .or_else(|| first.strip_prefix("S⌀"))
        .or_else(|| first.strip_prefix("s⌀"))
    {
        zone_shape_raw = "spherical".to_owned();
        if rest.is_empty() {
            tokens.remove(0);
        } else {
            tokens[0] = rest;
        }
    } else if let Some(rest) =
        first.strip_prefix('Ø').or_else(|| first.strip_prefix('ø')).or_else(|| first.strip_prefix('⌀'))
    {
        zone_shape_raw = "diametrical".to_owned();
        if rest.is_empty() {
            tokens.remove(0);
        } else {
            tokens[0] = rest;
        }
    }
    if tokens.is_empty() {
        return Err(schema_err("shorthand.tolerance", "missing numeric tolerance value"));
    }

    let tolerance_text = tokens[0].to_owned();
    let mut unit_raw = default_unit.to_owned();
    let mut saw_unit = false;
    let mut material_modifier_raw = String::new();
    let mut extra_modifiers_raw = Vec::new();

    for &tok in &tokens[1..] {
        let low = tok.to_ascii_lowercase();
        // Uppercase `M` in an FCF compartment is always Maximum Material Condition (MMC);
        // only exact lowercase `m` denotes metres.
        if matches!(low.as_str(), "mm" | "in" | "um" | "µm" | "μm") || tok == "m" {
            if saw_unit {
                return Err(schema_err("shorthand.unit", "duplicate or conflicting unit tokens"));
            }
            saw_unit = true;
            unit_raw = tok.to_owned();
        } else if matches!(tok, "M" | "L" | "S" | "Ⓜ" | "Ⓛ" | "Ⓢ") || matches!(low.as_str(), "mmc" | "lmc" | "rfs")
        {
            if !material_modifier_raw.is_empty() {
                return Err(schema_err("shorthand.material_modifier", "duplicate or conflicting material modifiers"));
            }
            material_modifier_raw = tok.to_owned();
        } else {
            extra_modifiers_raw.push(tok.to_owned());
        }
    }

    let mut datums = Vec::new();
    for (di, &d_comp) in parts[2..].iter().enumerate() {
        if d_comp.is_empty() {
            return Err(schema_err(format!("shorthand.datums[{di}]"), "empty datum compartment is not permitted"));
        }
        let mut d_toks = d_comp.split_whitespace();
        let label = d_toks
            .next()
            .ok_or_else(|| schema_err(format!("shorthand.datums[{di}]"), "missing datum label"))?
            .to_owned();
        let modifier_raw = d_toks.next().unwrap_or("").to_owned();
        if d_toks.next().is_some() {
            return Err(schema_err(
                format!("shorthand.datums[{di}]"),
                "unexpected trailing token(s) in datum compartment",
            ));
        }
        let is_feature_of_size = datum_fos_flags.get(di).copied().unwrap_or(false);
        datums.push(DatumRefProposal { label, modifier_raw, is_feature_of_size });
    }

    Ok((
        characteristic_raw,
        FcfSegmentProposal {
            tolerance_text,
            unit_raw,
            zone_shape_raw,
            material_modifier_raw,
            extra_modifiers_raw,
            datums,
        },
    ))
}
