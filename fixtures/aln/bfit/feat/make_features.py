#!/usr/bin/env python3
"""Reference sets of spec node ALN.BFIT.FEAT.SOLVE (project-generated, CC0-1.0, seed 11).

`block_holes.json`: a plane, four circles and a cylinder of a block. The measured side is the nominal side
taken back by a planted pose of 3 mm and 2 degrees, computed with 50 digits, so the best fit is that pose.
`noisy` is the same set with 5 um of Gaussian noise on every measured position (seed 11).
`plate_2d.json`: three circles in the xy plane and a planted move in that plane, with noise-free features.
Lengths are metres. Nothing here runs the Rust code.

  python fixtures/aln/bfit/feat/make_features.py [--check]
"""
import json
import random
import sys
from decimal import Decimal as D, getcontext
from pathlib import Path

getcontext().prec = 50
HERE = Path(__file__).resolve().parent
PI = D("3.14159265358979323846264338327950288419716939937510582097494459")


def sincos(x):
    s, c, term, k = D(0), D(0), D(1), 0
    while abs(term) > D(10) ** -48 or k < 4:
        if k % 2 == 0:
            c += term if k % 4 == 0 else -term
        else:
            s += term if k % 4 == 1 else -term
        k += 1
        term = term * x / k
    return s, c


def rotation(axis, degrees):
    n = sum(D(a) * D(a) for a in axis).sqrt()
    x, y, z = (D(a) / n for a in axis)
    s, c = sincos(PI * D(degrees) / 180)
    k = 1 - c
    return [[c + x * x * k, x * y * k - z * s, x * z * k + y * s],
            [y * x * k + z * s, c + y * y * k, y * z * k - x * s],
            [z * x * k - y * s, z * y * k + x * s, c + z * z * k]]


def back(r, v):
    return [sum(r[i][k] * v[i] for i in range(3)) for k in range(3)]


POSITIONS = {"plane": "centroid", "circle": "centre", "cylinder": "point"}
DIRECTIONS = {"plane": "normal", "circle": "normal", "cylinder": "axis"}


def document(nominals, r, t, noise):
    def measured(n, rng):
        kind = n["type"]
        place = back(r, [D(a) - D(b) for a, b in zip(n["position"], t)])
        out = {POSITIONS[kind]: [float(x) + (rng.gauss(0, noise) if rng else 0.0) for x in place],
               DIRECTIONS[kind]: [float(x) for x in back(r, [D(x) for x in n["direction"]])]}
        if "diameter" in n:
            out["diameter"] = float(n["diameter"])
        return out

    def nominal(n):
        kind = n["type"]
        place = "point" if kind == "plane" else POSITIONS[kind]
        out = {place: [float(x) for x in n["position"]], DIRECTIONS[kind]: [float(x) for x in n["direction"]]}
        for k in ("diameter", "length"):
            if k in n:
                out[k] = float(n[k])
        return out

    rng = random.Random(11)
    pairs = lambda g: [{"type": n["type"], "measured": measured(n, g), "nominal": nominal(n)} for n in nominals]
    doc = {"pose": {"r": [[float(x) for x in row] for row in r], "t": [float(x) for x in t]}, "pairs": pairs(None)}
    if noise:
        doc["noisy"] = pairs(rng)
    return json.dumps(doc, indent=1) + "\n"


def feature(kind, position, direction, **sizes):
    return {"type": kind, "position": position, "direction": direction, **sizes}


Z = ("0", "0", "1")
BLOCK = [
    feature("plane", ("0.05", "0.03", "0.04"), Z),
    feature("circle", ("0.01", "0.01", "0.04"), Z, diameter="0.008"),
    feature("circle", ("0.09", "0.01", "0.04"), Z, diameter="0.008"),
    feature("circle", ("0.09", "0.05", "0.04"), Z, diameter="0.008"),
    feature("circle", ("0.01", "0.05", "0.04"), Z, diameter="0.01"),
    feature("cylinder", ("0.05", "0", "0.02"), ("0", "1", "0"), diameter="0.02", length="0.06"),
]
PLATE = [feature("circle", p, Z, diameter="0.012") for p in (("0", "0", "0"), ("0.2", "0", "0"), ("0.05", "0.12", "0"))]
FILES = {
    "block_holes.json": document(BLOCK, rotation((1, 2, 2), "2"), [D("0.002"), D("-0.001"), D("0.002")], 5e-6),
    "plate_2d.json": document(PLATE, rotation((0, 0, 1), "7"), [D("0.004"), D("-0.003"), D(0)], 0),
}
if __name__ == "__main__":
    for name, text in FILES.items():
        if "--check" in sys.argv:
            if (HERE / name).read_text() != text:
                sys.exit(f"{name} is stale")
        else:
            (HERE / name).write_text(text)
