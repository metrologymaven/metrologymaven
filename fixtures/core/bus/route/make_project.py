#!/usr/bin/env python3
"""Deterministic CC-BY-4.0 generator for `fixtures/core/bus/route/project`
(spec node `CORE.BUS.ROUTE` AC-1).

Builds a genuine, hash-chain-verifiable Metrology Maven project folder with:
- layout v1 (`format`, `blobs/sha256/...`, `kernels/`, `tmp/`, `project.db`);
- `project.db` at schema v2 (applying compiled `v1.sql` and `v2.sql`, WAL mode,
  fully checkpointed so no `-wal`/`-shm` companion files are committed);
- 3 committed W2 `test.write@1` entries on working branch `main` (stream `record`,
  human principal `alice`, timestamps in 2025-01-01 UTC so every host clock is ahead),
  plus their content-addressed payload blobs and `heads` row.

Written with Python's standard library only (hashlib, json, sqlite3), never by running
the Rust code under test.

Usage:
  PYTHONDONTWRITEBYTECODE=1 python3 fixtures/core/bus/route/make_project.py
  PYTHONDONTWRITEBYTECODE=1 python3 fixtures/core/bus/route/make_project.py --check
"""

from __future__ import annotations

import hashlib
import json
import shutil
import sqlite3
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[3]
V1_DDL = ROOT / "crates" / "fid-store" / "src" / "schema" / "v1.sql"
V2_DDL = ROOT / "crates" / "fid-store" / "src" / "schema" / "v2.sql"
OUT_PROJECT = HERE / "project"
OUT_MANIFEST = HERE / "manifest.json"

ZERO = "sha256:" + "0" * 64
STREAM = "record"
BRANCH = "main"
PROJECT_UUID = "01900000-0000-7000-8000-000000000001"
REGISTRY_MANIFEST = "sha256:" + "07" * 32
KERNEL_MANIFEST = "sha256:" + "02" * 32


def canon(v: object) -> bytes:
    """RFC 8785 canonical JSON for values with integer numbers and BMP keys."""
    return json.dumps(v, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode("utf-8")


def sha(data: bytes) -> str:
    return "sha256:" + hashlib.sha256(data).hexdigest()


def salt_for(seq: int, field: str) -> str:
    return hashlib.sha256(f"core-bus-route-fixture/{seq}/{field}".encode("ascii")).hexdigest()[:32]


def commit(salt_hex: str, value: object) -> str:
    return sha(bytes.fromhex(salt_hex) + canon(value))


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
    assert buf.strip() == "", "trailing incomplete SQL statement"
    return out


def build_entry(seq: int, prev: str, logical_parent: str | None) -> tuple[dict, bytes, str, bytes]:
    salts: dict[str, str] = {}
    payload: dict[str, object] = {}

    def c(field: str, value: object) -> str:
        s = salt_for(seq, field)
        salts[field] = s
        payload[field] = value
        return commit(s, value)

    args = {"count": seq, "target": f"seed-{seq}"}
    events = [{"body": {"count": seq, "target": f"seed-{seq}"}, "type": "TestWritten"}]

    header: dict[str, object] = {
        "schema_version": 1,
        "kind": "command",
        "stream": STREAM,
        "seq": str(seq),
        "prev": prev,
        "branch": BRANCH,
        "logical_parent": logical_parent,
        "time": {
            "utc": f"2025-01-01T10:00:0{seq - 1}Z",
            "mono_ns": str(seq * 1000),
            "sync": "ntp",
        },
        "principal": {
            "kind": "human",
            "commit": c("identity", "alice"),
        },
        "ai_assistance": "none",
        "manifests": {
            "registry": REGISTRY_MANIFEST,
            "kernel": KERNEL_MANIFEST,
        },
        "command": {
            "id": "test.write",
            "major": 1,
            "class": "W2",
            "determinism": "D0",
            "seed": str(seq),
            "args_commit": c("args", args),
            "events_commit": c("events", events),
            "inputs": [],
            "outputs": [],
            "algorithms": [],
        },
    }
    entry_hash = sha(canon(header))
    header["hash"] = entry_hash
    header_bytes = canon(header)
    payload["salts"] = salts
    payload_bytes = canon(payload)
    payload_digest = sha(payload_bytes)
    return header, header_bytes, payload_digest, payload_bytes


def build_project(dest: Path) -> dict:
    dest.mkdir(parents=True, exist_ok=True)
    (dest / "blobs" / "sha256").mkdir(parents=True, exist_ok=True)
    (dest / "kernels").mkdir(parents=True, exist_ok=True)
    (dest / "tmp").mkdir(parents=True, exist_ok=True)
    (dest / "kernels" / ".gitkeep").write_bytes(b"")
    (dest / "tmp" / ".gitkeep").write_bytes(b"")
    (dest / "format").write_text(f"fid-project-layout@1\nuuid={PROJECT_UUID}\n", encoding="utf-8", newline="\n")

    db_path = dest / "project.db"
    con = sqlite3.connect(str(db_path), isolation_level=None)
    con.execute("PRAGMA foreign_keys=ON")
    mode = con.execute("PRAGMA journal_mode=WAL").fetchone()[0]
    assert mode == "wal", mode
    con.execute("BEGIN IMMEDIATE")
    for stmt in split_statements(V1_DDL.read_text(encoding="utf-8")):
        con.execute(stmt)
    con.execute("INSERT INTO schema_meta (version) VALUES (1)")
    for stmt in split_statements(V2_DDL.read_text(encoding="utf-8")):
        con.execute(stmt)
    con.execute("INSERT INTO schema_meta (version) VALUES (2)")

    prev = ZERO
    logical_parent: str | None = None
    records: list[dict[str, object]] = []
    for seq in range(1, 4):
        header, header_bytes, payload_digest, payload_bytes = build_entry(seq, prev, logical_parent)
        entry_hash = str(header["hash"])
        hex_digest = payload_digest.removeprefix("sha256:")
        blob_path = dest / "blobs" / "sha256" / hex_digest[0:2] / hex_digest[2:4] / hex_digest
        blob_path.parent.mkdir(parents=True, exist_ok=True)
        blob_path.write_bytes(payload_bytes)

        con.execute(
            "INSERT INTO entries (seq, hash, stream, branch, kind, prev_hash, header) VALUES (?,?,?,?,?,?,?)",
            (seq, entry_hash, STREAM, BRANCH, "command", prev, header_bytes),
        )
        con.execute(
            "INSERT INTO entry_blobs (entry_hash, role, digest) VALUES (?,?,?)",
            (entry_hash, "payload", payload_digest),
        )
        records.append(
            {
                "seq": seq,
                "hash": entry_hash,
                "prev": prev,
                "logical_parent": logical_parent,
                "payload_digest": payload_digest,
            }
        )
        prev = entry_hash
        logical_parent = entry_hash

    con.execute("INSERT INTO heads (branch, entry_hash) VALUES (?,?)", (BRANCH, prev))
    assert con.execute("PRAGMA foreign_key_check").fetchall() == []
    con.execute("COMMIT")
    con.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    con.close()

    for suffix in ("-wal", "-shm", "-journal"):
        comp = dest / f"project.db{suffix}"
        if comp.exists():
            comp.unlink()

    return {
        "branch": BRANCH,
        "entries": records,
        "entry_count": len(records),
        "head": prev,
        "licence": "CC-BY-4.0",
        "project_uuid": PROJECT_UUID,
        "schema_version": 2,
        "stream": STREAM,
    }


def dump_db(path: Path) -> list[str]:
    con = sqlite3.connect(f"file:{path.as_posix()}?mode=ro&immutable=1", uri=True)
    try:
        return list(con.iterdump())
    finally:
        con.close()


def collect_non_db_files(root: Path) -> dict[str, bytes]:
    out: dict[str, bytes] = {}
    for p in sorted(root.rglob("*")):
        if p.is_file():
            rel = p.relative_to(root).as_posix()
            if rel == "project.db":
                continue
            out[rel] = p.read_bytes()
    return out


def manifest_text(manifest: dict) -> str:
    return json.dumps(manifest, indent=2, sort_keys=True) + "\n"


def main() -> int:
    check = sys.argv[1:] == ["--check"]
    with tempfile.TemporaryDirectory() as tmp:
        fresh = Path(tmp) / "project"
        manifest = build_project(fresh)
        m_text = manifest_text(manifest)
        if check:
            ok = (
                OUT_PROJECT.is_dir()
                and (OUT_PROJECT / "project.db").is_file()
                and OUT_MANIFEST.is_file()
                and dump_db(fresh / "project.db") == dump_db(OUT_PROJECT / "project.db")
                and collect_non_db_files(fresh) == collect_non_db_files(OUT_PROJECT)
                and OUT_MANIFEST.read_text(encoding="utf-8") == m_text
            )
            print("fixtures/core/bus/route/project up to date" if ok else "fixtures/core/bus/route/project is stale")
            return 0 if ok else 1

        if OUT_PROJECT.exists():
            shutil.rmtree(OUT_PROJECT)
        shutil.copytree(fresh, OUT_PROJECT)
        OUT_MANIFEST.write_text(m_text, encoding="utf-8", newline="\n")
    print(f"wrote {OUT_PROJECT} and {OUT_MANIFEST}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
