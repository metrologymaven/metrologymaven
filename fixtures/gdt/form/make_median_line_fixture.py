#!/usr/bin/env python3
"""Writes median_line_bowed.json, the fixture of GDT.FORM.STRAIGHT.DERIVED (AC-1, AC-2).

Twenty points of a median line 100 mm long, on a circular bow that rises 0.010 mm, turned and moved in
space. The exact axes are d = (2, 1, -2)/3 along the line and h = (2, -2, 1)/3, the way it bows. The two
ends and the top of the bow are points of the line, and the top is point 8, not halfway in the list.

The least cylinder has a diameter of exactly the rise. It is enough: the cylinder about the line halfway
between the chord and the top holds every point, since the bow lies between the two. And no cylinder is
thinner: it would hold the triangle of the two ends and the top. A cylinder of diameter D meets the plane
of the triangle in a strip of width D or in an ellipse within such a strip, and no strip that holds a
triangle is narrower than its shortest altitude, here the rise.

The places along the line are exact rationals and the heights have 60 digits, rounded once at the end.
Seeded and project-generated; CC0-1.0.

Run with --check to compare with the committed file.
"""

import json
import pathlib
import random
import sys
from decimal import Decimal, getcontext
from fractions import Fraction as F

getcontext().prec = 60
OUT = pathlib.Path(__file__).resolve().parent / "median_line_bowed.json"
D = [F(2, 3), F(1, 3), F(-2, 3)]
H = [F(2, 3), F(-2, 3), F(1, 3)]
MIDDLE = [F(1, 5), F(-3, 10), F(1, 4)]
HALF = F(50, 1000)
RISE = F(1, 10**5)
TOP = 8


def height(x):
    """Height of the bow above its chord at the place x: 0 at both ends, RISE at 0."""
    radius = (HALF * HALF + RISE * RISE) / (2 * RISE)
    square = radius * radius - x * x
    root = (Decimal(square.numerator) / Decimal(square.denominator)).sqrt()
    return F(root) - radius + RISE


def build():
    rng = random.Random(5704)
    left = sorted(rng.sample(range(-48000, -2000), TOP - 1))
    right = sorted(rng.sample(range(2000, 48000), 19 - TOP - 1))
    places = [-HALF] + [F(x, 10**6) for x in left] + [F(0)] + [F(x, 10**6) for x in right] + [HALF]
    points = [[float(MIDDLE[c] + x * D[c] + height(x) * H[c]) for c in range(3)] for x in places]
    return {
        "id": "gdt/form/median_line_bowed",
        "license": "CC0-1.0",
        "diameter_m": float(RISE),
        "contacts": [0, TOP, 19],
        "direction": [float(v) for v in D],
        "points": points,
    }


def text():
    doc = build()
    rows = ",\n".join("    " + json.dumps(p) for p in doc.pop("points"))
    head = ",\n".join(f"  {json.dumps(k)}: {json.dumps(v)}" for k, v in doc.items())
    return f'{{\n{head},\n  "points": [\n{rows}\n  ]\n}}\n'


if __name__ == "__main__":
    if "--check" in sys.argv:
        if OUT.read_text(encoding="utf-8") != text():
            sys.exit(f"{OUT.name} differs from its generator")
        print(f"{OUT.name}: ok")
    else:
        OUT.write_text(text(), encoding="utf-8", newline="\n")
