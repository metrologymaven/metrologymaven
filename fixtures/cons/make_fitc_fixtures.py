#!/usr/bin/env python3
"""Fixture for `KRN.CONS.ELEM.FITC`: a bolt circle, `fixtures/cons/fitc-boltcircle-v1`.

- `holes.tsv`: eight fitted hole circles with their centres on a pitch circle of 100 mm in a tilted plane,
  each centre off by noise of 2 um in every direction: centre, normal, radius, in metres.
- `expected.tsv`: the circle in space through the centres that has the least sum of squared distances:
  centre, normal (first component positive) and radius.

The solver here shares nothing with the one of the kernel: Gauss-Newton on the six unknowns with
derivatives by differences, in exact-enough decimal numbers. The inputs are rounded to 1 nm and the
results to 1e-12 m, so that the files do not depend on the last bits of a math library.

Usage: python fixtures/cons/make_fitc_fixtures.py [--check]
"""

import math
import random
import sys
from decimal import Decimal, getcontext
from pathlib import Path

getcontext().prec = 50
HERE = Path(__file__).resolve().parent / "fitc-boltcircle-v1"
NOISE, PITCH_RADIUS, HOLE_RADIUS = 2e-6, 0.05, 0.0045
CENTRE, NORMAL = (0.2, -0.1, 0.3), (0.36, 0.48, 0.8)


def dot(a, b):
    return sum(x * y for x, y in zip(a, b))


def cross(a, b):
    return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]


def unit(a):
    length = dot(a, a).sqrt()
    return [x / length for x in a]


def holes():
    rng = random.Random(20261215)
    u = (0.8, -0.6, 0.0)
    v = cross(NORMAL, u)
    out = []
    for i in range(8):
        a = math.radians(45 * i + 10)
        c = [
            m + PITCH_RADIUS * (math.cos(a) * p + math.sin(a) * q) + rng.gauss(0, NOISE)
            for m, p, q in zip(CENTRE, u, v)
        ]
        out.append((c, NORMAL, HOLE_RADIUS + rng.gauss(0, NOISE)))
    return out


def residuals(x, points, u, v, n):
    """Two for each point, whose squares add up to that of its distance from the circle."""
    m = unit([a + x[3] * b + x[4] * c for a, b, c in zip(n, u, v)])
    out = []
    for p in points:
        d = [a - b for a, b in zip(p, x[:3])]
        height = dot(d, m)
        out += [height, (dot(d, d) - height * height).sqrt() - x[5]]
    return out, m


def solve(a, b):
    n = len(b)
    rows = [list(r) + [y] for r, y in zip(a, b)]
    for i in range(n):
        best = max(range(i, n), key=lambda k: abs(rows[k][i]))
        rows[i], rows[best] = rows[best], rows[i]
        for k in range(n):
            if k != i:
                f = rows[k][i] / rows[i][i]
                rows[k] = [p - f * q for p, q in zip(rows[k], rows[i])]
    return [rows[i][n] / rows[i][i] for i in range(n)]


def circle(points):
    n = unit([Decimal(str(x)) for x in NORMAL])
    u = unit(cross(n, [Decimal(0), Decimal(0), Decimal(1)]))
    v = cross(n, u)
    x = [sum(p[k] for p in points) / len(points) for k in range(3)] + [Decimal(0), Decimal(0), Decimal("0.05")]
    h = Decimal("1e-20")
    for _ in range(60):
        r, _ = residuals(x, points, u, v, n)
        columns = []
        for k in range(6):
            moved = list(x)
            moved[k] += h
            columns.append([(b - a) / h for a, b in zip(r, residuals(moved, points, u, v, n)[0])])
        normal = [[dot(a, b) for b in columns] for a in columns]
        step = solve(normal, [-dot(c, r) for c in columns])
        x = [a + b for a, b in zip(x, step)]
        if max(abs(s) for s in step) < Decimal("1e-19"):
            break
    else:
        raise SystemExit("the solver does not converge")
    m = residuals(x, points, u, v, n)[1]
    first = next(a for a in reversed(m) if abs(a) >= 0.4375)
    return x[:3], [a if first > 0 else -a for a in m], x[5]


def files():
    rows = [[f"{x:.9f}" for x in c] + [repr(x) for x in n] + [f"{r:.9f}"] for c, n, r in holes()]
    c, n, r = circle([[Decimal(x) for x in row[:3]] for row in rows])
    place = Decimal("1e-12")
    expected = [str(x.quantize(place)) for x in [*c, *n, r]]
    head = "cx\tcy\tcz\tnx\tny\tnz\tr"
    return {
        "holes.tsv": "\n".join([head] + ["\t".join(row) for row in rows]) + "\n",
        "expected.tsv": "\n".join([head, "\t".join(expected)]) + "\n",
    }


def main():
    made = files()
    if sys.argv[1:] == ["--check"]:
        bad = [k for k, v in made.items() if (HERE / k).read_bytes() != v.encode()]
        sys.exit(f"differ: {bad}" if bad else None)
    HERE.mkdir(exist_ok=True)
    for name, body in made.items():
        (HERE / name).write_bytes(body.encode())
    print(f"wrote {len(made)} fixture files to {HERE}")


if __name__ == "__main__":
    main()
