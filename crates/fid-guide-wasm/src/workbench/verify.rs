//! `workbench.verify_package`: Fail-closed local verification of any Metrology Maven
//! Result Package `.zip` via `fid-pkg::reader::PackageReader` + RFC 8785 journal hash-chain
//! verification. Zero network calls, zero file upload.

use std::collections::BTreeMap;
use std::io::Cursor;

use fid_canon::{digest_bytes, parse_with_limits, to_canonical_bytes, CValue};
use fid_pkg::reader::{inspect_reader, MemberState, PackageReader};

use crate::json_helpers::{c_bool, c_str, c_u64, c_usize, opt_str};
use crate::workbench::base64_decode;
use crate::LabError;

/// Maximum decoded Result Package size accepted in browser WASM (700 KiB).
const MAX_VERIFY_ZIP_BYTES: usize = 700 * 1024;
/// Maximum member size extracted for journal/CSV preview (256 KiB).
const MAX_PREVIEW_MEMBER_BYTES: u64 = 256 * 1024;

/// Verifies a Base64-encoded `.zip` Result Package fail-closed through `fid-pkg::PackageReader`.
///
/// Always returns `ok: true` on a well-formed request (even when the uploaded `.zip` is
/// tampered or malformed!) with `verdict: "VERIFIED"` or `verdict: "FAILED"` and structured
/// member-level and container-level diagnostics so the browser UI can display exact tamper causes.
pub fn verify_package(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let b64 = opt_str(params, "package_zip_base64")?
        .ok_or_else(|| LabError::new("invalid_param", "expected string `package_zip_base64`"))?;
    let bytes = base64_decode(b64, MAX_VERIFY_ZIP_BYTES)?;
    let archive_sha256 = digest_bytes(&bytes).to_string();

    let mut out = BTreeMap::new();
    out.insert("archive_bytes".to_string(), c_usize(bytes.len())?);
    out.insert("archive_sha256".to_string(), c_str(&archive_sha256));

    let mut reader = match PackageReader::open(Cursor::new(bytes.as_slice())) {
        Ok(r) => r,
        Err(err) => {
            out.insert("verdict".to_string(), c_str("FAILED"));
            out.insert("verified".to_string(), c_bool(false));
            out.insert("error_code".to_string(), c_str(err.code()));
            out.insert("error_message".to_string(), c_str(err.to_string()));
            out.insert("members".to_string(), CValue::Arr(vec![]));
            return Ok(CValue::Obj(out));
        }
    };

    let inv = inspect_reader(&mut reader);
    let manifest = reader.manifest();
    let created_by = manifest.created_by.clone();
    let manifest_sha256 = digest_bytes(reader.manifest_bytes()).to_string();
    let statement_sha256 = reader.statement_sha256().map(|d| d.to_string());
    let (statement_status, statement_matches, statement_ok) = match reader.statement_is_for_manifest() {
        Ok(Some(true)) => ("matched", true, true),
        Ok(Some(false)) => ("mismatch", false, false),
        Ok(None) => ("absent", false, true),
        Err(err) => {
            out.insert("statement_error".to_string(), c_str(err.to_string()));
            ("error", false, false)
        }
    };

    let mut member_rows = Vec::with_capacity(inv.members.len());
    let mut failed_members: Vec<String> = Vec::new();
    let mut first_member_err_code: Option<&'static str> = None;
    for m in &inv.members {
        let mut mo = BTreeMap::new();
        mo.insert("path".to_string(), c_str(&m.path));
        mo.insert("media_type".to_string(), c_str(&m.media_type));
        mo.insert("length".to_string(), c_str(&m.length));
        mo.insert("sha256".to_string(), c_str(&m.sha256));
        mo.insert("status".to_string(), c_str(m.status.as_str()));
        if m.status != MemberState::Ok {
            failed_members.push(format!("{} ({})", m.path, m.status.as_str()));
            if first_member_err_code.is_none() {
                first_member_err_code = Some(match m.status {
                    MemberState::DigestMismatch => "pkg.digest_mismatch",
                    MemberState::Limit => "pkg.limit",
                    MemberState::Malformed => "pkg.malformed",
                    MemberState::Io => "pkg.io",
                    MemberState::Ok => "pkg.ok",
                });
            }
        }
        member_rows.push(CValue::Obj(mo));
    }

    // Check journal hash chain if `journal/events.json` exists and passes member verification.
    let (journal_checked, journal_valid, journal_entries, journal_note) = verify_journal_member(&mut reader);

    // Optional verified preview of `results/form3.csv` (only read after member SHA-256 passes!).
    let form3_preview = match reader.read_member("results/form3.csv", MAX_PREVIEW_MEMBER_BYTES) {
        Ok(Some(raw)) => std::str::from_utf8(&raw).ok().map(String::from),
        _ => None,
    };

    let all_members_ok = inv.all_ok();
    let journal_ok = !journal_checked || journal_valid;
    let verified = all_members_ok && statement_ok && journal_ok;

    out.insert("verdict".to_string(), c_str(if verified { "VERIFIED" } else { "FAILED" }));
    out.insert("verified".to_string(), c_bool(verified));
    out.insert("format_version".to_string(), c_str(&inv.format_version));
    out.insert("evidence_tier".to_string(), c_str(inv.evidence_tier.as_str()));
    out.insert("created_by".to_string(), c_str(created_by));
    out.insert("profile_digest".to_string(), c_str(&inv.profile_digest));
    out.insert("manifest_sha256".to_string(), c_str(manifest_sha256));
    out.insert("statement_status".to_string(), c_str(statement_status));
    out.insert("statement_matches_manifest".to_string(), c_bool(statement_matches));
    if let Some(st) = statement_sha256 {
        out.insert("statement_sha256".to_string(), c_str(st));
    }
    out.insert("signature_count".to_string(), c_u64(u64::from(inv.signature_count))?);
    out.insert("member_count".to_string(), c_usize(inv.members.len())?);
    out.insert("members".to_string(), CValue::Arr(member_rows));
    out.insert("journal_checked".to_string(), c_bool(journal_checked));
    out.insert("journal_valid".to_string(), c_bool(journal_valid));
    out.insert("journal_entries".to_string(), c_usize(journal_entries)?);
    out.insert("journal_note".to_string(), c_str(journal_note));
    if let Some(csv) = form3_preview {
        out.insert("form3_csv_preview".to_string(), c_str(csv));
    }
    if !verified {
        let code = if !all_members_ok {
            first_member_err_code.unwrap_or("pkg.digest_mismatch")
        } else if !statement_ok {
            "pkg.statement_mismatch"
        } else {
            "journal.chain_broken"
        };
        let msg = if !failed_members.is_empty() {
            format!("tampered or invalid members: {}", failed_members.join(", "))
        } else if !statement_ok {
            "in-toto statement.json does not match manifest.json".to_string()
        } else {
            "journal hash chain failed recomputation".to_string()
        };
        out.insert("error_code".to_string(), c_str(code));
        out.insert("error_message".to_string(), c_str(msg));
    }

    Ok(CValue::Obj(out))
}

fn verify_journal_member(reader: &mut PackageReader<Cursor<&[u8]>>) -> (bool, bool, usize, String) {
    let raw = match reader.read_member("journal/events.json", MAX_PREVIEW_MEMBER_BYTES) {
        Ok(Some(b)) => b,
        Ok(None) => return (false, true, 0, "no journal/events.json member".to_string()),
        Err(e) => return (true, false, 0, format!("journal member failed digest check: {e}")),
    };
    let val = match parse_with_limits(&raw, MAX_PREVIEW_MEMBER_BYTES as usize, 16) {
        Ok(v) => v,
        Err(e) => return (true, false, 0, format!("journal JSON malformed: {e}")),
    };
    let CValue::Arr(items) = val else {
        return (true, false, 0, "journal/events.json root is not an array".to_string());
    };
    let mut prev: Option<String> = None;
    for (idx, item) in items.iter().enumerate() {
        let CValue::Obj(map) = item else {
            return (true, false, idx, format!("journal entry {idx} is not an object"));
        };
        let Some(CValue::Num(seq_f)) = map.get("seq") else {
            return (true, false, idx, format!("journal entry {idx} missing seq"));
        };
        let expected_seq = (idx + 1) as f64;
        if !seq_f.is_finite() || *seq_f != expected_seq {
            return (true, false, idx, format!("journal entry {idx} seq mismatch"));
        }
        let Some(CValue::Str(cmd)) = map.get("command_id") else {
            return (true, false, idx, format!("journal entry {idx} missing command_id"));
        };
        let Some(CValue::Str(res_digest)) = map.get("result_digest") else {
            return (true, false, idx, format!("journal entry {idx} missing result_digest"));
        };
        let Some(CValue::Str(stored_hash)) = map.get("entry_hash") else {
            return (true, false, idx, format!("journal entry {idx} missing entry_hash"));
        };
        let stored_prev = match map.get("prev_hash") {
            Some(CValue::Null) | None => None,
            Some(CValue::Str(s)) => Some(s.as_str()),
            _ => return (true, false, idx, format!("journal entry {idx} invalid prev_hash")),
        };
        if stored_prev != prev.as_deref() {
            return (true, false, idx, format!("journal entry {} prev_hash chain broken", idx + 1));
        }
        let mut recompute = BTreeMap::new();
        recompute.insert("command_id".to_string(), CValue::Str(cmd.clone()));
        recompute.insert(
            "prev_hash".to_string(),
            match &prev {
                Some(h) => CValue::Str(h.clone()),
                None => CValue::Null,
            },
        );
        recompute.insert("result_digest".to_string(), CValue::Str(res_digest.clone()));
        recompute.insert("seq".to_string(), CValue::Num(expected_seq));
        let canon = match to_canonical_bytes(&CValue::Obj(recompute)) {
            Ok(b) => b,
            Err(e) => return (true, false, idx, format!("journal canonicalize failed: {e}")),
        };
        let expected_hash = digest_bytes(&canon).to_string();
        if expected_hash != *stored_hash {
            return (true, false, idx, format!("journal entry {} entry_hash mismatch", idx + 1));
        }
        prev = Some(expected_hash);
    }
    (true, true, items.len(), format!("all {} journal entries linked and verified", items.len()))
}
