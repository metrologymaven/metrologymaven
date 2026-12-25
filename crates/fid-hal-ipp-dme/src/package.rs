//! Deterministic `fid-pkg` Result Package export for replayable I++ DME CMM sessions.
//!
//! Packages:
//! - `journal/ipp-dme-transcript.json`: full wire command/response audit log + `H1` gate verdicts
//! - `points/tactile-probes.json`: canonical validated `fid-hal-idl` `ProbePoint` records
//! - `results/session-summary.json`: session digest, point count, and denied-motion telemetry
//!
//! Motion-gate secret keys are NEVER serialized into any package member.

use std::collections::BTreeMap;

use fid_canon::{parse as parse_canon, to_canonical_bytes, CValue};
use fid_pkg::{build_package, BuiltPackage, EvidenceTier, MemberInput, PackageInput, PkgPath, JSON_MEDIA_TYPE};
use fid_types::Digest;

use crate::cmm::VirtualCmm;
use crate::error::IppError;

/// Metadata supplied by the caller when exporting a session Result Package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportMetadata {
    pub created_by: String,
    pub profile_digest: Digest,
    pub kernel_manifest_digest: Digest,
}

/// Exports the full I++ DME session transcript, `H1` motion-gate audit trail, and validated
/// `fid-hal-idl` [`fid_hal_idl::caps::tactile::ProbePoint`]s into a deterministic `D0` `fid-pkg`
/// Result Package (`EvidenceTier::Points`), verifiable by `fid_pkg::reader::PackageReader`.
pub fn export_session_package(cmm: &VirtualCmm, meta: &ExportMetadata) -> Result<BuiltPackage, IppError> {
    let transcript_digest = cmm.transcript_digest()?;

    // 1. journal/ipp-dme-transcript.json
    let mut entries_arr = Vec::with_capacity(cmm.transcript().len());
    for e in cmm.transcript() {
        let mut m = BTreeMap::new();
        m.insert("accepted".to_owned(), CValue::Bool(e.accepted));
        m.insert("command_digest".to_owned(), CValue::Str(e.command_digest.as_str().to_owned()));
        m.insert("command_name".to_owned(), CValue::Str(e.command_name.to_owned()));
        m.insert(
            "error_code".to_owned(),
            match e.error_code {
                Some(c) => CValue::Str(c.to_owned()),
                None => CValue::Null,
            },
        );
        m.insert("gate_verdict".to_owned(), CValue::Str(e.gate_verdict.to_owned()));
        m.insert("motion_gated".to_owned(), CValue::Bool(e.motion_gated));
        m.insert(
            "operator_id".to_owned(),
            match &e.operator_id {
                Some(op) => CValue::Str(op.clone()),
                None => CValue::Null,
            },
        );
        m.insert("tag".to_owned(), CValue::U64(u64::from(e.tag)));
        m.insert("wire_responses".to_owned(), CValue::Arr(e.wire_responses.iter().cloned().map(CValue::Str).collect()));
        entries_arr.push(CValue::Obj(m));
    }
    let mut transcript_doc = BTreeMap::new();
    transcript_doc.insert("entries".to_owned(), CValue::Arr(entries_arr));
    transcript_doc.insert("envelope_digest".to_owned(), CValue::Str(cmm.envelope_digest().as_str().to_owned()));
    transcript_doc.insert("schema".to_owned(), CValue::Str("fid.ipp-dme-transcript/1".to_owned()));
    transcript_doc.insert("session_id".to_owned(), CValue::Str(cmm.session_id().to_string()));
    transcript_doc.insert("transcript_digest".to_owned(), CValue::Str(transcript_digest.as_str().to_owned()));
    let transcript_bytes = to_canonical_bytes(&CValue::Obj(transcript_doc))
        .map_err(|e| IppError::PackageError { detail: format!("transcript encode: {e}") })?;

    // 2. points/tactile-probes.json
    let mut points_arr = Vec::with_capacity(cmm.probe_points().len());
    for pt in cmm.probe_points() {
        let pt_bytes =
            pt.to_json().map_err(|e| IppError::PackageError { detail: format!("ProbePoint encode: {e}") })?;
        let pt_val =
            parse_canon(&pt_bytes).map_err(|e| IppError::PackageError { detail: format!("ProbePoint parse: {e}") })?;
        points_arr.push(pt_val);
    }
    let mut points_doc = BTreeMap::new();
    points_doc.insert("point_count".to_owned(), CValue::U64(cmm.probe_points().len() as u64));
    points_doc.insert("points".to_owned(), CValue::Arr(points_arr));
    points_doc.insert("schema".to_owned(), CValue::Str("fid.ipp-dme-points/1".to_owned()));
    points_doc.insert("session_id".to_owned(), CValue::Str(cmm.session_id().to_string()));
    let points_bytes = to_canonical_bytes(&CValue::Obj(points_doc))
        .map_err(|e| IppError::PackageError { detail: format!("points encode: {e}") })?;

    // 3. results/session-summary.json
    let mut summary_doc = BTreeMap::new();
    summary_doc.insert("command_count".to_owned(), CValue::U64(cmm.transcript().len() as u64));
    summary_doc.insert("denied_motion_count".to_owned(), CValue::U64(cmm.denied_motion_count()));
    summary_doc.insert("envelope_digest".to_owned(), CValue::Str(cmm.envelope_digest().as_str().to_owned()));
    summary_doc.insert("point_count".to_owned(), CValue::U64(cmm.probe_points().len() as u64));
    summary_doc.insert("schema".to_owned(), CValue::Str("fid.ipp-dme-summary/1".to_owned()));
    summary_doc.insert("session_id".to_owned(), CValue::Str(cmm.session_id().to_string()));
    summary_doc.insert("state".to_owned(), CValue::Str(cmm.state().as_str().to_owned()));
    summary_doc.insert("transcript_digest".to_owned(), CValue::Str(transcript_digest.as_str().to_owned()));
    let summary_bytes = to_canonical_bytes(&CValue::Obj(summary_doc))
        .map_err(|e| IppError::PackageError { detail: format!("summary encode: {e}") })?;

    let mk_path =
        |p: &str| PkgPath::parse(p).map_err(|e| IppError::PackageError { detail: format!("PkgPath {p}: {e}") });

    let input = PackageInput {
        created_by: meta.created_by.clone(),
        evidence_tier: EvidenceTier::Points,
        profile_digest: meta.profile_digest,
        kernel_manifest_digest: meta.kernel_manifest_digest,
        result_count: cmm.probe_points().len() as u64,
        members: vec![
            MemberInput {
                path: mk_path("journal/ipp-dme-transcript.json")?,
                media_type: JSON_MEDIA_TYPE.to_owned(),
                body: transcript_bytes,
            },
            MemberInput {
                path: mk_path("points/tactile-probes.json")?,
                media_type: JSON_MEDIA_TYPE.to_owned(),
                body: points_bytes,
            },
            MemberInput {
                path: mk_path("results/session-summary.json")?,
                media_type: JSON_MEDIA_TYPE.to_owned(),
                body: summary_bytes,
            },
        ],
    };

    build_package(&input).map_err(|e| IppError::PackageError { detail: format!("build_package: {e}") })
}
