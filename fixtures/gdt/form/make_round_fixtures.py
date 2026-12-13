#!/usr/bin/env python3
"""Reference data for GDT.FORM.ROUND (roundness), stdlib only. Writes `round_known_mz.json` and
`round_from_cylinder_cloud.json`.

Each section is a ring about a planted centre c with nominal radius r and width 2 h: two outer
contacts at c +- (r + h) e, two inner contacts at c +- (r - h) f with f perpendicular to e, and
filler strictly between the two circles.

Why 2 h is the minimum zone: the ring holds all points, so 2 h is enough. For any other centre
c + x e + y f, one outer contact is at least r + h + |x| away, and, while |y| <= r - h, one inner
contact is at most r - h - |y| + |x| away (the triangle inequality on its two offsets). The
difference is at least 2 h + |y|. For |y| > r - h the farthest outer contact exceeds the nearest
inner one by far more than 2 h, since h is tiny beside r: with D and d the two distances,
D^2 - d^2 >= 2 |y| (r - h) + 2 |x| (r + h) and D + d <= 2 (r + h + |x| + |y|), so
D - d >= (r - h) (|x| + |y|) / (r + h + |x| + |y|) > (r - h)^2 / (2 r), and
`ring` asserts that this is more than 2 h.

The cloud is a tilted cylinder. Every point has a partner half a turn away at the same height, so
the planted axis is a stationary point of the least-squares cylinder and the fit returns it up to
rounding; the fitted radius does not enter. Section k is where the axis has z = `positions[k]`.
Its ring points lie within the band and not all in the section plane, and points just outside the
band are far out of round, so a wrong band or a wrong plane changes the value. The tilt is close to
the 45 degrees allowed, so that confusing a length along the axis with one along z is seen.

The geometry is rational and each coordinate is rounded once to binary64. With `--check` the
files are rebuilt in memory and compared with the committed ones. All data is synthetic; CC0.
"""

import json
import random
import sys
from fractions import Fraction as F
from pathlib import Path

HERE = Path(__file__).resolve().parent
SEED = 0x0D0
MM = F(1, 1000)
UM = MM / 1000


def direction(t):
    """The rational unit vector at angle 2 atan(t)."""
    return ((1 - t * t) / (1 + t * t), 2 * t / (1 + t * t))


def ring(rng, count, r, width):
    """`count` points of a ring about the origin, in pairs half a turn apart, as (x, y, pair).

    Returns the points and the numbers of the outer and the inner contacts.
    """
    h = width / 2
    assert (r - h) ** 2 / (2 * r) > 2 * h
    e = direction(F(rng.randrange(1, 1000), 1000))
    points = []
    for (ux, uy), rho in [(e, r + h), ((-e[1], e[0]), r - h)]:
        points += [(rho * ux, rho * uy), (-rho * ux, -rho * uy)]
    while len(points) < count:
        ux, uy = direction(F(rng.randrange(0, 10_000), 10_000))
        if rng.random() < 0.5:
            ux, uy = -uy, ux
        rho = r + h * F(rng.randrange(-950, 951), 1000)
        points += [(rho * ux, rho * uy), (-rho * ux, -rho * uy)]
    assert len(points) == count
    return points, [0, 1], [2, 3]


def shuffled(rng, points, *groups):
    order = list(range(len(points)))
    rng.shuffle(order)
    out = [None] * len(points)
    for source, target in enumerate(order):
        out[target] = points[source]
    return out, [sorted(order[i] for i in g) for g in groups]


def given_sections():
    rng = random.Random(SEED)
    centre = (F(12) * MM, F(-7) * MM)
    sections = []
    for z, width in [(5 * MM, 4 * UM), (10 * MM, 6 * UM), (15 * MM, 5 * UM)]:
        local, outer, inner = ring(rng, 60, 10 * MM, width)
        points = [[float(centre[0] + x), float(centre[1] + y), float(z)] for x, y in local]
        points, (outer, inner) = shuffled(rng, points, outer, inner)
        sections.append(
            {"inner_contacts": inner, "outer_contacts": outer, "points": points, "position": float(z), "width_m": float(width)}
        )
    return {"schema": "fid-gdt-form-round-fixture/1", "sections": sections}


def cloud():
    rng = random.Random(SEED + 1)
    # Frame of the cylinder: the unit quaternion (40, 8, -12, 0) / sqrt(1808), a tilt of 39.6 degrees.
    a, b, c, d = 40, 8, -12, 0
    s = a * a + b * b + c * c + d * d
    u = [F(a * a + b * b - c * c - d * d, s), F(2 * (b * c + a * d), s), F(2 * (b * d - a * c), s)]
    v = [F(2 * (b * c - a * d), s), F(a * a - b * b + c * c - d * d, s), F(2 * (c * d + a * b), s)]
    w = [F(2 * (b * d + a * c), s), F(2 * (c * d - a * b), s), F(a * a - b * b - c * c + d * d, s)]
    base = [30 * MM, -20 * MM, 0]
    band = MM / 10
    points = []
    planted = []

    def place(x, y, t):
        points.append([float(base[k] + x * u[k] + y * v[k] + t * w[k]) for k in range(3)])

    for z, width in [(5 * MM, 4 * UM), (10 * MM, 7 * UM), (15 * MM, 5 * UM)]:
        local, outer, inner = ring(rng, 80, 10 * MM, width)
        at = z / w[2]
        first = len(points)
        for i, (x, y) in enumerate(local):
            if i % 2 == 0:
                off = band * F(rng.randrange(-990, 991), 1000)
            place(x, y, at + off)
        planted.append({"first": first, "inner": inner, "outer": outer, "position": float(z), "width_m": float(width)})
        # Just outside the band, 0.5 mm out of round.
        for side in (-1, 1):
            for rho in (10 * MM + MM / 4, 10 * MM - MM / 4):
                x, y = direction(F(rng.randrange(0, 1000), 1000))
                for sign in (1, -1):
                    place(sign * rho * x, sign * rho * y, at + side * band * F(101, 100))
    for _ in range(60):
        x, y = direction(F(rng.randrange(0, 1000), 1000))
        t = F(rng.randrange(0, 26_000), 1000) * MM
        if all(abs(t - F(p) * MM / w[2]) > MM / 2 for p in (5, 10, 15)):
            place(10 * MM * x, 10 * MM * y, t)
            place(-10 * MM * x, -10 * MM * y, t)
    groups = [[p["first"] + i for i in p[kind]] for p in planted for kind in ("inner", "outer")]
    points, groups = shuffled(rng, points, *groups)
    sections = [
        {
            "inner_contacts": groups[2 * k],
            "outer_contacts": groups[2 * k + 1],
            "position": p["position"],
            "width_m": p["width_m"],
        }
        for k, p in enumerate(planted)
    ]
    return {
        "axis": [float(x) for x in w],
        "band_half_width_m": float(band),
        "points": points,
        "points_per_section": 80,
        "schema": "fid-gdt-form-round-cloud-fixture/1",
        "sections": sections,
    }


def main():
    for name, doc in [("round_known_mz.json", given_sections()), ("round_from_cylinder_cloud.json", cloud())]:
        doc = {**doc, "license": "CC0-1.0", "seed": SEED}
        text = json.dumps(doc, sort_keys=True, separators=(",", ":"))
        data = (text.replace('{"inner', '\n{"inner').replace("],[", "],\n[") + "\n").encode("ascii")
        out = HERE / name
        if "--check" not in sys.argv[1:]:
            out.write_bytes(data)
        elif not out.exists() or out.read_bytes().replace(b"\r\n", b"\n") != data:
            sys.exit(f"stale: {name}; run {Path(__file__).name}")
        print(f"ok: {name}")


if __name__ == "__main__":
    main()
