#!/usr/bin/env python3
"""Reference values for unc.op.fit_circle@1.0.0 (UNC.MODEL.CONTRIB.CIRC). CC-BY-4.0.

    python fixtures/unc/model/contrib/make_circle_cases.py [--check]

Written from the spec page, without the Rust code. The directions and deviations are the exact values of doubles, and
everything after that is rational arithmetic. Least squares: the normal equations. The other circles: the smallest of
all vertices of the linear program, each found by solving for every possible active set. Standard library only.
"""

import json
import math
import random
import struct
import sys
from fractions import Fraction as Q
from itertools import combinations
from pathlib import Path

PATH = Path(__file__).resolve().parent / "circle_cases.json"
SEED = 0x43495243  # "CIRC"


def bits(x):
    return struct.pack(">d", x).hex()


def solve(rows, rhs):
    """The solution of a square system, or None."""
    n = len(rows)
    m = [list(r) + [b] for r, b in zip(rows, rhs)]
    for i in range(n):
        p = next((k for k in range(i, n) if m[k][i] != 0), None)
        if p is None:
            return None
        m[i], m[p] = m[p], m[i]
        m[i] = [v / m[i][i] for v in m[i]]
        for k in range(n):
            if k != i and m[k][i] != 0:
                m[k] = [v - m[k][i] * w for v, w in zip(m[k], m[i])]
    return [r[-1] for r in m]


def lowest(rows, rhs):
    """min x[0] with rows x >= rhs, over all vertices."""
    best = None
    for active in combinations(range(len(rows)), len(rows[0])):
        x = solve([rows[i] for i in active], [rhs[i] for i in active])
        if x is None or (best is not None and x[0] >= best[0]):
            continue
        if all(sum(a * b for a, b in zip(r, x)) >= b0 for r, b0 in zip(rows, rhs)):
            best = x
    return best


def circle(method, u, d):
    """(a, b, r): the move of the centre and the growth of the radius."""
    if method == "ls":
        rows = [[x, y, Q(1)] for x, y in u]
        gram = [[sum(r[i] * r[j] for r in rows) for j in range(3)] for i in range(3)]
        return solve(gram, [sum(r[i] * v for r, v in zip(rows, d)) for i in range(3)])
    if method == "mc":
        r, a, b = lowest([[Q(1), x, y] for x, y in u], d)
        return a, b, r
    if method == "mi":
        r, a, b = lowest([[Q(1), x, y] for x, y in u], [-v for v in d])
        return -a, -b, -r
    rows = [[Q(1), s * x, s * y, Q(s)] for x, y in u for s in (1, -1)]
    _, a, b, r = lowest(rows, [s * v for v in d for s in (1, -1)])
    return a, b, r


def case(name, method, angles, d):
    u = [(math.cos(t), math.sin(t)) for t in angles]
    exact, dev = [(Q(x), Q(y)) for x, y in u], [Q(v) for v in d]
    a, b, r = circle(method, exact, dev)
    left = [v - a * x - b * y for (x, y), v in zip(exact, dev)]
    near = lambda q: bits(q.numerator / q.denominator + 0.0)  # noqa: E731
    return {"name": name, "method": method, "directions": [bits(v) for p in u for v in p], "d": [bits(v) for v in d],
            "diameter": near(2 * r),
            # The first order leaves the centre of these open if two opposite points carry the circle.
            "roundness": near(max(left) - min(left)) if method in ("ls", "mz") else None}


def cases():
    rng = random.Random(SEED)
    out = []
    even = lambda n: [2 * math.pi * i / n for i in range(n)]  # noqa: E731
    for method in ("ls", "mz", "mc", "mi"):
        out.append(case("one point out of four", method, even(4), [1e-6, 0.0, 0.0, 0.0]))
        for i in range(12):
            n = rng.randint(4, 9)
            if i % 2:
                angles = even(n)
            else:  # Uneven, in no order, and with no gap of half a circle.
                while True:
                    angles = [rng.uniform(0, 2 * math.pi) for _ in range(n)]
                    s = sorted(angles)
                    if max(b - a for a, b in zip(s, s[1:] + [s[0] + 2 * math.pi])) < 2.9:
                        break
            out.append(case(f"seeded {i}", method, angles, [rng.gauss(0, 1e-6) for _ in range(n)]))
    # Least squares and minimum zone also work on a part of a circle.
    for method in ("ls", "mz"):
        arc = [0.1, 0.4, 0.8, 1.1, 1.5]
        out.append(case("quarter", method, arc, [rng.gauss(0, 1e-6) for _ in arc]))
    return out


def main():
    data = json.dumps({"cases": cases()}, indent=1) + "\n"
    if "--check" in sys.argv[1:]:
        fresh = PATH.is_file() and PATH.read_text() == data
        print("ok" if fresh else f"stale: {PATH.name}")
        return int(not fresh)
    PATH.write_text(data)
    print("written")
    return 0


if __name__ == "__main__":
    sys.exit(main())
