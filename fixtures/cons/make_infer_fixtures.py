#!/usr/bin/env python3
"""Seeded probe hits for KRN.CONS.AUTO.INFER (AC-1 to AC-3), CC-BY-4.0.

Writes `infer-hits-v1/hits.tsv`: 60 sets, 10 for each type, of 4 to 25 points with 2 um of normal noise in
each coordinate and unit normals that are off by about 1 degree. Every feature has a random place and
direction within 0.3 m. A block starts with `# <type> <n>`; the lines after it are x y z nx ny nz.

How a hit is made, with sizes in millimetres:
  - point: the same place, touched from directions all around;
  - line: 10 to 80 long, along an edge that is touched from any side square to it;
  - plane: a rectangle with sides of 10 to 60;
  - circle: radius 3 to 30, all the way round;
  - sphere: radius 3 to 15, the upper half;
  - cylinder: radius 3 to 20 and 0.8 to 3 radii long, all the way round, with hits near both ends.
Circles, spheres and cylinders are bores (normals inwards) in every second set.

The smallest number of points is 5 for a circle, 6 for a sphere and 8 for a cylinder: with fewer, a fit has
no redundancy, or one hit decides everything.

Run: python3 fixtures/cons/make_infer_fixtures.py [--check]
"""

from __future__ import annotations

import math
import random
import sys
from pathlib import Path

PATH = Path(__file__).resolve().parent / "infer-hits-v1" / "hits.tsv"
MM = 1e-3
LEAST = {"point": 4, "line3": 4, "plane": 4, "circle3": 5, "sphere": 6, "cylinder": 8}
V = tuple[float, float, float]


def unit(v: V) -> V:
    n = math.sqrt(sum(x * x for x in v))
    return (v[0] / n, v[1] / n, v[2] / n)


def frame(rng: random.Random) -> list[V]:
    """Three random axes at right angles."""
    z = unit((rng.gauss(0, 1), rng.gauss(0, 1), rng.gauss(0, 1)))
    a = unit((rng.gauss(0, 1), rng.gauss(0, 1), rng.gauss(0, 1)))
    d = sum(p * q for p, q in zip(a, z))
    x = unit((a[0] - d * z[0], a[1] - d * z[1], a[2] - d * z[2]))
    y = (z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0])
    return [x, y, z]


def hits(kind: str, n: int, side: float, rng: random.Random) -> list[tuple[V, V]]:
    """Points and outward normals in the axes of the feature."""
    out = []
    size, long = rng.uniform(10, 60) * MM, rng.uniform(10, 60) * MM
    r = {"circle3": rng.uniform(3, 30), "sphere": rng.uniform(3, 15), "cylinder": rng.uniform(3, 20)}.get(kind, 0) * MM
    for i in range(n):
        # Evenly spread with some play, so that no set leaves half a circle out.
        t = (i + rng.uniform(-0.25, 0.25)) / n
        a = 2 * math.pi * t
        if kind == "point":
            z = rng.uniform(-1, 1)
            s = math.sqrt(1 - z * z)
            out.append(((0.0, 0.0, 0.0), (s * math.cos(a), s * math.sin(a), z)))
        elif kind == "line3":
            b = rng.uniform(0, 2 * math.pi)
            out.append(((0.0, 0.0, 1.3 * long * t), (math.cos(b), math.sin(b), 0.0)))
        elif kind == "plane":
            # Round a rectangle, the first four at its corners.
            u, v = ((i % 4) in (1, 2), (i % 4) in (2, 3))
            if i >= 4:
                u, v = rng.random(), rng.random()
            out.append(((size * u, long * v, 0.0), (0.0, 0.0, 1.0)))
        elif kind == "circle3":
            d = (math.cos(a), math.sin(a), 0.0)
            out.append(((r * d[0], r * d[1], 0.0), d))
        elif kind == "sphere":
            z = 1.0 if i == 0 else rng.uniform(0.0, 0.8)
            s = math.sqrt(1 - z * z)
            d = (s * math.cos(a), s * math.sin(a), z)
            out.append(((r * d[0], r * d[1], r * d[2]), d))
        else:
            d = (math.cos(a), math.sin(a), 0.0)
            tall = r * (0.8 + 2.2 * (long / (60 * MM)))
            z = tall * ((i % 2) * 0.9 + rng.uniform(0.0, 0.1))
            out.append(((r * d[0], r * d[1], z), d))
    return [(p, (side * d[0], side * d[1], side * d[2])) for p, d in out]


def build() -> str:
    lines = []
    for k, kind in enumerate(LEAST):
        for j in range(10):
            rng = random.Random(1000 * (k + 1) + j)
            n = LEAST[kind] + round(j * (25 - LEAST[kind]) / 9)
            axes = frame(rng)
            at = [rng.uniform(-0.3, 0.3) for _ in range(3)]
            lines.append(f"# {kind} {n}")
            for p, d in hits(kind, n, -1.0 if j % 2 else 1.0, rng):
                q = [at[c] + sum(p[a] * axes[a][c] for a in range(3)) + rng.gauss(0, 2e-6) for c in range(3)]
                m = unit(tuple(sum(d[a] * axes[a][c] for a in range(3)) + rng.gauss(0, 0.012) for c in range(3)))
                lines.append("\t".join(repr(x) for x in [*q, *m]))
    return "\n".join(lines) + "\n"


def main() -> int:
    text = build()
    if "--check" in sys.argv:
        same = PATH.exists() and PATH.read_text(encoding="utf-8") == text
        print("infer-hits-v1 matches" if same else "infer-hits-v1 differs")
        return 0 if same else 1
    PATH.write_text(text, encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
