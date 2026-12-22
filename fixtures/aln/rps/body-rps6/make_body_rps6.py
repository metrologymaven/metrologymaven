#!/usr/bin/env python3
"""Reference points for spec node ALN.RPS.LOCK (project-generated, CC-BY-4.0, seed 9): writes body.json.

A body panel of 1.2 x 0.8 m, curved in both directions, with five reference points: a hole locked in X and
Y, a slot locked in Y and three surface points locked in Z, six independent locks. The measured points are
the nominal points taken back by a planted pose (12 degrees about (1, -2, 5), then a shift), computed with
50 digits, so the pose is known. In the unlocked directions each point is moved by up to 5 mm first: an
exact solution must not care.

`noisy` has 0.05 mm of Gaussian noise on every measured coordinate and eight locks: the hole also in Z
and the slot also in Z. Lengths are metres. Nothing here runs the Rust code.

  python fixtures/aln/rps/body-rps6/make_body_rps6.py [--check]
"""
import json
import random
import sys
from decimal import Decimal as D, getcontext
from pathlib import Path

getcontext().prec = 50
OUT = Path(__file__).resolve().with_name("body.json")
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


def panel(x, y):
    """A point of the panel: a shallow bowl, rounded to a micrometre as a drawing states it."""
    z = D("0.08") * (D(x) - D("0.6")) ** 2 + D("0.05") * (D(y) - D("0.4")) ** 2 + D("0.35")
    return [D(x), D(y), z.quantize(D("0.000001"))]


R, T = rotation((1, -2, 5), "12"), [D("0.35"), D("-0.8"), D("0.15")]
POINTS = [("hole", panel("0.1", "0.1"), "xy"), ("slot", panel("1.1", "0.12"), "y"), ("surface_1", panel("0.15", "0.7"), "z"),
          ("surface_2", panel("1.05", "0.68"), "z"), ("surface_3", panel("0.6", "0.05"), "z")]
MORE = {"hole": "xyz", "slot": "yz"}


def back(p):
    return [sum(R[i][k] * (p[i] - T[i]) for i in range(3)) for k in range(3)]


def main():
    rng = random.Random(9)
    floats = lambda v: [float(x) for x in v]
    exact, noisy = [], []
    for name, nominal, locks in POINTS:
        shifted = [x + (D(0) if a in locks else D(repr(round(rng.uniform(-5e-3, 5e-3), 6)))) for x, a in zip(nominal, "xyz")]
        exact.append({"name": name, "measured": floats(back(shifted)), "nominal": floats(nominal), "locks": list(locks)})
        measured = [float(x) + rng.gauss(0, 5e-5) for x in back(nominal)]
        noisy.append({"name": name, "measured": measured, "nominal": floats(nominal), "locks": list(MORE.get(name, locks))})
    corners = [panel(x, y) for x in ("0", "1.2") for y in ("0", "0.8")]
    doc = {"pose": {"r": [floats(row) for row in R], "t": floats(T)}, "corners": [floats(p) for p in corners],
           "corners_measured": [floats(back(p)) for p in corners], "exact": exact, "noisy": noisy}
    text = json.dumps(doc, indent=1) + "\n"
    if "--check" in sys.argv:
        sys.exit(0 if OUT.read_text() == text else "body.json is stale")
    OUT.write_text(text)


main()
