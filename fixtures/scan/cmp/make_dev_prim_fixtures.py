#!/usr/bin/env python3
"""Independent reference for SCAN.CMP.DEV.PRIM (CC0); writes dev_sphere.tsv, dev_cube_edges.tsv
and dev_open_plate.tsv.

Stdlib only. Shares no code with the Rust crates: no projection, no pseudo-normal rule, only
the closed forms of a sphere, a cube and a square. Every expected value is computed exactly
(fractions of the binary64 coordinates, one square root at 60 digits) and rounded once.

- dev_sphere: sphere of radius 50 mm about the origin. The deviation is |p| - r.
- dev_cube_edges: cube [-10 mm, 10 mm]^3. With e_k = |p_k| - h: inside or on the surface the
  deviation is the largest e_k. Outside, the closest point moves by e_k on every axis with
  e_k >= 0, so `shortest` is the root of the sum of their squares. The outward normal there is
  (1, .., 1) / sqrt(m) on the m axes with e_k >= 0 (the m faces meet at equal angles), so
  `normal` is the sum of these e_k over sqrt(m). The grid reaches every face, edge and corner.
  Label `rim`: one e_k > 0 and another exactly 0, so the point stands exactly above the rim of
  a face and the closest point may as well be counted to that face. For these the last column
  is `normal` with the face's own normal (the e_k > 0), else it repeats `normal`.
- dev_open_plate: the square [0, 50 mm]^2 in z = 0, normal +z, open on all sides. Strictly
  inside the border both methods give z. On or beyond it, `shortest` is the distance to the
  border without a sign and `normal` has no value (`off_edge`). Label `rim`: the point stands
  exactly above the border and may as well be counted as inside (then both methods give z).

Columns: a label, then x, y, z and the expected values as binary64 bit patterns (hex).

Run:  python fixtures/scan/cmp/make_dev_prim_fixtures.py [--check]
"""

import itertools
import math
import os
import random
import struct
import sys
from decimal import Decimal, getcontext
from fractions import Fraction

getcontext().prec = 60
HERE = os.path.dirname(os.path.abspath(__file__))


def hx(x):
    return "%016x" % struct.unpack("<Q", struct.pack("<d", x + 0.0))[0]


def root(q):
    """The square root of a fraction, to 60 digits, as a fraction."""
    return Fraction((Decimal(q.numerator) / Decimal(q.denominator)).sqrt())


def fl(q):
    """A fraction rounded to the nearest binary64."""
    return float(q)


def row(label, p, values):
    return "\t".join([label] + [hx(c) for c in p] + values) + "\n"


def head(text):
    return "".join("# %s\n" % t for t in text) + "# Written by make_dev_prim_fixtures.py (CC0).\n"


def sphere():
    r = 0.05
    rng = random.Random(20261214)
    offsets = [0.0, 1e-13, -1e-13, 5e-10, -5e-10, 3e-9, -3e-9, 1e-6, -1e-6, 5e-5, -5e-5, 1e-4, -1e-4]
    dirs = [("pole", (0.0, 0.0, 1.0)), ("pole", (0.0, 0.0, -1.0)), ("seam", (1.0, 0.0, 0.0)),
            ("seam", (0.6, 0.0, 0.8)), ("axis", (-1.0, 0.0, 0.0)), ("axis", (0.0, 1.0, 0.0))]
    while len(dirs) < 30:
        v = [rng.uniform(-1.0, 1.0) for _ in range(3)]
        n = math.sqrt(sum(c * c for c in v))
        if 0.1 < n <= 1.0:
            dirs.append(("any", tuple(c / n for c in v)))
    out = [head(["Sphere of radius 50 mm about the origin: label, point, deviation."])]
    for (label, d), o in itertools.product(dirs, offsets):
        p = [(r + o) * c for c in d]
        dev = root(sum(Fraction(c) ** 2 for c in p)) - Fraction(r)
        out.append(row(label, p, [hx(fl(dev))]))
    return "".join(out)


def cube():
    h = 0.01
    grid = [-0.0131, -h - 1e-6, -h, -0.0088, -0.0031, 0.0027, 0.0093, h, h + 2e-6, 0.0142]
    out = [head(["Cube [-10 mm, 10 mm]^3: region, point, shortest, normal, normal on a rim."])]
    for p in itertools.product(grid, repeat=3):
        e = [abs(Fraction(c)) - Fraction(h) for c in p]
        if max(e) <= 0:
            short = norm = max(e)
            label = "inside" if max(e) < 0 else "surface"
        else:
            on = [x for x in e if x >= 0]
            short = root(sum(x * x for x in on))
            norm = sum(on) / root(Fraction(len(on)))
            label = ["face", "edge", "corner"][len(on) - 1]
        alt = norm
        if 0 in e and sum(1 for x in e if x > 0) == 1:
            label = "rim"
            alt = max(e)
        out.append(row(label, p, [hx(fl(short)), hx(fl(norm)), hx(fl(alt))]))
    return "".join(out)


def plate():
    s = 0.05
    xy = [-0.004, 0.0, 0.0129, 0.025, 0.0377, s, 0.0533]
    out = [head(["Open square [0, 50 mm]^2 in z = 0, normal +z: region, point, shortest, normal."])]
    for p in itertools.product(xy, xy, [-0.0021, 0.0, 0.0034]):
        if 0.0 < p[0] < s and 0.0 < p[1] < s:
            out.append(row("inner", p, [hx(p[2]), hx(p[2])]))
            continue
        gap = [max(-Fraction(c), Fraction(c) - Fraction(s), Fraction(0)) for c in p[:2]]
        d = root(sum(g * g for g in gap) + Fraction(p[2]) ** 2)
        out.append(row("border" if any(gap) else "rim", p, [hx(fl(d)), "off_edge"]))
    return "".join(out)


def main():
    stale = False
    for name, text in [("dev_sphere.tsv", sphere()), ("dev_cube_edges.tsv", cube()), ("dev_open_plate.tsv", plate())]:
        path = os.path.join(HERE, name)
        if "--check" in sys.argv[1:]:
            try:
                with open(path, encoding="utf-8", newline="") as f:
                    have = f.read()
            except FileNotFoundError:
                have = None
            if have != text:
                print("stale: " + name, file=sys.stderr)
                stale = True
        else:
            with open(path, "w", encoding="utf-8", newline="\n") as f:
                f.write(text)
    return 1 if stale else 0


if __name__ == "__main__":
    sys.exit(main())
