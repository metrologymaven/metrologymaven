#!/usr/bin/env python3
"""Fixtures of UNC.ORS.RUN: three small suites and what a run of them has to give.

    python fixtures/ors/run/make_fixtures.py [--check]

Every case is synthetic (CC-BY-4.0). Its command `sim.give_answer@1` exists only in tests and returns
what the input says. The expected outcomes are worked out here with exact fractions, without
crates/fid-ors. Standard library only.
"""

import hashlib
import json
import struct
import sys
from fractions import Fraction
from pathlib import Path

HERE = Path(__file__).resolve().parent
TRACE = HERE.parent / "trace"
UNSUPPORTED = "dmt:iso/flatness/none@1"
SUPPORTED = "dmt:asme/flatness/none@1"
KIND = {"m": "length", "rad": "angle", "1": "dimensionless"}
SI = {"m": (1, "m"), "mm": (1000, "m"), "rad": (1, "rad"), "1": (1, "1")}


def hx(x):
    return "0x" + struct.pack(">d", x).hex()


def jcs(v):
    return json.dumps(v, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def sha(text):
    return "sha256:" + hashlib.sha256(text.encode()).hexdigest()


class Suites:
    def __init__(self):
        self.files, self.cases, self.outcomes = {}, {}, []

    def case(self, suite, name, expected, params, read, verdict, detail=None, row=None):
        """`expected`: an outcome, or [(name, value, unit, uncertainty, tolerance)]."""
        doc = {"command": "sim.give_answer@1", "params": params, "read": read, "schema": "ors-call/v1"}
        text = jcs(doc)
        numbers = expected if isinstance(expected, list) else [("value", 1.0, "1", 0.0, 0.0)]
        self.files[f"mini/{suite}/inputs/{sha(text)[7:]}"] = text
        cid = f"ors:{suite}/{name}"
        case = {
            "schema": "ors-case/v1",
            "case": cid,
            "dataset": {
                "schema": "rdl-dataset/v1", "id": f"rdl:O/sim.give_answer.mini/{suite}-{name.replace(chr(46), chr(45))}/0001", "tier": "O",
                "aim": "sim.give_answer.mini",
                "inputs": [{"digest": sha(text), "unit": "m", "role": "call"}],
                "reference": {"precision_digits": 17, "outputs": [
                    {"name": n, "kind": KIND[SI[u][1]], "value_hex": hx(v / SI[u][0]), "test_uncertainty_hex": hx(du)}
                    for n, v, u, du, _ in numbers]},
                "cross_check": [], "provenance": {"source": "Synthetic case for the tests of the suite runner."},
                "licence": "CC-BY-4.0", "visibility": "public",
            },
            "dialect": "none", "citations": "none", "basis": "closed_form_math",
            "review": {"authors": ["case-author-a"], "reviewers": [], "status": "draft"},
        }
        if row:
            del case["basis"]
            case.update(dialect="ISO_GPS", dmt_row=row,
                        citations=[{"designator": "synthetic", "edition": "1", "clause": "99.1"}],
                        review={"authors": ["case-author-a"], "reviewers": ["reviewer-one", "reviewer-two"],
                                "status": "reviewed"})
        if not isinstance(expected, list):
            case["expected"] = {"outcome": expected}
        elif len(expected) == 1:
            _, v, u, _, t = expected[0]
            case["expected"] = {"value_hex": hx(v), "unit": u}
            case["acceptance_tolerance"] = {"value_hex": hx(t), "unit": u}
        else:
            case["expected"] = [{"name": n, "unit": u, "value_hex": hx(v)} for n, v, u, _, _ in expected]
            case["acceptance_tolerance"] = [{"name": n, "unit": u, "value_hex": hx(t)} for n, _, u, _, t in expected]
        self.cases.setdefault(suite, {})[cid] = case
        self.outcomes.append({"case": cid, "suite": f"ors-{suite}@1.0.0", "verdict": verdict, "detail": detail,
                              "command": None if verdict == "not_applicable" else doc["command"]})
        if verdict in ("passed", "failed") and isinstance(expected, list):
            # The verdict given by hand is the one that exact numbers give.
            answers = params["answer"]
            fits = all(abs(Fraction(answers[n]) - Fraction(v) / SI[u][0]) + Fraction(du) <= Fraction(t) / SI[u][0]
                       for n, v, u, du, t in expected)
            assert fits == (verdict == "passed"), cid


def values(**units):
    return {"values": {n: {"path": ["answer", n], "unit": u} for n, u in units.items()}}


def build():
    s = Suites()
    um = 1e-6
    # Numbers. The first is stated in mm and answered in m.
    s.case("mini-a", "length.001", [("value", 25.0, "mm", 1e-12, 0.001)], {"answer": {"value": 0.0250005}},
           values(value="m"), "passed")
    # The deviation is within the tolerance, and with the uncertainty of the reference it is not.
    s.case("mini-a", "length.002", [("value", 0.5, "m", 0.2 * um, um)], {"answer": {"value": 0.5000009}},
           values(value="m"), "failed")
    s.case("mini-a", "pose.001", [("t_x", 0.25, "m", 0.0, 1e-9), ("r_z", 0.5, "rad", 0.0, 1e-9)],
           {"answer": {"t_x": 0.25, "r_z": 0.5}}, values(t_x="m", r_z="rad"), "passed")
    outcome = {"outcome": ["answer", "outcome"]}
    s.case("mini-b", "flatness.001", "CONFORMS", {"answer": {"outcome": "CONFORMS"}}, outcome, "passed", row=SUPPORTED)
    s.case("mini-b", "flatness.002", "CONFORMS", {"answer": {"outcome": "INDETERMINATE"}}, outcome, "failed",
           row=SUPPORTED)
    # The answer would be right, but the row says that it is not supported.
    s.case("mini-b", "flatness.003", "CONFORMS", {"answer": {"outcome": "CONFORMS"}}, outcome, "not_applicable",
           row=UNSUPPORTED)
    s.case("mini-c", "angle.001", [("value", 0.5, "rad", 1e-12, 1e-6)], {"answer": {"value": 0.5}}, values(value="rad"),
           "passed")
    s.case("mini-c", "refused.001", [("value", 0.5, "1", 0.0, 1.0)], {"refuse": True}, values(value="1"), "error",
           "precondition/false")
    dmt = (TRACE / "dmt_stub.digest").read_text().strip()
    for suite, cases in s.cases.items():
        manifest = {"schema": "ors-suite/v1", "name": f"ors-{suite}", "version": "1.0.0", "licence": "CC-BY-4.0",
                    "dmt_digest": dmt, "cases": sorted(cases),
                    "changelog": [{"version": "1.0.0", "cases": [], "reason": "Synthetic cases for the runner."}]}
        s.files[f"mini/{suite}/suite.json"] = jcs(manifest)
        for cid, case in cases.items():
            s.files[f"mini/{suite}/cases/{cid.split('/')[1]}.json"] = jcs(case)
    s.outcomes.sort(key=lambda o: (o["suite"], o["case"]))
    assert len(s.outcomes) == 8
    # The shard of a case, for the test of the rule.
    shards = {o["case"]: int.from_bytes(hashlib.sha256(o["case"].encode()).digest()[:8], "big") % 3 for o in s.outcomes}
    s.files["expected_outcomes.json"] = json.dumps({"outcomes": s.outcomes, "shard_of_3": shards}, indent=1,
                                                   sort_keys=True) + "\n"
    return s.files


def main():
    files, stale = build(), []
    have = {str(p.relative_to(HERE)) for p in (HERE / "mini").rglob("*") if p.is_file()}
    if "--check" in sys.argv[1:]:
        stale = [n for n, t in files.items() if not (HERE / n).is_file() or (HERE / n).read_bytes() != t.encode()]
        stale += sorted(have - set(files))
        print("stale: " + ", ".join(stale) if stale else "ok")
        return int(bool(stale))
    for name in have - set(files):
        (HERE / name).unlink()
    for name, text in files.items():
        (HERE / name).parent.mkdir(parents=True, exist_ok=True)
        (HERE / name).write_bytes(text.encode())
    print("written")
    return 0


if __name__ == "__main__":
    sys.exit(main())
