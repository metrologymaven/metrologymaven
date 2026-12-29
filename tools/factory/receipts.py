"""Machine-executed anti-hallucination Proof Receipt generator (`factory.py verify-card`).

Executes each argv command declared in an `audit/l2/<subsystem>.toml` Reality Card
with `shell=False`, captures exit codes and stdout/stderr digests, hashes every declared
`evidence_paths` file, binds everything to the live `source_tree_sha`, and writes a
tamper-evident receipt to `audit/receipts/<subsystem>.json`.
"""

from __future__ import annotations

import hashlib
import subprocess
import time
from pathlib import Path
from typing import Any

from .ledger import (
    RealityCard,
    SubsystemTree,
    canonical_json_bytes,
    compute_receipt_digest,
    receipt_filename,
    sha256_file,
)

DEFAULT_CMD_TIMEOUT_S = 180


def verify_and_write_receipt(
    root: Path,
    card: RealityCard,
    tree: SubsystemTree,
    timeout_s: int = DEFAULT_CMD_TIMEOUT_S,
) -> tuple[Path, dict[str, Any]]:
    """Run `card.verify_commands` and write `audit/receipts/<subsystem>.json`."""
    if not card.verify_commands:
        raise ValueError(f"card '{card.subsystem_id}' has no verify_commands to execute")

    cmd_records: list[dict[str, Any]] = []
    all_passed = True

    for argv in card.verify_commands:
        t0 = time.monotonic()
        try:
            proc = subprocess.run(
                list(argv),
                cwd=root,
                capture_output=True,
                text=True,
                timeout=timeout_s,
                shell=False,
            )
            exit_code = proc.returncode
            stdout_sha = f"sha256:{hashlib.sha256(proc.stdout.encode('utf-8')).hexdigest()}"
            stderr_sha = f"sha256:{hashlib.sha256(proc.stderr.encode('utf-8')).hexdigest()}"
            timed_out = False
        except subprocess.TimeoutExpired:
            exit_code = -1
            stdout_sha = "sha256:timeout"
            stderr_sha = "sha256:timeout"
            timed_out = True
        except OSError as exc:
            exit_code = -2
            stdout_sha = "sha256:oserror"
            stderr_sha = f"sha256:{hashlib.sha256(str(exc).encode('utf-8')).hexdigest()}"
            timed_out = False

        elapsed_ms = int((time.monotonic() - t0) * 1000)
        if exit_code != 0:
            all_passed = False
        cmd_records.append(
            {
                "argv": list(argv),
                "exit_code": exit_code,
                "timed_out": timed_out,
                "elapsed_ms": elapsed_ms,
                "stdout_sha256": stdout_sha,
                "stderr_sha256": stderr_sha,
            }
        )

    evidence_digests: dict[str, str] = {}
    for rel in sorted(card.evidence_paths):
        target = root / rel
        if target.is_file():
            evidence_digests[rel] = sha256_file(target)
        else:
            evidence_digests[rel] = "MISSING"
            all_passed = False

    payload: dict[str, Any] = {
        "schema_version": 1,
        "subsystem": card.subsystem_id,
        "source_tree_sha": tree.source_tree_sha,
        "all_passed": all_passed,
        "commands": cmd_records,
        "evidence_digests": evidence_digests,
    }
    payload["receipt_digest"] = compute_receipt_digest(payload)

    rdir = root / "audit" / "receipts"
    rdir.mkdir(parents=True, exist_ok=True)
    out_path = rdir / receipt_filename(card.subsystem_id)
    out_path.write_bytes(canonical_json_bytes(payload))
    return out_path, payload
