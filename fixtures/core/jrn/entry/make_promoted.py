#!/usr/bin/env python3
"""Generate fixtures/core/jrn/entry/promoted.json (CORE.JRN.ENTRY AC-16, decision D-126).

Entries of schema version 5: a `command` entry that is a promoted copy. Standard library only. It is
the version 3 entry of make_replay_record.py beside this file, with two more members at the top of
the header: `promoted_from`, the head of the source branch, and `promoted_entry`, the entry that it is
a copy of.

`vectors` hold the draft, its salts, the expected header and payload, and `without`: the header of the
same draft without its origin. `invalid_headers` are each one hand-labelled change of a valid one, with
a fitting hash.

Usage: python fixtures/core/jrn/entry/make_promoted.py
"""

import copy
import json

import make_replay_record as rr
import make_vectors as mv


def rehashed(h):
    h = {k: v for k, v in h.items() if k != "hash"}
    h["hash"] = mv.sha(mv.canon(h))
    return h


def build(name, draft, seq, prev):
    plain = copy.deepcopy(draft)
    origin = {k: plain.pop(k) for k in ("promoted_from", "promoted_entry")}
    without, payload, commitments, _ = rr.build(name, plain, seq, prev)
    return rehashed({**without, "schema_version": 5, **origin}), payload, commitments, without


def main():
    plain = rr.draft(2, rr.record(context={"namespace": rr.NAMESPACE}, observations=[rr.clock(1_797_900_000_123)]))
    routed = rr.draft(5, rr.record())
    routed["command"]["events"] = [{"type": "a@1", "n": 1}, {"type": "BranchCreated", "n": 2}]
    routed["command"]["event_sources"] = ["handler", "bus_route"]
    coedited = rr.draft(9, rr.record())
    coedited["agent_coedited"] = True
    vectors = []
    seq, prev = 1, mv.ZERO
    for name, draft in [("copy", plain), ("bus_added_event", routed), ("coedited", coedited)]:
        draft["promoted_from"] = mv.d("source head")
        # The last command of the branch is a copy of its head.
        draft["promoted_entry"] = mv.d("source head" if name == "coedited" else "source of " + name)
        h, payload, commitments, without = build(name, draft, seq, prev)
        vectors.append({"name": name, "seq": str(seq), "prev": prev, "draft": draft, "salts": payload["salts"],
                        "header": h, "payload": payload, "commitments": commitments, "without": without})
        seq, prev = seq + 1, h["hash"]

    good, v3 = vectors[0]["header"], vectors[0]["without"]
    origin = {k: good[k] for k in ("promoted_from", "promoted_entry")}
    session = mv.build("session", mv.session_draft(0), 1, mv.ZERO)[0]
    v1 = mv.build("command", mv.command_draft(2), 1, mv.ZERO)[0]

    def bad(name, h, fn):
        h = copy.deepcopy(h)
        fn(h)
        return {"name": name, "header": rehashed(h)}

    invalid = [
        bad("v1_with_origin", v1, lambda h: h.update(origin)),
        bad("v3_with_origin", v3, lambda h: h.update(origin)),
        bad("v3_with_promoted_from", v3, lambda h: h.__setitem__("promoted_from", origin["promoted_from"])),
        bad("v5_without_origin", v3, lambda h: h.__setitem__("schema_version", 5)),
        bad("v5_without_promoted_from", good, lambda h: h.pop("promoted_from")),
        bad("v5_without_promoted_entry", good, lambda h: h.pop("promoted_entry")),
        bad("v5_promoted_from_zero", good, lambda h: h.__setitem__("promoted_from", mv.ZERO)),
        bad("v5_promoted_entry_zero", good, lambda h: h.__setitem__("promoted_entry", mv.ZERO)),
        bad("v5_promoted_entry_null", good, lambda h: h.__setitem__("promoted_entry", None)),
        bad("v5_not_a_digest", good, lambda h: h.__setitem__("promoted_entry", "main")),
        bad("v5_without_replay_commit", good, lambda h: h["command"].pop("replay_commit")),
        bad("v5_without_agent_coedited", good, lambda h: h.pop("agent_coedited")),
        bad("v5_event_sources_all_handler", good, lambda h: h["command"].__setitem__("event_sources", ["handler"])),
        bad("v5_session_header", session, lambda h: h.update({"schema_version": 5, "agent_coedited": False, **origin})),
    ]
    out = {"license": "CC-BY-4.0", "vectors": vectors, "invalid_headers": invalid}
    (mv.HERE / "promoted.json").write_text(json.dumps(out, indent=1, ensure_ascii=False) + "\n",
                                           encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
