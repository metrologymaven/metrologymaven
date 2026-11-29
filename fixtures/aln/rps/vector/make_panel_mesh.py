#!/usr/bin/env python3
"""Independent reference for ALN.RPS.VECTOR.SURF; writes panel_mesh.json.

Stdlib only (fractions, json). Shares no code with the Rust crates: every expected value is
either an input of the synthetic construction (a known rigid placement of a tessellated panel)
or an exact rational line-triangle intersection computed here. Written from
spec/aln/rps/vector/surf/NODE.md (AC-1, AC-2, REQ-001, REQ-002, REQ-004) and the parent's
REQ-ALN.RPS.VECTOR-005. All data is invented (CC0-1.0, project-authored); nothing comes from
an external dataset.

Panel (part coordinates, metres). An analytic sheet-metal panel: a skin z = x^2 / 2 (radius
1 m along x) over x in [-1/2, 1/2], y in [-3/8, 3/8], a side flange (the wall y = 3/8 from the
skin edge down to z = -1/4, outward normal +y) and an end flange (the wall x = 1/2 from the
skin edge down to z = -1/4, outward normal +x). The skin is tessellated on the grid
x = i / 16, y = j / 8 with its vertices on the analytic surface (each grid cell split along
the diagonal from its lowest-x, lowest-y corner); each flange column is one planar quad split
in two. Every vertex is an exact dyadic rational. Triangles are oriented outward, and the
script asserts that no directed edge appears twice (consistent orientation) and that no edge
has more than two triangles.

Vector points. Skin points s1 to s4 sit on mesh vertices, so the tessellation meets the
analytic surface exactly there (REQ-ALN.RPS.VECTOR-005 needs no tessellation error budget at
those points). Flange points f1 to f3 and e1 sit inside planar flange triangles. Their nominal
vectors are exact rational unit vectors near the surface normals. Unlocked u1 sits on the
analytic skin inside a triangle: its line meets the chord facet 1/2048 m above it, which the
expected deviation records (the tessellation error is visible there). Unlocked u2 is 1/512 m
outside the side flange along its vector. Case "misses" adds m1 (locked) exactly 6 mm from its
facet along its vector (beyond the 5 mm search length: excluded no_intersection), m2 whose
line misses the mesh entirely (excluded no_intersection), and m3 below the skin, whose
intersection lies behind it along the line (either sign, REQ-001).

Every nominal position and vector is rounded once to binary64 (Python's float(Fraction) is
correctly rounded); the expected deviations use those rounded values exactly (as Fractions).

Placement. The measured mesh is the panel placed by A(x) = R x + t, R the exact rational
rotation of the integer quaternion (2000, 1, -1, 1) (about 0.099 degrees) and
t = (1/2048, -1/4096, 3/4096) m (about 0.91 mm); each data vertex is A(v) rounded once. The
solver's pose maps data to part coordinates, so the expected pose is A^-1 (R^T and -R^T t,
each entry rounded once). At A^-1 the counterpart of a point is the intersection of its exact
nominal line with the exact panel, so the expected deviation is the line parameter s of the
nearest intersection (smallest |s|, ties to the lowest triangle index) times |d|^2, with
|d| the norm of the rounded vector, or no_intersection when there is none or |s| |d| exceeds
the search length. For each hit the script lists every triangle the line meets at that |s|
(several at a vertex: which one the solver reports depends on rounding there) and whether the
hit is inside a single triangle.

Nothing uses libm or prints a transcendental value, and every sum is an explicit loop, so the
file is the same on every platform.

Run:  python fixtures/aln/rps/vector/make_panel_mesh.py [--check]
With --check nothing is written; exits non-zero if the output differs.
"""

import json
import sys
from fractions import Fraction as F
from pathlib import Path

HERE = Path(__file__).resolve().parent
OUT = HERE / "panel_mesh.json"

QUAT = (2000, 1, -1, 1)
TRANS = [F(1, 2048), F(-1, 4096), F(3, 4096)]
SEARCH = F(5, 1000)
BOTTOM = F(-1, 4)
XS = [F(i, 16) for i in range(-8, 9)]
YS = [F(j, 8) for j in range(-3, 4)]
Y_SIDE = F(3, 8)
X_END = F(1, 2)


def sub(a, b):
    return [a[0] - b[0], a[1] - b[1], a[2] - b[2]]


def add(a, b):
    return [a[0] + b[0], a[1] + b[1], a[2] + b[2]]


def scale(a, s):
    return [a[0] * s, a[1] * s, a[2] * s]


def dot(a, b):
    acc = a[0] * b[0]
    acc = acc + a[1] * b[1]
    acc = acc + a[2] * b[2]
    return acc


def cross(a, b):
    return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]


def mat_vec(r, x):
    return [dot(r[0], x), dot(r[1], x), dot(r[2], x)]


def transpose(r):
    return [[r[j][i] for j in range(3)] for i in range(3)]


def rotation(q):
    a, b, c, d = q
    n = a * a + b * b + c * c + d * d
    r = [
        [a * a + b * b - c * c - d * d, 2 * (b * c - a * d), 2 * (b * d + a * c)],
        [2 * (b * c + a * d), a * a - b * b + c * c - d * d, 2 * (c * d - a * b)],
        [2 * (b * d - a * c), 2 * (c * d + a * b), a * a - b * b - c * c + d * d],
    ]
    return [[F(x, n) for x in row] for row in r]


def exact(x):
    """The binary64 value nearest x, as an exact Fraction."""
    return F(float(x))


def skin_z(x):
    return x * x / 2


# ------------------------------------------------------------------ the panel mesh


class MeshBuilder:
    def __init__(self):
        self.verts = []
        self.index = {}
        self.tris = []

    def vertex(self, p):
        key = (p[0], p[1], p[2])
        if key not in self.index:
            self.index[key] = len(self.verts)
            self.verts.append(list(p))
        return self.index[key]

    def triangle(self, a, b, c, outward):
        ia, ib, ic = self.vertex(a), self.vertex(b), self.vertex(c)
        n = cross(sub(b, a), sub(c, a))
        assert dot(n, n) != 0, "degenerate triangle"
        if dot(n, outward) < 0:
            ib, ic = ic, ib
        self.tris.append([ia, ib, ic])


def build_panel():
    m = MeshBuilder()
    for i in range(len(XS) - 1):
        for j in range(len(YS) - 1):
            x0, x1, y0, y1 = XS[i], XS[i + 1], YS[j], YS[j + 1]
            a = [x0, y0, skin_z(x0)]
            b = [x1, y0, skin_z(x1)]
            c = [x1, y1, skin_z(x1)]
            d = [x0, y1, skin_z(x0)]
            up = [F(0), F(0), F(1)]
            m.triangle(a, b, c, up)
            m.triangle(a, c, d, up)
    for i in range(len(XS) - 1):
        x0, x1 = XS[i], XS[i + 1]
        t0 = [x0, Y_SIDE, skin_z(x0)]
        t1 = [x1, Y_SIDE, skin_z(x1)]
        b0 = [x0, Y_SIDE, BOTTOM]
        b1 = [x1, Y_SIDE, BOTTOM]
        out = [F(0), F(1), F(0)]
        m.triangle(b0, b1, t1, out)
        m.triangle(b0, t1, t0, out)
    ze = skin_z(X_END)
    for j in range(len(YS) - 1):
        y0, y1 = YS[j], YS[j + 1]
        t0 = [X_END, y0, ze]
        t1 = [X_END, y1, ze]
        b0 = [X_END, y0, BOTTOM]
        b1 = [X_END, y1, BOTTOM]
        out = [F(1), F(0), F(0)]
        m.triangle(b0, b1, t1, out)
        m.triangle(b0, t1, t0, out)
    directed = set()
    undirected = {}
    for t in m.tris:
        for k in range(3):
            e = (t[k], t[(k + 1) % 3])
            assert e not in directed, "inconsistent orientation"
            directed.add(e)
            key = (min(e), max(e))
            undirected[key] = undirected.get(key, 0) + 1
    for count in undirected.values():
        assert count <= 2, "non-manifold edge"
    return m


# ------------------------------------------------------------------ exact line-triangle


def intersect(n, d, tri):
    """(s, interior) for the line n + s d and the closed triangle, or None."""
    a, b, c = tri
    e1 = sub(b, a)
    e2 = sub(c, a)
    pv = cross(d, e2)
    det = dot(e1, pv)
    if det == 0:
        return None
    tv = sub(n, a)
    u = dot(tv, pv) / det
    qv = cross(tv, e1)
    v = dot(d, qv) / det
    if u < 0 or v < 0 or u + v > 1:
        return None
    s = dot(e2, qv) / det
    interior = u > 0 and v > 0 and u + v < 1
    return s, interior


def nearest(verts, tris, n, d):
    best = None
    for k, t in enumerate(tris):
        r = intersect(n, d, [verts[t[0]], verts[t[1]], verts[t[2]]])
        if r is None:
            continue
        s, interior = r
        if best is None or abs(s) < abs(best[0]):
            best = (s, [(k, interior)])
        elif abs(s) == abs(best[0]):
            best[1].append((k, interior))
    return best


# ------------------------------------------------------------------ vector points


def unit(v, den):
    out = [F(c, den) for c in v]
    assert dot(out, out) == 1
    return out


def facet_z(m, x, y):
    """z of the skin facet above (x, y) along +z (the facet is linear in x only)."""
    r = nearest(m.verts, m.tris, [x, y, F(0)], [F(0), F(0), F(1)])
    return r[0]


def points(m):
    up = [F(0), F(0), F(1)]
    side = [F(0), F(1), F(0)]
    end = [F(1), F(0), F(0)]
    pts = [
        ("s1", [F(0), F(0), F(0)], up, True),
        ("s2", [F(-3, 8), F(1, 4), skin_z(F(-3, 8))], unit([5, 0, 12], 13), True),
        ("s3", [F(3, 8), F(-1, 4), skin_z(F(3, 8))], unit([-5, 0, 12], 13), True),
        ("s4", [F(1, 4), F(1, 4), skin_z(F(1, 4))], unit([-7, 0, 24], 25), True),
        ("f1", [F(-5, 32), Y_SIDE, F(-1, 8)], side, True),
        ("f2", [F(7, 32), Y_SIDE, F(-3, 16)], side, True),
        ("f3", [F(-13, 32), Y_SIDE, F(-5, 32)], side, True),
        ("e1", [X_END, F(-3, 32), F(-1, 8)], end, True),
        ("u1", [F(3, 32), F(1, 32), skin_z(F(3, 32))], up, False),
        ("u2", [F(11, 32), Y_SIDE + F(1, 512), F(-1, 16)], side, False),
    ]
    x1, y1 = F(5, 32), F(-5, 32)
    x3, y3 = F(-7, 32), F(-1, 32)
    extra = [
        ("m1", [x1, y1, facet_z(m, x1, y1) + F(6, 1000)], up, True),
        ("m2", [F(3, 5), F(0), F(9, 50)], up, False),
        ("m3", [x3, y3, skin_z(x3) - F(1, 256)], up, False),
    ]
    out = []
    for group in (pts, extra):
        rows = []
        for name, p, d, locked in group:
            rows.append((name, [exact(c) for c in p], [exact(c) for c in d], locked))
        out.append(rows)
    return out


def expectation(m, rows):
    exp = []
    for name, n, d, _locked in rows:
        r = nearest(m.verts, m.tris, n, d)
        dd = dot(d, d)
        # |s| |d| <= SEARCH  <=>  s^2 |d|^2 <= SEARCH^2 (exact, no square root).
        if r is None or r[0] * r[0] * dd > SEARCH * SEARCH:
            exp.append({"name": name, "status": "no_intersection"})
            continue
        s, hits = r
        tris = [k for k, _ in hits]
        interior = len(hits) == 1 and hits[0][1]
        exp.append(
            {
                "name": name,
                "status": "hit",
                "deviation": float(s * dd),
                "triangles": tris,
                "interior": interior,
            }
        )
    return exp


def main():
    check = "--check" in sys.argv[1:]
    m = build_panel()
    r = rotation(QUAT)
    for i in range(3):
        for j in range(3):
            assert dot(r[i], r[j]) == (1 if i == j else 0)
    data = [[float(c) for c in add(mat_vec(r, v), TRANS)] for v in m.verts]
    rt = transpose(r)
    t_inv = scale(mat_vec(rt, TRANS), -1)
    panel_rows, extra_rows = points(m)

    def rows_json(rows):
        return [
            {"name": n, "nominal": [float(c) for c in p], "vector": [float(c) for c in d], "locked": lk}
            for n, p, d, lk in rows
        ]

    doc = {
        "about": "ALN.RPS.VECTOR.SURF reference; generated by make_panel_mesh.py (CC0-1.0, invented data).",
        "search_length_m": float(SEARCH),
        "vertices": data,
        "triangles": m.tris,
        "points": rows_json(panel_rows),
        "extra_points": rows_json(extra_rows),
        "expected_rotation": [[float(c) for c in row] for row in rt],
        "expected_translation": [float(c) for c in t_inv],
        "expected": {
            "panel": expectation(m, panel_rows),
            "misses": expectation(m, panel_rows + extra_rows),
        },
    }
    text = json.dumps(doc, indent=1, sort_keys=False) + "\n"
    if check:
        old = OUT.read_bytes().decode("utf-8") if OUT.exists() else ""
        if old != text:
            print("panel_mesh.json is out of date; run make_panel_mesh.py", file=sys.stderr)
            return 1
        return 0
    with open(OUT, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)
    return 0


if __name__ == "__main__":
    sys.exit(main())
