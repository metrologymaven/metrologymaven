#!/usr/bin/env python3
"""Generate fixtures/core/jrn/entry/replay_record.json (CORE.JRN.ENTRY AC-12 and AC-13, D-076).

Entries of schema version 3: a `command` entry that commits to a replay record. Standard
library only. The rules of versions 1 and 2 come from make_vectors.py beside this file, which
is the reference for them; this file adds the ones of D-076:

- the record is payload field `replay` with its own salt, committed as `command.replay_commit`;
- a header with that commitment is version 3 and always has `agent_coedited` and
  `command.event_sources`; without a record the header is the version 1 or 2 one, unchanged.

`vectors` hold the draft, its salts, the expected header and payload, and `without`: the header
of the same draft without its record. `invalid_headers` and `invalid_records` are each one
hand-labelled change of a valid one.

Usage: python fixtures/core/jrn/entry/make_replay_record.py
"""

import copy
import json
import struct

import make_vectors as mv

NAMESPACE = "8d9f1a52-6d0c-4a7e-9a51-0d6a1f2b3c4d"


def bits(x):
    return "0x" + struct.pack(">d", x).hex()


def record(**fields):
    r = {"schema": "fid.replay-record/1", "context": {}, "observations": [], "gaps": [], "decisions": [],
         "values": []}
    r.update(fields)
    return r


def clock(ms):
    return {"kind": "clock", "value": {"kind": "now_ms", "value": str(ms)}}


def random_bits(value, width=74):
    return {"kind": "random_bits", "value": {"kind": "random_bits", "value": hex(value), "width": str(width)}}


def draft(i, rec):
    d = mv.command_draft(i)
    d["command"]["replay"] = rec
    return d


def build(name, d, seq, prev):
    """make_vectors.build of the draft without its record, then the version 3 header."""
    plain = copy.deepcopy(d)
    rec = plain["command"].pop("replay")
    h1, payload, commitments, _ = mv.build(name, plain, seq, prev)
    h = {k: v for k, v in h1.items() if k != "hash"}
    h["schema_version"] = 3
    h["agent_coedited"] = d.get("agent_coedited", False)
    h["command"] = dict(h["command"])
    sources = d["command"].get("event_sources") or []
    if any(s != "handler" for s in sources):
        h["command"]["event_sources"] = sources
    else:
        h["command"].pop("event_sources", None)
    salt = mv.salt_for(name, "replay")
    payload["replay"] = rec
    payload["salts"]["replay"] = salt
    commitments["replay"] = mv.commit(salt, rec)
    h["command"]["replay_commit"] = commitments["replay"]
    h["hash"] = mv.sha(mv.canon(h))
    return h, payload, commitments, h1


def main():
    ids = [clock(1_797_900_000_123), random_bits(0x2AF00000000000000FF), clock(1_797_900_000_124), random_bits(0)]
    cases = [
        ("empty", draft(1, record())),
        ("two_ids", draft(2, record(context={"namespace": NAMESPACE}, observations=ids))),
        ("file_and_gap", draft(8, record(
            context={"namespace": NAMESPACE},
            observations=[{"kind": "external_file", "blob": mv.d("file")},
                          {"kind": "clock", "value": {"kind": "host_time", "utc": "2026-12-22T01:02:03Z"}}],
            gaps=["host.geometry", "host.inspection"]))),
        ("decisions_and_values", draft(3, record(
            decisions=["CONFORMS", "NONCONFORMS", "CONFORMS"],
            values=[{"entity": "F-0003", "quantity": "length", "value": bits(0.0125)}]))),
        ("negative_zero_and_subnormal", draft(12, record(
            values=[{"entity": "F-0012", "quantity": "angle", "value": bits(-0.0)},
                    {"entity": "F-0112", "quantity": "length", "value": bits(5e-324)}]))),
    ]
    routed = draft(5, record(observations=ids[:2]))
    routed["command"]["events"] = [{"type": "a@1", "n": 1}, {"type": "BranchCreated", "n": 2}]
    routed["command"]["event_sources"] = ["handler", "bus_route"]
    coedited = draft(9, record())
    coedited["agent_coedited"] = True
    cases += [("bus_added_event", routed), ("coedited", coedited)]

    vectors = []
    seq, prev = 1, mv.ZERO
    for name, d in cases:
        h, payload, commitments, without = build(name, d, seq, prev)
        vectors.append({"name": name, "seq": str(seq), "prev": prev, "draft": d, "salts": payload["salts"],
                        "header": h, "payload": payload, "commitments": commitments, "without": without})
        seq, prev = seq + 1, h["hash"]

    good = vectors[1]["header"]
    v1 = vectors[1]["without"]
    v2 = vectors[5]["without"]
    commit = good["command"]["replay_commit"]
    session = mv.build("session", mv.session_draft(0), 1, mv.ZERO)[0]
    headers = []

    def bad_header(name, h, fn):
        h = copy.deepcopy(h)
        fn(h)
        h["hash"] = mv.sha(mv.canon({k: v for k, v in h.items() if k != "hash"}))
        headers.append({"name": name, "header": h})

    bad_header("v1_with_replay_commit", v1, lambda h: h["command"].__setitem__("replay_commit", commit))
    bad_header("v2_with_replay_commit", v2, lambda h: h["command"].__setitem__("replay_commit", commit))
    bad_header("v3_without_replay_commit", good, lambda h: h["command"].pop("replay_commit"))
    bad_header("v3_event_sources_all_handler", good,
               lambda h: h["command"].__setitem__("event_sources", ["handler"]))
    bad_header("v3_event_sources_empty", good, lambda h: h["command"].__setitem__("event_sources", []))
    bad_header("v3_without_agent_coedited", good, lambda h: h.pop("agent_coedited"))
    bad_header("v3_replay_commit_not_a_digest", good, lambda h: h["command"].__setitem__("replay_commit", "x"))
    bad_header("v3_session_header", session, lambda h: h.update({"schema_version": 3, "agent_coedited": False}))
    bad_header("v4_command", good, lambda h: h.__setitem__("schema_version", 4))
    bad_header("version_7", good, lambda h: h.__setitem__("schema_version", 7))

    full = record(context={"namespace": NAMESPACE}, observations=ids, gaps=["a.b", "c"], decisions=["CONFORMS"],
                  values=[{"entity": "F-0002", "quantity": "length", "value": bits(1.5)}])
    records = []

    def bad_record(name, fn):
        r = copy.deepcopy(full)
        fn(r)
        records.append({"name": name, "record": r})

    obs = lambda v: lambda r: r.__setitem__("observations", v)
    val = lambda **kw: lambda r: r["values"][0].update(kw)
    bad_record("unknown_key", lambda r: r.__setitem__("note", "x"))
    bad_record("missing_key", lambda r: r.pop("gaps"))
    bad_record("other_schema", lambda r: r.__setitem__("schema", "fid.replay-record/2"))
    bad_record("context_not_text", lambda r: r.__setitem__("context", {"namespace": 1}))
    bad_record("context_name", lambda r: r.__setitem__("context", {"Name": "x"}))
    bad_record("observation_without_value", obs([{"kind": "clock"}]))
    bad_record("observation_with_both", obs([{"kind": "clock", "value": 1, "blob": mv.ZERO}]))
    bad_record("observation_kind", obs([{"kind": "Clock", "value": 1}]))
    bad_record("observation_blob_not_a_digest", obs([{"kind": "external_file", "blob": "sha256:00"}]))
    bad_record("too_many_observations", obs([{"kind": "clock", "value": 0}] * 4097))
    bad_record("too_many_bytes", obs([{"kind": "clock", "value": "x" * (1 << 20)}]))
    bad_record("gaps_unsorted", lambda r: r.__setitem__("gaps", ["c", "a.b"]))
    bad_record("gap_twice", lambda r: r.__setitem__("gaps", ["c", "c"]))
    bad_record("gap_name", lambda r: r.__setitem__("gaps", ["a..b"]))
    bad_record("decision_empty", lambda r: r.__setitem__("decisions", [" "]))
    bad_record("value_not_bits", val(value=1.5))
    bad_record("value_uppercase_bits", val(value="0x3FF8000000000000"))
    bad_record("value_infinite", val(value="0x7ff0000000000000"))
    bad_record("value_nan", val(value="0x7ff8000000000000"))
    bad_record("value_extra_key", val(unit="mm"))
    bad_record("entity_twice", lambda r: r["values"].append(dict(r["values"][0])))
    bad_record("entity_is_no_output", val(entity="F-9999"))
    # The two large records are written as a rule, not in full.
    for r in records:
        if r["name"] == "too_many_observations":
            r["record"]["observations"] = []
            r["repeat"] = {"observation": {"kind": "clock", "value": 0}, "times": 4097}
        if r["name"] == "too_many_bytes":
            r["record"]["observations"] = []
            r["repeat"] = {"observation": {"kind": "clock", "value": "x" * 1024}, "times": 1024}

    out = {"vectors": vectors, "valid_record": full, "invalid_headers": headers, "invalid_records": records}
    (mv.HERE / "replay_record.json").write_text(json.dumps(out, indent=1, ensure_ascii=False) + "\n",
                                                encoding="utf-8", newline="\n")
    print(f"wrote {len(vectors)} vectors, {len(headers)} invalid headers and {len(records)} invalid records")


if __name__ == "__main__":
    main()
