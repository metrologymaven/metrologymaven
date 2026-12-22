#!/usr/bin/env python3
"""Golden journal `small` (spec node CORE.JRN, used by TRUST.PKG.CONTENT.JSEG).

Written from the published header rules with the Python standard library alone, so it checks
the Rust code instead of repeating it.

small.jsonl                 45 entries of stream `main`, seq 1..45, one `{"header","payload"}`
                            object per line in RFC 8785 form (ASCII text and integers only)
small.checkpoints/<n>.json  checkpoints at 10 and 40
../../pkg/content/redacted/journal.jsonl
                            the same journal with the `reason` body and salt of entry 25 removed

Entry 1 and entry 20 are session headers. Entries 30 and 44 are on branch `trial`; every other
entry is on `main`. The salts are fixed test values, not secrets.

Usage: make_fixtures.py [--check]
"""
import hashlib
import json
import pathlib
import sys

HERE = pathlib.Path(__file__).resolve().parent
REDACTED = HERE.parents[1] / "pkg" / "content" / "redacted" / "journal.jsonl"
ZERO = "sha256:" + "0" * 64
TOTAL = 45
TRIAL = (30, 44)
SESSIONS = (1, 20)


def canon(value) -> bytes:
    """RFC 8785 for the subset used here: ASCII strings, small integers, null, containers."""
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode()


def sha(data: bytes) -> str:
    return "sha256:" + hashlib.sha256(data).hexdigest()


def salt(seq: int, field: str) -> str:
    return hashlib.sha256(f"golden-small:{seq}:{field}".encode()).hexdigest()[:32]


def commit(payload: dict, seq: int, field: str, value) -> str:
    hexed = salt(seq, field)
    payload["salts"][field] = hexed
    payload[field] = value
    return sha(bytes.fromhex(hexed) + canon(value))


def entries():
    prev, parent, out = ZERO, {}, []
    for seq in range(1, TOTAL + 1):
        branch = "trial" if seq in TRIAL else "main"
        payload = {"salts": {}}
        head = {
            "ai_assistance": "none",
            "branch": branch,
            "logical_parent": parent.get(branch, parent.get("main")),
            "manifests": {"kernel": sha(b"kernel"), "registry": sha(b"registry")},
            "prev": prev,
            "principal": {
                "commit": commit(payload, seq, "identity", {"id": "golden", "kind": "script"}),
                "kind": "script",
            },
            "schema_version": 1,
            "seq": str(seq),
            "stream": "main",
            "time": {"mono_ns": str(1000 * seq), "sync": "test", "utc": f"2026-01-01T00:00:{seq:02d}Z"},
        }
        if seq in SESSIONS:
            head["kind"] = "session_header"
            head["session"] = {"app_version": "0.0.0", "session_id": f"s-{SESSIONS.index(seq) + 1}"}
        else:
            head["kind"] = "command"
            head["reason_commit"] = commit(payload, seq, "reason", f"step {seq}")
            head["command"] = {
                "algorithms": [],
                "args_commit": commit(payload, seq, "args", {"n": seq}),
                "class": "R1",
                "determinism": "D0",
                "events_commit": commit(payload, seq, "events", []),
                "id": "eval.evaluate_plan",
                "inputs": [],
                "major": 1,
                "outputs": [{"digest": sha(f"output {seq}".encode())}],
                "seed": "0",
            }
        head["hash"] = sha(canon(head))
        prev = head["hash"]
        parent[branch] = prev
        out.append({"header": head, "payload": payload})
    return out


def lines(items) -> bytes:
    return b"".join(canon(i) + b"\n" for i in items)


def generate():
    items = entries()
    files = {HERE / "small.jsonl": lines(items)}
    for seq in (10, 40):
        files[HERE / "small.checkpoints" / f"{seq}.json"] = canon({
            "count": str(seq),
            "format": "linear-v1",
            "head": items[seq - 1]["header"]["hash"],
            "reason": "export",
            "seq": str(seq),
            "stream": "main",
            "time": f"2026-01-01T00:00:{seq:02d}Z",
        })
    body = items[24]["payload"]
    del body["reason"], body["salts"]["reason"]
    files[REDACTED] = lines(items)
    return files


def main() -> int:
    bad = 0
    for path, data in generate().items():
        if "--check" in sys.argv[1:]:
            if not path.exists() or path.read_bytes() != data:
                print(f"differs: {path}")
                bad = 1
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
    return bad


if __name__ == "__main__":
    sys.exit(main())
