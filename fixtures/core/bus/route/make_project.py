#!/usr/bin/env python3
"""Generate fixtures/core/bus/route/project.json (spec node CORE.BUS.ROUTE).

The leaf names its fixture `fixtures/core/bus/route/project`: a synthetic project whose
working branch `main` holds 3 entries. A project folder (SQLite file, salted entries) cannot
be committed byte for byte, so this file describes it instead: the three `test.write@1` calls
a person commits to build `main` (commands of the CORE.BUS.PIPE.STAGE probe registry,
`fixtures/core/bus/pipe/stage/probes/registry.json`), and every expected value of the tests,
stated here from the rules of spec/core/bus/route/NODE.md and never by running the Rust code:

- "clients": agent names and the `<client>` segment each reduces to (REQ-001): ASCII letters
  lower-cased; every run of other characters becomes one `-`; leading and trailing `-`
  dropped; cut to 32 characters and a trailing `-` dropped again. `null` when nothing is
  left: such a name cannot name a branch.
- "numbering": for a set of existing branch names and a client, the next `<n>` (REQ-001:
  the highest existing positive integer of that client plus 1), as a decimal string, since
  the largest ones are not exact as JSON numbers. Only names of exactly the form
  `agent/<client>/<decimal without leading zero>` whose number fits 64 bits count. `null`
  when the next number would not fit 64 bits (the numbers are exhausted).
- "agent": the AC-1 session (agent name, two session IDs) and the branch each session's
  first commit creates.
- "args": the arguments digest of a call (REQ-006, REQ-007): SHA-256 of the RFC 8785 bytes
  of `{"approval_of", "command", "params"}`. The parameters here are ASCII strings and small
  integers, for which sorted-key compact json.dumps is the canonical form.
- "replies": the reply documents stored in an idempotency record: a committed command
  (`done`: its events and result) and a filed pending request (`pending`).
- "record": one idempotency record (`fid-idempotency/1`) with its canonical bytes, its
  digest (the address of the record blob) and the `key` column of its two `idempotency` rows:
  the key row (branch, one space, key) and the record row (the same, one more space, the
  record's digest).

CC-BY-4.0 project data.

Run:    python fixtures/core/bus/route/make_project.py
Check:  python fixtures/core/bus/route/make_project.py --check
"""

import hashlib
import json
import re
import sys
from pathlib import Path

OUT = Path(__file__).resolve().parent / "project.json"

RECORD_FORMAT = "fid-idempotency/1"
CLIENT_MAX = 32
U64_MAX = 2**64 - 1


def canonical(v):
    return json.dumps(v, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode("utf-8")


def sha256(b):
    return "sha256:" + hashlib.sha256(b).hexdigest()


def reduce_client(name):
    """REQ-001: the agent name lower-cased and reduced to [a-z0-9-]{1,32}; None if empty."""
    out = []
    for ch in name:
        if "A" <= ch <= "Z":
            out.append(chr(ord(ch) + 32))
        elif "a" <= ch <= "z" or "0" <= ch <= "9":
            out.append(ch)
        else:
            out.append("-")
    slug = re.sub(r"-+", "-", "".join(out)).strip("-")
    slug = slug[:CLIENT_MAX].rstrip("-")
    return slug or None


def next_number(existing, client):
    """REQ-001: the next unused positive integer for `client` (highest existing + 1)."""
    best = 0
    prefix = "agent/" + client + "/"
    for name in existing:
        if not name.startswith(prefix):
            continue
        tail = name[len(prefix):]
        if not re.fullmatch(r"[1-9][0-9]*", tail):
            continue
        n = int(tail)
        if n <= U64_MAX:
            best = max(best, n)
    return str(best + 1) if best < U64_MAX else None


def args_digest(command, params, approval_of=None):
    doc = {"approval_of": approval_of, "command": command, "params": params}
    c = canonical(doc)
    return {
        "command": command,
        "params": params,
        "approval_of": approval_of,
        "canonical": c.decode("utf-8"),
        "digest": sha256(c),
    }


def event(target, count):
    return {"body": {"count": count, "target": target}, "type": "TestWritten"}


def done_reply(events, result=None):
    return {"events": events, "kind": "done", "result": result}


def pending_reply(request_id):
    return {"kind": "pending", "request_id": request_id}


def record(branch, key, digest, reply):
    doc = {"args_digest": digest, "branch": branch, "format": RECORD_FORMAT, "key": key, "reply": reply}
    c = canonical(doc)
    return {
        "branch": branch,
        "key": key,
        "args_digest": digest,
        "reply": reply,
        "format": RECORD_FORMAT,
        "canonical": c.decode("utf-8"),
        "digest": sha256(c),
        "row_key": branch + " " + key,
        "record_row_key": branch + " " + key + " " + sha256(c),
    }


CLIENT_NAMES = [
    "Claude Code",
    "claude-code",
    "Claude  Code",
    "  Claude_Code!  ",
    "CLAUDE.CODE/v2",
    "agent",
    "a",
    "A1",
    "9lives",
    "-x-",
    "x--y",
    "café bot",
    "助手",
    "",
    "   ",
    "---",
    "!!!",
    "abcdefghijklmnopqrstuvwxyz0123456789",
    "abcdefghijklmnopqrstuvwxyz01234 6789",
    "abcdefghijklmnopqrstuvwxyz0123-----x",
    "MiXeD CaSe 42",
    "tab\tseparated",
    "new\nline",
    "under_score.dot",
]

NUMBERING = [
    ([], "claude-code"),
    (["main"], "claude-code"),
    (["agent/claude-code/1", "main"], "claude-code"),
    (["agent/claude-code/1", "agent/claude-code/2", "main"], "claude-code"),
    (["agent/claude-code/2", "agent/claude-code/7", "main"], "claude-code"),
    (["agent/claude-code/10", "agent/claude-code/9"], "claude-code"),
    (["agent/claude/5", "agent/claude-code-x/8", "agent/other/3"], "claude-code"),
    (["agent/claude-code/01", "agent/claude-code/x", "agent/claude-code/1/2"], "claude-code"),
    (["agent/claude-code/0"], "claude-code"),
    (["agent/a/18446744073709551614"], "a"),
    (["agent/a/18446744073709551615"], "a"),
    (["agent/a/99999999999999999999999"], "a"),
]


def build():
    main = [
        {"command": "test.write@1", "params": {"target": "a", "count": 1}},
        {"command": "test.write@1", "params": {"target": "b", "count": 2}},
        {"command": "test.write@1", "params": {"target": "c", "count": 3}},
    ]
    agent_name = "Claude Code"
    client = reduce_client(agent_name)
    keyed_call = {"command": "test.write@1", "params": {"target": "k", "count": 7}}
    other_call = {"command": "test.write@1", "params": {"target": "k", "count": 8}}
    request_id = "01900000-0000-7000-8000-000000000001"
    args = [
        args_digest(keyed_call["command"], keyed_call["params"]),
        args_digest(other_call["command"], other_call["params"]),
        args_digest("test.request@1", keyed_call["params"]),
        args_digest("test.request@1", keyed_call["params"], request_id),
    ]
    replies = {
        "done": done_reply([event("k", 7)]),
        "pending": pending_reply(request_id),
    }
    return {
        "format": "fid-route-fixture/1",
        "working_branch": "main",
        "main": main,
        "agent": {
            "name": agent_name,
            "client": client,
            "sessions": ["0190a6f2-7c1e-7d7a-9b0e-000000000001", "0190a6f2-7c1e-7d7a-9b0e-000000000002"],
            "branches": ["agent/%s/1" % client, "agent/%s/2" % client],
            "call": {"command": "test.write@1", "params": {"target": "agent", "count": 4}},
        },
        "clients": [{"name": n, "client": reduce_client(n)} for n in CLIENT_NAMES],
        "numbering": [{"existing": e, "client": c, "next": next_number(e, c)} for e, c in NUMBERING],
        "keyed": {"key": "k1", "call": keyed_call, "other": other_call},
        "args": args,
        "replies": replies,
        "record": record("main", "k1", args[0]["digest"], replies["done"]),
    }


def main():
    text = json.dumps(build(), indent=1, sort_keys=True, ensure_ascii=True) + "\n"
    if "--check" in sys.argv[1:]:
        if not OUT.exists() or OUT.read_text(encoding="utf-8") != text:
            print("stale: %s" % OUT, file=sys.stderr)
            return 1
        print("up to date: %s" % OUT)
        return 0
    OUT.write_text(text, encoding="utf-8", newline="\n")
    print("wrote %s" % OUT)
    return 0


if __name__ == "__main__":
    sys.exit(main())
