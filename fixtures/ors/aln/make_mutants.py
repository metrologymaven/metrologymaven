#!/usr/bin/env python3
"""Faults on purpose for the exact alignment cases (UNC.ORS.ALN.EXACT AC-H2, UNC.ORS.RUN AC-H2, AC-H3).

    python fixtures/ors/aln/make_mutants.py [--check]

Writes exact/mutants.json: what tools/rdl/align_oracle.py answers to each case, and for each fault and
command what a solver with that fault answers (null if it finds no solution) and which cases then fail,
by comparing with 130 digits here. CC-BY-4.0. Standard library only.
"""

import json
import struct
import sys
from decimal import Decimal, localcontext
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[2] / "tools" / "rdl"))

import align_oracle as oracle  # noqa: E402

SUITE = HERE / "exact" / "suite"
NAMES = ("t_x", "t_y", "t_z", "r_x", "r_y", "r_z")


def number(text):
    return struct.unpack(">d", bytes.fromhex(text.removeprefix("0x")))[0]


def load():
    """Per case: its name, the input and the case document."""
    out = []
    for path in sorted((SUITE / "cases").glob("*.json")):
        case = json.loads(path.read_bytes())
        digest = case["dataset"]["inputs"][0]["digest"].removeprefix("sha256:")
        out.append((path.stem, json.loads((SUITE / "inputs" / digest).read_bytes()), case))
    return out


CASES = load()


def fails(case, values):
    """Whether six values are outside the tolerance of the case."""
    pairs = zip(NAMES, case["expected"], case["acceptance_tolerance"])
    return any(abs(values[n] - Decimal(number(e["value_hex"]))) > Decimal(number(t["value_hex"])) for n, e, t in pairs)


def decimals(points):
    return [{**p, **{k: [Decimal(x) for x in p[k]] for k in ("measured", "nominal")},
             "held": [[Decimal(x) for x in d] for d in p["held"]]} for p in points]


def best_fit(doc):
    """What a solver does that takes every point as held in all directions."""
    rows, shift = oracle.pairs(decimals(doc["points"]))
    return dict(zip(NAMES, shift + oracle.vector_of(rows)))


def result(rows, shift, vector=None):
    return dict(zip(NAMES, list(shift) + list(vector if vector is not None else oracle.vector_of(rows))))


def with_points(doc, change):
    doc = json.loads(json.dumps(doc))
    change(doc["points"])
    return doc


def solved(doc):
    _, rows, shift = oracle.solution(doc)
    return rows, shift


def sign_flip(doc):
    rows, shift = solved(doc)
    return result(rows, shift, [-x for x in oracle.vector_of(rows)])


def transposed(doc):
    rows, shift = solved(doc)
    return result([list(c) for c in zip(*rows)], shift)


def degrees(doc):
    rows, shift = solved(doc)
    return result(rows, shift, [x * 180 / Decimal("3.14159265358979323846") for x in oracle.vector_of(rows)])


def datum_order(doc):
    """Primary and secondary are taken the wrong way round: the frame is built from the line first."""
    points = decimals(doc["points"])
    of = {g: [p["measured"] for p in points if p["group"] == g] for g in ("primary", "secondary", "tertiary")}
    a, b, c = of["primary"]
    z = oracle.unit(oracle.cross(oracle.sub(b, a), oracle.sub(c, a)))
    x = oracle.unit(oracle.sub(of["secondary"][1], of["secondary"][0]))
    y = oracle.unit(oracle.cross(z, x))
    z = oracle.cross(x, y)
    s = of["secondary"][0]
    if doc["command"] == "align.run_321@1":
        return result([x, y, z], [-oracle.dot(x, of["tertiary"][0]), -oracle.dot(y, s), -oracle.dot(z, a)])
    # Held points: the groups change their directions.
    swapped = {"primary": "secondary", "secondary": "primary"}

    def change(ps):
        held = {p["group"]: p["held"] for p in ps}
        for p in ps:
            p["held"] = held[swapped.get(p["group"], p["group"])]
    return result(*solved(with_points(doc, change)))


def swapped_points(doc):
    def change(ps):
        ps[0]["measured"], ps[1]["measured"] = ps[1]["measured"], ps[0]["measured"]
    return result(*solved(with_points(doc, change)))


ALL = ("run_321", "run_321_iterative", "run_rps", "run_rps_vector", "run_point_pairs")
LOCKED = ("run_321", "run_321_iterative", "run_rps", "run_rps_vector")
MUTANTS = {
    "rotation vector with the other sign": (sign_flip, ALL),
    "matrix transposed": (transposed, ALL),
    "degrees for radians": (degrees, ALL),
    "wrong datum order": (datum_order, ("run_321", "run_321_iterative")),
    "two points swapped": (swapped_points, ("run_rps", "run_rps_vector", "run_point_pairs")),
    "locks ignored": (best_fit, LOCKED),
}


def build():
    with localcontext() as context:
        context.prec = oracle.PRECISION
        text = lambda values: {n: format(Decimal(v), ".59e") for n, v in values.items()}  # noqa: E731
        good = {name: text(oracle.outputs(doc)) for name, doc, _ in CASES}
        mutants = []
        for fault, (mutant, aims) in MUTANTS.items():
            for aim in aims:
                answers, failed = {}, []
                for name, doc, case in CASES:
                    if name.split(".")[0] != aim:
                        continue
                    try:
                        values = mutant(doc)
                        answers[name] = text(values)
                        wrong = fails(case, {n: Decimal(v) for n, v in answers[name].items()})
                    except oracle.OracleError:
                        answers[name], wrong = None, True
                    if wrong:
                        failed.append(name)
                mutants.append({"aim": aim, "answers": answers, "fails": failed, "fault": fault})
    return json.dumps({"mutants": mutants, "oracle": good}, indent=1, sort_keys=True) + "\n"


def main():
    path, data = HERE / "exact" / "mutants.json", build().encode()
    if "--check" in sys.argv[1:]:
        fresh = path.is_file() and path.read_bytes() == data
        print("ok" if fresh else f"stale: {path.name}")
        return int(not fresh)
    path.write_bytes(data)
    print("written")
    return 0


if __name__ == "__main__":
    sys.exit(main())
