#!/usr/bin/env python3
"""Writes straight_lines_planted.json, the fixture of GDT.FORM.STRAIGHT.LINEEL (AC-1, AC-2).

A plate, turned and moved in space, with five line elements 2 mm apart. The exact axes are
d = (2, 1, -2)/3 along the elements, n = (1, 2, 2)/3 across them and h = (2, -2, 1)/3 upwards.

Each element is a straight line at a small slope of its own, with a planted zone of width w around it:
two points on one side of the zone and one on the other side between them, and the rest strictly
inside. That proves the least width without a solver. Any strip that holds the element holds the
triangle of those three points, and no strip that holds a triangle is narrower than its shortest
altitude, which is the one onto its longest side: here the side between the two points, so w.

Points lie up to 0.02 mm beside the plane of their element. In element 5 one point is on the plane and
the others are 0.15 mm beside it, so a narrower band keeps only that one (AC-2).

Positions are exact rationals, rounded once. Seeded and project-generated; CC0-1.0.

Run with --check to compare with the committed file.
"""

import json
import pathlib
import random
import sys
from fractions import Fraction as F

OUT = pathlib.Path(__file__).resolve().parent / "straight_lines_planted.json"
D = [F(2, 3), F(1, 3), F(-2, 3)]
N = [F(1, 3), F(2, 3), F(2, 3)]
H = [F(2, 3), F(-2, 3), F(1, 3)]
ORIGIN = [F(3, 10), F(-1, 5), F(3, 20)]
SPACING = F(2, 1000)
WIDTHS = {1: F(2, 10**6), 2: F(2, 10**6), 3: F(6, 10**6), 4: F(2, 10**6), 5: F(2, 10**6)}
POINTS = 30


def unit(m):
    """Cosine and sine of a small angle, about 2/m, whose squares add up to exactly 1."""
    return F(m * m - 1, m * m + 1), F(2 * m, m * m + 1)


def element(k, rng):
    w = WIDTHS[k]
    slope = unit(600 + 100 * k)
    side = 1 if k % 2 else -1
    places = [(F(-40, 1000), side * w / 2), (F(45, 1000), side * w / 2), (F(k, 1000), -side * w / 2)]
    for _ in range(POINTS - 3):
        places.append((F(rng.randrange(-50000, 50001), 10**6), w * F(rng.randrange(-450, 451), 1000)))
    out = []
    for i, (along, up) in enumerate(places):
        if k == 5:
            beside = F(0) if i == 4 else F(rng.choice([-1, 1]) * 15, 10**5)
        else:
            beside = F(rng.randrange(-20, 21), 10**6)
        x = along * slope[0] - up * slope[1]
        y = along * slope[1] + up * slope[0] + F(k, 10**5)
        across = k * SPACING + beside
        out.append([float(ORIGIN[c] + x * D[c] + across * N[c] + y * H[c]) for c in range(3)])
    return out


def build():
    rng = random.Random(5703)
    points, owner = [], []
    for k in sorted(WIDTHS):
        points += element(k, rng)
        owner += [k] * POINTS
    contacts = {str(k): [(k - 1) * POINTS + j for j in range(3)] for k in WIDTHS}
    order = list(range(len(points)))
    rng.shuffle(order)
    place = {old: new for new, old in enumerate(order)}
    return {
        "id": "gdt/form/straight_lines_planted",
        "license": "CC0-1.0",
        "origin": [float(v) for v in ORIGIN],
        "plane_normal": [float(v) for v in N],
        "line_direction": [float(v) for v in D],
        "spacing": float(SPACING),
        "elements": [
            {"index": k, "width_m": float(WIDTHS[k]), "contacts": sorted(place[i] for i in contacts[str(k)]),
             "points": sorted(place[i] for i in range(len(points)) if owner[i] == k)}
            for k in sorted(WIDTHS)
        ],
        "points": [points[i] for i in order],
    }


def text():
    doc = build()
    rows = ",\n".join("    " + json.dumps(p) for p in doc.pop("points"))
    elements = ",\n".join("    " + json.dumps(e) for e in doc.pop("elements"))
    head = ",\n".join(f"  {json.dumps(k)}: {json.dumps(v)}" for k, v in doc.items())
    return f'{{\n{head},\n  "elements": [\n{elements}\n  ],\n  "points": [\n{rows}\n  ]\n}}\n'


if __name__ == "__main__":
    if "--check" in sys.argv:
        if OUT.read_text(encoding="utf-8") != text():
            sys.exit(f"{OUT.name} differs from its generator")
        print(f"{OUT.name}: ok")
    else:
        OUT.write_text(text(), encoding="utf-8", newline="\n")
