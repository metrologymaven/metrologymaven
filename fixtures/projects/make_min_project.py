#!/usr/bin/env python3
"""Deterministic CC-BY-4.0 generator and checker for `fixtures/projects/min.fid/`
(shared minimal project fixture referenced by VIZ.SHELL.DOCK.HOST AC-1 and downstream
VIZ.SHELL / AUTO.MCP leaves).

Builds an authentic CORE.STO.LAYOUT v1 + CORE.STO.SQL v2 + CORE.JRN.CHAIN +
CORE.PRJ.CONT.LIFE genesis project directory using Python's stdlib `sqlite3` and
`hashlib` only (zero third-party dependencies):
  - `format`: `fid-project-layout@1` + deterministic UUIDv7
  - `project.db`: WAL-mode SQLite database with `v1.sql` + `v2.sql` applied,
    `schema_meta` rows (1, 2), verified `record` chain (`seq=1` `session_header`,
    `seq=2` `project.create_project@1` with `ProjectIdentified` + `IdentityRecord`),
    `heads("main", seq2_hash)`, fully checkpointed via `PRAGMA wal_checkpoint(TRUNCATE)`
    with zero `-wal`/`-shm`/`-journal` companion files
  - `blobs/sha256/<h0h1>/<h2h3>/<hex>`: exact CAS blobs for `IdentityRecord` and
    both entry payloads
  - `kernels/<64-hex>`: minimal canonical kernel manifest stub under a valid HexName
    (never `.gitkeep`, which would fail `Store::copy_to` `HexName` validation)
  - `tmp/00`: 0-byte sentinel preserving `tmp/` in git under a valid store name
  - NO `lock` file (unowned project folder, ready for read-only or copied RW open)

Usage:
  python fixtures/projects/make_min_project.py          # write fixtures/projects/min.fid/
  python fixtures/projects/make_min_project.py --check  # verify logical DB + exact file bytes
"""

from __future__ import annotations

import hashlib
import json
import sqlite3
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
V1_DDL = ROOT / "crates" / "fid-store" / "src" / "schema" / "v1.sql"
V2_DDL = ROOT / "crates" / "fid-store" / "src" / "schema" / "v2.sql"
OUT_DIR = HERE / "min.fid"

LAYOUT_UUID = "01936f00-0000-7000-8000-000000000001"
PROJECT_UUID = "01936f00-0000-7000-8000-000000000001"
NAMESPACE_UUID = "01936f00-0000-4000-8000-000000000002"
SESSION_UUID = "01936f00-0000-7000-8000-000000000003"
GENESIS_PREV = "sha256:" + ("0" * 64)

# Fixed 128-bit salts for deterministic D0 fixture commitments.
SALT_IDENTITY = bytes([0x11] * 16)
SALT_ARGS = bytes([0x22] * 16)
SALT_EVENTS = bytes([0x33] * 16)


def canonical_bytes(obj: object) -> bytes:
    """RFC 8785 canonical JSON bytes for ASCII objects/arrays/strings/ints/bools/null."""
    return json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode("utf-8")


def sha256_digest(data: bytes) -> str:
    return "sha256:" + hashlib.sha256(data).hexdigest()


def commit_value(salt: bytes, value: object) -> str:
    return sha256_digest(salt + canonical_bytes(value))


def split_statements(sql: str) -> list[str]:
    out: list[str] = []
    buf = ""
    for line in sql.splitlines(keepends=True):
        if not buf and (line.strip() == "" or line.lstrip().startswith("--")):
            continue
        buf += line
        if sqlite3.complete_statement(buf):
            out.append(buf.strip())
            buf = ""
    if buf.strip():
        raise AssertionError("trailing incomplete SQL statement")
    return out


def build_artifacts() -> tuple[dict[str, bytes], list[tuple[int, str, str, str, str, str, bytes]], list[tuple[str, str, str]], tuple[str, str]]:
    """Constructs exact non-DB files and SQLite row tuples deterministically."""
    kernel_stub = canonical_bytes({"format": "fid-kernel-stub@1", "id": "min"})
    kernel_hex = hashlib.sha256(kernel_stub).hexdigest()
    kernel_digest = "sha256:" + kernel_hex
    registry_digest = sha256_digest(canonical_bytes({"format": "fid-registry-stub@1", "id": "min"}))

    identity_record = {
        "format": "fid-project-identity/1",
        "namespace": NAMESPACE_UUID,
        "project": PROJECT_UUID,
    }
    record_bytes = canonical_bytes(identity_record)
    record_digest = sha256_digest(record_bytes)

    principal_id = "user:fixture"
    principal_commit = commit_value(SALT_IDENTITY, principal_id)

    # Entry 1: session_header on stream "record", branch "main".
    s_unhashed = {
        "ai_assistance": "none",
        "branch": "main",
        "kind": "session_header",
        "logical_parent": None,
        "manifests": {"kernel": kernel_digest, "registry": registry_digest},
        "prev": GENESIS_PREV,
        "principal": {"commit": principal_commit, "kind": "human"},
        "schema_version": 1,
        "seq": "1",
        "session": {"app_version": "0.1.0", "session_id": SESSION_UUID},
        "stream": "record",
        "time": {"mono_ns": "1000000", "sync": "synced", "utc": "2026-12-07T00:00:00Z"},
    }
    s_hash = sha256_digest(canonical_bytes(s_unhashed))
    s_header_bytes = canonical_bytes({**s_unhashed, "hash": s_hash})
    s_payload_bytes = canonical_bytes(
        {
            "identity": principal_id,
            "salts": {"identity": SALT_IDENTITY.hex()},
        }
    )
    s_payload_digest = sha256_digest(s_payload_bytes)

    # Entry 2: project.create_project@1 genesis command on stream "record", branch "main".
    g_args = {"label": "Minimal Shell Project", "target": "min.fid"}
    g_events = [{"body": identity_record, "type": "ProjectIdentified"}]
    g_args_commit = commit_value(SALT_ARGS, g_args)
    g_events_commit = commit_value(SALT_EVENTS, g_events)
    g_unhashed = {
        "ai_assistance": "none",
        "branch": "main",
        "command": {
            "algorithms": [],
            "args_commit": g_args_commit,
            "class": "W2",
            "determinism": "D0",
            "events_commit": g_events_commit,
            "id": "project.create_project",
            "inputs": [],
            "major": 1,
            "outputs": [{"digest": record_digest, "entity": PROJECT_UUID}],
            "seed": "0",
        },
        "kind": "command",
        "logical_parent": None,
        "manifests": {"kernel": kernel_digest, "registry": registry_digest},
        "prev": s_hash,
        "principal": {"commit": principal_commit, "kind": "human"},
        "schema_version": 1,
        "seq": "2",
        "stream": "record",
        "time": {"mono_ns": "1000001", "sync": "synced", "utc": "2026-12-07T00:00:00Z"},
    }
    g_hash = sha256_digest(canonical_bytes(g_unhashed))
    g_header_bytes = canonical_bytes({**g_unhashed, "hash": g_hash})
    g_payload_bytes = canonical_bytes(
        {
            "args": g_args,
            "events": g_events,
            "identity": principal_id,
            "salts": {
                "args": SALT_ARGS.hex(),
                "events": SALT_EVENTS.hex(),
                "identity": SALT_IDENTITY.hex(),
            },
        }
    )
    g_payload_digest = sha256_digest(g_payload_bytes)

    files: dict[str, bytes] = {
        "format": f"fid-project-layout@1\nuuid={LAYOUT_UUID}\n".encode("ascii"),
        f"kernels/{kernel_hex}": kernel_stub,
        "tmp/00": b"",
    }
    for dig, blob in (
        (record_digest, record_bytes),
        (s_payload_digest, s_payload_bytes),
        (g_payload_digest, g_payload_bytes),
    ):
        hex_part = dig.removeprefix("sha256:")
        files[f"blobs/sha256/{hex_part[0:2]}/{hex_part[2:4]}/{hex_part}"] = blob

    entries_rows = [
        (1, s_hash, "record", "main", "session_header", GENESIS_PREV, s_header_bytes),
        (2, g_hash, "record", "main", "command", s_hash, g_header_bytes),
    ]
    entry_blobs_rows = [
        (s_hash, "payload", s_payload_digest),
        (g_hash, "payload", g_payload_digest),
        (g_hash, "ref", record_digest),
    ]
    head_row = ("main", g_hash)
    return files, entries_rows, entry_blobs_rows, head_row


def build_db(
    db_path: Path,
    entries_rows: list[tuple[int, str, str, str, str, str, bytes]],
    entry_blobs_rows: list[tuple[str, str, str]],
    head_row: tuple[str, str],
) -> None:
    con = sqlite3.connect(str(db_path), isolation_level=None)
    try:
        con.execute("PRAGMA foreign_keys=ON")
        mode = con.execute("PRAGMA journal_mode=WAL").fetchone()[0]
        if mode != "wal":
            raise AssertionError(f"expected WAL mode, got {mode!r}")
        con.execute("BEGIN IMMEDIATE")
        for stmt in split_statements(V1_DDL.read_text(encoding="utf-8")):
            con.execute(stmt)
        con.execute("INSERT INTO schema_meta (version) VALUES (1)")
        for stmt in split_statements(V2_DDL.read_text(encoding="utf-8")):
            con.execute(stmt)
        con.execute("INSERT INTO schema_meta (version) VALUES (2)")
        for row in entries_rows:
            con.execute(
                "INSERT INTO entries (seq, hash, stream, branch, kind, prev_hash, header) VALUES (?,?,?,?,?,?,?)",
                row,
            )
        for row in entry_blobs_rows:
            con.execute("INSERT INTO entry_blobs (entry_hash, role, digest) VALUES (?,?,?)", row)
        con.execute("INSERT INTO heads (branch, entry_hash) VALUES (?,?)", head_row)
        fk = con.execute("PRAGMA foreign_key_check").fetchall()
        if fk:
            raise AssertionError(f"foreign_key_check failed: {fk!r}")
        con.execute("COMMIT")
        con.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    finally:
        con.close()


def dump_db(path: Path) -> list[str]:
    con = sqlite3.connect(f"file:{path.as_posix()}?mode=ro&immutable=1", uri=True)
    try:
        return list(con.iterdump())
    finally:
        con.close()


def list_tree(root: Path) -> dict[str, bytes]:
    out: dict[str, bytes] = {}
    if not root.is_dir():
        return out
    for p in sorted(root.rglob("*")):
        if p.is_file():
            rel = p.relative_to(root).as_posix()
            out[rel] = p.read_bytes()
    return out


def main() -> int:
    check = sys.argv[1:] == ["--check"]
    if sys.argv[1:] and not check:
        sys.stderr.write("usage: make_min_project.py [--check]\n")
        return 2

    files, entries_rows, entry_blobs_rows, head_row = build_artifacts()
    with tempfile.TemporaryDirectory() as tmp:
        fresh_db = Path(tmp) / "project.db"
        build_db(fresh_db, entries_rows, entry_blobs_rows, head_row)

        if check:
            expected_keys = sorted(list(files.keys()) + ["project.db"])
            actual = list_tree(OUT_DIR)
            if sorted(actual.keys()) != expected_keys:
                sys.stderr.write(
                    f"min.fid file set mismatch:\n  expected={expected_keys}\n  actual={sorted(actual.keys())}\n"
                )
                return 1
            for rel, want_bytes in files.items():
                if actual[rel] != want_bytes:
                    sys.stderr.write(f"min.fid byte mismatch at {rel}\n")
                    return 1
            if dump_db(fresh_db) != dump_db(OUT_DIR / "project.db"):
                sys.stderr.write("min.fid/project.db logical dump mismatch\n")
                return 1
            print("fixtures/projects/min.fid is up to date")
            return 0

        if OUT_DIR.exists():
            for p in sorted(OUT_DIR.rglob("*"), reverse=True):
                if p.is_file() or p.is_symlink():
                    p.unlink()
                elif p.is_dir():
                    p.rmdir()
        OUT_DIR.mkdir(parents=True, exist_ok=True)
        for rel, data in sorted(files.items()):
            dest = OUT_DIR / rel
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_bytes(data)
        (OUT_DIR / "project.db").write_bytes(fresh_db.read_bytes())
        print(f"wrote {OUT_DIR}")
        return 0


if __name__ == "__main__":
    raise SystemExit(main())
