//! Wave 7 Cryptography, Hash-Chain, Governance Profile, RFC 9562 UUIDv5 & Vocabulary Lint Ops:
//! - `workbench.dsse_verify`: `fid-sign-core` DSSE v1.0 Ed25519 / ECDSA P-256 verification & tamper audit
//! - `workbench.chain_audit`: `fid-chain` + `fid-trust-canon` streaming journal segment verification
//! - `workbench.profile_inspect`: `fid-profile` built-in + tenant governance profile instantiation
//! - `workbench.uuid_derive`: `fid-uuid` deterministic RFC 9562 UUIDv5 & QIF QPId derivation
//! - `workbench.vocab_lint`: `fid-vocab` clean-room metrology claim & terminology lint engine

use std::collections::BTreeMap;

use fid_canon::{digest_bytes, CValue};
use fid_chain::links::{walk_segment_bytes, ChainVerdict, ZERO_DIGEST};
use fid_profile::{instantiate as instantiate_profile, CanonicalProfile, ProfileName};
use fid_sign_core::{verify as dsse_verify_env, Envelope, PublicKey};
use fid_trust_canon::{
    digest_canonical as trust_digest_canonical, entry_hash as trust_entry_hash, parse as trust_parse,
    serialize as trust_serialize, Value as TrustValue,
};
use fid_uuid::{uuid_v5, Uuid};
use fid_vocab::{lint as vocab_run_lint, RuleSet, Severity, Unit};

use crate::json_helpers::{c_bool, c_str, c_u64, c_usize, opt_bool, opt_str, opt_u64};
use crate::LabError;

const MAX_DSSE_INPUT_BYTES: usize = 128 * 1024;
const MAX_PEM_BYTES: usize = 16 * 1024;
const MAX_SEGMENT_BYTES: usize = 128 * 1024;
const MAX_TENANT_BYTES: usize = 32 * 1024;
const MAX_VOCAB_BYTES: usize = 32 * 1024;
const MAX_UUID_FEATURES: usize = 32;

// Real published RFC test-key DSSE v1.0 golden envelopes & SPKI public keys (zero private keys).
const DSSE_ED25519_JSON: &str = include_str!("../../../../fixtures/dsse/golden/ed25519.dsse.json");
const DSSE_P256_JSON: &str = include_str!("../../../../fixtures/dsse/golden/p256.dsse.json");
const DSSE_TWO_SIG_JSON: &str = include_str!("../../../../fixtures/dsse/golden/two-signatures.dsse.json");
const DSSE_P256_HIGH_S_JSON: &str = include_str!("../../../../fixtures/dsse/golden/p256-high-s.dsse.json");
const DSSE_P256_LONGFORM_JSON: &str = include_str!("../../../../fixtures/dsse/golden/p256-longform-len.dsse.json");
const DSSE_RSA_JSON: &str = include_str!("../../../../fixtures/dsse/golden/rsa.dsse.json");

const PUB_ED25519_PEM: &str = include_str!("../../../../fixtures/dsse/keys/ed25519-test.pub.pem");
const PUB_P256_PEM: &str = include_str!("../../../../fixtures/dsse/keys/p256-test.pub.pem");
const PUB_RSA_PEM: &str = include_str!("../../../../fixtures/dsse/keys/rsa-test.pub.pem");

fn dsse_preset(name: &str) -> Result<(&'static str, &'static str, &'static str), LabError> {
    match name {
        "ed25519_valid" => Ok((
            DSSE_ED25519_JSON,
            PUB_ED25519_PEM,
            "Valid Ed25519 DSSE v1.0 attestation over an in-toto Result Package statement.",
        )),
        "p256_valid" => Ok((
            DSSE_P256_JSON,
            PUB_P256_PEM,
            "Valid ECDSA P-256 (low-S canonical DER) DSSE v1.0 attestation.",
        )),
        "dual_signed_ed25519" => Ok((
            DSSE_TWO_SIG_JSON,
            PUB_ED25519_PEM,
            "Dual-signed envelope (P-256 + Ed25519) verified against the Ed25519 key.",
        )),
        "dual_signed_p256" => Ok((
            DSSE_TWO_SIG_JSON,
            PUB_P256_PEM,
            "Dual-signed envelope (P-256 + Ed25519) verified against the ECDSA P-256 key.",
        )),
        "p256_high_s" => Ok((
            DSSE_P256_HIGH_S_JSON,
            PUB_P256_PEM,
            "Attack fixture: ECDSA P-256 signature with malleable high-S scalar (must be refused).",
        )),
        "p256_noncanonical_der" => Ok((
            DSSE_P256_LONGFORM_JSON,
            PUB_P256_PEM,
            "Attack fixture: ECDSA P-256 non-canonical long-form ASN.1 DER length (must be refused).",
        )),
        "rsa_unsupported" => Ok((
            DSSE_RSA_JSON,
            PUB_RSA_PEM,
            "Unsupported SPKI algorithm fixture: RSA key refused with sig.unsupported_algorithm.",
        )),
        other => Err(LabError::new(
            "invalid_preset",
            format!(
                "unknown DSSE preset `{other}` (use ed25519_valid, p256_valid, dual_signed_ed25519, dual_signed_p256, p256_high_s, p256_noncanonical_der, or rsa_unsupported)"
            ),
        )),
    }
}

/// Verifies a DSSE v1.0 envelope against an SPKI public key using `fid-sign-core`,
/// optionally injecting 1-bit payload or signature tamper to prove fail-closed rejection.
pub fn dsse_verify(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let preset = opt_str(params, "preset")?.unwrap_or("ed25519_valid");
    let custom_env = opt_str(params, "envelope_json")?;
    let custom_pem = opt_str(params, "public_key_pem")?;
    let tamper_payload = opt_bool(params, "tamper_payload", false)?;
    let tamper_sig = opt_bool(params, "tamper_sig", false)?;

    let (preset_env, preset_pem, preset_note) = dsse_preset(preset)?;
    let env_src = match custom_env {
        Some(raw) => {
            if raw.trim().is_empty() {
                return Err(LabError::new("invalid_param", "envelope_json must not be empty"));
            }
            if raw.len() > MAX_DSSE_INPUT_BYTES {
                return Err(LabError::new("oversized_input", "envelope_json exceeds 128 KiB limit"));
            }
            raw
        }
        None => preset_env,
    };
    let pem_src = match custom_pem {
        Some(raw) => {
            if raw.trim().is_empty() {
                return Err(LabError::new("invalid_param", "public_key_pem must not be empty"));
            }
            if raw.len() > MAX_PEM_BYTES {
                return Err(LabError::new("oversized_input", "public_key_pem exceeds 16 KiB limit"));
            }
            raw
        }
        None => preset_pem,
    };

    let mut out = BTreeMap::new();
    out.insert("preset".to_string(), c_str(preset));
    out.insert(
        "note".to_string(),
        c_str(if custom_env.is_some() || custom_pem.is_some() {
            "Custom DSSE v1.0 envelope / SPKI public key verified in memory."
        } else {
            preset_note
        }),
    );
    out.insert("tamper_payload".to_string(), c_bool(tamper_payload));
    out.insert("tamper_sig".to_string(), c_bool(tamper_sig));
    out.insert("envelope_json".to_string(), c_str(env_src));
    out.insert("public_key_pem".to_string(), c_str(pem_src));

    let parsed_env = match Envelope::from_json(env_src.as_bytes()) {
        Ok(env) => env,
        Err(e) => {
            out.insert("status".to_string(), c_str("refused"));
            out.insert("error_code".to_string(), c_str(e.code()));
            out.insert("error_message".to_string(), c_str(e.to_string()));
            out.insert("signature_count".to_string(), c_usize(0)?);
            out.insert("signatures".to_string(), CValue::Arr(vec![]));
            return Ok(CValue::Obj(out));
        }
    };

    let mut env = parsed_env;
    if tamper_payload {
        if let Some(first) = env.payload.first_mut() {
            *first ^= 0x01;
        } else {
            env.payload.push(0x01);
        }
    }
    if tamper_sig {
        for sig in &mut env.signatures {
            if let Some(last) = sig.sig.last_mut() {
                *last ^= 0x01;
            }
        }
    }

    let pae_bytes = env.pae();
    let pae_digest = digest_bytes(&pae_bytes).to_string();
    let payload_digest = digest_bytes(&env.payload).to_string();
    let payload_preview = match std::str::from_utf8(&env.payload) {
        Ok(s) => s.chars().take(1024).collect::<String>(),
        Err(_) => format!("<binary payload: {} bytes>", env.payload.len()),
    };

    out.insert("payload_type".to_string(), c_str(&env.payload_type));
    out.insert("payload_bytes_len".to_string(), c_usize(env.payload.len())?);
    out.insert("payload_sha256".to_string(), c_str(payload_digest));
    out.insert("payload_preview".to_string(), c_str(payload_preview));
    out.insert("pae_bytes_len".to_string(), c_usize(pae_bytes.len())?);
    out.insert("pae_sha256".to_string(), c_str(pae_digest));
    out.insert("signature_count".to_string(), c_usize(env.signatures.len())?);

    let key = match PublicKey::from_pem(pem_src) {
        Ok(k) => k,
        Err(e) => {
            let sig_rows = env
                .signatures
                .iter()
                .map(|s| {
                    let mut m = BTreeMap::new();
                    m.insert("keyid".to_string(), c_str(&s.keyid));
                    m.insert("sig_bytes".to_string(), c_usize(s.sig.len()).unwrap_or(CValue::Null));
                    m.insert("keyid_matches_key".to_string(), c_bool(false));
                    CValue::Obj(m)
                })
                .collect();
            out.insert("status".to_string(), c_str("refused"));
            out.insert("error_code".to_string(), c_str(e.code()));
            out.insert("error_message".to_string(), c_str(e.to_string()));
            out.insert("key_algorithm".to_string(), c_str("unsupported"));
            out.insert("key_fingerprint".to_string(), CValue::Null);
            out.insert("signatures".to_string(), CValue::Arr(sig_rows));
            return Ok(CValue::Obj(out));
        }
    };

    let fp = key.fingerprint();
    let fp_str = fp.as_str().to_string();
    out.insert("key_algorithm".to_string(), c_str(key.algorithm().name()));
    out.insert("key_fingerprint".to_string(), c_str(&fp_str));

    let mut sig_rows = Vec::with_capacity(env.signatures.len());
    for s in &env.signatures {
        let mut m = BTreeMap::new();
        m.insert("keyid".to_string(), c_str(&s.keyid));
        m.insert("sig_bytes".to_string(), c_usize(s.sig.len())?);
        m.insert("keyid_matches_key".to_string(), c_bool(s.keyid.is_empty() || s.keyid == fp_str));
        sig_rows.push(CValue::Obj(m));
    }
    out.insert("signatures".to_string(), CValue::Arr(sig_rows));

    match dsse_verify_env(&env, &key) {
        Ok(verified_fp) => {
            out.insert("status".to_string(), c_str("verified"));
            out.insert("verified_fingerprint".to_string(), c_str(verified_fp.as_str()));
            out.insert("error_code".to_string(), CValue::Null);
            out.insert("error_message".to_string(), CValue::Null);
        }
        Err(e) => {
            out.insert("status".to_string(), c_str("refused"));
            out.insert("verified_fingerprint".to_string(), CValue::Null);
            out.insert("error_code".to_string(), c_str(e.code()));
            out.insert("error_message".to_string(), c_str(e.to_string()));
        }
    }

    Ok(CValue::Obj(out))
}

// ---------------------------------------------------------------------------
// Tab 25: Tamper-Evident Journal Hash-Chain Auditor (`fid-chain` + `fid-trust-canon`)
// ---------------------------------------------------------------------------

struct ChainEntryMeta {
    seq: u64,
    hash: String,
    line: String,
}

fn sha256_label(label: &str) -> String {
    trust_digest_canonical(label.as_bytes()).to_string()
}

fn build_journal_entry(
    seq: u64,
    kind: &str,
    command_id: Option<&str>,
    prev: &str,
    step_note: &str,
) -> Result<ChainEntryMeta, LabError> {
    let mut header_fields: Vec<(String, TrustValue)> = vec![
        ("ai_assistance".to_string(), TrustValue::String("none".to_string())),
        ("branch".to_string(), TrustValue::String("main".to_string())),
        ("kind".to_string(), TrustValue::String(kind.to_string())),
        ("logical_parent".to_string(), TrustValue::Null),
        (
            "manifests".to_string(),
            TrustValue::Object(vec![
                ("kernel".to_string(), TrustValue::String(sha256_label("kernel:fid-kernel@1.0.0"))),
                ("registry".to_string(), TrustValue::String(sha256_label("registry:workspace@1"))),
            ]),
        ),
        ("prev".to_string(), TrustValue::String(prev.to_string())),
        (
            "principal".to_string(),
            TrustValue::Object(vec![
                ("commit".to_string(), TrustValue::String(sha256_label("principal:cmm-lab-01"))),
                ("kind".to_string(), TrustValue::String("script".to_string())),
            ]),
        ),
        ("schema_version".to_string(), TrustValue::Number(1.0)),
        ("seq".to_string(), TrustValue::String(seq.to_string())),
        ("stream".to_string(), TrustValue::String("main".to_string())),
        (
            "time".to_string(),
            TrustValue::Object(vec![
                ("mono_ns".to_string(), TrustValue::String((seq * 1000).to_string())),
                ("sync".to_string(), TrustValue::String("test".to_string())),
                ("utc".to_string(), TrustValue::String("2026-12-22T00:00:00Z".to_string())),
            ]),
        ),
    ];

    match command_id {
        Some(cid) => {
            header_fields.push((
                "command".to_string(),
                TrustValue::Object(vec![
                    ("algorithms".to_string(), TrustValue::Array(vec![TrustValue::String(step_note.to_string())])),
                    ("args_commit".to_string(), TrustValue::String(sha256_label(&format!("args:{seq}:{cid}")))),
                    ("class".to_string(), TrustValue::String("R1".to_string())),
                    ("determinism".to_string(), TrustValue::String("D0".to_string())),
                    ("events_commit".to_string(), TrustValue::String(sha256_label(&format!("events:{seq}")))),
                    ("id".to_string(), TrustValue::String(cid.to_string())),
                    ("inputs".to_string(), TrustValue::Array(vec![])),
                    ("major".to_string(), TrustValue::Number(1.0)),
                    ("outputs".to_string(), TrustValue::Array(vec![])),
                    ("seed".to_string(), TrustValue::String("0".to_string())),
                ]),
            ));
        }
        None => {
            header_fields.push((
                "session".to_string(),
                TrustValue::Object(vec![
                    ("app_version".to_string(), TrustValue::String("0.1.0".to_string())),
                    ("session_id".to_string(), TrustValue::String(step_note.to_string())),
                ]),
            ));
        }
    }

    let pre_header = TrustValue::Object(header_fields.clone());
    let pre_bytes = trust_serialize(&pre_header).map_err(|e| LabError::new("canon_error", e.to_string()))?;
    let h = trust_entry_hash(&pre_bytes).map_err(|e| LabError::new("hash_error", e.to_string()))?;
    let hash_str = h.to_string();

    header_fields.push(("hash".to_string(), TrustValue::String(hash_str.clone())));
    let mut envelope_fields = vec![("header".to_string(), TrustValue::Object(header_fields))];
    if command_id.is_some() {
        envelope_fields.push((
            "payload".to_string(),
            TrustValue::Object(vec![("note".to_string(), TrustValue::String(step_note.to_string()))]),
        ));
    }
    let line_bytes = trust_serialize(&TrustValue::Object(envelope_fields))
        .map_err(|e| LabError::new("canon_error", e.to_string()))?;
    let line = String::from_utf8(line_bytes).map_err(|e| LabError::new("utf8_error", e.to_string()))?;

    Ok(ChainEntryMeta { seq, hash: hash_str, line })
}

fn build_demo_journal() -> Result<Vec<ChainEntryMeta>, LabError> {
    let steps: [(&str, Option<&str>, &str); 8] = [
        ("session_header", None, "sess-aerospace-fai-001"),
        ("command", Some("io.points.import"), "import.datum_a.hits@1"),
        ("command", Some("io.points.import"), "import.bore_c.hits@1"),
        ("command", Some("aln.datum_321"), "align.datum_321@1.0.0"),
        ("command", Some("fit.cylinder.ls"), "fit.cylinder.ls@1.0.0"),
        ("command", Some("gdt.position.eval"), "gdt.position.cyl@1.0.0"),
        ("command", Some("dec.evaluate"), "dr:guard-band(r=1)@1"),
        ("command", Some("pkg.export"), "pkg.fidpkg@1"),
    ];
    let mut out = Vec::with_capacity(steps.len());
    let mut prev = ZERO_DIGEST.to_string();
    for (i, (kind, cid, note)) in steps.iter().enumerate() {
        let entry = build_journal_entry((i + 1) as u64, kind, *cid, &prev, note)?;
        prev = entry.hash.clone();
        out.push(entry);
    }
    Ok(out)
}

fn extract_entry_preview(line: &str, idx: usize) -> (Option<u64>, String, String, String, String) {
    let Ok(TrustValue::Object(top)) = trust_parse(line.as_bytes()) else {
        return (
            None,
            "malformed".to_string(),
            format!("line {idx} (truncated/invalid JSON)"),
            "—".to_string(),
            "—".to_string(),
        );
    };
    let Some(TrustValue::Object(hdr)) = top.iter().find(|(k, _)| k == "header").map(|(_, v)| v) else {
        return (None, "malformed".to_string(), "missing header".to_string(), "—".to_string(), "—".to_string());
    };
    let get_s = |k: &str| -> String {
        hdr.iter()
            .find(|(key, _)| key == k)
            .and_then(|(_, v)| match v {
                TrustValue::String(s) => Some(s.clone()),
                _ => None,
            })
            .unwrap_or_else(|| "—".to_string())
    };
    let seq = get_s("seq").parse::<u64>().ok();
    let kind = get_s("kind");
    let prev = get_s("prev");
    let hash = get_s("hash");
    let cmd_id = hdr
        .iter()
        .find(|(k, _)| k == "command")
        .and_then(|(_, v)| match v {
            TrustValue::Object(c) => c.iter().find(|(ck, _)| ck == "id").and_then(|(_, cv)| match cv {
                TrustValue::String(s) => Some(s.clone()),
                _ => None,
            }),
            _ => None,
        })
        .unwrap_or_else(|| kind.clone());
    (seq, kind, cmd_id, prev, hash)
}

/// Walks a `journal/segment.jsonl` stream with `fid-chain::walk_segment_bytes`, proving
/// independent RFC 8785 (`fid-trust-canon`) entry-hash, predecessor-link, sequence, and anchor checks.
pub fn chain_audit(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let attack = opt_str(params, "attack")?.unwrap_or("clean");
    let target_u64 = opt_u64(params, "target_index")?.unwrap_or(4);
    if !(1..=6).contains(&target_u64) {
        return Err(LabError::new("invalid_param", "target_index must be in 1..=6"));
    }
    let target_idx = target_u64 as usize;
    let custom_jsonl = opt_str(params, "segment_jsonl")?;

    let (segment_jsonl, attack_desc) = match custom_jsonl {
        Some(raw) => {
            if raw.trim().is_empty() {
                return Err(LabError::new("invalid_param", "segment_jsonl must not be empty"));
            }
            if raw.len() > MAX_SEGMENT_BYTES {
                return Err(LabError::new("oversized_input", "segment_jsonl exceeds 128 KiB limit"));
            }
            (raw.to_string(), "Custom journal/segment.jsonl verified with fid-chain::walk_segment_bytes.")
        }
        None => {
            let mut entries = build_demo_journal()?;
            let desc = match attack {
                "clean" => "Intact 8-entry measurement journal starting from genesis (ZERO_DIGEST).",
                "modify_entry" => {
                    entries[target_idx].line = entries[target_idx].line.replace("\"R1\"", "\"R0\"");
                    "Tampered header field (`class`: R1 -> R0) without recomputing entry hash (HASH_MISMATCH)."
                }
                "remove_entry" => {
                    entries.remove(target_idx);
                    "Deleted one entry from the middle of the journal (LINK_MISMATCH + SEQUENCE_GAP)."
                }
                "insert_repeat_seq" => {
                    let prev = entries[target_idx - 1].hash.clone();
                    let repeat_seq = entries[target_idx - 1].seq;
                    let forged = build_journal_entry(
                        repeat_seq,
                        "command",
                        Some("fit.forged.override"),
                        &prev,
                        "forged.override@1",
                    )?;
                    entries.insert(target_idx, forged);
                    "Inserted a validly hashed entry with a repeated sequence number (SEQUENCE_REPEAT)."
                }
                "reorder_entries" => {
                    entries.swap(target_idx, target_idx + 1);
                    "Swapped two adjacent journal entries (LINK_MISMATCH + SEQUENCE_GAP)."
                }
                "truncate_json" => {
                    let keep = entries[target_idx].line.len() / 2;
                    let cut = entries[target_idx]
                        .line
                        .char_indices()
                        .take_while(|(i, _)| *i <= keep)
                        .last()
                        .map_or(0, |(i, _)| i);
                    entries[target_idx].line.truncate(cut);
                    entries.truncate(target_idx + 1);
                    "Truncated segment mid-JSON on the last entry (TRUNCATED)."
                }
                "unanchored_slice" => {
                    entries.drain(0..2);
                    "Mid-journal slice starting at seq 3 with no signed checkpoint anchor (UNANCHORED)."
                }
                other => {
                    return Err(LabError::new(
                        "invalid_param",
                        format!(
                            "unknown attack `{other}` (use clean, modify_entry, remove_entry, insert_repeat_seq, reorder_entries, truncate_json, or unanchored_slice)"
                        ),
                    ));
                }
            };
            let mut text = String::new();
            for e in &entries {
                text.push_str(&e.line);
                text.push('\n');
            }
            (text, desc)
        }
    };

    let walk = walk_segment_bytes(segment_jsonl.as_bytes(), &[])
        .map_err(|e| LabError::new("chain_walk_error", e.to_string()))?;

    let mut finding_rows = Vec::with_capacity(walk.findings.len());
    for f in &walk.findings {
        let mut m = BTreeMap::new();
        m.insert("index".to_string(), c_u64(f.index)?);
        m.insert("kind".to_string(), c_str(f.kind.as_str()));
        m.insert("detail".to_string(), c_str(&f.detail));
        finding_rows.push(CValue::Obj(m));
    }

    let lines: Vec<&str> = segment_jsonl.lines().collect();
    let mut entry_rows = Vec::with_capacity(lines.len().min(64));
    for (idx, line) in lines.iter().take(64).enumerate() {
        let (seq, kind, cmd_id, prev, hash) = extract_entry_preview(line, idx);
        let status = match walk.first_failing_index {
            Some(fail_i) if (idx as u64) == fail_i => "BROKEN",
            Some(fail_i) if (idx as u64) > fail_i => "UNCHECKED",
            _ => "VERIFIED",
        };
        let mut m = BTreeMap::new();
        m.insert("index".to_string(), c_usize(idx)?);
        m.insert(
            "seq".to_string(),
            match seq {
                Some(s) => c_u64(s)?,
                None => CValue::Null,
            },
        );
        m.insert("kind".to_string(), c_str(kind));
        m.insert("command_id".to_string(), c_str(cmd_id));
        m.insert("prev_short".to_string(), c_str(prev.chars().take(19).collect::<String>()));
        m.insert("hash_short".to_string(), c_str(hash.chars().take(19).collect::<String>()));
        m.insert("status".to_string(), c_str(status));
        entry_rows.push(CValue::Obj(m));
    }

    let seg_digest = digest_bytes(segment_jsonl.as_bytes()).to_string();
    let mut out = BTreeMap::new();
    out.insert("attack".to_string(), c_str(attack));
    out.insert("target_index".to_string(), c_usize(target_idx)?);
    out.insert("description".to_string(), c_str(attack_desc));
    out.insert("verdict".to_string(), c_str(walk.verdict.as_str()));
    out.insert("is_valid".to_string(), c_bool(walk.verdict == ChainVerdict::Valid));
    out.insert("entries_total".to_string(), c_usize(lines.len())?);
    out.insert("entries_verified".to_string(), c_u64(walk.entries_verified)?);
    out.insert(
        "first_failing_index".to_string(),
        match walk.first_failing_index {
            Some(i) => c_u64(i)?,
            None => CValue::Null,
        },
    );
    out.insert("findings".to_string(), CValue::Arr(finding_rows));
    out.insert("entries".to_string(), CValue::Arr(entry_rows));
    out.insert("segment_sha256".to_string(), c_str(seg_digest));
    out.insert("segment_jsonl".to_string(), c_str(segment_jsonl));
    Ok(CValue::Obj(out))
}

// ---------------------------------------------------------------------------
// Tab 26: Regulated Governance Profile Explorer (`fid-profile`)
// ---------------------------------------------------------------------------

fn profile_row(cp: &CanonicalProfile) -> CValue {
    let doc = cp.document();
    let p = doc.params();
    let mut m = BTreeMap::new();
    m.insert("name".to_string(), c_str(doc.name().as_str()));
    m.insert("version".to_string(), c_u64(u64::from(doc.version())).unwrap_or(CValue::Null));
    m.insert("agent_writes".to_string(), c_str(p.agent_writes().as_str()));
    m.insert("allow_software_keys".to_string(), c_bool(p.allow_software_keys()));
    m.insert("program_release_by_other".to_string(), c_str(p.program_release_by_other().as_str()));
    m.insert("release_requires_signatures".to_string(), c_bool(p.release_requires_signatures()));
    m.insert(
        "required_meanings".to_string(),
        CValue::Arr(p.required_meanings().iter().map(|c| c_str(c.as_str())).collect()),
    );
    m.insert(
        "tenant_meanings".to_string(),
        CValue::Arr(
            p.tenant_meanings()
                .iter()
                .map(|tm| {
                    let mut o = BTreeMap::new();
                    o.insert("code".to_string(), c_str(tm.code().as_str()));
                    o.insert("label".to_string(), c_str(tm.label()));
                    o.insert("description".to_string(), c_str(tm.description()));
                    CValue::Obj(o)
                })
                .collect(),
        ),
    );
    m.insert("digest".to_string(), c_str(cp.digest().to_string()));
    m.insert("member_path".to_string(), c_str(cp.member_path()));
    CValue::Obj(m)
}

/// Instantiates Metrology Maven's built-in governance profiles (`lean`, `regulated`, `assistive_only`)
/// with optional tenant parameter JSON via `fid-profile::instantiate`.
pub fn profile_inspect(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let name_str = opt_str(params, "profile")?.unwrap_or("regulated");
    let Some(profile_name) = ProfileName::from_wire(name_str) else {
        return Err(LabError::new(
            "invalid_param",
            format!("unknown governance profile `{name_str}` (use lean, regulated, or assistive_only)"),
        ));
    };
    let tenant_preset = opt_str(params, "tenant_preset")?.unwrap_or("none");
    let custom_tenant = opt_str(params, "tenant_json")?;

    let tenant_src: Option<String> = match custom_tenant {
        Some(raw) => {
            if raw.trim().is_empty() {
                return Err(LabError::new("invalid_param", "tenant_json must not be empty"));
            }
            if raw.len() > MAX_TENANT_BYTES {
                return Err(LabError::new("oversized_input", "tenant_json exceeds 32 KiB limit"));
            }
            Some(raw.to_string())
        }
        None => match tenant_preset {
            "none" => None,
            "two_stage_qa" => Some(
                r#"{"required_meanings":["REVIEWED","APPROVED"],"tenant_meanings":[{"code":"X_FAIR_QA","description":"First-Article quality engineer sign-off before lot release.","label":"FAIR QA Check"}]}"#
                    .to_string(),
            ),
            "forbidden_override" => Some(r#"{"allow_software_keys":true}"#.to_string()),
            "missing_approved" => Some(r#"{"required_meanings":["AUTHORED","REVIEWED"]}"#.to_string()),
            other => {
                return Err(LabError::new(
                    "invalid_preset",
                    format!(
                        "unknown tenant_preset `{other}` (use none, two_stage_qa, forbidden_override, or missing_approved)"
                    ),
                ));
            }
        },
    };

    let mut all_profiles = Vec::with_capacity(ProfileName::ALL.len());
    for pn in ProfileName::ALL {
        let cp = CanonicalProfile::builtin(pn).map_err(|e| LabError::new("profile_error", e.to_string()))?;
        all_profiles.push(profile_row(&cp));
    }

    let mut out = BTreeMap::new();
    out.insert("selected_profile".to_string(), c_str(profile_name.as_str()));
    out.insert("tenant_preset".to_string(), c_str(tenant_preset));
    out.insert(
        "tenant_json".to_string(),
        match &tenant_src {
            Some(s) => c_str(s),
            None => c_str("{}"),
        },
    );
    out.insert("all_profiles".to_string(), CValue::Arr(all_profiles));

    match instantiate_profile(profile_name, tenant_src.as_deref().map(str::as_bytes)) {
        Ok(cp) => {
            let canon_str =
                String::from_utf8(cp.bytes().to_vec()).map_err(|e| LabError::new("utf8_error", e.to_string()))?;
            out.insert("status".to_string(), c_str("instantiated"));
            out.insert("error_code".to_string(), CValue::Null);
            out.insert("error_message".to_string(), CValue::Null);
            out.insert("canonical_digest".to_string(), c_str(cp.digest().to_string()));
            out.insert("member_path".to_string(), c_str(cp.member_path()));
            out.insert("canonical_json".to_string(), c_str(canon_str));
            out.insert("instantiated".to_string(), profile_row(&cp));
        }
        Err(e) => {
            out.insert("status".to_string(), c_str("refused"));
            out.insert("error_code".to_string(), c_str(e.code()));
            out.insert("error_message".to_string(), c_str(e.to_string()));
            out.insert("canonical_digest".to_string(), CValue::Null);
            out.insert("member_path".to_string(), CValue::Null);
            out.insert("canonical_json".to_string(), CValue::Null);
            out.insert("instantiated".to_string(), CValue::Null);
        }
    }

    Ok(CValue::Obj(out))
}

// ---------------------------------------------------------------------------
// Tab 27: Deterministic RFC 9562 UUIDv5 & QIF QPId Generator (`fid-uuid`)
// ---------------------------------------------------------------------------

// RFC 9562 well-known namespaces + Metrology Maven deterministic QIF namespace.
const NS_DNS: &str = "6ba7b810-9dad-11d1-80b4-00c04fd430c8";
const NS_URL: &str = "6ba7b811-9dad-11d1-80b4-00c04fd430c8";
const NS_OID: &str = "6ba7b812-9dad-11d1-80b4-00c04fd430c8";

fn resolve_namespace(preset: &str, custom: Option<&str>) -> Result<(Uuid, &'static str), LabError> {
    if let Some(raw) = custom {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(LabError::new("invalid_param", "custom_namespace must not be empty"));
        }
        if trimmed.len() > 128 {
            return Err(LabError::new("oversized_input", "custom_namespace exceeds 128-byte limit"));
        }
        let u = Uuid::parse(trimmed).map_err(|_| {
            LabError::new("bad_id", format!("custom_namespace `{trimmed}` is not a valid 36-char UUID"))
        })?;
        return Ok((u, "Custom UUID Namespace"));
    }
    match preset {
        "qif_project" => {
            let dns = Uuid::parse(NS_DNS).map_err(|_| LabError::new("bad_id", "NS_DNS"))?;
            Ok((uuid_v5(&dns, b"qif.metrologymaven.io"), "Metrology Maven QIF Project Namespace"))
        }
        "dns" => Ok((Uuid::parse(NS_DNS).map_err(|_| LabError::new("bad_id", "NS_DNS"))?, "RFC 9562 DNS Namespace")),
        "url" => Ok((Uuid::parse(NS_URL).map_err(|_| LabError::new("bad_id", "NS_URL"))?, "RFC 9562 URL Namespace")),
        "oid" => Ok((Uuid::parse(NS_OID).map_err(|_| LabError::new("bad_id", "NS_OID"))?, "RFC 9562 OID Namespace")),
        other => Err(LabError::new(
            "invalid_preset",
            format!("unknown namespace `{other}` (use qif_project, dns, url, or oid)"),
        )),
    }
}

/// Derives deterministic RFC 9562 UUIDv5 / QIF 3.0 QPId identifiers via `fid-uuid`
/// and optionally parses/audits an arbitrary UUID string.
pub fn uuid_derive(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let ns_preset = opt_str(params, "namespace")?.unwrap_or("qif_project");
    let custom_ns = opt_str(params, "custom_namespace")?;
    let part_number = opt_str(params, "part_number")?.unwrap_or("MM-AERO-401").trim();
    let revision = opt_str(params, "revision")?.unwrap_or("Rev-C").trim();
    if part_number.is_empty() || part_number.len() > 96 {
        return Err(LabError::new("invalid_param", "part_number must be 1..=96 chars"));
    }
    if revision.is_empty() || revision.len() > 32 {
        return Err(LabError::new("invalid_param", "revision must be 1..=32 chars"));
    }

    let (ns_uuid, ns_label) = resolve_namespace(ns_preset, custom_ns)?;

    let raw_features = opt_str(params, "features_csv")?
        .unwrap_or("Datum_A_Plane,Datum_B_Bore,Datum_C_Slot,Main_Bore_Dia,Main_Bore_Position,Flange_Flatness");
    if raw_features.len() > 8192 {
        return Err(LabError::new("oversized_input", "features_csv exceeds 8 KiB limit"));
    }
    let features: Vec<String> = raw_features
        .split([',', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .take(MAX_UUID_FEATURES + 1)
        .map(|s| s.chars().take(64).collect::<String>())
        .collect();
    if features.is_empty() {
        return Err(LabError::new("invalid_param", "features_csv must list at least one feature name"));
    }
    if features.len() > MAX_UUID_FEATURES {
        return Err(LabError::new(
            "invalid_param",
            format!("features_csv supports at most {MAX_UUID_FEATURES} entries"),
        ));
    }

    let doc_key = format!("qif:doc:{part_number}:{revision}");
    let doc_uuid = uuid_v5(&ns_uuid, doc_key.as_bytes());

    let mut derived_rows = Vec::with_capacity(features.len());
    for (idx, fname) in features.iter().enumerate() {
        let key = format!("qif:feature:{part_number}:{revision}:{fname}");
        let u = uuid_v5(&doc_uuid, key.as_bytes());
        let mut m = BTreeMap::new();
        m.insert("index".to_string(), c_usize(idx + 1)?);
        m.insert("feature".to_string(), c_str(fname));
        m.insert("canonical_name".to_string(), c_str(key));
        m.insert("qpid".to_string(), c_str(u.to_string()));
        m.insert("version".to_string(), c_u64(u64::from(u.version()))?);
        m.insert("variant_bits".to_string(), c_u64(u64::from(u.variant_bits()))?);
        derived_rows.push(CValue::Obj(m));
    }

    let inspect_obj = match opt_str(params, "inspect_uuid")? {
        Some(raw) if !raw.trim().is_empty() => {
            let trimmed = raw.trim();
            if trimmed.len() > 128 {
                return Err(LabError::new("oversized_input", "inspect_uuid exceeds 128-byte limit"));
            }
            let mut m = BTreeMap::new();
            m.insert("input".to_string(), c_str(trimmed));
            match Uuid::parse(trimmed) {
                Ok(u) => {
                    m.insert("valid".to_string(), c_bool(true));
                    m.insert("canonical".to_string(), c_str(u.to_string()));
                    m.insert("version".to_string(), c_u64(u64::from(u.version()))?);
                    m.insert("variant_bits".to_string(), c_u64(u64::from(u.variant_bits()))?);
                    m.insert("is_rfc9562_variant".to_string(), c_bool(u.variant_bits() == 0b10));
                    m.insert("is_nil".to_string(), c_bool(u == Uuid::NIL));
                    m.insert("is_max".to_string(), c_bool(u == Uuid::MAX));
                    m.insert("error_code".to_string(), CValue::Null);
                }
                Err(e) => {
                    m.insert("valid".to_string(), c_bool(false));
                    m.insert("error_code".to_string(), c_str(e.code()));
                }
            }
            CValue::Obj(m)
        }
        _ => CValue::Null,
    };

    let mut out = BTreeMap::new();
    out.insert("namespace_preset".to_string(), c_str(ns_preset));
    out.insert("namespace_label".to_string(), c_str(ns_label));
    out.insert("namespace_uuid".to_string(), c_str(ns_uuid.to_string()));
    out.insert("part_number".to_string(), c_str(part_number));
    out.insert("revision".to_string(), c_str(revision));
    out.insert("document_key".to_string(), c_str(doc_key));
    out.insert("document_qpid".to_string(), c_str(doc_uuid.to_string()));
    out.insert("document_version".to_string(), c_u64(u64::from(doc_uuid.version()))?);
    out.insert("document_variant_bits".to_string(), c_u64(u64::from(doc_uuid.variant_bits()))?);
    out.insert("feature_count".to_string(), c_usize(derived_rows.len())?);
    out.insert("derived".to_string(), CValue::Arr(derived_rows));
    out.insert("inspected".to_string(), inspect_obj);
    Ok(CValue::Obj(out))
}

// ---------------------------------------------------------------------------
// Tab 28: Clean-Room Metrology Claim & Vocabulary Auditor (`fid-vocab`)
// ---------------------------------------------------------------------------

// Clean-room fid-vocab-rules/1 ruleset with zero external product names or filesystem reads.
const CLEAN_VOCAB_RULES_TOML: &str = r#"
format = "fid-vocab-rules/1"
version = "workbench-metrology-1"

[[rule]]
id = "VC001"
kind = "claim"
severity = "error"
message = "Regulated claim wording requires an explicit standard designator (e.g. ISO, ASME, JCGM) in the same sentence."
words = [
    "certify",
    "certifies",
    "certified",
    "certifying",
    "certification",
    "compliant",
    "conformant",
    "validate",
    "validates",
    "validated",
    "validating",
    "traceable",
    "traceability",
]
qualifiers = ["designator"]
scope = "sentence"

[[rule]]
id = "VC004"
kind = "preferred"
severity = "warn"
message = "Use the preferred project term 'Dialect Mapping Table' (D-009)."
phrases = [
    "dialect map",
    "DMT table",
    "translation table",
    "dialect table",
    "GD&T mapping table",
]
preferred = "Dialect Mapping Table"

[[rule]]
id = "VC005"
kind = "preferred"
severity = "warn"
message = "Use precise metrology outcomes ('Conforms' / 'Nonconforms' / 'Indeterminate') per ISO 14253-1 rather than informal pass/fail phrases."
phrases = [
    "passed inspection",
    "failed inspection",
    "good part",
    "bad part",
]
preferred = "Conforms / Nonconforms"
"#;

fn vocab_preset_text(preset: &str) -> Result<(&'static str, &'static str), LabError> {
    match preset {
        "clean_fai_report" => Ok((
            "Clean FAI report note with properly qualified standards references.",
            "Bore diameter 25.0024 mm conforms under ISO 14253-1:2017 guard-band rule (r = 1U).\nProbing uncertainty U = 0.0028 mm (k = 2) is traceable to gauge-block calibration under ISO 15530-3:2011.\nInspect the active Dialect Mapping Table digest before releasing the lot.",
        )),
        "unqualified_claims" => Ok((
            "Draft quality copy containing unqualified regulated claim words (triggers VC001 errors).",
            "This CMM inspection package is fully certified for aerospace production.\nAll geometric tolerances are automatically compliant and traceable out of the box.\nOur fitting solver is validated across every manufacturing process.",
        )),
        "terminology_drift" => Ok((
            "Report template with informal pass/fail wording and non-preferred DMT synonyms (triggers VC004/VC005 warnings).",
            "Check the dialect map and translation table before evaluating the datum frame.\nBalloon 4 passed inspection and was marked as a good part.\nBalloon 9 failed inspection on the secondary bore.",
        )),
        "mixed_audit" => Ok((
            "Mixed quality SOP combining clean qualified sentences, VC001 errors, and VC004/VC005 warnings.",
            "Position tolerance conforms under ASME Y14.5-2018 and was validated per ISO 10360-6:2001.\nThe exported PDF report is certified for immediate delivery.\nOpen the DMT table if any feature failed inspection.",
        )),
        other => Err(LabError::new(
            "invalid_preset",
            format!(
                "unknown vocab preset `{other}` (use clean_fai_report, unqualified_claims, terminology_drift, or mixed_audit)"
            ),
        )),
    }
}

/// Audits metrology report text or quality copy with `fid-vocab::lint` (`fid-vocab-rules/1`).
pub fn vocab_lint(params: &BTreeMap<String, CValue>) -> Result<CValue, LabError> {
    let preset = opt_str(params, "preset")?.unwrap_or("mixed_audit");
    let custom_text = opt_str(params, "text")?;
    let (preset_note, preset_body) = vocab_preset_text(preset)?;

    let text = match custom_text {
        Some(raw) => {
            if raw.trim().is_empty() {
                return Err(LabError::new("invalid_param", "text must not be empty"));
            }
            if raw.len() > MAX_VOCAB_BYTES {
                return Err(LabError::new("oversized_input", "text exceeds 32 KiB limit"));
            }
            raw
        }
        None => preset_body,
    };

    let ruleset =
        RuleSet::parse(CLEAN_VOCAB_RULES_TOML, None).map_err(|e| LabError::new("rules_parse_error", e.to_string()))?;

    let mut units = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut u = Unit::new(format!("line.{}", idx + 1), trimmed);
        u.file = "report-input.txt".to_string();
        u.line = u32::try_from(idx + 1).unwrap_or(u32::MAX);
        u.col = 1;
        units.push(u);
    }

    let report = vocab_run_lint(&ruleset, &units);
    let err_n = report.error_count();
    let warn_n = report.findings.iter().filter(|f| f.severity == Severity::Warn).count();
    let verdict = if err_n > 0 {
        "FAIL"
    } else if warn_n > 0 {
        "WARN"
    } else {
        "PASS"
    };

    let mut finding_rows = Vec::with_capacity(report.findings.len());
    for f in &report.findings {
        let mut m = BTreeMap::new();
        m.insert("rule".to_string(), c_str(&f.rule));
        m.insert("severity".to_string(), c_str(f.severity.as_str()));
        m.insert("line".to_string(), c_u64(u64::from(f.line))?);
        m.insert("col".to_string(), c_u64(u64::from(f.col))?);
        m.insert("offset".to_string(), c_u64(u64::from(f.offset))?);
        m.insert("matched".to_string(), CValue::Arr(f.matched.iter().map(c_str).collect()));
        m.insert("message".to_string(), c_str(&f.message));
        finding_rows.push(CValue::Obj(m));
    }

    let mut rules_summary = Vec::with_capacity(ruleset.rules.len());
    for r in &ruleset.rules {
        let mut m = BTreeMap::new();
        m.insert("id".to_string(), c_str(&r.id));
        m.insert("severity".to_string(), c_str(r.severity.as_str()));
        m.insert("message".to_string(), c_str(&r.message));
        rules_summary.push(CValue::Obj(m));
    }

    let mut out = BTreeMap::new();
    out.insert("preset".to_string(), c_str(preset));
    out.insert(
        "note".to_string(),
        c_str(if custom_text.is_some() { "Custom metrology text audited with fid-vocab." } else { preset_note }),
    );
    out.insert("verdict".to_string(), c_str(verdict));
    out.insert("rules_version".to_string(), c_str(&report.rules_version));
    out.insert("rules_count".to_string(), c_usize(ruleset.rules.len())?);
    out.insert("units_checked".to_string(), c_usize(units.len())?);
    out.insert("error_count".to_string(), c_usize(err_n)?);
    out.insert("warning_count".to_string(), c_usize(warn_n)?);
    out.insert("findings".to_string(), CValue::Arr(finding_rows));
    out.insert("rules".to_string(), CValue::Arr(rules_summary));
    out.insert("text".to_string(), c_str(text));
    out.insert("text_sha256".to_string(), c_str(digest_bytes(text.as_bytes()).to_string()));
    Ok(CValue::Obj(out))
}
