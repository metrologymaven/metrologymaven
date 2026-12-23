#!/usr/bin/env python3
"""Independent references for KRN.CONS.DERIV.SPT (AC-1) and KRN.CONS.DERIV.EDGE (AC-3), CC-BY-4.0.

Writes
  - `spt-analytic-v1/{plane,cylinder,sphere,torus}.tsv`: 500 seeded parameter pairs with the point and the
    outward normal from the closed form of the surface, at 50 digits. The first line gives the frame and
    the sizes. Columns: u v cx cy cz nx ny nz.
  - `edge-mesh-v1/stepped_block.txt`: the sizes of a stepped block of unit cells, the counts and a checksum of
    its triangulated surface, and the expected boundary and feature polylines at 30 degrees as vertex
    indices. The oracle never computes an angle: it works with the integer directions of the cell faces.

The rule by which the mesh is made (the test follows the same one): cell (x, y, z) is solid when
0 <= x < A, 0 <= y < B and 0 <= z < (H1 if x < S else H2), except that with `open` the faces at z = 0 are left
out. For z, then y, then x, then the directions +x -x +y -y +z -z in this order, a solid cell beside an
empty one gives a square with corners q0 q1 q2 q3 (counter-clockwise from outside) as triangles
(q0 q1 q2) and (q0 q2 q3). The vertices are the used lattice points in the order of (z, y, x).

Run: python3 fixtures/cons/make_deriv_fixtures.py [--check]
"""

from __future__ import annotations

import random
import sys
from decimal import Decimal, getcontext
from pathlib import Path

getcontext().prec = 50
HERE = Path(__file__).resolve().parent
D = Decimal


def sin_cos(x: D) -> tuple[D, D]:
    """Taylor series after eight halvings."""
    y = x / 256
    s, term, k = D(0), y, 1
    while abs(term) > D(10) ** -60:
        s += term
        term = -term * y * y / ((k + 1) * (k + 2))
        k += 2
    c, term, k = D(0), D(1), 0
    while abs(term) > D(10) ** -60:
        c += term
        term = -term * y * y / ((k + 1) * (k + 2))
        k += 2
    for _ in range(8):
        s, c = 2 * s * c, c * c - s * s
    return s, c


def unit(v: list[D]) -> list[D]:
    n = sum(x * x for x in v).sqrt()
    return [x / n for x in v]


def cross(a: list[D], b: list[D]) -> list[D]:
    return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]


ORIGIN = [0.125, -0.375, 0.5]
AXIS = [0.48, 0.6, 0.64]
REF = [0.8, 0.0, -0.6]


def analytic(kind: str, sizes: list[float], seed: int) -> str:
    rng = random.Random(seed)
    o = [D(x) for x in ORIGIN]
    z = unit([D(x) for x in AXIS])
    x0 = [D(x) for x in REF]
    d = sum(a * b for a, b in zip(x0, z))
    x = unit([a - d * b for a, b in zip(x0, z)])
    y = cross(z, x)
    out = ["# origin axis ref sizes: " + " ".join(repr(v) for v in ORIGIN + AXIS + REF + sizes)]
    size = [D(v) for v in sizes]
    for _ in range(500):
        if kind == "plane":
            u, v = rng.uniform(-0.2, 0.2), rng.uniform(-0.2, 0.2)
            local, n = [D(u), D(v), D(0)], [D(0), D(0), D(1)]
        else:
            u = rng.uniform(0.0, 6.28)
            su, cu = sin_cos(D(u))
            if kind == "cylinder":
                v = rng.uniform(-0.1, 0.1)
                local, n = [size[0] * cu, size[0] * su, D(v)], [cu, su, D(0)]
            elif kind == "sphere":
                v = rng.uniform(-1.55, 1.55)
                sv, cv = sin_cos(D(v))
                n = [cv * cu, cv * su, sv]
                local = [size[0] * a for a in n]
            else:
                v = rng.uniform(0.0, 6.28)
                sv, cv = sin_cos(D(v))
                n = [cv * cu, cv * su, sv]
                rho = size[0] + size[1] * cv
                local = [rho * cu, rho * su, size[1] * sv]
        c = [o[i] + local[0] * x[i] + local[1] * y[i] + local[2] * z[i] for i in range(3)]
        m = [n[0] * x[i] + n[1] * y[i] + n[2] * z[i] for i in range(3)]
        out.append("\t".join(repr(float(a)) for a in [u, v, *c, *m]))
    return "\n".join(out) + "\n"


# ------------------------------------------------------------------ stepped block

A, B, S, H1, H2 = 60, 40, 25, 30, 14
DIRS = {
    # direction: the corners of the cell face, counter-clockwise from outside
    (1, 0, 0): [(1, 0, 0), (1, 1, 0), (1, 1, 1), (1, 0, 1)],
    (-1, 0, 0): [(0, 0, 0), (0, 0, 1), (0, 1, 1), (0, 1, 0)],
    (0, 1, 0): [(0, 1, 0), (0, 1, 1), (1, 1, 1), (1, 1, 0)],
    (0, -1, 0): [(0, 0, 0), (1, 0, 0), (1, 0, 1), (0, 0, 1)],
    (0, 0, 1): [(0, 0, 1), (1, 0, 1), (1, 1, 1), (0, 1, 1)],
    (0, 0, -1): [(0, 0, 0), (0, 1, 0), (1, 1, 0), (1, 0, 0)],
}


def solid(x: int, y: int, z: int) -> bool:
    return 0 <= x < A and 0 <= y < B and 0 <= z < (H1 if x < S else H2)


def polylines(open_: bool) -> list[str]:
    squares = []
    for z in range(H1):
        for y in range(B):
            for x in range(A):
                if solid(x, y, z):
                    for d, corners in DIRS.items():
                        if not solid(x + d[0], y + d[1], z + d[2]) and not (open_ and z == 0 and d[2] < 0):
                            squares.append((d, [(x + i, y + j, z + k) for i, j, k in corners]))
    points = sorted({p for _, q in squares for p in q}, key=lambda p: (p[2], p[1], p[0]))
    index = {p: i for i, p in enumerate(points)}
    # The lattice edges (never the diagonals, which lie inside a square) with the directions beside them,
    # and the way in which the first square walks them.
    beside: dict[tuple[int, int], list[tuple[tuple[int, int, int], bool]]] = {}
    check = 0
    for d, q in squares:
        ids = [index[p] for p in q]
        for t in ((ids[0], ids[1], ids[2]), (ids[0], ids[2], ids[3])):
            for v in t:
                check = (check * 1000003 + v + 1) % (1 << 61)
        for a, b in zip(ids, ids[1:] + ids[:1]):
            beside.setdefault((min(a, b), max(a, b)), []).append((d, a < b))
    lines = [f"{'open' if open_ else 'closed'} vertices {len(points)} triangles {2 * len(squares)} check {check}"]
    kinds = {
        "boundary": {e: s[0][1] for e, s in beside.items() if len(s) == 1},
        "feature": {e: True for e, s in beside.items() if len(s) == 2 and s[0][0] != s[1][0]},
    }
    assert all(len(s) <= 2 for s in beside.values())
    for kind, edges in kinds.items():
        # A graph walk over sets, not the sorted end list of the implementation.
        near: dict[int, set[int]] = {}
        for a, b in edges:
            near.setdefault(a, set()).add(b)
            near.setdefault(b, set()).add(a)
        left = set(edges)
        while left:
            a, b = first = min(left)
            left.remove(first)
            chain = [a, b]
            for end in (-1, 0):
                while len(near[chain[end]]) == 2 and not (len(chain) > 2 and chain[0] == chain[-1]):
                    here, came = chain[end], chain[end - 1 if end else 1]
                    (there,) = near[here] - {came}
                    left.remove((min(here, there), max(here, there)))
                    chain.insert(len(chain) if end else 0, there)
            if not edges[first]:
                chain.reverse()
            closed = chain[0] == chain[-1]
            if closed:
                chain.pop()
            lines.append(f"{kind} {'closed' if closed else 'open'} " + " ".join(map(str, chain)))
    return lines


def main() -> int:
    files = {
        "spt-analytic-v1/plane.tsv": analytic("plane", [], 1),
        "spt-analytic-v1/cylinder.tsv": analytic("cylinder", [0.02], 2),
        "spt-analytic-v1/sphere.tsv": analytic("sphere", [0.035], 3),
        "spt-analytic-v1/torus.tsv": analytic("torus", [0.05, 0.0125], 4),
        "edge-mesh-v1/stepped_block.txt": "\n".join(
            [f"# A B S H1 H2: {A} {B} {S} {H1} {H2}", *polylines(False), *polylines(True)]
        )
        + "\n",
    }
    bad = 0
    for name, text in files.items():
        path = HERE / name
        if "--check" in sys.argv:
            if not path.exists() or path.read_text(encoding="utf-8") != text:
                print(f"{name} differs")
                bad = 1
        else:
            path.parent.mkdir(exist_ok=True)
            path.write_text(text, encoding="utf-8")
    return bad


if __name__ == "__main__":
    sys.exit(main())
