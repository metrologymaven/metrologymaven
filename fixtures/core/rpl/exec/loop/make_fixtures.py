#!/usr/bin/env python3
"""Independent stdlib-Python fixture generator for CORE.RPL.EXEC.LOOP (AC-1..AC-5).

Generates deterministic synthetic journal fixtures without running or importing Rust:
- `session_50.json`: 50 W2 entries of synthetic `demo.set@1` commands on branch `main`,
  with real schema-v1 `CORE.JRN.ENTRY` headers, salted commitments (`args`, `events`,
  `identity`), chained `prev` hashes, recorded outputs/decisions, and independently
  computed scratch state digests after steps 10, 20, and 50 (AC-1, AC-4, AC-5).
- `hidden_major.json`: 1 W2 entry for `demo.cmd@1` whose lifecycle state is `hidden`
  (replaced by `demo.cmd@2`), with `@1`-specific output and state digest (AC-2).
- `migrated.json`: 1 W2 entry for removed `demo.cmd@1` with registered migrator
  `demo.migrate_cmd_1_2@1.0.0` targeting retained `demo.cmd@2`, whose output and state
  digest match `demo.cmd@2` on the migrated arguments (AC-3).
- `LICENSE.txt`: CC-BY-4.0 notice.

Usage:
  python3 fixtures/core/rpl/exec/loop/make_fixtures.py          # write fixtures
  python3 fixtures/core/rpl/exec/loop/make_fixtures.py --check  # verify committed fixtures
"""

import hashlib
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[4]
HERE = Path(__file__).resolve().parent
SEED = "CORE.RPL.EXEC.LOOP/20261214"

GENESIS_PREV = "sha256:" + ("0" * 64)


def sha256(data: bytes) -> str:
    return "sha256:" + hashlib.sha256(data).hexdigest()


def canon(value) -> bytes:
    """RFC 8785 canonical UTF-8 bytes for fixtures using ASCII strings, ints, bools, nulls, lists, dicts."""
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode("utf-8")


def salt_for(case: str, seq: int, field: str) -> bytes:
    return hashlib.sha256(f"{SEED}:{case}:{seq}:{field}".encode("utf-8")).digest()[:16]


def commit(salt: bytes, value) -> str:
    return sha256(salt + canon(value))


def state_digest(state: dict[str, str]) -> str:
    return sha256(canon(state))


REGISTRY_MANIFEST = sha256(f"{SEED}:registry-manifest-v1".encode("utf-8"))
KERNEL_MANIFEST = sha256(f"{SEED}:kernel-manifest-v1".encode("utf-8"))


def make_command_entry(
    *,
    case: str,
    seq: int,
    prev: str,
    logical_parent: str | None,
    cmd_id: str,
    major: int,
    args: dict,
    events: list[dict],
    output_kind: str,
    output_value: float,
    output_digest: str,
    decisions: list[str],
    seed: int = 0,
) -> tuple[dict, str]:
    identity = {"user": "op-01"}
    s_id = salt_for(case, seq, "identity")
    s_args = salt_for(case, seq, "args")
    s_events = salt_for(case, seq, "events")

    header_unhashed = {
        "schema_version": 1,
        "kind": "command",
        "stream": "record",
        "seq": str(seq),
        "prev": prev,
        "branch": "main",
        "logical_parent": logical_parent,
        "time": {
            "utc": f"2026-12-14T10:{(seq // 60):02d}:{(seq % 60):02d}Z",
            "mono_ns": str(1_000_000_000 + seq),
            "sync": "synced",
        },
        "principal": {
            "kind": "human",
            "commit": commit(s_id, identity),
        },
        "ai_assistance": "none",
        "manifests": {
            "registry": REGISTRY_MANIFEST,
            "kernel": KERNEL_MANIFEST,
        },
        "command": {
            "id": cmd_id,
            "major": major,
            "class": "W2",
            "determinism": "D0",
            "seed": str(seed),
            "args_commit": commit(s_args, args),
            "events_commit": commit(s_events, events),
            "inputs": [],
            "outputs": [{"entity": output_kind, "digest": output_digest}],
            "algorithms": [],
        },
    }
    entry_hash = sha256(canon(header_unhashed))
    header = dict(header_unhashed)
    header["hash"] = entry_hash

    payload = {
        "salts": {
            "args": s_args.hex(),
            "events": s_events.hex(),
            "identity": s_id.hex(),
        },
        "args": args,
        "events": events,
        "identity": identity,
    }

    entry = {
        "header": header,
        "payload": payload,
        "recorded_outputs": [
            {
                "kind": output_kind,
                "value": output_value,
                "digest": output_digest,
            }
        ],
        "recorded_decisions": decisions,
        "recorded_limits": [],
        "observations": [],
        "inline_observations": {},
    }
    return entry, entry_hash


def emit_json(doc) -> bytes:
    return (json.dumps(doc, indent=1, sort_keys=True, ensure_ascii=True) + "\n").encode("utf-8")


def build_session_50() -> bytes:
    state: dict[str, str] = {}
    entries = []
    prev = GENESIS_PREV
    logical_parent: str | None = None
    step_digests: dict[str, str] = {}

    for seq in range(1, 51):
        key = f"feat_{seq % 17:02d}"
        val = f"val_{seq:03d}"
        quarter_units = seq  # exact binary float: seq * 0.25
        args = {
            "key": key,
            "quarter_units": str(quarter_units),
            "value": val,
        }
        events = [{"key": key, "kind": "set", "value": val}]
        output_value = quarter_units * 0.25
        output_digest = sha256(b"demo.set@1:" + canon(args))
        if seq % 7 == 0:
            decisions = ["NONCONFORMS"]
        elif seq % 11 == 0:
            decisions = ["INDETERMINATE"]
        else:
            decisions = ["CONFORMS"]

        entry, entry_hash = make_command_entry(
            case="session_50",
            seq=seq,
            prev=prev,
            logical_parent=logical_parent,
            cmd_id="demo.set",
            major=1,
            args=args,
            events=events,
            output_kind="length",
            output_value=output_value,
            output_digest=output_digest,
            decisions=decisions,
            seed=seq,
        )
        state[key] = val
        entries.append(entry)
        prev = entry_hash
        logical_parent = entry_hash

        if seq in (10, 20, 50):
            step_digests[str(seq)] = state_digest(state)

    doc = {
        "branch": "main",
        "entry_count": 50,
        "head_hash": prev,
        "kernel_manifest": KERNEL_MANIFEST,
        "registry_manifest": REGISTRY_MANIFEST,
        "decls": [
            {"command": "demo.set@1", "lifecycle": {"state": "active", "since": "2026-01-15"}},
        ],
        "migrators": [],
        "entries": entries,
        "expected_state_digest_step_10": step_digests["10"],
        "expected_state_digest_step_20": step_digests["20"],
        "expected_state_digest_step_50": step_digests["50"],
    }
    return emit_json(doc)


def build_hidden_major() -> bytes:
    state: dict[str, str] = {}
    args = {"k": "datum_a", "v": "12"}
    events = [{"key": "datum_a", "kind": "set", "value": "v1:12"}]
    output_digest = sha256(b"demo.cmd@1:" + canon(args))
    entry, entry_hash = make_command_entry(
        case="hidden_major",
        seq=1,
        prev=GENESIS_PREV,
        logical_parent=None,
        cmd_id="demo.cmd",
        major=1,
        args=args,
        events=events,
        output_kind="length",
        output_value=12.0,
        output_digest=output_digest,
        decisions=["CONFORMS"],
        seed=1,
    )
    state["datum_a"] = "v1:12"

    doc = {
        "branch": "main",
        "entry_count": 1,
        "head_hash": entry_hash,
        "kernel_manifest": KERNEL_MANIFEST,
        "registry_manifest": REGISTRY_MANIFEST,
        "decls": [
            {
                "command": "demo.cmd@1",
                "lifecycle": {
                    "state": "hidden",
                    "since": "2026-06-01",
                    "replaced_by": "demo.cmd@2",
                    "remove_after": "2027-06-01",
                },
            },
            {
                "command": "demo.cmd@2",
                "lifecycle": {"state": "active", "since": "2026-06-01"},
            },
        ],
        "migrators": [],
        "entries": [entry],
        "expected_state_digest": state_digest(state),
    }
    return emit_json(doc)


def build_migrated() -> bytes:
    state: dict[str, str] = {}
    recorded_v1_args = {"k": "part_a", "v": "12"}
    migrated_v2_args = {"key": "part_a", "schema": "v2", "value": "12"}
    events = [{"key": "part_a", "kind": "set", "value": "v2:12"}]
    output_digest = sha256(b"demo.cmd@2:" + canon(migrated_v2_args))
    entry, entry_hash = make_command_entry(
        case="migrated",
        seq=1,
        prev=GENESIS_PREV,
        logical_parent=None,
        cmd_id="demo.cmd",
        major=1,
        args=recorded_v1_args,
        events=events,
        output_kind="length",
        output_value=12.0,
        output_digest=output_digest,
        decisions=["CONFORMS"],
        seed=1,
    )
    state["part_a"] = "v2:12"

    doc = {
        "branch": "main",
        "entry_count": 1,
        "head_hash": entry_hash,
        "kernel_manifest": KERNEL_MANIFEST,
        "registry_manifest": REGISTRY_MANIFEST,
        "decls": [
            {
                "command": "demo.cmd@1",
                "lifecycle": {
                    "state": "removed",
                    "since": "2026-09-01",
                    "replaced_by": "demo.cmd@2",
                },
            },
            {
                "command": "demo.cmd@2",
                "lifecycle": {"state": "active", "since": "2026-06-01"},
            },
        ],
        "migrators": [
            {
                "id": "demo.migrate_cmd_1_2@1.0.0",
                "command": "demo.cmd",
                "from_major": 1,
                "to_major": 2,
            }
        ],
        "entries": [entry],
        "expected_dispatched_command": "demo.cmd@2",
        "expected_migrators": ["demo.migrate_cmd_1_2@1.0.0"],
        "expected_state_digest": state_digest(state),
    }
    return emit_json(doc)


def outputs() -> dict[Path, bytes]:
    return {
        HERE / "session_50.json": build_session_50(),
        HERE / "hidden_major.json": build_hidden_major(),
        HERE / "migrated.json": build_migrated(),
        HERE / "LICENSE.txt": (
            "Synthetic, project-authored test fixtures for spec node CORE.RPL.EXEC.LOOP.\n"
            "Licensed under CC-BY-4.0.\n"
        ).encode("utf-8"),
    }


def main() -> int:
    files = outputs()
    if "--check" in sys.argv[1:]:
        stale = []
        for path, want in sorted(files.items()):
            if not path.is_file() or path.read_bytes() != want:
                stale.append(str(path.relative_to(ROOT)))
        if stale:
            print(f"FAIL: stale CORE.RPL.EXEC.LOOP fixtures: {', '.join(stale)}")
            return 1
        print(f"fixtures/core/rpl/exec/loop: ok ({len(files)} files)")
        return 0
    for path, want in sorted(files.items()):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(want)
    print(f"wrote {len(files)} fixture files under {HERE}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
