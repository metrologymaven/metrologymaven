#!/usr/bin/env python3
"""Synthetic journals for TRUST.PROFILE.GATE.STAMP: only what the module reads, in the form of CORE.JRN.ENTRY.

    make_stamp.py [--check]
"""
import json
import pathlib
import sys

HERE = pathlib.Path(__file__).resolve().parent
DIGESTS = json.loads((HERE.parent / "digests.json").read_text())
LEAN, REGULATED, ASSISTIVE = DIGESTS["lean"], DIGESTS["regulated"], DIGESTS["assistive_only"]


def line(seq, kind, body, branch="main", payload=None):
    entry = {"header": {"seq": str(seq), "kind": kind, "branch": branch, **body}}
    if payload is not None:
        entry["payload"] = payload
    return entry


def session(seq, digest, branch="main"):
    facts = {"session_id": "s-%d" % seq, "app_version": "0.0.1"}
    if digest:
        facts["profile_digest"] = digest
    return line(seq, "session_header", {"session": facts}, branch)


def command(seq, name="project.create_group", events=(), branch="main", removed=False):
    payload = {} if removed else {"events": list(events)}
    return line(seq, "command", {"command": {"id": name, "major": 1}}, branch, payload)


def change(seq, digest, branch="main", removed=False):
    event = {"type": "ProfileSet", "body": {"new_digest": digest}}
    return command(seq, "sign.set_profile", [event], branch, removed)


def journals():
    head = [session(1, LEAN)] + [command(s) for s in range(2, 12)]
    changed = head + [change(12, REGULATED), command(13), session(14, REGULATED), command(15)]
    yield "change-mid-session", changed
    yield "edited-header", [session(14, LEAN) if e["header"]["seq"] == "14" else e for e in changed]
    yield "edited-first-header", [session(1, ASSISTIVE)] + changed[1:]
    # A change on the branch of somebody else changes nothing; setting the same profile again has no event.
    yield "no-change", head + [change(12, REGULATED, "agent/a/1"), command(13, "sign.set_profile"), session(14, LEAN)]
    yield "removed-content", head + [change(12, REGULATED, removed=True), session(14, ASSISTIVE), session(15, LEAN)]
    yield "old-headers", [session(1, None), command(2), change(3, REGULATED), session(4, None), command(5)]


def main():
    stale = []
    for name, entries in journals():
        text = "".join(json.dumps(e, sort_keys=True, separators=(",", ":")) + "\n" for e in entries)
        path = HERE / (name + ".jsonl")
        if "--check" not in sys.argv[1:]:
            path.write_text(text)
        elif not path.exists() or path.read_text() != text:
            stale.append(path.name)
    if stale:
        sys.exit("out of date: " + ", ".join(stale))


if __name__ == "__main__":
    main()
