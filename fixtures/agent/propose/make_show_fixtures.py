#!/usr/bin/env python3
"""Fixtures of AGENT.PROPOSE.SHOW, written with the reference of make_impact_fixtures.py and without the crate.

show-complete/   a brief at the head of agent/s1 that claims what the branch changes (AC-1, AC-5)
show-stale/      the same with a command after the brief (AC-2)
show-missing/    no brief (AC-3)
show-mismatch/   the brief claims C3, and the branch changes C1 only (AC-4)
show-replaced/   an old brief, a command, and a new brief at the head: the new one is current
show-fields/     a stored brief that the schema of today refuses, with a command after it

Each folder has project.json (as for the impact, and `attached`, what the attach entries hold) and show.json, the
canonical result. Usage: make_show_fixtures.py [--check]. Licence: CC0-1.0.
"""
import json
import sys
from pathlib import Path

import make_impact_fixtures as ref

HERE = Path(__file__).resolve().parent
BRANCH = "agent/s1"
ref.REG_CLASSES["agent.attach_brief@1"] = "W1"
C1, C2, C3 = ref.C1, ref.C2, ref.C3


def brief(claims, **changes):
    b = json.loads((HERE / "brief-valid.json").read_bytes())
    return {**b, "claimed_characteristics": claims, **changes}


class Proposal:
    """A branch on which the agent measures again and attaches briefs."""

    def __init__(self):
        self.p, self.attached = ref.Project(), []
        ref.base_main(self.p)
        self.p.branch(BRANCH, 3)
        self.last = 3

    def add(self, command, outputs=()):
        seq = len(self.p.rows) + 1
        self.p.add(seq, BRANCH, "agent", "command", command, self.last, outputs)
        self.last = seq
        return seq

    def measure(self, *records):
        self.add("gdt.eval_flatness", [(i, self.p.put(ref.record(*r))) for i, r in records])

    def attach(self, b):
        bound = self.p.hashes[self.last]
        self.attached.append({"seq": self.add("agent.attach_brief"), "bound_head": bound, "brief": b})

    def files(self, name, verdict, fields=()):
        project = {**self.p.to_json(), "attached": self.attached}
        impact = ref.impact(project, BRANCH)
        shown = self.attached[-1]["brief"] if self.attached and verdict != "fields_missing" else None
        mismatches = []
        if shown:
            claimed = set(shown["claimed_characteristics"])
            changed = {c["id"] for c in impact["characteristics"]}
            mismatches = [{"id": i, "kind": "claimed_not_changed"} for i in sorted(claimed - changed)]
            mismatches += [{"id": i, "kind": "changed_not_claimed"} for i in sorted(changed - claimed)]
        result = {"brief": shown, "fields": list(fields), "impact": impact, "mismatches": mismatches, "verdict": verdict}
        return {f"{name}/project.json": ref.dump(project), f"{name}/show.json": ref.cbytes(result)}


WORSE = (C1, ("C1", "NONCONFORMS", "UEC-2", 3.75e-5))
OTHER = (C2, ("C2", "CONFORMS", "UEC-2", 2.625e-5))


def build():
    files = {}
    p = Proposal()
    p.measure(WORSE, OTHER)
    p.attach(brief([C1, C2]))
    files |= p.files("show-complete", "complete")
    p.add("report.add_note")
    files |= p.files("show-stale", "stale")
    p.attach(brief([C2, C1], goal="The note is part of it now."))
    files |= p.files("show-replaced", "complete")

    p = Proposal()
    p.measure(WORSE)
    files |= p.files("show-missing", "brief_missing")
    p.attach(brief([C3]))
    files |= p.files("show-mismatch", "complete")
    assert json.loads(files["show-mismatch/show.json"])["mismatches"] == [
        {"id": C3, "kind": "claimed_not_changed"}, {"id": C1, "kind": "changed_not_claimed"}]

    p = Proposal()
    p.measure(WORSE)
    p.attach(brief([C1], confidence=0.8, goal=""))
    p.add("report.add_note")
    files |= p.files("show-fields", "fields_missing", ["confidence", "goal"])
    return files


def main():
    stale = []
    for name, data in build().items():
        path = HERE / name
        if "--check" in sys.argv[1:]:
            stale += [] if path.exists() and path.read_bytes() == data else [name]
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
    if stale:
        sys.exit("stale: " + ", ".join(stale))


if __name__ == "__main__":
    main()
