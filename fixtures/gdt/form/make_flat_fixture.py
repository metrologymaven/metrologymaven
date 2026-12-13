#!/usr/bin/env python3
"""Reference data for GDT.FORM.FLAT (flatness), stdlib only. Writes `flat_known_mz.json`.

Each case is a tilted plane zone of known width: four contact points on its two faces (three on
one, one on the other, above the triangle), and filler points strictly inside.

Why the width is known: the filler lies inside the planted zone, so the planted width is enough
for all points. It is also the least possible, because no pair of parallel planes holding just
the four contacts is closer. The width of a tetrahedron is the smallest of its four altitudes
and its three distances between opposite edges, and the script checks, in exact rational
arithmetic, that the planted altitude is the smallest of the seven.

The geometry is rational (the rotation is the unit quaternion (5, 1, 2, 1) / sqrt 31) and each
coordinate is rounded once to binary64. The rounding moves a point by less than 1e-16 m near the
origin and less than 1e-13 m at 1 km.

With `--check` the file is rebuilt in memory and compared with the committed one. All data is
synthetic; CC0.
"""

import json
import random
import sys
from fractions import Fraction as F
from pathlib import Path

OUT = Path(__file__).resolve().parent / "flat_known_mz.json"
SEED = 0xF1A7


def rotation(a, b, c, d):
    s = a * a + b * b + c * c + d * d
    m = [
        [a * a + b * b - c * c - d * d, 2 * (b * c - a * d), 2 * (b * d + a * c)],
        [2 * (b * c + a * d), a * a - b * b + c * c - d * d, 2 * (c * d - a * b)],
        [2 * (b * d - a * c), 2 * (c * d + a * b), a * a - b * b - c * c + d * d],
    ]
    return [[F(x, s) for x in row] for row in m]


ROT = rotation(5, 1, 2, 1)
MM = F(1, 1000)


def sub(a, b):
    return [x - y for x, y in zip(a, b)]


def dot(a, b):
    return sum(x * y for x, y in zip(a, b))


def cross(a, b):
    return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]


def tetrahedron_widths_squared(p):
    """Squared altitudes and opposite-edge distances; their minimum is the squared width."""
    out = []
    for i in range(4):
        a, b, c = (p[j] for j in range(4) if j != i)
        n = cross(sub(b, a), sub(c, a))
        out.append(dot(sub(p[i], a), n) ** 2 / dot(n, n))
    for (i, j), (k, m) in [((0, 1), (2, 3)), ((0, 2), (1, 3)), ((0, 3), (1, 2))]:
        n = cross(sub(p[j], p[i]), sub(p[m], p[k]))
        out.append(dot(sub(p[k], p[i]), n) ** 2 / dot(n, n))
    return out


def case(rng, name, count, width, triangle_on_top, origin, spread):
    """A zone of `width` centred on `origin`, its normal the rotated z axis."""
    side = 1 if triangle_on_top else -1
    half = width / 2
    triangle = [(40, 0), (-20, 35), (-20, -35)]
    local = [(F(u) * spread, F(v) * spread, side * half) for u, v in triangle]
    local.append((2 * spread, 3 * spread, -side * half))
    widths = tetrahedron_widths_squared(local)
    assert min(widths) == widths[3] == width**2, name
    for _ in range(count - 4):
        u, v = (F(rng.randrange(-40_000, 40_001), 1000) * spread for _ in range(2))
        local.append((u, v, F(rng.randrange(-900, 901), 1000) * half))
    # Spread the contacts through the set, so that no test passes by looking at the first points.
    order = list(range(count))
    rng.shuffle(order)
    points = [None] * count
    for source, target in enumerate(order):
        points[target] = [float(o + dot(row, local[source])) for o, row in zip(origin, ROT)]
    faces = [sorted(order[:3]), [order[3]]]
    return {
        "lower_contacts": faces[1 if triangle_on_top else 0],
        "name": name,
        "points": points,
        "upper_contacts": faces[0 if triangle_on_top else 1],
        "width_m": float(width),
    }


def build():
    rng = random.Random(SEED)
    near = [F(1, 20), F(-3, 100), F(1, 50)]
    doc = {
        "cases": [
            case(rng, "plate", 500, 8 * MM / 1000, True, near, MM),
            case(rng, "triangle_below", 60, 50 * MM / 1000, False, near, MM),
            case(rng, "far_from_origin", 60, 20 * MM / 1000, True, [F(1000), F(-700), F(250)], 10 * MM),
            case(rng, "optical_flat", 60, MM / 100_000, True, near, MM),
        ],
        "license": "CC0-1.0",
        "normal": [float(row[2]) for row in ROT],
        "schema": "fid-gdt-form-flat-fixture/1",
        "seed": SEED,
    }
    assert len({tuple(p) for c in doc["cases"] for p in c["points"]}) == 680
    text = json.dumps(doc, sort_keys=True, separators=(",", ":"))
    return (text.replace('{"lower', '\n{"lower').replace("],[", "],\n[") + "\n").encode("ascii")


def main():
    data = build()
    if "--check" not in sys.argv[1:]:
        OUT.write_bytes(data)
    elif not OUT.exists() or OUT.read_bytes().replace(b"\r\n", b"\n") != data:
        sys.exit(f"stale: {OUT.name}; run {Path(__file__).name}")
    print(f"ok: {OUT.name}")


if __name__ == "__main__":
    main()
