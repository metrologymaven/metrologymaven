#!/usr/bin/env python3
"""GEO.CAD.NOMINAL.MERGE fixtures and expected values (independent stdlib Python, CC-BY-4.0).

Writes into fixtures/geo/cad/nominal/:
  split_faces.json    AC-1, AC-2: one body (an open sheet of independent faces):
                      - a hole split into two half-cylinder faces f.hole.a (0 to pi) and f.hole.b
                        (pi to 2 pi), exact rational NURBS (two 90-degree spans per half, weights
                        1, sqrt(1/2), 1; after Piegl and Tiller, The NURBS Book, ch. 7), sense
                        reversed (material inside), radius 2^-8 m, axis +Z through (2^-4, 2^-5);
                      - a plane (z = 2^-6) split into three analytic patches f.top.1, f.top.2,
                        f.top.3, each with its own placement: f.top.2 turned 90 degrees in the
                        plane, f.top.3 with axis -Z and sense reversed (the same out-of-material
                        normal +Z);
                      - a coaxial boss f.boss of radius 2^-7 m (a NURBS half cylinder, sense same).
  merge_cases.json    bodies of the other cases:
                      - material (AC-3): a hole half and a boss half of equal radius on one axis,
                        and two coplanar planes with opposite out-of-material normals;
                      - radius (AC-4): two hole halves on one axis whose radii differ by 2e-7 m;
                      - bands: two coaxial analytic cylinder bands, stacked, the second placed
                        with axis -Z, with their circle, seam and vertex entities (the touching
                        circles, the collinear seams and the coincident vertices are compatible).
  merge_expected.json the expected proposals and singles of every case and the merged extents.

Run:  python fixtures/geo/cad/nominal/make_merge_fixtures.py          (writes the three files)
      python fixtures/geo/cad/nominal/make_merge_fixtures.py --check  (fails if anything is stale)

How the expected values are made (never by running the Rust code; shares no code with it):
- Every generating value is a dyadic rational (plus the AC-4 radius 2^-8 + 2e-7 as binary64),
  every direction an exact axis-aligned unit vector. The NURBS control points are computed from
  them in exact rational arithmetic and rounded to binary64 once; the only irrational input is
  the weight sqrt(1/2) from math.sqrt (correctly rounded, the same on every platform). No other
  libm function is used.
- The oracle groups the *generating* elements (the analytic values each face, edge or vertex was
  made from, not anything recognised) by the leaf's rules, in exact rational arithmetic: labels
  ascending bytewise; same kind and material side (a plane's side is its out-of-material normal);
  lengths compared squared against the tolerance squared, so no square root is taken; with
  axis-aligned exact directions an angle within 1e-9 rad means equal directions (or opposite, for
  primitives whose direction does not matter), which the script asserts is the only case used.
  The floors 2^-47 M and 2^-1000 are computed and asserted to lie below the tolerances, so the
  tolerances given are the ones applied.
- The true deviation of each merged group is the largest exact distance from a member's
  generating geometry to the representative's (here a radius difference, or 0); the Rust bound
  must be at least that (and not much more for these well-aligned members).
- Merged extents are the hull of the members' extents in the representative's placement:
  plane boxes from the patch corners mapped exactly, axial ranges from the band heights and seam
  ranges, the touching full circles one full turn.
- Self-check: each NURBS face is evaluated in exact rational arithmetic (Cox-de Boor in
  fractions) on a 9 x 9 grid, its distance to the generating cylinder computed with 50-digit
  decimals, and the script fails unless every distance is below 1e-15 m.
"""

import json
import math
import sys
from decimal import Decimal, getcontext
from fractions import Fraction as Q
from pathlib import Path

ROOT = Path(__file__).resolve().parents[4]
OUT = ROOT / "fixtures" / "geo" / "cad" / "nominal"
LICENSE = "CC-BY-4.0"
getcontext().prec = 50

S = math.sqrt(0.5)
TAU = math.tau  # constant, not computed by libm

EX, EY, EZ = (Q(1), Q(0), Q(0)), (Q(0), Q(1), Q(0)), (Q(0), Q(0), Q(1))

# Generating values (metres).
XH, YH = Q(1, 16), Q(1, 32)  # hole axis
RH = Q(1, 256)  # hole radius
RB = Q(1, 128)  # boss radius
H = Q(1, 64)  # plate thickness, top plane height
W = Q(1, 32)  # patch width along x
Y0, D = Q(1, 16), Q(1, 32)  # patch strip y range [Y0, Y0 + D]
LEN_TOL = Q(1e-7)
ANG_TOL = Q(1e-9)


def neg(v):
    return tuple(-x for x in v)


def add(a, b):
    return tuple(x + y for x, y in zip(a, b))


def sub(a, b):
    return tuple(x - y for x, y in zip(a, b))


def mul(k, v):
    return tuple(k * x for x in v)


def dot(a, b):
    acc = Q(0)
    for x, y in zip(a, b):
        acc += x * y
    return acc


def cross(a, b):
    return (a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0])


def f3(v):
    return [float(x) for x in v]


def frame_json(o, z, x):
    return {"origin": f3(o), "axis": f3(z), "ref_dir": f3(x)}


# ---------------------------------------------------------------- body script builder


class Body:
    def __init__(self, body_id):
        self.body_id = body_id
        self.vertices, self.edges, self.coedges, self.loops, self.faces = [], [], [], [], []
        self.gen = []  # generating elements for the oracle

    def vertex(self, p, label):
        self.vertices.append({"label": label, "point": f3(p)})
        self.gen.append({"label": label, "kind": "point", "material": None, "o": p, "extent": None})
        return len(self.vertices) - 1

    def edge(self, curve, start, end, rng, label, gen):
        self.edges.append({"label": label, "curve": curve, "start": start, "end": end, "range": [float(r) for r in rng]})
        if gen is not None:
            gen["label"] = label
            self.gen.append(gen)
        return len(self.edges) - 1

    def coedge(self, e, sense, pcurve=None):
        self.coedges.append({"label": f"c.{len(self.coedges)}", "edge": e, "sense": sense, "pcurve": pcurve})
        return len(self.coedges) - 1

    def loop(self, cs, label):
        self.loops.append({"label": label, "coedges": cs, "outer": True})
        return len(self.loops) - 1

    def face(self, surface, sense, loops, label, gen):
        self.faces.append({"label": label, "loops": loops, "sense": sense, "surface": surface})
        gen["label"] = label
        self.gen.append(gen)

    def json(self, description):
        return {
            "body_id": self.body_id,
            "description": description,
            "license": LICENSE,
            "vertices": self.vertices,
            "edges": self.edges,
            "coedges": self.coedges,
            "loops": self.loops,
            "faces": self.faces,
            "shells": [{"closed": False, "faces": list(range(len(self.faces)))}],
        }


def line_curve(a, b):
    """Analytic line from a to b (axis-aligned): runs along ref_dir from origin a, range [0, |b - a|]."""
    d = sub(b, a)
    nz = [i for i in range(3) if d[i] != 0]
    assert len(nz) == 1, "axis-aligned edges only"
    length = abs(d[nz[0]])
    x = mul(1 / length, d)
    z = EZ if x[2] == 0 else EY  # a unit vector perpendicular to x
    curve = dict(type="line", **frame_json(a, z, x))
    return curve, length, x


def plane_patch(b, label, corners, origin, z, x, sense):
    """A plane face bounded by the closed polygon `corners` (axis-aligned sides), not shared."""
    vs = [b.vertex(p, f"v.{label[2:]}.{k}") for k, p in enumerate(corners)]
    cs = []
    for k in range(len(corners)):
        a, c = corners[k], corners[(k + 1) % len(corners)]
        curve, length, xd = line_curve(a, c)
        gen = {"kind": "line", "material": None, "o": a, "d": xd, "extent": ("axial", Q(0), length)}
        e = b.edge(curve, vs[k], vs[(k + 1) % len(corners)], (0, length), f"e.{label[2:]}.{k}", gen)
        cs.append(b.coedge(e, "same"))
    lp = b.loop(cs, f"l.{label[2:]}")
    y = cross(z, x)
    loc = [(dot(sub(p, origin), x), dot(sub(p, origin), y)) for p in corners]
    box = ("planar", min(p[0] for p in loc), max(p[0] for p in loc), min(p[1] for p in loc), max(p[1] for p in loc))
    material = "outside" if sense == "same" else "inside"
    n_out = z if material == "outside" else neg(z)
    gen = {"kind": "plane", "material": material, "o": origin, "d": n_out, "z": z, "x": x, "extent": box}
    b.face(dict(type="plane", **frame_json(origin, z, x)), sense, [lp], label, gen)


# Unit half circles in the local (X, Y) plane, two 90-degree spans each.
HALF_A = [(Q(1), Q(0)), (Q(1), Q(1)), (Q(0), Q(1)), (Q(-1), Q(1)), (Q(-1), Q(0))]  # 0 to pi
HALF_B = [(-cx, -cy) for cx, cy in HALF_A]  # pi to 2 pi
HALF_W = [1.0, S, 1.0, S, 1.0]
K_HALF = [0.0, 0.0, 0.0, 0.5, 0.5, 1.0, 1.0, 1.0]
K_LIN = [0.0, 0.0, 1.0, 1.0]


def nurbs_curve(ctrl, weights, knots, degree):
    return {"type": "nurbs", "degree": degree, "knots": knots, "ctrl": ctrl, "weights": weights, "periodic": False}


def half_cylinder(b, label, centre, r, z0, z1, half, sense):
    """A NURBS half-cylinder face over its whole parameter square, bounded by its four boundary
    iso-curves (NURBS edges with line pcurves), as GEO.CAD.NOMINAL.RECOG reads such faces."""
    ctrl, w = [], []
    for i, (cx, cy) in enumerate(half):
        for z in (z0, z1):
            ctrl.append(f3((centre[0] + r * cx, centre[1] + r * cy, z)))
            w.append(HALF_W[i])
    surf = {"type": "nurbs", "degree_u": 2, "degree_v": 1, "knots_u": K_HALF, "knots_v": K_LIN, "n_u": 5, "n_v": 2,
            "ctrl": ctrl, "weights": w, "periodic_u": False, "periodic_v": False}
    self_check(surf, centre, r)
    n_u, n_v = 5, 2

    def row(j):
        return nurbs_curve([ctrl[i * n_v + j] for i in range(n_u)], [w[i * n_v + j] for i in range(n_u)], K_HALF, 2)

    def col(i):
        return nurbs_curve([ctrl[i * n_v + j] for j in range(n_v)], [w[i * n_v + j] for j in range(n_v)], K_LIN, 1)

    tag = label[2:]
    corners = [ctrl[0], ctrl[(n_u - 1) * n_v], ctrl[(n_u - 1) * n_v + 1], ctrl[1]]
    vs = []
    for k, p in enumerate(corners):
        b.vertices.append({"label": f"v.{tag}.{k}", "point": p})  # not oracle elements (faces only)
        vs.append(len(b.vertices) - 1)
    e0 = b.edge(row(0), vs[0], vs[1], (0, 1), f"e.{tag}.0", None)
    e1 = b.edge(col(n_u - 1), vs[1], vs[2], (0, 1), f"e.{tag}.1", None)
    e2 = b.edge(row(n_v - 1), vs[3], vs[2], (0, 1), f"e.{tag}.2", None)
    e3 = b.edge(col(0), vs[0], vs[3], (0, 1), f"e.{tag}.3", None)
    cs = [
        b.coedge(e0, "same", {"type": "line2", "origin": [0.0, 0.0], "dir": [1.0, 0.0]}),
        b.coedge(e1, "same", {"type": "line2", "origin": [1.0, 0.0], "dir": [0.0, 1.0]}),
        b.coedge(e2, "reversed", {"type": "line2", "origin": [0.0, 1.0], "dir": [1.0, 0.0]}),
        b.coedge(e3, "reversed", {"type": "line2", "origin": [0.0, 0.0], "dir": [0.0, 1.0]}),
    ]
    lp = b.loop(cs, f"l.{tag}")
    material = "outside" if sense == "same" else "inside"
    gen = {"kind": "cylinder", "material": material, "o": (centre[0], centre[1], z0), "d": EZ, "r": r,
           "extent": None}
    b.face(surf, sense, [lp], label, gen)


def band(b, label, centre, r, z_lo, z_hi, flip, sense):
    """An analytic cylinder band between two wrapping circles and a seam (GEO.CAD.NOMINAL.DIRECT
    measures its axial extent). With `flip` the face and its circles are placed with axis -Z from
    the top."""
    tag = label[2:]
    z = neg(EZ) if flip else EZ
    origin = (centre[0], centre[1], z_hi if flip else z_lo)
    p_lo = (centre[0] + r, centre[1], z_lo)
    p_hi = (centre[0] + r, centre[1], z_hi)
    v_lo = b.vertex(p_lo, f"v.{tag}.bottom")
    v_hi = b.vertex(p_hi, f"v.{tag}.top")
    circles = []
    for v, zz, name in ((v_lo, z_lo, "bottom"), (v_hi, z_hi, "top")):
        c = (centre[0], centre[1], zz)
        gen = {"kind": "circle", "material": None, "o": c, "d": z, "x": EX, "r": r, "extent": ("angular", 0.0, TAU)}
        circles.append(b.edge(dict(type="circle", radius=float(r), **frame_json(c, z, EX)), v, v, (0, TAU),
                              f"e.{tag}.{name}", gen))
    curve, length, xd = line_curve(p_lo, p_hi)
    gen = {"kind": "line", "material": None, "o": p_lo, "d": xd, "extent": ("axial", Q(0), length)}
    seam = b.edge(curve, v_lo, v_hi, (0, length), f"e.{tag}.seam", gen)
    cs = [b.coedge(circles[0], "same"), b.coedge(seam, "same"), b.coedge(circles[1], "reversed"),
          b.coedge(seam, "reversed")]
    lp = b.loop(cs, f"l.{tag}")
    heights = [dot(sub(p, origin), z) for p in (p_lo, p_hi)]
    material = "outside" if sense == "same" else "inside"
    gen = {"kind": "cylinder", "material": material, "o": origin, "d": z, "r": r,
           "extent": ("axial", min(heights), max(heights))}
    b.face(dict(type="cylinder", radius=float(r), **frame_json(origin, z, EX)), sense, [lp], label, gen)


# ---------------------------------------------------------------- NURBS self-check


def full_basis(knots, p, t):
    # Degree-0 basis over every span, then Cox-de Boor up to degree p.
    m = len(knots) - 1
    nb = []
    for i in range(m):
        lo, hi = knots[i], knots[i + 1]
        if lo < hi and (lo <= t < hi or (t == knots[-1] and hi == knots[-1])):
            nb.append(Q(1))
        else:
            nb.append(Q(0))
    for k in range(1, p + 1):
        nxt = []
        for i in range(m - k):
            a = Q(0)
            if knots[i + k] != knots[i]:
                a += (t - knots[i]) / (knots[i + k] - knots[i]) * nb[i]
            if knots[i + k + 1] != knots[i + 1]:
                a += (knots[i + k + 1] - t) / (knots[i + k + 1] - knots[i + 1]) * nb[i + 1]
            nxt.append(a)
        nb = nxt
    return nb


def eval_surface(s, u, v):
    ku = [Q(k) for k in s["knots_u"]]
    kv = [Q(k) for k in s["knots_v"]]
    bu = full_basis(ku, s["degree_u"], u)
    bv = full_basis(kv, s["degree_v"], v)
    num, den = [Q(0)] * 3, Q(0)
    for i in range(s["n_u"]):
        for j in range(s["n_v"]):
            k = i * s["n_v"] + j
            wt = Q(s["weights"][k]) * bu[i] * bv[j]
            p = s["ctrl"][k]
            for c in range(3):
                num[c] += wt * Q(p[c])
            den += wt
    return [x / den for x in num]


def self_check(surf, centre, r):
    for i in range(9):
        for j in range(9):
            p = eval_surface(surf, Q(i, 8), Q(j, 8))
            dx, dy = p[0] - centre[0], p[1] - centre[1]
            rho = (Decimal(dx.numerator) / Decimal(dx.denominator)) ** 2
            rho += (Decimal(dy.numerator) / Decimal(dy.denominator)) ** 2
            dist = abs(rho.sqrt() - Decimal(r.numerator) / Decimal(r.denominator))
            if dist >= Decimal("1e-15"):
                raise SystemExit(f"NURBS self-check failed: {dist}")


# ---------------------------------------------------------------- oracle


AXES = {EX, EY, EZ, neg(EX), neg(EY), neg(EZ)}


def same_dir(a, b, signed):
    """Angle measure <= ANG_TOL, for exact axis-aligned unit directions."""
    assert a in AXES and b in AXES, "oracle handles axis-aligned directions only"
    return a == b or (not signed and a == neg(b))


def dist2_to_line(p, o, d):
    c = cross(sub(p, o), d)
    return dot(c, c)


def compatible(a, b, tol):
    """The leaf's compatibility rules on generating elements; lengths compared squared."""
    if a["kind"] != b["kind"]:
        return False
    t2 = tol * tol
    k = a["kind"]
    if k == "plane":
        return (same_dir(a["d"], b["d"], True) and dot(sub(b["o"], a["o"]), a["d"]) ** 2 <= t2
                and dot(sub(a["o"], b["o"]), b["d"]) ** 2 <= t2)
    if a["material"] != b["material"]:
        return False
    if k == "cylinder":
        return (same_dir(a["d"], b["d"], False) and dist2_to_line(b["o"], a["o"], a["d"]) <= t2
                and dist2_to_line(a["o"], b["o"], b["d"]) <= t2 and (a["r"] - b["r"]) ** 2 <= t2)
    if k == "line":
        return (same_dir(a["d"], b["d"], False) and dist2_to_line(b["o"], a["o"], a["d"]) <= t2
                and dist2_to_line(a["o"], b["o"], b["d"]) <= t2)
    if k == "circle":
        dd = sub(a["o"], b["o"])
        return same_dir(a["d"], b["d"], False) and dot(dd, dd) <= t2 and (a["r"] - b["r"]) ** 2 <= t2
    if k == "point":
        dd = sub(a["o"], b["o"])
        return dot(dd, dd) <= t2
    raise SystemExit(f"kind {k} not used by these fixtures")


def magnitude(gens):
    m = Q(0)
    for g in gens:
        for x in g["o"]:
            m = max(m, abs(x))
        if "r" in g:
            m = max(m, g["r"])
        e = g["extent"]
        if e is not None and e[0] in ("planar", "axial"):
            for x in e[1:]:
                m = max(m, abs(Q(x)))
    return m


def merged_extent(members):
    rep = members[0]
    ext = [m["extent"] for m in members]
    if any(e is None for e in ext):
        return {"type": "not_defined"}
    if rep["kind"] == "plane":
        x_r, z_r = rep["x"], rep["z"]
        y_r = cross(z_r, x_r)
        u0, u1, v0, v1 = rep["extent"][1:]
        for m in members[1:]:
            y_m = cross(m["z"], m["x"])
            _, a0, a1, b0, b1 = m["extent"]
            for xx in (a0, a1):
                for yy in (b0, b1):
                    q = add(add(m["o"], mul(xx, m["x"])), mul(yy, y_m))
                    px, py = dot(sub(q, rep["o"]), x_r), dot(sub(q, rep["o"]), y_r)
                    u0, u1, v0, v1 = min(u0, px), max(u1, px), min(v0, py), max(v1, py)
        return {"type": "planar", "u": [float(u0), float(u1)], "v": [float(v0), float(v1)]}
    if rep["kind"] in ("cylinder", "line"):
        lo, hi = rep["extent"][1], rep["extent"][2]
        for m in members[1:]:
            for h in m["extent"][1:]:
                z = dot(sub(add(m["o"], mul(h, m["d"])), rep["o"]), rep["d"])
                lo, hi = min(lo, z), max(hi, z)
        return {"type": "axial", "h": [float(lo), float(hi)]}
    if rep["kind"] == "circle":
        # Every circle of these fixtures is a full turn: the representative's own arc.
        assert all(e[0] == "angular" and e[1] == 0.0 and e[2] == TAU for e in ext)
        return {"type": "angular", "a": [0.0, TAU]}
    raise SystemExit("unexpected merged kind")


def true_deviation(members):
    """The largest distance from a member's generating geometry (over its extent) to the
    representative's, exactly. These fixtures only merge coaxial cylinders, coplanar planes,
    collinear lines, concentric coplanar circles and coincident points; anything else fails."""
    rep = members[0]
    worst = Q(0)
    for m in members[1:]:
        k = m["kind"]
        if k == "cylinder":
            assert dist2_to_line(m["o"], rep["o"], rep["d"]) == 0 and cross(m["d"], rep["d"]) == (0, 0, 0)
            d = abs(m["r"] - rep["r"])
        elif k == "plane":
            _, a0, a1, b0, b1 = m["extent"]
            y_m = cross(m["z"], m["x"])
            d = Q(0)
            for xx in (a0, a1):
                for yy in (b0, b1):
                    q = add(add(m["o"], mul(xx, m["x"])), mul(yy, y_m))
                    d = max(d, abs(dot(sub(q, rep["o"]), rep["d"])))
        elif k == "line":
            assert dist2_to_line(m["o"], rep["o"], rep["d"]) == 0 and cross(m["d"], rep["d"]) == (0, 0, 0)
            d = Q(0)
        elif k == "circle":
            assert m["o"] == rep["o"] and cross(m["d"], rep["d"]) == (0, 0, 0)
            d = abs(m["r"] - rep["r"])
        elif k == "point":
            assert m["o"] == rep["o"]
            d = Q(0)
        else:
            raise SystemExit(f"no exact deviation for {k}")
        worst = max(worst, d)
    return float(worst)


def oracle(gens, tol):
    floor = max(Q(2) ** -47 * magnitude(gens), Q(2) ** -1000)
    assert floor < tol and Q(2) ** -47 < ANG_TOL, "the floors must not be what is applied here"
    order = sorted(gens, key=lambda g: g["label"].encode())
    groups = []
    for g in order:
        for grp in groups:
            if compatible(grp[0], g, tol):
                grp.append(g)
                break
        else:
            groups.append([g])
    proposals, singles = [], []
    for grp in groups:
        if len(grp) == 1:
            singles.append(grp[0]["label"])
            continue
        rep = grp[0]
        proposals.append({
            "members": [m["label"] for m in grp],
            "kind": rep["kind"],
            "material": rep["material"],
            "method": "merged",
            "recognised_members": any(m.get("nurbs") for m in grp),
            "true_deviation_m": true_deviation(grp),
            "extent": merged_extent(grp),
        })
    return {"proposals": proposals, "singles": singles, "len_tol_m": float(tol)}


# ---------------------------------------------------------------- bodies


def mark_nurbs(b):
    for g in b.gen:
        if g["kind"] == "cylinder" and g["extent"] is None:
            g["nurbs"] = True


def split_faces():
    b = Body("6d657267652d73706c69742d30303031")
    c = (XH, YH)
    half_cylinder(b, "f.hole.a", c, RH, Q(0), H, HALF_A, "reversed")
    half_cylinder(b, "f.hole.b", c, RH, Q(0), H, HALF_B, "reversed")
    half_cylinder(b, "f.boss", c, RB, H, 2 * H, HALF_A, "same")

    def rect(x0, x1):
        return [(x0, Y0, H), (x1, Y0, H), (x1, Y0 + D, H), (x0, Y0 + D, H)]

    plane_patch(b, "f.top.1", rect(Q(0), W), (Q(0), Y0, H), EZ, EX, "same")
    plane_patch(b, "f.top.2", rect(W, 2 * W), (2 * W, Y0 + D, H), EZ, EY, "same")
    plane_patch(b, "f.top.3", rect(2 * W, 3 * W), (3 * W, Y0, H), neg(EZ), neg(EX), "reversed")
    mark_nurbs(b)
    return b


def material_case():
    b = Body("6d657267652d6d6174657269616c3031")
    c = (XH, YH)
    half_cylinder(b, "f.hole", c, RH, Q(0), H, HALF_A, "reversed")
    half_cylinder(b, "f.boss", c, RH, Q(0), H, HALF_B, "same")
    sq = [(Q(0), Q(0), Q(0)), (W, Q(0), Q(0)), (W, W, Q(0)), (Q(0), W, Q(0))]
    sq2 = [(W, Q(0), Q(0)), (2 * W, Q(0), Q(0)), (2 * W, W, Q(0)), (W, W, Q(0))]
    plane_patch(b, "f.wall.1", sq, (Q(0), Q(0), Q(0)), EZ, EX, "same")
    plane_patch(b, "f.wall.2", sq2, (W, Q(0), Q(0)), EZ, EX, "reversed")
    mark_nurbs(b)
    return b


R_AC4 = Q(float(RH) + 2e-7)  # binary64 2^-8 + 2e-7


def radius_case():
    b = Body("6d657267652d7261646975732d303031")
    c = (XH, YH)
    half_cylinder(b, "f.half.a", c, RH, Q(0), H, HALF_A, "reversed")
    half_cylinder(b, "f.half.b", c, R_AC4, Q(0), H, HALF_B, "reversed")
    mark_nurbs(b)
    return b


def bands_case():
    b = Body("6d657267652d62616e64732d30303031")
    c = (XH, YH)
    band(b, "f.band.1", c, RB, Q(0), H / 2, False, "same")
    band(b, "f.band.2", c, RB, H / 2, H, True, "same")
    return b


def faces_only(b):
    return [g for g in b.gen if g["label"].startswith("f.")]


def build():
    sf = split_faces()
    mat, rad, bands = material_case(), radius_case(), bands_case()
    cases = {
        "material": mat.json("AC-3: a hole and a boss half of equal radius on one axis, opposite material; "
                             "two coplanar planes with opposite out-of-material normals"),
        "radius": rad.json("AC-4: two hole halves on one axis, radii 2^-8 m and 2^-8 m + 2e-7 m"),
        "bands": bands.json("two stacked coaxial analytic bands, the second placed with axis -Z, with their "
                            "circle, seam and vertex entities"),
    }
    expected = {
        "description": "GEO.CAD.NOMINAL.MERGE expected proposals (make_merge_fixtures.py oracle on the "
                       "generating values; faces only except for bands, which uses every face, edge and vertex)",
        "license": LICENSE,
        "split_faces": oracle(faces_only(sf), LEN_TOL),
        "material": oracle(faces_only(mat), LEN_TOL),
        "radius_default": oracle(faces_only(rad), LEN_TOL),
        "radius_1e-6": oracle(faces_only(rad), Q(1e-6)),
        "bands": oracle(bands.gen, LEN_TOL),
        "ac4_radius_difference_m": float(R_AC4 - RH),
    }
    # The AC statements themselves, checked on the oracle's output.
    e = expected
    assert [p["members"] for p in e["split_faces"]["proposals"]] == [["f.hole.a", "f.hole.b"],
                                                                      ["f.top.1", "f.top.2", "f.top.3"]]
    assert e["split_faces"]["singles"] == ["f.boss"]
    assert e["material"]["proposals"] == []
    assert e["radius_default"]["proposals"] == [] and len(e["radius_1e-6"]["proposals"]) == 1
    return sf.json("AC-1, AC-2: a hole split into two half-cylinder faces, a plane split into three "
                   "patches, a coaxial boss of a different radius"), cases, expected


def dumps(obj):
    return json.dumps(obj, indent=1, sort_keys=True) + "\n"


def main():
    check = "--check" in sys.argv[1:]
    sf, cases, expected = build()
    files = {"split_faces.json": dumps(sf), "merge_cases.json": dumps({"bodies": cases, "license": LICENSE}),
             "merge_expected.json": dumps(expected)}
    if check:
        stale = [n for n, text in files.items()
                 if not (OUT / n).exists() or (OUT / n).read_text(encoding="utf-8") != text]
        if stale:
            raise SystemExit(f"stale: {stale}")
        print(f"{len(files)} files up to date")
    else:
        for n, text in files.items():
            (OUT / n).write_text(text, encoding="utf-8", newline="\n")
        print(f"wrote {len(files)} files")


if __name__ == "__main__":
    main()
