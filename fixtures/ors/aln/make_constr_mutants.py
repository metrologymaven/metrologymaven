#!/usr/bin/env python3
"""Faults on purpose for the constrained best-fit cases (UNC.ORS.ALN.CONSTR AC-H2).

    python fixtures/ors/aln/make_constr_mutants.py [--check]

Writes constr/mutants.json: per fault what a solver with that fault answers to each case it applies to,
and which cases then fail, by comparing with 110 digits. CC-BY-4.0. Standard library only.
"""

import json
import struct
import sys
from decimal import Decimal, localcontext
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[2] / "tools" / "rdl"))

import constr_oracle as oracle  # noqa: E402
from align_oracle import ONE, ZERO, move, rotation_of  # noqa: E402

SUITE = HERE / "constr" / "suite"


def number(text):
    return struct.unpack(">d", bytes.fromhex(text.removeprefix("0x")))[0]


def cases():
    out = []
    for path in sorted((SUITE / "cases").glob("run_bestfit_constrained.*.json")):
        case = json.loads(path.read_bytes())
        digest = case["dataset"]["inputs"][0]["digest"].removeprefix("sha256:")
        out.append((path.stem, case, json.loads((SUITE / "inputs" / digest).read_bytes())))
    return out


def fails(case, values):
    rows = zip(oracle.NAMES, case["expected"], case["acceptance_tolerance"])
    return any(abs(values[n] - Decimal(number(e["value_hex"]))) > Decimal(number(t["value_hex"])) for n, e, t in rows)


def ignored(doc):
    """The locks are ignored."""
    return oracle.outputs(doc, locks=[])


def posed(doc, values):
    """The pose with these parameters."""
    start, (fr, ft) = oracle.rigid(doc["start"]), oracle.rigid(doc["lock_frame"])
    turn = [[ONE if i == j else ZERO for j in range(3)] for i in range(3)]
    for i, name in enumerate(oracle.LOCKS[3:]):
        turn = oracle.product(rotation_of([values["d_" + name] if i == j else ZERO for j in range(3)]), turn)
    back = oracle.transposed(fr)
    # F P F^-1 S, applied to the matrix and to the shift.
    rows = oracle.product(oracle.product(oracle.product(fr, turn), back), start[0])
    inside = move(back, oracle.ORIGIN, oracle.sub(start[1], ft))
    return rows, move(fr, ft, move(turn, [values["d_" + n] for n in oracle.LOCKS[:3]], inside))


def afterwards(doc):
    """The best fit without locks, and then the locked parameters are set to 0."""
    values = ignored(doc)
    values.update({"d_" + name: ZERO for name in doc["locks"]})
    rows, shift = posed(doc, values)
    problem, total = oracle.problem_of(doc)
    return oracle.answer(problem, total, rows, shift, oracle.rigid(doc["start"]), oracle.rigid(doc["lock_frame"]),
                         doc["locks"])


def other_axis(doc):
    """The locks are on the next axis."""
    after = dict(zip(("tx", "ty", "tz", "rx", "ry", "rz"), ("ty", "tz", "tx", "ry", "rz", "rx")))
    return oracle.outputs(doc, locks=[after[name] for name in doc["locks"]])


def nominal_axes(doc):
    """The locks are along the axes of the nominal frame, through the same point."""
    frame = {**doc["lock_frame"], "rotation_vector": ["0", "0", "0"]}
    return oracle.outputs({**doc, "lock_frame": frame})


def no_root(doc):
    """The weights multiply the residuals and not their squares."""
    return oracle.outputs(doc, power=2)


def no_weights(doc):
    """Every face counts the same."""
    return oracle.outputs({**doc, "faces": [{**face, "weight": "1"} for face in doc["faces"]]})


LOCKED = ("all_rotations", "one_rotation", "one_translation", "translation_plane")
MUTANTS = {
    "lock ignored": (ignored, LOCKED),
    "lock applied after the fit": (afterwards, LOCKED),
    # Turning the axes changes nothing where all three turns are locked.
    "lock on the wrong axis": (other_axis, LOCKED[1:]),
    "lock along the nominal axes": (nominal_axes, LOCKED[1:]),
    "weights without square root": (no_root, ("weighted_regions",)),
    "weights ignored": (no_weights, ("weighted_regions",)),
}


def build():
    mutants = []
    with localcontext() as context:
        context.prec = oracle.PRECISION
        every = {name.split(".")[1]: (name, case, doc) for name, case, doc in cases()}
        for fault, (mutant, names) in MUTANTS.items():
            answers, failed = {}, []
            for short in names:
                name, case, doc = every[short]
                values = mutant(doc)
                answers[name] = oracle.text(values)
                if fails(case, values):
                    failed.append(name)
            mutants.append({"answers": answers, "fails": failed, "fault": fault})
    return json.dumps({"mutants": mutants}, indent=1, sort_keys=True) + "\n"


def main():
    path, data = HERE / "constr" / "mutants.json", build().encode()
    if "--check" in sys.argv[1:]:
        fresh = path.is_file() and path.read_bytes() == data
        print("ok" if fresh else f"stale: {path.name}")
        return int(not fresh)
    path.write_bytes(data)
    print("written")
    return 0


if __name__ == "__main__":
    sys.exit(main())
