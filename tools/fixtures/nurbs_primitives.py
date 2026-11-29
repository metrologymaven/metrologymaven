#!/usr/bin/env python3
"""GEO.CAD.NOMINAL.RECOG fixtures: exact rational NURBS encodings of analytic primitives.

Independent Python reference (stdlib only, CC-BY-4.0). It never runs the Rust code and shares no
code with crates/fid-geo-cad or crates/fid-geo-nurbs.

Writes into fixtures/geo/cad/nominal/:
  nurbs_primitives.json  one body (fid-geo-cad topology script format) with five NURBS faces
                         without loops (plane, cylinder, cone, sphere, torus) and one analytic plane
                         face (the disc) whose outer loop is a NURBS full-circle edge and whose inner
                         loop is a slit along a NURBS line edge, both in the disc's plane. Key "expected": per label the generating
                         analytic values (kind, origin, axis, ref_dir, sizes) and the material side.
  cylinder_perturbed.json  the cylinder face alone, its control point (0, 0) moved 1e-6 m radially
                         outward (AC-3). Key "expected": the deviation of the perturbed surface from
                         the generating cylinder, maximised over the 17 x 17 grid.
  freeform.json          a bicubic B-spline bump (seed 21) that is no primitive (AC-2).

Run:  python tools/fixtures/nurbs_primitives.py           (writes the three files)
      python tools/fixtures/nurbs_primitives.py --check   (fails if a file is stale)

Constructions (after Piegl and Tiller, The NURBS Book, ch. 7 and 8; cited, not copied):
- full circle: degree 2, 9 control points on the circumscribed square, knots
  [0,0,0,1/4,1/4,1/2,1/2,3/4,3/4,1,1,1], weights 1 at the square's edge midpoints and
  w = sqrt(2)/2 at its corners;
- plane: a rational degree (2, 1) patch with coplanar control points (planar for any weights);
- cylinder and cone: the circle times a degree-1 direction between two coaxial circles (equal
  radii: cylinder; radii r0 and r0 + h tan(a): cone);
- sphere and torus: surfaces of revolution of a semicircle (degree 2, 5 points, knots
  [0,0,0,1/2,1/2,1,1,1]) or a full circle about the axis; control point (i, j) is the meridian
  point j turned to the circle point i, weight w_i w_j.

Every placement is a rational orthonormal frame (Pythagorean quadruples such as (1,2,2)/3), every
size is dyadic, the cone has tan(a) = 1/2 exactly. Control points are computed exactly in rationals
and rounded once to binary64; the weight w is sqrt(2)/2 at 60 digits, rounded once. The script then
checks, in exact rational arithmetic for positions (the binary64 data read back exactly) and 60-digit
square roots, that every point of a 33 x 33 parameter grid lies within 1e-15 m of the generating
primitive, and it finds the material side from the exact natural normal Su x Sv at the domain
centre turned by the face sense. The expected values are the generating values, never a fit.
"""

import json
import random
import sys
from decimal import Decimal, getcontext
from fractions import Fraction as Q
from pathlib import Path

getcontext().prec = 60

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "fixtures" / "geo" / "cad" / "nominal"
LICENSE = "CC-BY-4.0"
TOL_FIXTURE = Q(1, 10**15)


def die(msg):
    raise SystemExit("nurbs_primitives: " + msg)


# ---------------------------------------------------------------- exact helpers

def f(x):
    """Round a rational once to binary64 (correctly rounded)."""
    return float(x)


def fr(x):
    """The exact rational of a binary64 (or a rational unchanged)."""
    return Q(x)


def add(a, b):
    return [a[0] + b[0], a[1] + b[1], a[2] + b[2]]


def sub(a, b):
    return [a[0] - b[0], a[1] - b[1], a[2] - b[2]]


def mul(a, s):
    return [a[0] * s, a[1] * s, a[2] * s]


def dot(a, b):
    acc = Q(0)
    for k in range(3):
        acc = acc + a[k] * b[k]
    return acc


def cross(a, b):
    return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]


def dsqrt(x):
    """60-digit square root of a non-negative rational."""
    if x < 0:
        die("sqrt of a negative value")
    return (Decimal(x.numerator) / Decimal(x.denominator)).sqrt()


def datan(x):
    """60-digit arctangent of a rational |x| <= 1/2 by its Taylor series."""
    x = Decimal(x.numerator) / Decimal(x.denominator)
    term, acc, k = x, Decimal(0), 0
    while True:
        add_ = term / (2 * k + 1)
        if add_ == 0 or abs(add_) < Decimal(10) ** -70:
            break
        acc = acc + (add_ if k % 2 == 0 else -add_)
        term = term * x * x
        k = k + 1
    return acc


W = float(Decimal(2).sqrt() / 2)  # the corner weight sqrt(2)/2, rounded once


def frame(o, z, x):
    """A rational orthonormal frame (checked), origin dyadic."""
    if dot(z, z) != 1 or dot(x, x) != 1 or dot(z, x) != 0:
        die("frame is not orthonormal")
    return {"o": o, "z": z, "x": x, "y": cross(z, x)}


def world(fr_, a, b, c):
    """O + a X + b Y + c Z, exact."""
    return add(add(add(fr_["o"], mul(fr_["x"], a)), mul(fr_["y"], b)), mul(fr_["z"], c))


# Unit square of the full circle and its weights.
SQ = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1), (1, 0)]
SQW = [1.0, W, 1.0, W, 1.0, W, 1.0, W, 1.0]
CIRCLE_KNOTS = [0.0, 0.0, 0.0, 0.25, 0.25, 0.5, 0.5, 0.75, 0.75, 1.0, 1.0, 1.0]
HALF = [(0, -1), (1, -1), (1, 0), (1, 1), (0, 1)]
HALFW = [1.0, W, 1.0, W, 1.0]
HALF_KNOTS = [0.0, 0.0, 0.0, 0.5, 0.5, 1.0, 1.0, 1.0]


def pt(p):
    return [f(p[0]), f(p[1]), f(p[2])]


# ---------------------------------------------------------------- rational B-spline evaluation

def span_basis(knots, p, n, t):
    """Values and first derivatives of the p+1 non-zero basis functions at t (exact), and the span
    (right-continuous; at the domain end the last non-empty span)."""
    k = [fr(x) for x in knots]
    if t >= k[n]:
        s = n - 1
        while k[s] == k[s + 1]:
            s = s - 1
    else:
        s = p
        while not (k[s] <= t < k[s + 1]):
            s = s + 1

    def N(i, q):
        if q == 0:
            return Q(1) if i == s else Q(0)
        out = Q(0)
        d1 = k[i + q] - k[i]
        if d1 != 0:
            out = out + (t - k[i]) / d1 * N(i, q - 1)
        d2 = k[i + q + 1] - k[i + 1]
        if d2 != 0:
            out = out + (k[i + q + 1] - t) / d2 * N(i + 1, q - 1)
        return out

    def dN(i, q):
        out = Q(0)
        d1 = k[i + q] - k[i]
        if d1 != 0:
            out = out + Q(q) / d1 * N(i, q - 1)
        d2 = k[i + q + 1] - k[i + 1]
        if d2 != 0:
            out = out - Q(q) / d2 * N(i + 1, q - 1)
        return out

    idx = list(range(s - p, s + 1))
    return idx, [N(i, p) for i in idx], [dN(i, p) for i in idx]


def surf_eval(s, u, v):
    """Exact position, S_u and S_v of a rational surface script at rationals (u, v)."""
    iu, nu, dnu = span_basis(s["knots_u"], s["degree_u"], s["n_u"], u)
    iv, nv, dnv = span_basis(s["knots_v"], s["degree_v"], s["n_v"], v)
    A, Au, Av = [Q(0)] * 3, [Q(0)] * 3, [Q(0)] * 3
    Wt, Wu, Wv = Q(0), Q(0), Q(0)
    for a, i in enumerate(iu):
        for b, j in enumerate(iv):
            k = i * s["n_v"] + j
            w = fr(s["weights"][k]) if s["weights"] is not None else Q(1)
            P = [fr(c) for c in s["ctrl"][k]]
            for c in range(3):
                A[c] = A[c] + nu[a] * nv[b] * w * P[c]
                Au[c] = Au[c] + dnu[a] * nv[b] * w * P[c]
                Av[c] = Av[c] + nu[a] * dnv[b] * w * P[c]
            Wt = Wt + nu[a] * nv[b] * w
            Wu = Wu + dnu[a] * nv[b] * w
            Wv = Wv + nu[a] * dnv[b] * w
    S = [A[c] / Wt for c in range(3)]
    Su = [(Au[c] - Wu * S[c]) / Wt for c in range(3)]
    Sv = [(Av[c] - Wv * S[c]) / Wt for c in range(3)]
    return S, Su, Sv


def curve_eval(c, t):
    idx, n, _ = span_basis(c["knots"], c["degree"], len(c["ctrl"]), t)
    A, Wt = [Q(0)] * 3, Q(0)
    for a, i in enumerate(idx):
        w = fr(c["weights"][i]) if c["weights"] is not None else Q(1)
        P = [fr(x) for x in c["ctrl"][i]]
        for k in range(3):
            A[k] = A[k] + n[a] * w * P[k]
        Wt = Wt + n[a] * w
    return [A[k] / Wt for k in range(3)]


# ---------------------------------------------------------------- distances to the primitives

def local(g, q):
    d = sub(q, g["frame"]["o"])
    return dot(d, g["frame"]["x"]), dot(d, g["frame"]["y"]), dot(d, g["frame"]["z"])


def distance(g, q):
    """60-digit distance from q (exact rational point) to the generating primitive g."""
    x, y, z = local(g, q)
    k = g["kind"]
    if k == "plane":
        return abs(Decimal(z.numerator) / Decimal(z.denominator))
    rho = dsqrt(x * x + y * y)
    dz = Decimal(z.numerator) / Decimal(z.denominator)
    if k == "cylinder":
        return abs(rho - Decimal(g["radius"]))
    if k == "cone":
        t = g["tan"]
        lin = rho - Decimal(g["radius"]) - dz * (Decimal(t.numerator) / Decimal(t.denominator))
        return abs(lin) / dsqrt(1 + t * t)
    if k == "sphere":
        return abs(dsqrt(x * x + y * y + z * z) - Decimal(g["radius"]))
    if k == "torus":
        d = rho - Decimal(g["major_radius"])
        return abs((d * d + dz * dz).sqrt() - Decimal(g["minor_radius"]))
    if k == "circle":
        d = rho - Decimal(g["radius"])
        return (d * d + dz * dz).sqrt()
    if k == "line":
        # The line runs along X: distance is hypot(y, z).
        return dsqrt(y * y + z * z)
    die("kind " + k)


def outward(g, q):
    """The direction from the primitive's inner side to its outer side at q (rational, unnormalised):
    away from the axis (cylinder, cone), the centre (sphere) or the tube circle (torus); +Z of a plane."""
    x, y, z = local(g, q)
    fr_ = g["frame"]
    k = g["kind"]
    if k == "plane":
        return fr_["z"]
    radial = add(mul(fr_["x"], x), mul(fr_["y"], y))
    if k in ("cylinder", "cone"):
        return radial
    if k == "sphere":
        return sub(q, fr_["o"])
    if k == "torus":
        # q minus its tube-circle centre: radial * (1 - R / rho) + z Z; the sign of (1 - R/rho) is
        # that of rho - R, decided exactly through rho^2 - R^2.
        rho2 = x * x + y * y
        R = fr(g["major_radius"])
        s = 1 if rho2 > R * R else -1
        return add(mul(radial, s), mul(fr_["z"], z))
    die("kind " + k)


# ---------------------------------------------------------------- the primitives

PLANE = {"kind": "plane", "frame": frame([Q(1, 128), Q(-1, 64), Q(1, 256)], [Q(1, 3), Q(2, 3), Q(2, 3)],
                                          [Q(2, 3), Q(1, 3), Q(-2, 3)])}
CYL = {"kind": "cylinder", "radius": 0.0125,
       "frame": frame([Q(3, 1024), Q(1, 256), Q(-1, 128)], [Q(2, 7), Q(3, 7), Q(6, 7)], [Q(3, 7), Q(-6, 7), Q(2, 7)]),
       "heights": [Q(-1, 128), Q(1, 64)]}
CONE = {"kind": "cone", "radius": 0.01, "tan": Q(1, 2),
        "frame": frame([Q(-5, 1024), Q(1, 512), Q(1, 1024)], [Q(1, 9), Q(4, 9), Q(8, 9)], [Q(4, 9), Q(7, 9), Q(-4, 9)]),
        "heights": [Q(0), Q(1, 64)]}
SPH = {"kind": "sphere", "radius": 0.015,
       "frame": frame([Q(1, 512), Q(-3, 1024), Q(1, 256)], [Q(2, 11), Q(6, 11), Q(9, 11)],
                      [Q(6, 11), Q(7, 11), Q(-6, 11)])}
TOR = {"kind": "torus", "major_radius": 0.02, "minor_radius": 0.005,
       "frame": frame([Q(1, 1024), Q(1, 512), Q(-3, 1024)], [Q(4, 9), Q(4, 9), Q(7, 9)], [Q(1, 9), Q(-8, 9), Q(4, 9)])}
CIRC = {"kind": "circle", "radius": 0.01,
        "frame": frame([Q(-1, 256), Q(3, 512), Q(1, 128)], [Q(2, 7), Q(3, 7), Q(6, 7)], [Q(6, 7), Q(2, 7), Q(-3, 7)])}
# The line lies in the circle's plane, inside the disc: from the centre - X/256 along X, length 1/128.
LINE = {"kind": "line", "length": Q(1, 128),
        "frame": frame(sub(CIRC["frame"]["o"], mul(CIRC["frame"]["x"], Q(1, 256))), CIRC["frame"]["z"],
                       CIRC["frame"]["x"])}


def plane_surface(g):
    fr_ = g["frame"]
    a = [Q(-1, 64), Q(1, 256), Q(1, 64)]
    shear = [Q(0), Q(1, 512), Q(-1, 1024)]
    b = [Q(-1, 128), Q(1, 64)]
    ctrl, w = [], []
    for i in range(3):
        for j in range(2):
            ctrl.append(pt(world(fr_, a[i], b[j] + shear[i], Q(0))))
            w.append([1.0, 0.5, 1.0][i])
    return {"type": "nurbs", "degree_u": 2, "degree_v": 1, "knots_u": [0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            "knots_v": [0.0, 0.0, 1.0, 1.0], "n_u": 3, "n_v": 2, "ctrl": ctrl, "weights": w,
            "periodic_u": False, "periodic_v": False}


def ruled_surface(g, radii):
    """Circle (u) times a degree-1 direction (v) between the circles at heights h0, h1 of radii r0, r1."""
    fr_ = g["frame"]
    ctrl, w = [], []
    for i in range(9):
        for j in range(2):
            r = radii[j]
            ctrl.append(pt(world(fr_, r * SQ[i][0], r * SQ[i][1], g["heights"][j])))
            w.append(SQW[i])
    return {"type": "nurbs", "degree_u": 2, "degree_v": 1, "knots_u": CIRCLE_KNOTS, "knots_v": [0.0, 0.0, 1.0, 1.0],
            "n_u": 9, "n_v": 2, "ctrl": ctrl, "weights": w, "periodic_u": False, "periodic_v": False}


def revolved_surface(g, meridian, mw, mknots):
    """Revolve meridian points (rho, z) about the axis: control point (i, j) = meridian j turned to
    circle point i, weight w_i w_j (the product rounded once)."""
    fr_ = g["frame"]
    ctrl, w = [], []
    for i in range(9):
        for j in range(len(meridian)):
            rho, z = meridian[j]
            ctrl.append(pt(world(fr_, rho * SQ[i][0], rho * SQ[i][1], z)))
            w.append(f(fr(SQW[i]) * fr(mw[j])))
    return {"type": "nurbs", "degree_u": 2, "degree_v": 2, "knots_u": CIRCLE_KNOTS, "knots_v": mknots,
            "n_u": 9, "n_v": len(meridian), "ctrl": ctrl, "weights": w, "periodic_u": False, "periodic_v": False}


def surfaces():
    r = fr(CYL["radius"])
    r0 = fr(CONE["radius"])
    r1 = r0 + CONE["heights"][1] * CONE["tan"]
    rs = fr(SPH["radius"])
    R, rt = fr(TOR["major_radius"]), fr(TOR["minor_radius"])
    return {
        "plane": plane_surface(PLANE),
        "cylinder": ruled_surface(CYL, [r, r]),
        "cone": ruled_surface(CONE, [r0, r1]),
        "sphere": revolved_surface(SPH, [(rs * a, rs * b) for a, b in HALF], HALFW, HALF_KNOTS),
        "torus": revolved_surface(TOR, [(R + rt * a, rt * b) for a, b in SQ], SQW, CIRCLE_KNOTS),
    }


def line_curve(g):
    fr_ = g["frame"]
    L = g["length"]
    ctrl = [pt(world(fr_, s, Q(0), Q(0))) for s in (Q(0), L * Q(3, 10), L)]
    return {"type": "nurbs", "degree": 2, "knots": [0.0, 0.0, 0.0, 1.0, 1.0, 1.0], "ctrl": ctrl,
            "weights": [1.0, 0.75, 1.0], "periodic": False}


def circle_curve(g):
    fr_ = g["frame"]
    r = fr(g["radius"])
    ctrl = [pt(world(fr_, r * a, r * b, Q(0))) for a, b in SQ]
    return {"type": "nurbs", "degree": 2, "knots": CIRCLE_KNOTS, "ctrl": ctrl, "weights": SQW, "periodic": False}


# ---------------------------------------------------------------- checks

def grid(n):
    return [Q(i, n - 1) for i in range(n)]


def check_surface(name, s, g):
    worst = Decimal(0)
    for u in grid(33):
        for v in grid(33):
            S, _, _ = surf_eval(s, u, v)
            d = distance(g, S)
            if d > worst:
                worst = d
    if worst > Decimal(TOL_FIXTURE.numerator) / Decimal(TOL_FIXTURE.denominator):
        die(f"{name}: NURBS deviates {worst} m from the primitive")


def check_curve(name, c, g):
    worst = Decimal(0)
    for t in grid(65):
        d = distance(g, curve_eval(c, t))
        if d > worst:
            worst = d
    if worst > Decimal(TOL_FIXTURE.numerator) / Decimal(TOL_FIXTURE.denominator):
        die(f"{name}: NURBS curve deviates {worst} m from the primitive")


def material(s, g, sense):
    """Outside when the out-of-material normal (Su x Sv, negated for a reversed face) points to the
    primitive's outer side at the domain centre (decided exactly)."""
    S, Su, Sv = surf_eval(s, Q(1, 2), Q(1, 2))
    n = cross(Su, Sv)
    side = dot(n, outward(g, S))
    if side == 0:
        die("material side undecided")
    natural_out = side > 0
    return "outside" if natural_out == (sense == "same") else "inside"


def expected_entry(g, extra):
    fr_ = g["frame"]
    e = {"kind": g["kind"], "origin": pt(fr_["o"]), "axis": pt(fr_["z"]), "ref_dir": pt(fr_["x"])}
    for k in ("radius", "major_radius", "minor_radius"):
        if k in g:
            e[k] = g[k]
    if g["kind"] == "cone":
        # Half-angle atan(1/2) at 60 digits, rounded once; the radius is the one at the origin.
        e["half_angle"] = float(datan(g["tan"]))
    e.update(extra)
    return e


# ---------------------------------------------------------------- bodies

def primitives_body():
    surf = surfaces()
    senses = {"plane": "same", "cylinder": "same", "cone": "reversed", "sphere": "same", "torus": "reversed"}
    gens = {"plane": PLANE, "cylinder": CYL, "cone": CONE, "sphere": SPH, "torus": TOR}
    faces, expected = [], {}
    for name in ("plane", "cylinder", "cone", "sphere", "torus"):
        check_surface(name, surf[name], gens[name])
        faces.append({"label": "f_" + name, "loops": [], "sense": senses[name], "surface": surf[name]})
        expected["f_" + name] = expected_entry(gens[name], {"material": material(surf[name], gens[name],
                                                                                 senses[name])})
    line = line_curve(LINE)
    circ = circle_curve(CIRC)
    check_curve("line", line, LINE)
    check_curve("circle", circ, CIRC)
    a = pt(curve_eval(line, Q(0)))
    b = pt(curve_eval(line, Q(1)))
    c0 = pt(curve_eval(circ, Q(0)))
    vertices = [{"label": "v_line_a", "point": a}, {"label": "v_line_b", "point": b},
                {"label": "v_circle", "point": c0}]
    edges = [{"label": "e_line", "curve": line, "start": 0, "end": 1, "range": [0.0, 1.0]},
             {"label": "e_circle", "curve": circ, "start": 2, "end": 2, "range": [0.0, 1.0]}]
    coedges = [{"label": "c_circle", "edge": 1, "pcurve": None, "sense": "same"},
               {"label": "c_line_fwd", "edge": 0, "pcurve": None, "sense": "same"},
               {"label": "c_line_back", "edge": 0, "pcurve": None, "sense": "reversed"}]
    loops = [{"label": "l_outer", "coedges": [0], "outer": True},
             {"label": "l_slit", "coedges": [1, 2], "outer": False}]
    host = {"type": "plane", "origin": pt(CIRC["frame"]["o"]), "axis": pt(CIRC["frame"]["z"]),
            "ref_dir": pt(CIRC["frame"]["x"])}
    faces.append({"label": "f_host", "loops": [0, 1], "sense": "same", "surface": host})
    expected["e_line"] = expected_entry(LINE, {})
    expected["e_circle"] = expected_entry(CIRC, {})
    return {"body_id": "6e757262732d7072696d697469766573", "license": LICENSE,
            "vertices": vertices, "edges": edges, "coedges": coedges, "loops": loops, "faces": faces,
            "shells": [{"closed": False, "faces": list(range(len(faces)))}], "expected": expected}


def perturbed_body():
    s = surfaces()["cylinder"]
    fr_ = CYL["frame"]
    r = fr(CYL["radius"])
    # Control point (0, 0): circle point (1, 0) at height h0, moved radially (along X) by 1e-6 m.
    p00 = pt(world(fr_, r + Q(1, 10**6), Q(0), CYL["heights"][0]))
    s["ctrl"][0] = p00
    worst, at = Decimal(0), None
    for i, u in enumerate(grid(17)):
        for j, v in enumerate(grid(17)):
            S, _, _ = surf_eval(s, u, v)
            d = distance(CYL, S)
            if d > worst:
                worst, at = d, (i, j)
    if at != (0, 0):
        die("perturbed cylinder: worst grid point is not the corner")
    expected = {"f_cylinder": expected_entry(CYL, {"material": "outside", "max_grid_deviation_m": float(worst),
                                                    "worst_grid_index": [0, 0]})}
    return {"body_id": "63796c2d7065727475726265642d3031", "license": LICENSE,
            "vertices": [], "edges": [], "coedges": [], "loops": [],
            "faces": [{"label": "f_cylinder", "loops": [], "sense": "same", "surface": s}],
            "shells": [{"closed": False, "faces": [0]}], "expected": expected}


def freeform_body():
    rng = random.Random(21)
    n = 6
    xs = [Q(-1, 64) + Q(1, 32) * Q(i, n - 1) for i in range(n)]
    ctrl = []
    for i in range(n):
        for j in range(n):
            bump = Q(1, 256) if (2 <= i <= 3 and 2 <= j <= 3) else Q(0)
            jitter = Q(rng.randint(-8, 8), 2**14)
            ctrl.append(pt([xs[i], xs[j], bump + jitter]))
    knots = [0.0, 0.0, 0.0, 0.0, 1.0 / 3.0, 2.0 / 3.0, 1.0, 1.0, 1.0, 1.0]
    s = {"type": "nurbs", "degree_u": 3, "degree_v": 3, "knots_u": knots, "knots_v": knots, "n_u": n, "n_v": n,
         "ctrl": ctrl, "weights": None, "periodic_u": False, "periodic_v": False}
    return {"body_id": "66726565666f726d2d62756d702d3231", "license": LICENSE, "seed": 21,
            "vertices": [], "edges": [], "coedges": [], "loops": [],
            "faces": [{"label": "f_bump", "loops": [], "sense": "same", "surface": s}],
            "shells": [{"closed": False, "faces": [0]}],
            "expected": {"f_bump": {"kind": "not_recognised", "best_deviation_above_m": 1e-4}}}


def dumps(obj):
    return json.dumps(obj, indent=1, sort_keys=True) + "\n"


def main():
    check = "--check" in sys.argv[1:]
    files = {"nurbs_primitives.json": dumps(primitives_body()),
             "cylinder_perturbed.json": dumps(perturbed_body()),
             "freeform.json": dumps(freeform_body())}
    stale = []
    for name, text in files.items():
        p = OUT / name
        if check:
            if not p.exists() or p.read_bytes() != text.encode("utf-8"):
                stale.append(name)
        else:
            p.write_text(text, encoding="utf-8", newline="\n")
    if check:
        if stale:
            die("stale: " + ", ".join(stale))
        print(f"{len(files)} files up to date")
    else:
        print(f"wrote {len(files)} files")


if __name__ == "__main__":
    main()
