#!/usr/bin/env python3
"""Generate fixtures/core/jrn/entry/profile_digest.json (CORE.JRN.ENTRY AC-14 and AC-15, D-077).

Entries of schema version 4: a `session_header` that names the profile which governed the project
when the session started, as `session.profile_digest`. Standard library only. The rules of version 1
come from make_vectors.py beside this file, which is the reference for them. A version 4 header also
has `agent_coedited: false`; the payload is that of the same draft without the digest.

`vectors` hold the draft, its salts, the expected header and payload, and `without`: the header of the
same draft without the digest, which is the version 1 header of before. `invalid_headers` are each one
hand-labelled change of a valid one, with a fitting hash; `newer` are headers of a version that does
not exist yet.

Usage: python fixtures/core/jrn/entry/make_profile.py
"""

import copy
import json

import make_vectors as mv


def rehashed(h):
    h = {k: v for k, v in h.items() if k != "hash"}
    h["hash"] = mv.sha(mv.canon(h))
    return h


def build(name, draft, seq, prev):
    plain = copy.deepcopy(draft)
    digest = plain["session"].pop("profile_digest")
    without, payload, commitments, _ = mv.build(name, plain, seq, prev)
    h = copy.deepcopy(without)
    h["schema_version"] = 4
    h["agent_coedited"] = False
    h["session"]["profile_digest"] = digest
    return rehashed(h), payload, commitments, without


def main():
    vectors = []
    seq, prev = 1, mv.ZERO
    for i, profile in enumerate(["lean", "regulated", "lean"]):
        draft = mv.session_draft(i)
        draft["session"]["profile_digest"] = mv.d(profile)
        name = f"{i}_{profile}"
        h, payload, commitments, without = build(name, draft, seq, prev)
        vectors.append({"name": name, "seq": str(seq), "prev": prev, "draft": draft, "salts": payload["salts"],
                        "header": h, "payload": payload, "commitments": commitments, "without": without})
        seq, prev = seq + 1, h["hash"]

    good, v1 = vectors[1]["header"], vectors[1]["without"]
    command = mv.build("command", mv.command_draft(2), 1, mv.ZERO)[0]
    digest = good["session"]["profile_digest"]

    def bad(name, h, fn):
        h = copy.deepcopy(h)
        fn(h)
        return {"name": name, "header": rehashed(h)}

    invalid = [
        bad("v1_with_profile_digest", v1, lambda h: h["session"].__setitem__("profile_digest", digest)),
        bad("v2_with_profile_digest", good, lambda h: h.update({"schema_version": 2, "agent_coedited": True})),
        bad("v3_with_profile_digest", good, lambda h: h.__setitem__("schema_version", 3)),
        bad("v4_without_profile_digest", good, lambda h: h["session"].pop("profile_digest")),
        bad("v4_profile_digest_null", good, lambda h: h["session"].__setitem__("profile_digest", None)),
        bad("v4_not_a_digest", good, lambda h: h["session"].__setitem__("profile_digest", "lean")),
        bad("v4_without_agent_coedited", good, lambda h: h.pop("agent_coedited")),
        bad("v4_coedited", good, lambda h: h.__setitem__("agent_coedited", True)),
        bad("v4_other_name", good, lambda h: h["session"].__setitem__("profile", "lean")),
        bad("v4_command", command, lambda h: h.update({"schema_version": 4, "agent_coedited": False})),
        bad("version_4_and_a_half", good, lambda h: h.__setitem__("schema_version", 4.5)),
        bad("version_as_text", good, lambda h: h.__setitem__("schema_version", "7")),
    ]
    newer = [bad(f"version_{n}", good, lambda h: h.__setitem__("schema_version", n)) for n in (7, 1000)]
    out = {"license": "CC-BY-4.0", "vectors": vectors, "invalid_headers": invalid, "newer": newer}
    (mv.HERE / "profile_digest.json").write_text(json.dumps(out, indent=1, ensure_ascii=False) + "\n",
                                                 encoding="utf-8")


if __name__ == "__main__":
    main()
