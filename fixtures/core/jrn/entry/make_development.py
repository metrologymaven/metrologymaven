#!/usr/bin/env python3
"""Generate fixtures/core/jrn/entry/development.json (CORE.JRN.ENTRY AC-17, decision D-128).

Entries of schema version 6: any entry whose header names a kernel in development, with
`manifests.kernel_state: "development"`. Standard library only. The header is made member by member from the
rule of REQ-025, and not from an older version: `agent_coedited` always; `command.event_sources` exactly if a
source is not `handler`; `command.replay_commit` exactly with a replay record; `promoted_from` and
`promoted_entry` exactly on a promoted copy; `session.profile_digest` exactly if the profile is known.

`vectors` hold the draft, its salts, the expected header and payload, and `without`: the header of the same
draft without the state, from the script of its version. `invalid_headers` are each one hand-labelled change of
a valid one, with a fitting hash.

Usage: python fixtures/core/jrn/entry/make_development.py
"""

import copy
import json

import make_profile as pf
import make_promoted as pr
import make_replay_record as rr
import make_vectors as mv

NO_KERNEL = mv.sha(b"")


def without_state(name, draft, seq, prev):
    d = copy.deepcopy(draft)
    d["manifests"].pop("kernel_state")
    if "promoted_from" in d:
        return pr.build(name, d, seq, prev)[:3]
    if "replay" in d.get("command", {}):
        return rr.build(name, d, seq, prev)[:3]
    if "profile_digest" in d.get("session", {}):
        return pf.build(name, d, seq, prev)[:3]
    return mv.build(name, d, seq, prev)[:3]


def build(name, draft, seq, prev):
    old, payload, commitments = without_state(name, draft, seq, prev)
    # What no version changes.
    h = {k: old[k] for k in ("kind", "stream", "seq", "prev", "branch", "logical_parent", "time", "principal",
                             "ai_assistance", "reason_commit", "human_assertion", "upgrade", "head_move")
         if k in old}
    h["schema_version"] = 6
    h["manifests"] = {k: draft["manifests"][k] for k in ("registry", "kernel", "kernel_state")}
    h["agent_coedited"] = draft.get("agent_coedited", False)
    for k in ("promoted_from", "promoted_entry"):
        if k in draft:
            h[k] = draft[k]
    if "session" in draft:
        h["session"] = dict(draft["session"])
    if "command" in draft:
        h["command"] = {k: v for k, v in old["command"].items() if k not in ("event_sources", "replay_commit")}
        sources = draft["command"].get("event_sources", [])
        if any(s != "handler" for s in sources):
            h["command"]["event_sources"] = sources
        if "replay" in draft["command"]:
            h["command"]["replay_commit"] = commitments["replay"]
    h["hash"] = mv.sha(mv.canon(h))
    return h, payload, commitments, old


def main():
    routed = {"events": [{"type": "a@1", "n": 1}, {"type": "BranchCreated", "n": 2}],
              "event_sources": ["handler", "bus_route"]}
    origin = {"promoted_from": mv.d("source head"), "promoted_entry": mv.d("source entry")}
    recorded = lambda i: rr.draft(i, rr.record(context={"namespace": rr.NAMESPACE},
                                               observations=[rr.clock(1_797_900_000_123)]))
    cases = [("command", mv.command_draft(1)), ("session", mv.session_draft(1)), ("upgrade", mv.upgrade_draft(0)),
             ("head_move", mv.head_move_draft(3)), ("bus_event", mv.command_draft(4)),
             ("coedited", mv.command_draft(9)), ("coedited_move", mv.head_move_draft(2)),
             ("record", recorded(2)), ("record_bus_event", recorded(5)), ("record_coedited", recorded(9)),
             ("copy", recorded(2)), ("copy_bus_event_coedited", recorded(5)), ("profile", mv.session_draft(2))]
    vectors = []
    seq, prev = 1, mv.ZERO
    for name, draft in cases:
        draft["manifests"]["kernel_state"] = "development"
        if "bus_event" in name:
            draft["command"].update(copy.deepcopy(routed))
        if "coedited" in name:
            draft["agent_coedited"] = True
        if name.startswith("copy"):
            draft.update(origin)
        if name == "profile":
            draft["session"]["profile_digest"] = mv.d("lean")
        h, payload, commitments, old = build(name, draft, seq, prev)
        vectors.append({"name": name, "seq": str(seq), "prev": prev, "draft": draft, "salts": payload["salts"],
                        "header": h, "payload": payload, "commitments": commitments, "without": old})
        seq, prev = seq + 1, h["hash"]

    of = {v["name"]: v["header"] for v in vectors}
    old = {v["name"]: v["without"] for v in vectors}

    def bad(name, h, fn):
        h = copy.deepcopy(h)
        fn(h)
        return {"name": name, "header": pr.rehashed(h)}

    state = lambda value: lambda h: h["manifests"].__setitem__("kernel_state", value)
    invalid = [bad(f"v{old[n]['schema_version']}_with_state", old[n], state("development"))
               for n in ("command", "coedited", "record", "profile", "copy")]
    invalid += [
        bad("without_state", of["command"], lambda h: h["manifests"].pop("kernel_state")),
        bad("state_null", of["command"], state(None)),
        bad("state_released", of["command"], state("released")),
        bad("state_empty", of["command"], state("")),
        bad("state_true", of["command"], state(True)),
        bad("state_on_top", of["command"], lambda h: h.__setitem__("kernel_state", "development")),
        bad("no_kernel", of["session"], lambda h: h["manifests"].__setitem__("kernel", NO_KERNEL)),
        bad("command_without_coedited", of["command"], lambda h: h.pop("agent_coedited")),
        bad("move_without_coedited", of["head_move"], lambda h: h.pop("agent_coedited")),
        bad("sources_all_handler", of["command"], lambda h: h["command"].update({"event_sources": ["handler"]})),
        bad("sources_empty", of["record"], lambda h: h["command"].update({"event_sources": []})),
        bad("replay_commit_null", of["command"], lambda h: h["command"].update({"replay_commit": None})),
        bad("copy_without_record", of["copy"], lambda h: h["command"].pop("replay_commit")),
        bad("copy_without_entry", of["copy"], lambda h: h.pop("promoted_entry")),
        bad("copy_without_from", of["copy"], lambda h: h.pop("promoted_from")),
        bad("copy_of_nothing", of["copy"], lambda h: h.__setitem__("promoted_entry", mv.ZERO)),
        bad("move_as_copy", of["head_move"], lambda h: h.update(origin)),
        bad("profile_null", of["session"], lambda h: h["session"].update({"profile_digest": None})),
        bad("profile_on_top", of["session"], lambda h: h.update({"profile_digest": mv.d("lean")})),
    ]
    out = {"license": "CC-BY-4.0", "vectors": vectors, "invalid_headers": invalid}
    (mv.HERE / "development.json").write_text(json.dumps(out, indent=1, ensure_ascii=False) + "\n",
                                              encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
