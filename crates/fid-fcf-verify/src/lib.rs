//! Structured 2D drawing / balloon Feature Control Frame (FCF) verifier against ISO 1101 /
//! ASME Y14.5 rules and `fid-gps` DMT resolution (Wave 7.3, `layer: services`).
//!
//! # Guarantees (`CONSTITUTION C1`, `C6`, `D-031`, `D-049`)
//! - **Zero hallucinated FCFs:** Every proposed FCF extracted by a local VLM/OCR pipeline must
//!   pass exact positive decimal parsing, closed characteristic & zone-shape compatibility,
//!   DRF presence/naming/uniqueness rules, material/datum/extra modifier & dialect rules,
//!   exact composite tightening checks, AND `fid-gps::resolve::resolve` against the governing
//!   [`DmtTable`]. Every rejection is preserved in [`FcfVerificationBundle::rejected`] with
//!   clean-room standard clause designators.
//! - **Untrusted text containment (`C6`):** Drawing balloon IDs, feature labels, raw OCR text,
//!   and model/client labels remain wrapped in [`UntrustedText`]; control/format/bidi sequences
//!   are escaped before inclusion in the generated `fid-agent` [`ProposalBrief`].
//! - **Non-adoption boundary (`D-031`):** All certified FCFs carry
//!   `governance_status == "proposed"` and are packaged into a validated `fid-agent`
//!   [`ProposalBrief`] claiming ONLY the deterministic UUIDv5 IDs of certified FCFs.
//! - **Determinism (`D0`):** Zero `unsafe`, zero panics, zero `HashMap`/`HashSet`, zero floats
//!   in tolerance comparisons, RFC 8785 canonical JSON, and domain-tagged `FIDFCF01` SHA-256
//!   digest.

pub mod error;
pub mod model;
pub mod parse;
mod rules;

use std::collections::BTreeMap;

use fid_agent::{
    Confidence, ProposalBrief, MAX_CLIENT_MODEL_CHARS, MAX_CONFIDENCE_REASON_CHARS, MAX_GOAL_CHARS,
    MAX_RATIONALE_STEP_CHARS,
};
use fid_canon::{to_canonical_bytes, CValue};
use fid_gps::dmt::{Dialect, DmtTable};
use fid_io_reg::UntrustedText;
use fid_kci::kci::Sha256;
use fid_types::{Determinism, Digest, SideEffect};
use fid_uuid::{uuid_v5, Uuid};

pub use error::{FcfVerifyError, RejectionCode, RejectionRecord};
pub use model::{
    cmp_exact_length, CertifiedDatumRef, CertifiedFcf, CertifiedFcfSegment, Characteristic, DatumModifier,
    DatumRefProposal, DrawingBBox, ExactPositiveDecimal, ExtraModifier, FcfProposal, FcfSegmentProposal, LengthUnit,
    MaterialModifier, ProposalEnvelope, ZoneShape, MAX_DECIMAL_LEN, MAX_JSON_DEPTH, MAX_PAYLOAD_BYTES, MAX_PROPOSALS,
    MAX_TEXT_CHARS,
};
pub use parse::{parse_fcf_shorthand, parse_proposal_envelope_json, PROPOSAL_SCHEMA};

use rules::verify_single_proposal;

/// Determinism class: pure D0 (no randomness, no clocks, exact decimal arithmetic).
pub const VERIFY_DETERMINISM: Determinism = Determinism::D0;
/// Side-effect class: pure read (R0).
pub const VERIFY_SIDE_EFFECT: SideEffect = SideEffect::R0;
/// Domain tag for the canonical verified FCF bundle SHA-256 digest.
pub const BUNDLE_DIGEST_TAG: &[u8; 8] = b"FIDFCF01";
/// Governance status enforced by `D-031` (human-only adoption).
pub const GOVERNANCE_STATUS_PROPOSED: &str = "proposed";
/// Fixed RFC 9562 UUIDv5 namespace for drawing FCF characteristic proposals.
const FCF_UUID_NAMESPACE: Uuid =
    Uuid::from_bytes([0x6d, 0x6d, 0x66, 0x63, 0x66, 0x76, 0x31, 0x00, 0x80, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77]);

/// Caller-supplied options for FCF verification.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VerifyOptions {
    /// Optional defaults-profile variant overrides passed to `fid_gps::resolve::resolve`.
    pub dmt_profile: BTreeMap<String, String>,
    /// Optional skill reference recorded in the generated `fid-agent` [`ProposalBrief`].
    pub skill_ref: Option<String>,
}

/// Complete deterministic output of FCF verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FcfVerificationBundle {
    pub source_drawing_digest: Digest,
    pub dialect: Dialect,
    pub editions: Vec<String>,
    pub dmt_digest: Digest,
    /// Unconditionally `"proposed"` (`D-031`).
    pub governance_status: &'static str,
    /// FCFs that passed every ISO 1101 / ASME Y14.5 rule AND `fid-gps` DMT resolution.
    pub certified: Vec<CertifiedFcf>,
    /// Rejected FCFs with deterministic reason codes and clean-room clause citations.
    pub rejected: Vec<RejectionRecord>,
    /// Schema-validated `fid-agent` [`ProposalBrief`] claiming ONLY `certified` characteristic IDs.
    pub proposal_brief: ProposalBrief,
    /// RFC 8785 canonical JSON of this verification bundle.
    pub canonical_json: Vec<u8>,
    /// Domain-tagged `FIDFCF01` SHA-256 digest over `canonical_json`.
    pub digest: Digest,
}

fn sanitize_bounded(text: &UntrustedText, max_chars: usize, fallback: &str) -> String {
    let escaped = text.as_display().to_string();
    let trimmed = escaped.trim();
    if trimmed.is_empty() {
        return fallback.to_owned();
    }
    let mut out = String::new();
    for ch in trimmed.chars().take(max_chars) {
        out.push(ch);
    }
    out
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn datum_to_cvalue(d: &CertifiedDatumRef) -> CValue {
    let mut m = BTreeMap::new();
    m.insert("label".to_owned(), CValue::Str(d.canonical_label.clone()));
    m.insert("letters".to_owned(), CValue::Arr(d.letters.iter().cloned().map(CValue::Str).collect()));
    m.insert("modifier".to_owned(), CValue::Str(d.modifier.as_str().to_owned()));
    CValue::Obj(m)
}

fn segment_to_cvalue(seg: &CertifiedFcfSegment) -> CValue {
    let mut m = BTreeMap::new();
    m.insert("datums".to_owned(), CValue::Arr(seg.datums.iter().map(datum_to_cvalue).collect()));
    m.insert("dmt_chain_digest".to_owned(), CValue::Str(seg.dmt_chain_digest.as_str().to_owned()));
    m.insert("dmt_limitations".to_owned(), CValue::Arr(seg.dmt_limitations.iter().cloned().map(CValue::Str).collect()));
    m.insert("dmt_row".to_owned(), CValue::Str(seg.dmt_row.clone()));
    m.insert("dmt_row_status".to_owned(), CValue::Str(seg.dmt_row_status.as_str().to_owned()));
    m.insert("dmt_variant".to_owned(), CValue::Str(seg.dmt_variant.clone()));
    m.insert(
        "extra_modifiers".to_owned(),
        CValue::Arr(seg.extra_modifiers.iter().map(|e| CValue::Str(e.dmt_token().to_owned())).collect()),
    );
    m.insert("material_modifier".to_owned(), CValue::Str(seg.material_modifier.as_str().to_owned()));
    m.insert("tolerance".to_owned(), CValue::Str(seg.tolerance.as_str().to_owned()));
    m.insert("unit".to_owned(), CValue::Str(seg.unit.as_str().to_owned()));
    m.insert("zone_shape".to_owned(), CValue::Str(seg.zone_shape.as_str().to_owned()));
    CValue::Obj(m)
}

fn derive_characteristic_id(
    drawing_digest: Digest,
    proposal_index: usize,
    balloon_id: &UntrustedText,
    characteristic: Characteristic,
    segments: &[CertifiedFcfSegment],
) -> Result<Uuid, FcfVerifyError> {
    let mut payload = BTreeMap::new();
    payload.insert("balloon_id".to_owned(), CValue::Str(balloon_id.as_display().to_string()));
    payload.insert("characteristic".to_owned(), CValue::Str(characteristic.as_str().to_owned()));
    payload.insert("drawing".to_owned(), CValue::Str(drawing_digest.as_str().to_owned()));
    payload.insert("proposal_index".to_owned(), CValue::U64(proposal_index as u64));
    payload.insert("segments".to_owned(), CValue::Arr(segments.iter().map(segment_to_cvalue).collect()));
    let bytes = to_canonical_bytes(&CValue::Obj(payload))
        .map_err(|e| FcfVerifyError::Internal { reason: format!("uuid canonical encode: {e}") })?;
    Ok(uuid_v5(&FCF_UUID_NAMESPACE, &bytes))
}

fn build_proposal_brief(
    envelope: &ProposalEnvelope,
    certified: &[CertifiedFcf],
    rejected: &[RejectionRecord],
    dmt_digest: Digest,
    opts: &VerifyOptions,
) -> Result<ProposalBrief, FcfVerifyError> {
    let total = envelope.proposals.len();
    let confidence = if certified.is_empty() {
        Confidence::Low
    } else if rejected.is_empty() {
        Confidence::High
    } else {
        Confidence::Medium
    };

    let goal = truncate_chars(
        &format!(
            "Verify {total} drawing FCF proposal(s) from {} under {} ({}) for human review",
            envelope.source_drawing_digest.as_str(),
            envelope.dialect.as_str(),
            envelope.editions.join(", ")
        ),
        MAX_GOAL_CHARS,
    );

    let mut rationale = vec![
        truncate_chars(
            &format!(
                "Deterministic ISO 1101 / ASME Y14.5 & DMT ({}) verification certified {} and rejected {} of {} FCF proposal(s).",
                dmt_digest.as_str(),
                certified.len(),
                rejected.len(),
                total
            ),
            MAX_RATIONALE_STEP_CHARS,
        ),
        "Every certified FCF remains in 'proposed' governance status pending human adoption (D-031).".to_owned(),
    ];
    if !rejected.is_empty() {
        let codes: Vec<&str> = rejected.iter().take(6).map(|r| r.code.as_str()).collect();
        rationale.push(truncate_chars(
            &format!("Rejected proposals excluded from claimed_characteristics: [{}].", codes.join(", ")),
            MAX_RATIONALE_STEP_CHARS,
        ));
    }

    let assumptions =
        vec!["Local VLM/OCR drawing text is untrusted (CONSTITUTION C6) and never adopted without human approval."
            .to_owned()];
    let confidence_reasons = vec![truncate_chars(
        &format!(
            "{} of {} drawing FCF proposal(s) passed ISO 1101 / ASME Y14.5 syntax, semantic, and fid-gps DMT resolution checks.",
            certified.len(),
            total
        ),
        MAX_CONFIDENCE_REASON_CHARS,
    )];

    let claimed: Vec<CValue> = certified.iter().map(|c| CValue::Str(c.characteristic_id.to_string())).collect();
    let client = sanitize_bounded(&envelope.source_client, MAX_CLIENT_MODEL_CHARS, "local-vlm");
    let model = sanitize_bounded(&envelope.source_model, MAX_CLIENT_MODEL_CHARS, "unknown-local-vlm");
    let skill_str = opts.skill_ref.as_deref().unwrap_or("fid.fcf-verify@1");

    let mut brief_obj = BTreeMap::new();
    brief_obj.insert("assumptions".to_owned(), CValue::Arr(assumptions.into_iter().map(CValue::Str).collect()));
    brief_obj.insert("claimed_characteristics".to_owned(), CValue::Arr(claimed));
    brief_obj.insert("client".to_owned(), CValue::Str(client));
    brief_obj.insert("confidence".to_owned(), CValue::Str(confidence.as_str().to_owned()));
    brief_obj.insert(
        "confidence_reasons".to_owned(),
        CValue::Arr(confidence_reasons.into_iter().map(CValue::Str).collect()),
    );
    brief_obj.insert("goal".to_owned(), CValue::Str(goal));
    brief_obj.insert("model".to_owned(), CValue::Str(model));
    brief_obj.insert("rationale".to_owned(), CValue::Arr(rationale.into_iter().map(CValue::Str).collect()));
    brief_obj.insert("skills_used".to_owned(), CValue::Arr(vec![CValue::Str(skill_str.to_owned())]));

    ProposalBrief::from_value(&CValue::Obj(brief_obj))
        .map_err(|e| FcfVerifyError::Internal { reason: format!("ProposalBrief validation failed: {e}") })
}

fn encode_bundle_canonical(
    envelope: &ProposalEnvelope,
    dmt_digest: Digest,
    certified: &[CertifiedFcf],
    rejected: &[RejectionRecord],
) -> Result<Vec<u8>, FcfVerifyError> {
    let mut cert_arr = Vec::with_capacity(certified.len());
    for c in certified {
        let mut cm = BTreeMap::new();
        cm.insert("balloon_id".to_owned(), CValue::Str(c.balloon_id.as_display().to_string()));
        cm.insert("characteristic".to_owned(), CValue::Str(c.characteristic.as_str().to_owned()));
        cm.insert("characteristic_id".to_owned(), CValue::Str(c.characteristic_id.to_string()));
        cm.insert("dialect".to_owned(), CValue::Str(c.dialect.as_str().to_owned()));
        cm.insert("dmt_digest".to_owned(), CValue::Str(c.dmt_digest.as_str().to_owned()));
        cm.insert("feature_label".to_owned(), CValue::Str(c.feature_label.as_display().to_string()));
        cm.insert("governance_status".to_owned(), CValue::Str(c.governance_status.to_owned()));
        cm.insert("proposal_index".to_owned(), CValue::U64(c.proposal_index as u64));
        cm.insert("segments".to_owned(), CValue::Arr(c.segments.iter().map(segment_to_cvalue).collect()));
        cert_arr.push(CValue::Obj(cm));
    }

    let mut rej_arr = Vec::with_capacity(rejected.len());
    for r in rejected {
        let mut rm = BTreeMap::new();
        rm.insert("balloon_id".to_owned(), CValue::Str(r.balloon_id.as_display().to_string()));
        rm.insert("code".to_owned(), CValue::Str(r.code.as_str().to_owned()));
        rm.insert("detail".to_owned(), CValue::Str(r.detail.clone()));
        rm.insert("proposal_index".to_owned(), CValue::U64(r.proposal_index as u64));
        rm.insert("rule_citation".to_owned(), CValue::Str(r.rule_citation.to_owned()));
        rej_arr.push(CValue::Obj(rm));
    }

    let mut root = BTreeMap::new();
    root.insert("certified".to_owned(), CValue::Arr(cert_arr));
    root.insert("dialect".to_owned(), CValue::Str(envelope.dialect.as_str().to_owned()));
    root.insert("dmt_digest".to_owned(), CValue::Str(dmt_digest.as_str().to_owned()));
    root.insert("editions".to_owned(), CValue::Arr(envelope.editions.iter().cloned().map(CValue::Str).collect()));
    root.insert("governance_status".to_owned(), CValue::Str(GOVERNANCE_STATUS_PROPOSED.to_owned()));
    root.insert("rejected".to_owned(), CValue::Arr(rej_arr));
    root.insert("schema".to_owned(), CValue::Str("fid.fcf-verified-bundle/1".to_owned()));
    root.insert("source_drawing_digest".to_owned(), CValue::Str(envelope.source_drawing_digest.as_str().to_owned()));

    to_canonical_bytes(&CValue::Obj(root))
        .map_err(|e| FcfVerifyError::Internal { reason: format!("bundle canonical encode: {e}") })
}

/// Verifies every proposed FCF inside `envelope` against ISO 1101 / ASME Y14.5 rules and the
/// governing `fid-gps` [`DmtTable`].
pub fn verify_envelope(
    envelope: &ProposalEnvelope,
    table: &DmtTable,
    opts: &VerifyOptions,
) -> Result<FcfVerificationBundle, FcfVerifyError> {
    if envelope.editions.is_empty() || envelope.editions.len() > parse::MAX_EDITIONS {
        return Err(FcfVerifyError::SchemaInvalid {
            field: "editions".to_owned(),
            reason: "must contain 1..=16 edition labels".to_owned(),
        });
    }
    let mut seen_editions = std::collections::BTreeSet::new();
    for (i, ed) in envelope.editions.iter().enumerate() {
        if !fid_gps::dmt::ident::is_label(ed, fid_gps::dmt::row::MAX_LABEL_LEN) {
            return Err(FcfVerifyError::SchemaInvalid {
                field: format!("editions[{i}]"),
                reason: "edition label must match DMT label grammar ([a-z0-9.-], 1..=32 bytes)".to_owned(),
            });
        }
        if !seen_editions.insert(ed.as_str()) {
            return Err(FcfVerifyError::SchemaInvalid {
                field: format!("editions[{i}]"),
                reason: "duplicate edition label".to_owned(),
            });
        }
    }
    if envelope.proposals.len() > MAX_PROPOSALS {
        return Err(FcfVerifyError::TooManyProposals { count: envelope.proposals.len(), max: MAX_PROPOSALS });
    }
    if let Some(ref sk) = opts.skill_ref {
        if fid_agent::SkillRef::parse(sk).is_none() {
            return Err(FcfVerifyError::InvalidOptions { reason: "skill_ref fails AGENT.PROPOSE.BRIEF grammar" });
        }
    }
    if opts.dmt_profile.len() > fid_gps::resolve::MAX_PROFILE_CHOICES {
        return Err(FcfVerifyError::InvalidOptions { reason: "dmt_profile exceeds MAX_PROFILE_CHOICES" });
    }
    for (k, v) in &opts.dmt_profile {
        if k.is_empty() || k.len() > fid_gps::resolve::MAX_PROFILE_KEY_LEN {
            return Err(FcfVerifyError::InvalidOptions { reason: "dmt_profile key length out of bounds" });
        }
        if v.chars().count() > fid_gps::resolve::MAX_PROFILE_VALUE_CHARS {
            return Err(FcfVerifyError::InvalidOptions { reason: "dmt_profile value exceeds char cap" });
        }
        if k.starts_with("dmt:") && table.get(k).is_none() {
            return Err(FcfVerifyError::InvalidOptions { reason: "dmt_profile references unknown DMT row" });
        }
    }

    let dmt_digest = table.digest();
    let mut certified = Vec::new();
    let mut rejected = Vec::new();

    for (idx, prop) in envelope.proposals.iter().enumerate() {
        match verify_single_proposal(idx, prop, envelope.dialect, &envelope.editions, &opts.dmt_profile, table) {
            Ok((characteristic, segments)) => {
                let characteristic_id = derive_characteristic_id(
                    envelope.source_drawing_digest,
                    idx,
                    &prop.balloon_id,
                    characteristic,
                    &segments,
                )?;
                certified.push(CertifiedFcf {
                    characteristic_id,
                    proposal_index: idx,
                    balloon_id: prop.balloon_id.clone(),
                    feature_label: prop.feature_label.clone(),
                    characteristic,
                    dialect: envelope.dialect,
                    segments,
                    dmt_digest,
                    governance_status: GOVERNANCE_STATUS_PROPOSED,
                });
            }
            Err(rec) => rejected.push(rec),
        }
    }

    let proposal_brief = build_proposal_brief(envelope, &certified, &rejected, dmt_digest, opts)?;
    let canonical_json = encode_bundle_canonical(envelope, dmt_digest, &certified, &rejected)?;

    let mut h = Sha256::new();
    h.update(BUNDLE_DIGEST_TAG);
    h.update(&canonical_json);
    let digest = Digest::from_bytes(h.finish());

    Ok(FcfVerificationBundle {
        source_drawing_digest: envelope.source_drawing_digest,
        dialect: envelope.dialect,
        editions: envelope.editions.clone(),
        dmt_digest,
        governance_status: GOVERNANCE_STATUS_PROPOSED,
        certified,
        rejected,
        proposal_brief,
        canonical_json,
        digest,
    })
}

/// Parses a bounded `fid.fcf-proposal/1` JSON payload and verifies every proposed FCF against
/// ISO 1101 / ASME Y14.5 rules and `table`.
pub fn verify_proposal_json(
    json_bytes: &[u8],
    table: &DmtTable,
    opts: &VerifyOptions,
) -> Result<FcfVerificationBundle, FcfVerifyError> {
    let envelope = parse_proposal_envelope_json(json_bytes)?;
    verify_envelope(&envelope, table, opts)
}
