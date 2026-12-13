#!/usr/bin/env python3
"""Fixture generator for KRN.MZ.RND.CYL (`fixtures/fit/mz-cyl-v1`).

License: CC-BY-4.0 (project-authored synthetic geometry).

Planted cases (`planted-*`). In an exact rational frame, six points lie on two coaxial cylinders
of radii R - W/2 and R + W/2, at angles with rational sine and cosine. They are drawn until the
optimality conditions of the minimum-zone cylinder have a solution with every multiplier above
1/50, found by exact elimination over the fractions:

    sum s l n = 0,  sum s l t n = 0,  sum over outer l = 1,  sum over inner l = 1

(n the radial direction, t the height, s = +1 for an outer and -1 for an inner point). The two
cylinders are then a strict local minimum. Every other point lies inside 9/10 of the zone and follows
a lobed, tapered, bent or wavy surface that the points cover closely, so no far away axis can do as
well. The reference width is W; rounding the coordinates to binary64 moves it by less than 1e-15 m,
or 1e-12 m for the case 1 km from the origin.

Oval cases (`oval-*`). Rings of points at the same angles every quarter turn on
R + E (1 - 2 s^2) (s the sine), so each ring has its largest radius at 0 and 180 degrees and its
smallest at 90 and 270. Each of these rings has the minimum zone 2 E about the axis by itself, and the
rings lie on both sides of the middle: the width is 2 E with fewer than six contacts.

Usage:
    python fixtures/fit/make_mz_cyl_fixtures.py          # write fixtures/fit/mz-cyl-v1/cases.txt
    python fixtures/fit/make_mz_cyl_fixtures.py --check  # verify byte-exact match
"""

from __future__ import annotations

import argparse
import struct
import sys
from fractions import Fraction as F
from pathlib import Path

OUT_FILE = Path(__file__).resolve().parent / "mz-cyl-v1" / "cases.txt"

# Exact rational right-handed orthonormal frames: (e1, e2, axis).
TILTED = ((F(2, 7), F(3, 7), F(6, 7)), (F(3, 7), F(-6, 7), F(2, 7)), (F(6, 7), F(2, 7), F(-3, 7)))
UPRIGHT = ((F(1), F(0), F(0)), (F(0), F(1), F(0)), (F(0), F(0), F(1)))


def f64_hex(x: F) -> str:
    return struct.pack(">d", float(x)).hex()


class Lcg:
    def __init__(self, seed: int):
        self.state = seed

    def unit(self) -> F:
        self.state = (self.state * 6364136223846793005 + 1442695040888963407) & ((1 << 64) - 1)
        return F((self.state >> 40) & 0xFFFF, 65536)

    def signed(self) -> F:
        return 2 * self.unit() - 1


def direction(turn: F) -> tuple[F, F]:
    """The point of the unit circle near the fraction `turn` of a full turn, with rational
    coordinates: the tangent of half the angle is rounded to a rational number."""
    quarter, rest = divmod(turn * 4, 1)
    u = rest  # 0 .. 1 over a quarter turn, close enough to even
    c, s = (1 - u * u) / (1 + u * u), 2 * u / (1 + u * u)
    for _ in range(int(quarter) % 4):
        c, s = -s, c
    return c, s


def solve(a: list[list[F]], b: list[F]) -> list[F] | None:
    n = len(b)
    m = [row[:] + [v] for row, v in zip(a, b)]
    for i in range(n):
        p = next((k for k in range(i, n) if m[k][i] != 0), None)
        if p is None:
            return None
        m[i], m[p] = m[p], m[i]
        m[i] = [v / m[i][i] for v in m[i]]
        for k in range(n):
            if k != i and m[k][i] != 0:
                f = m[k][i]
                m[k] = [x - f * y for x, y in zip(m[k], m[i])]
    return [row[n] for row in m]


def contacts(rng: Lcg, arc: F) -> list[tuple[int, tuple[F, F], F]]:
    """Six contacts (side, direction, height from -1 to 1) with every multiplier above 1/50."""
    while True:
        sides = [1, 1, 1, -1, -1, -1]
        dirs = [direction(arc * rng.unit()) for _ in sides]
        heights = [rng.signed() for _ in sides]
        rows = [
            [s * n[0] for s, n in zip(sides, dirs)],
            [s * n[1] for s, n in zip(sides, dirs)],
            [s * t * n[0] for s, n, t in zip(sides, dirs, heights)],
            [s * t * n[1] for s, n, t in zip(sides, dirs, heights)],
            [F(int(s > 0)) for s in sides],
            [F(int(s < 0)) for s in sides],
        ]
        x = solve(rows, [F(0)] * 4 + [F(1)] * 2)
        if x is not None and min(x) > F(1, 50):
            return list(zip(sides, dirs, heights))


def lobes3(c: F, s: F) -> F:
    return c * (4 * c * c - 3)


SHAPES = {
    "lobed": lambda c, s, t, e: F(4, 5) * lobes3(c, s) + F(1, 5) * e,
    "taper": lambda c, s, t, e: F(4, 5) * t + F(1, 5) * e,
    "bent": lambda c, s, t, e: F(4, 5) * c * (2 * t * t - 1) + F(1, 5) * e,
    "mixed": lambda c, s, t, e: F(3, 10) * (lobes3(c, s) + t + c * (2 * t * t - 1)) + F(1, 10) * e,
}


def place(frame, origin, x: F, y: F, z: F) -> list[F]:
    return [origin[j] + x * frame[0][j] + y * frame[1][j] + z * frame[2][j] for j in range(3)]


def record(name: str, width: F, radius: F, frame, origin, pts: list[list[F]], touching: list[int]) -> list[str]:
    return [
        f"case {name}",
        f"width {f64_hex(width)}",
        f"radius {f64_hex(radius)}",
        "axis " + " ".join(f64_hex(v) for v in frame[2]),
        "point " + " ".join(f64_hex(v) for v in origin),
        "contacts " + " ".join(str(i) for i in touching),
        "points " + " ".join(f64_hex(v) for p in pts for v in p),
        "end",
    ]


def planted(name, shape, radius, half, width, frame, origin, arc, n, seed) -> list[str]:
    rng = Lcg(seed)
    pts = []
    for s, (c, v), t in contacts(rng, arc):
        r = radius + s * width / 2
        pts.append(place(frame, origin, r * c, r * v, half * t))
    for _ in range(n):
        (c, s), t = direction(arc * rng.unit()), rng.signed()
        r = radius + width / 2 * F(9, 10) * SHAPES[shape](c, s, t, rng.signed())
        pts.append(place(frame, origin, r * c, r * s, half * t))
    # The contacts go to scattered places in the list.
    order = sorted(range(len(pts)), key=lambda i: (i * 7919 + 13) % 10007)
    return record(
        name, width, radius, frame, origin, [pts[i] for i in order], [k for k, i in enumerate(order) if i < 6]
    )


def oval(name, radius, half, e, frame, origin, rings, per_quarter) -> list[str]:
    pts = []
    for k in range(rings):
        t = F(2 * k, rings - 1) - 1
        for i in range(4 * per_quarter):
            c, s = direction(F(i, 4 * per_quarter))
            r = radius + e * (1 - 2 * s * s)
            pts.append(place(frame, origin, r * c, r * s, half * t))
    return record(name, 2 * e, radius, frame, origin, pts, [])


def generate() -> str:
    mm, um = F(1, 1000), F(1, 1_000_000)
    zero, part, far = (F(0),) * 3, (F(1, 8), F(-1, 4), F(3, 16)), (F(1000), F(-750), F(400))
    full, half_turn = F(1), F(1, 2)
    cases = [
        planted("planted-lobed", "lobed", 20 * mm, 30 * mm, 10 * um, UPRIGHT, zero, full, 194, 11),
        planted("planted-taper", "taper", 20 * mm, 30 * mm, 10 * um, TILTED, part, full, 194, 12),
        planted("planted-bent", "bent", 5 * mm, 40 * mm, 4 * um, TILTED, part, full, 194, 13),
        planted("planted-mixed", "mixed", 60 * mm, 15 * mm, 50 * um, TILTED, part, full, 194, 14),
        planted("planted-large-form", "mixed", 20 * mm, 30 * mm, 1000 * um, TILTED, part, full, 194, 15),
        planted("planted-half", "mixed", 20 * mm, 30 * mm, 10 * um, TILTED, part, half_turn, 194, 16),
        planted("planted-1km", "mixed", 20 * mm, 30 * mm, 10 * um, TILTED, far, full, 194, 17),
        planted("planted-many", "mixed", 20 * mm, 30 * mm, 10 * um, TILTED, part, full, 1994, 18),
        oval("oval-rings", 20 * mm, 30 * mm, 10 * um, TILTED, part, 4, 3),
        oval("oval-tiny-form", 20 * mm, 30 * mm, F(1, 100_000) * um, UPRIGHT, zero, 3, 2),
    ]
    out = [
        "# Minimum-zone cylinder fixtures (KRN.MZ.RND.CYL).",
        "# Generated by fixtures/fit/make_mz_cyl_fixtures.py (CC-BY-4.0). Metres; floats are big-endian",
        "# IEEE-754 binary64 hex. `contacts` are the planted contacts (empty where symmetry leaves a choice).",
        "",
    ]
    for c in cases:
        out += c + [""]
    return "\n".join(out)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="verify the committed fixture")
    args = parser.parse_args()
    content = generate()
    if args.check:
        if not OUT_FILE.exists() or OUT_FILE.read_text(encoding="utf-8") != content:
            print(f"MISMATCH: {OUT_FILE}", file=sys.stderr)
            return 1
        print(f"OK: {OUT_FILE}")
        return 0
    OUT_FILE.parent.mkdir(parents=True, exist_ok=True)
    OUT_FILE.write_text(content, encoding="utf-8", newline="\n")
    print(f"Wrote {OUT_FILE} ({len(content)} bytes)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
