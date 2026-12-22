"""Synthetic AGENT.PROPOSE.SHOW fixtures (CC0-1.0), generated with the IMPACT oracle.

Run this file with --check to compare all five projects without rewriting them.
The salts are deterministic only for these invented fixtures. The args and events
are separate committed fields of each detachable journal payload.
"""

import argparse
import hashlib
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.dont_write_bytecode = True
sys.path.insert(0, str(ROOT))
import make_impact_fixtures as ref

BRANCH = "agent/s1"
ATTACH = "agent.attach_brief"
ref.REG_CLASSES[ATTACH + "@1"] = "W1"


def add(p, branch, command=None, parent=None, outputs=(), args=None, events=()):
    """Use ref.Project for headers, then commit real payloads before building the next row."""
    seq = len(p.rows) + 1
    actor = "human" if branch == "main" else "agent"
    kind = "command" if command else "session_header"
    p.add(seq, branch, actor, kind, command, parent, outputs)
    row = p.rows[-1]
    header = json.loads(row["header"])
    payload = {"identity": {"name": "synthetic-" + actor}}
    if command:
        payload.update(args=args or {}, events=list(events))
    salts = {}
    for field, value in payload.items():
        salt = hashlib.sha256(f"show-{seq}-{field}".encode()).digest()[:16]
        salts[field] = salt.hex()
        commitment = ref.sha(salt + ref.cbytes(value))
        if field == "identity":
            header["principal"]["commit"] = commitment
        else:
            header["command"][field + "_commit"] = commitment
    payload["salts"] = salts
    row["refs"] = [["payload", p.put(ref.cbytes(payload))]]
    del header["hash"]
    header["hash"] = row["hash"] = p.hashes[seq] = ref.sha(ref.cbytes(header))
    row["header"] = ref.canon(header)
    return seq


def project(case):
    p = ref.Project()
    add(p, "main")
    before = p.put(ref.record(ref.C1, "CONFORMS", "UEC-2", 1.25e-5))
    after = p.put(ref.record(ref.C1, "NONCONFORMS", "UEC-2", 3.75e-5, interp="provisional"))
    fork = add(p, "main", "gdt.eval_flatness", outputs=[(ref.C1, before)])
    p.branch(BRANCH, fork)
    change = add(p, BRANCH, "gdt.eval_flatness", fork, [(ref.C1, after)])
    # Interleave a main edit. The bind target is the branch head, not stream prev.
    add(p, "main", "report.add_note", fork)
    if case != "missing":
        brief = {
            "goal": "Recheck the flatness of face A.",
            "rationale": ["Use the updated scan.", "Compare the decision with the baseline."],
            "assumptions": ["The fixture stayed in place."],
            "confidence": "medium",
            "confidence_reasons": ["Only one scan is available."],
            "claimed_characteristics": [ref.C3 if case == "mismatch" else ref.C1],
            "client": "synthetic-client",
            "model": "synthetic-model",
            "skills_used": ["skill.inspect.flatness@1"],
        }
        event = {"bound_head": p.hashes[change], "entry_id": ref.uuid("a005")}
        attach = add(p, BRANCH, ATTACH, change, args={"branch": BRANCH, "brief": brief}, events=[event])
        if case == "stale":
            add(p, BRANCH, "report.add_note", attach)
        if case == "fields-missing":
            # The latest historical attachment fails today's schema. Falling back to
            # its valid predecessor would incorrectly report this branch as complete.
            del brief["goal"], brief["rationale"]
            event = {"bound_head": p.hashes[attach], "entry_id": ref.uuid("a006")}
            add(p, BRANCH, ATTACH, attach, args={"branch": BRANCH, "brief": brief}, events=[event])
    result = p.to_json()
    impact = ref.impact(result, BRANCH)
    assert [row["characteristic"] for row in impact["characteristics"]] == [ref.C1]
    assert impact["entry_count"] == {"missing": 1, "stale": 3, "fields-missing": 3}.get(case, 2)
    return (json.dumps(result, sort_keys=True, indent=1) + "\n").encode("utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    check = parser.parse_args().check
    for case in ("complete", "stale", "missing", "mismatch", "fields-missing"):
        path = ROOT / ("show-" + case) / "project.json"
        if case == "fields-missing":
            path = ROOT / "show-missing" / "fields-missing.json"
        data = project(case)
        if check:
            if not path.is_file() or data != path.read_bytes():
                sys.exit(f"Stale fixture {path}")
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)


if __name__ == "__main__":
    main()
