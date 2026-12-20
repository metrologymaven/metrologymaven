#!/usr/bin/env python3
"""Generate fixtures/core/jrn/stream/ledger/vectors.json (CORE.JRN.STREAM.LEDGER AC-1).

Independent reference implementation written strictly from spec/core/jrn/stream/ledger/NODE.md
using Python's standard library only (argparse, hashlib, hmac, json, pathlib, sys), so the
Rust crate `fid-journal` is verified against an independent oracle, never itself.

Rules implemented here:
- RFC 8785 (JCS) canonical JSON encoding (UTF-16 code unit key order, minimal string escapes,
  no whitespace);
- Per-tenant pseudonym (REQ-002):
    "hmac-sha256:" + HMAC-SHA-256(tenant_key, JCS(identity)).hexdigest()
  with test-only keys of 32, 48, 64 and 65 bytes (>= 256 bits; 65 bytes exercises the
  RFC 2104 key-hashing path beyond the 64-byte SHA-256 block size);
- Salted commitment:
    "sha256:" + SHA-256(16-byte salt || JCS(value)).hexdigest()
  where `identity` and optional `on_behalf_of` commit the pseudonym string only, never any
  raw external identity;
- Access Ledger entry hash (REQ-001):
    "sha256:" + SHA-256(JCS(entry_without_hash)).hexdigest()
  extending the entry header with schema_version=1, kind="access_ledger",
  stream="access_ledger", principal_pseudonym, client, tool, inner_command, args_commit,
  result_commit, decision, optional consent_ref/approval_ref/egress/linked_entry, trace_id.

All tenant keys and salts in this file are deterministic test-only values.
CC-BY-4.0 project data.
Run:    python3 fixtures/core/jrn/stream/ledger/make_fixtures.py
Check:  python3 fixtures/core/jrn/stream/ledger/make_fixtures.py --check
"""

import argparse
import hashlib
import hmac
import json
import math
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
OUT_PATH = HERE / "vectors.json"
GENESIS_PREV = "sha256:" + "0" * 64
NO_KERNEL_MANIFEST = "sha256:" + hashlib.sha256(b"").hexdigest()


def jcs_escape_string(s: str) -> str:
    """RFC 8785 §3.2.2.2 minimal JSON string serialisation."""
    out = ['"']
    for ch in s:
        code = ord(ch)
        if ch == '"':
            out.append('\\"')
        elif ch == "\\":
            out.append("\\\\")
        elif code == 0x08:
            out.append("\\b")
        elif code == 0x0C:
            out.append("\\f")
        elif code == 0x0A:
            out.append("\\n")
        elif code == 0x0D:
            out.append("\\r")
        elif code == 0x09:
            out.append("\\t")
        elif code < 0x20:
            out.append(f"\\u{code:04x}")
        else:
            out.append(ch)
    out.append('"')
    return "".join(out)


def jcs_encode(value) -> str:
    """Independent RFC 8785 (JCS) canonical JSON encoder (UTF-16 key order)."""
    if value is None:
        return "null"
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, int):
        return str(value)
    if isinstance(value, float):
        if not math.isfinite(value):
            raise ValueError("non-finite float in JCS input")
        if value == 0.0:
            return "0"
        if value.is_integer():
            return str(int(value))
        return repr(value)
    if isinstance(value, str):
        return jcs_escape_string(value)
    if isinstance(value, list):
        return "[" + ",".join(jcs_encode(item) for item in value) + "]"
    if isinstance(value, dict):
        items = sorted(value.items(), key=lambda kv: kv[0].encode("utf-16-be"))
        return "{" + ",".join(f"{jcs_escape_string(k)}:{jcs_encode(v)}" for k, v in items) + "}"
    raise TypeError(f"unsupported JCS type: {type(value)!r}")


def jcs_bytes(value) -> bytes:
    return jcs_encode(value).encode("utf-8")


def sha256_digest(data: bytes) -> str:
    return "sha256:" + hashlib.sha256(data).hexdigest()


def pseudonymise(key_bytes: bytes, identity) -> str:
    if len(key_bytes) < 32:
        raise ValueError("tenant key must be >= 32 bytes")
    tag = hmac.new(key_bytes, jcs_bytes(identity), hashlib.sha256).hexdigest()
    return f"hmac-sha256:{tag}"


def test_key(label: str, length: int) -> bytes:
    """Deterministic test-only key material of `length` bytes (never used in production)."""
    buf = bytearray()
    counter = 0
    while len(buf) < length:
        buf.extend(hashlib.sha256(f"test-only-tenant-key/{label}/{counter}".encode("utf-8")).digest())
        counter += 1
    return bytes(buf[:length])


def salt_hex(case_name: str, field: str) -> str:
    return hashlib.sha256(f"test-only-ledger-salt/{case_name}/{field}".encode("utf-8")).hexdigest()[:32]


def salted_commit(salt: str, value) -> str:
    return sha256_digest(bytes.fromhex(salt) + jcs_bytes(value))


def build_entry_vector(name: str, draft: dict, seq: int, prev: str) -> dict:
    salts = {}
    payload = {}

    def commit(field: str, value) -> str:
        s = salt_hex(name, field)
        salts[field] = s
        payload[field] = value
        return salted_commit(s, value)

    principal = {
        "kind": draft["principal_kind"],
        "commit": commit("identity", draft["principal_pseudonym"]),
    }
    if "on_behalf_of_pseudonym" in draft:
        principal["on_behalf_of_commit"] = commit("on_behalf_of", draft["on_behalf_of_pseudonym"])

    entry = {
        "schema_version": 1,
        "kind": "access_ledger",
        "stream": "access_ledger",
        "seq": str(seq),
        "prev": prev,
        "branch": draft["branch"],
        "logical_parent": draft["logical_parent"],
        "time": dict(draft["time"]),
        "principal": principal,
        "ai_assistance": draft["ai_assistance"],
        "manifests": dict(draft["manifests"]),
        "principal_pseudonym": draft["principal_pseudonym"],
        "client": dict(draft["client"]),
        "tool": draft["tool"],
        "inner_command": draft["inner_command"],
        "args_commit": commit("args", draft["args"]),
        "result_commit": commit("result", draft["result"]),
        "decision": draft["decision"],
        "trace_id": draft["trace_id"],
    }
    if "reason" in draft:
        entry["reason_commit"] = commit("reason", draft["reason"])
    if "human_assertion" in draft:
        entry["human_assertion"] = draft["human_assertion"]
    if "consent_ref" in draft:
        entry["consent_ref"] = draft["consent_ref"]
    if "approval_ref" in draft:
        entry["approval_ref"] = draft["approval_ref"]
    if "egress" in draft:
        entry["egress"] = dict(draft["egress"])
    if "linked_entry" in draft:
        entry["linked_entry"] = draft["linked_entry"]

    entry_hash = sha256_digest(jcs_bytes(entry))
    entry["hash"] = entry_hash
    payload["salts"] = salts

    return {
        "name": name,
        "seq": str(seq),
        "prev": prev,
        "salts": salts,
        "draft": draft,
        "expected_entry": entry,
        "expected_canonical_entry": jcs_encode(entry),
        "expected_hash": entry_hash,
        "expected_payload": payload,
    }


def generate_document() -> dict:
    keys = {
        "tenant_32b": test_key("alpha-32b", 32),
        "tenant_alt_32b": test_key("beta-32b", 32),
        "tenant_48b": test_key("gamma-48b", 48),
        "tenant_64b": test_key("delta-64b", 64),
        "tenant_65b": test_key("epsilon-65b", 65),
    }

    raw_cases = [
        ("ascii_email_32b", "tenant_32b", "alice@example.com"),
        ("ascii_email_alt_tenant_32b", "tenant_alt_32b", "alice@example.com"),
        ("ascii_email_48b", "tenant_48b", "alice@example.com"),
        ("ascii_email_64b_block_edge", "tenant_64b", "alice@example.com"),
        ("ascii_email_65b_over_block", "tenant_65b", "alice@example.com"),
        ("unicode_latin_email_32b", "tenant_32b", "élise@métrologie.example"),
        ("unicode_cjk_email_48b", "tenant_48b", "用户@例え.jp"),
        ("escaped_string_64b", "tenant_64b", 'user "quoted" \\ slash\ttab'),
        ("empty_string_32b", "tenant_32b", ""),
        (
            "structured_oidc_unsorted_32b",
            "tenant_32b",
            {"sub": "usr-001", "iss": "https://idp.example.com", "aud": "metrology"},
        ),
        (
            "structured_nested_unicode_65b",
            "tenant_65b",
            {"ζ": [1, True, None], "a": "ok", "b": {"z": 2, "a": 1}},
        ),
        ("integer_identity_32b", "tenant_32b", 42),
        ("boolean_identity_alt_32b", "tenant_alt_32b", True),
    ]

    pseudonym_vectors = []
    for name, tenant, identity in raw_cases:
        key = keys[tenant]
        canon = jcs_encode(identity)
        pseudonym_vectors.append(
            {
                "name": name,
                "tenant": tenant,
                "key_bytes": len(key),
                "key_hex": key.hex(),
                "identity": identity,
                "canonical_identity": canon,
                "expected_pseudonym": pseudonymise(key, identity),
            }
        )

    alice_p = pseudonymise(keys["tenant_32b"], "alice@example.com")
    bob_p = pseudonymise(keys["tenant_32b"], "bob@example.com")
    svc_p = pseudonymise(keys["tenant_32b"], {"iss": "https://idp.example.com", "sub": "svc-export-01"})

    registry_digest = sha256_digest(b"test-registry-manifest-v1")
    linked_record_hash = sha256_digest(b"test-linked-record-entry-1")
    artifact_digest = sha256_digest(b"test-staged-egress-artifact-1")

    draft_1 = {
        "stream": "access_ledger",
        "branch": "main",
        "logical_parent": None,
        "time": {"utc": "2026-12-14T12:00:00Z", "mono_ns": "1000000", "sync": "ntp"},
        "principal_kind": "script",
        "principal_pseudonym": alice_p,
        "on_behalf_of_pseudonym": bob_p,
        "ai_assistance": "none",
        "manifests": {"registry": registry_digest, "kernel": NO_KERNEL_MANIFEST},
        "reason": "quarterly audit read",
        "client": {
            "client_name": "Metrology CLI",
            "client_version": "0.9.1",
            "model_name": "none",
        },
        "tool": "journal_list_entries",
        "inner_command": "journal.list_entries@1",
        "args": {"branch": "main", "from_seq": "1"},
        "result": {"count": 12},
        "decision": "allowed",
        "consent_ref": "consent-2026-q4-001",
        "trace_id": "trace:01945a2c-0001",
        "linked_entry": linked_record_hash,
    }
    ev_1 = build_entry_vector("allowed_full", draft_1, 1, GENESIS_PREV)

    draft_2 = {
        "stream": "access_ledger",
        "branch": "main",
        "logical_parent": None,
        "time": {"utc": "2026-12-14T12:00:05Z", "mono_ns": "6000000", "sync": "ntp"},
        "principal_kind": "agent",
        "principal_pseudonym": bob_p,
        "ai_assistance": "executed",
        "manifests": {"registry": registry_digest, "kernel": NO_KERNEL_MANIFEST},
        "client": {},
        "tool": "report_read_summary",
        "inner_command": "report.read_summary@1",
        "args": {"id": "rpt-42"},
        "result": {"denied": "no_consent"},
        "decision": "denied",
        "trace_id": "trace:01945a2c-0002",
    }
    ev_2 = build_entry_vector("denied_minimal", draft_2, 2, ev_1["expected_hash"])

    draft_3 = {
        "stream": "access_ledger",
        "branch": "main",
        "logical_parent": ev_2["expected_hash"],
        "time": {"utc": "2026-12-14T12:00:10Z", "mono_ns": "11000000", "sync": "ntp"},
        "principal_kind": "service",
        "principal_pseudonym": svc_p,
        "ai_assistance": "suggested",
        "manifests": {"registry": registry_digest, "kernel": NO_KERNEL_MANIFEST},
        "client": {
            "client_name": "Server Gateway",
            "model_name": "assistant-v2",
        },
        "tool": "egress_send",
        "inner_command": "egress.send@1",
        "args": {"destination": "https://records.example.com/v1/upload"},
        "result": {"request_id": "req-0007"},
        "decision": "request_filed",
        "approval_ref": "approval-req-0007",
        "egress": {
            "artifact": artifact_digest,
            "destination": "https://records.example.com/v1/upload",
        },
        "trace_id": "trace:01945a2c-0003",
    }
    ev_3 = build_entry_vector("request_filed_egress", draft_3, 3, ev_2["expected_hash"])

    return {
        "description": (
            "Independent HMAC-SHA-256 pseudonym and Access Ledger entry test vectors for "
            "CORE.JRN.STREAM.LEDGER (AC-1). Test-only keys only. CC-BY-4.0."
        ),
        "schema_version": 1,
        "pseudonym_vectors": pseudonym_vectors,
        "entry_vectors": [ev_1, ev_2, ev_3],
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="Generate or check CORE.JRN.STREAM.LEDGER fixture vectors.")
    parser.add_argument("--check", action="store_true", help="Verify vectors.json matches generated output.")
    args = parser.parse_args()

    doc = generate_document()
    rendered = json.dumps(doc, indent=2, ensure_ascii=False) + "\n"

    if args.check:
        if not OUT_PATH.exists():
            print(f"{OUT_PATH}: missing; run make_fixtures.py", file=sys.stderr)
            return 1
        have = OUT_PATH.read_bytes().decode("utf-8")
        if have != rendered:
            print(f"{OUT_PATH}: out of date; run make_fixtures.py", file=sys.stderr)
            return 1
        print(
            f"ok: {OUT_PATH.name} ({len(doc['pseudonym_vectors'])} pseudonym vectors, "
            f"{len(doc['entry_vectors'])} entry vectors)"
        )
        return 0

    OUT_PATH.write_bytes(rendered.encode("utf-8"))
    print(
        f"wrote {OUT_PATH} ({len(doc['pseudonym_vectors'])} pseudonym vectors, "
        f"{len(doc['entry_vectors'])} entry vectors)"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
