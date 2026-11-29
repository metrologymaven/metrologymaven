#!/usr/bin/env python3
"""GEO.CAD.NOMINAL.RECOG fixtures and expected values (independent stdlib Python, CC-BY-4.0).

Writes into fixtures/geo/cad/nominal/:
  nurbs_primitives.json  one body per primitive (plus two more torus patches: the inner side of a
                         fat torus, where the circumferential curvature is the larger, and the top
                         of the tube, where it is zero), each a single trimmed NURBS face bounded by its four
                         boundary iso-curves (NURBS edges, imported line pcurves on the parameter
                         square): a bilinear plane, a half cylinder, a half cone, a sphere patch and a
                         torus patch, all exact rational NURBS constructions (after Piegl and Tiller,
                         The NURBS Book, ch. 7 and 8: circular arcs of at most 90 degrees per span
                         with weights 1, sqrt(1/2), 1; tensor products and ruled surfaces of them),
                         plus the cylinder with one corner control point moved 1e-6 m outward along
                         the radius (AC-3). The line edge of AC-1 is the plane's first edge and the
                         circle edge the cylinder's first edge (a half circle in two spans).
  freeform.json          a bicubic Bezier bump on a 50 mm square, heights from a seeded LCG (seed 21).
  recog_expected.json    the generating analytic values of every primitive (AC-1), the corner
                         deviation of the perturbed cylinder (AC-3) and the labels to recognise.

Run:  python tools/fixtures/nurbs_primitives.py          (writes the three files)
      python tools/fixtures/nurbs_primitives.py --check  (fails if anything is stale)

How the values are made and checked (never by running the Rust code; shares no code with it):
- Every frame is one of two exactly orthonormal rational frames built from 3-4-5 rotations, every
  origin and size is a dyadic or short decimal number, and every control point is computed in
  exact rational arithmetic from them and rounded to binary64 once. The only irrational inputs are
  the weight sqrt(1/2) and the factor sqrt(2) of the sphere's middle meridian point, both from
  math.sqrt (IEEE 754 correctly rounded, so identical on every platform). No other libm function
  is used.
- The generating values written to recog_expected.json are those same rational inputs rounded to
  binary64: the frame origin and axis, the radii, and for the cone the apex, the opening axis and
  tan(half-angle) = 1/2 exactly (the Rust test takes the half-angle as fid_num atan(0.5)).
- Material side (AC-1): the natural normal Su x Sv at the domain centre from exact central
  differences, compared with the shape's outer side (sense same); for the plane only that normal
  is written (the test checks the element's out-of-material normal against it).
- Self-check: each NURBS face and edge is evaluated in exact rational arithmetic over the binary64
  values actually written (Cox-de Boor basis in fractions, rational weights as stored), on a
  9 x 9 parameter grid (9 parameters per edge), and its distance to the generating analytic shape
  is computed with 50-digit decimals; the script fails unless every distance is below 1e-15 m.
  For the perturbed cylinder it computes the corner's distance to the cylinder the same way and
  writes it as the expected AC-3 deviation.
"""

import json
import math
import sys
from decimal import Decimal, getcontext
from fractions import Fraction as Q
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "fixtures" / "geo" / "cad" / "nominal"
LICENSE = "CC-BY-4.0"
getcontext().prec = 50

S = math.sqrt(0.5)  # weight of the middle control point of a 90-degree arc
SQRT2 = math.sqrt(2.0)

# ---------------------------------------------------------------- frames (exact rationals)

X_A = (Q(3, 5), Q(4, 5), Q(0))
Y_A = (Q(-16, 25), Q(12, 25), Q(3, 5))
Z_A = (Q(12, 25), Q(-9, 25), Q(4, 5))
FRAME_A = (X_A, Y_A, Z_A)
FRAME_B = (Y_A, Z_A, X_A)  # (Y', Z', X) is right-handed as well


def dot(a, b):
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]


def check_frames():
    for f in (FRAME_A, FRAME_B):
        x, y, z = f
        for v in f:
            assert dot(v, v) == 1
        assert dot(x, y) == 0 and dot(y, z) == 0 and dot(x, z) == 0
        cr = (x[1] * y[2] - x[2] * y[1], x[2] * y[0] - x[0] * y[2], x[0] * y[1] - x[1] * y[0])
        assert cr == z, "frame not right-handed"


def world(origin, frame, a, b, c):
    """origin + a X + b Y + c Z in exact rationals (a, b, c rationals)."""
    x, y, z = frame
    return tuple(origin[k] + a * x[k] + b * y[k] + c * z[k] for k in range(3))


def f3(p):
    return [float(p[0]), float(p[1]), float(p[2])]


def q(x):
    return Q(x)


# ---------------------------------------------------------------- exact NURBS evaluation


def basis(knots, p, t):
    """All degree-p B-spline basis values at t (exact fractions), right-continuous, last span
    closed at the domain end."""
    n = len(knots) - p - 1
    hi = knots[n]
    vals = []
    for i in range(len(knots) - 1):
        a, b = knots[i], knots[i + 1]
        if a < b and (a <= t < b or (t == hi and b == hi)):
            vals.append(Q(1))
        else:
            vals.append(Q(0))
    for d in range(1, p + 1):
        nxt = []
        for i in range(len(knots) - 1 - d):
            v = Q(0)
            den = knots[i + d] - knots[i]
            if den != 0 and vals[i] != 0:
                v += (t - knots[i]) / den * vals[i]
            den = knots[i + d + 1] - knots[i + 1]
            if den != 0 and vals[i + 1] != 0:
                v += (knots[i + d + 1] - t) / den * vals[i + 1]
            nxt.append(v)
        vals = nxt
    return vals[:n]


def eval_curve(c, t):
    knots = [q(k) for k in c["knots"]]
    nb = basis(knots, c["degree"], t)
    w = c["weights"] or [1.0] * len(c["ctrl"])
    num = [Q(0), Q(0), Q(0)]
    den = Q(0)
    for i in range(len(nb)):
        bw = nb[i] * q(w[i])
        den += bw
        for k in range(3):
            num[k] += bw * q(c["ctrl"][i][k])
    return tuple(num[k] / den for k in range(3))


def eval_surface(s, u, v):
    bu = basis([q(k) for k in s["knots_u"]], s["degree_u"], u)
    bv = basis([q(k) for k in s["knots_v"]], s["degree_v"], v)
    n_v = s["n_v"]
    w = s["weights"] or [1.0] * len(s["ctrl"])
    num = [Q(0), Q(0), Q(0)]
    den = Q(0)
    for i in range(s["n_u"]):
        if bu[i] == 0:
            continue
        for j in range(n_v):
            if bv[j] == 0:
                continue
            bw = bu[i] * bv[j] * q(w[i * n_v + j])
            den += bw
            for k in range(3):
                num[k] += bw * q(s["ctrl"][i * n_v + j][k])
    return tuple(num[k] / den for k in range(3))


def dec(x):
    return Decimal(x.numerator) / Decimal(x.denominator)


def dsqrt(x):
    return dec(x).sqrt() if isinstance(x, Q) else x.sqrt()


def axis_frame(g):
    """Generating frame as exact rationals of the written binary64 values, re-normalised in
    50-digit decimals for the distance computations."""
    o = tuple(q(x) for x in g["origin"])
    z = tuple(q(x) for x in g["axis"])
    return o, z


def unit_dec(z):
    n = dsqrt(dot(z, z))
    return tuple(dec(c) / n for c in z)


def dist_to_shape(kind, g, p):
    """50-digit distance from exact point p to the generating analytic shape g."""
    o, z = axis_frame(g)
    d = tuple(p[k] - o[k] for k in range(3))
    zu = unit_dec(z)
    dd = tuple(dec(c) for c in d)
    h = dd[0] * zu[0] + dd[1] * zu[1] + dd[2] * zu[2]
    rad2 = dd[0] * dd[0] + dd[1] * dd[1] + dd[2] * dd[2] - h * h
    rho = rad2.sqrt() if rad2 > 0 else Decimal(0)
    if kind == "plane":
        return abs(h)
    if kind == "cylinder":
        return abs(rho - Decimal(g["radius"]))
    if kind == "sphere":
        return abs((rho * rho + h * h).sqrt() - Decimal(g["radius"]))
    if kind == "torus":
        a = rho - Decimal(g["major_radius"])
        return abs((a * a + h * h).sqrt() - Decimal(g["minor_radius"]))
    if kind == "cone":
        # Apex at o, axis z, tan(half-angle) = t: distance to the nappe on the query's side
        # (the patch lies at h > 0 with rho > 0).
        t = Decimal(g["tan_half_angle"])
        cos_a = 1 / (1 + t * t).sqrt()
        sin_a = t * cos_a
        return abs(rho * cos_a - h * sin_a)
    if kind == "line":
        return rho
    if kind == "circle":
        a = rho - Decimal(g["radius"])
        return (a * a + h * h).sqrt()
    raise ValueError(kind)


# ---------------------------------------------------------------- body scripts


def nurbs_curve(ctrl, weights, knots, degree):
    return {"type": "nurbs", "degree": degree, "knots": knots, "ctrl": ctrl, "weights": weights,
            "periodic": False}


def patch_body(name, body_id, surf):
    """One face over the whole parameter square [0, 1]^2 of `surf`, bounded by its four boundary
    iso-curves (taken from the control net, so each edge is exactly the surface boundary)."""
    n_u, n_v = surf["n_u"], surf["n_v"]
    ctrl, w = surf["ctrl"], surf["weights"]

    def net(i, j):
        return ctrl[i * n_v + j]

    def wt(i, j):
        return None if w is None else w[i * n_v + j]

    def row(j):  # u-direction curve at v index j
        pts = [net(i, j) for i in range(n_u)]
        ws = None if w is None else [wt(i, j) for i in range(n_u)]
        return nurbs_curve(pts, ws, surf["knots_u"], surf["degree_u"])

    def col(i):  # v-direction curve at u index i
        pts = [net(i, j) for j in range(n_v)]
        ws = None if w is None else [wt(i, j) for j in range(n_v)]
        return nurbs_curve(pts, ws, surf["knots_v"], surf["degree_v"])

    corners = [net(0, 0), net(n_u - 1, 0), net(n_u - 1, n_v - 1), net(0, n_v - 1)]
    lab = name
    return {
        "body_id": body_id,
        "description": f"{name}: one trimmed NURBS face over its whole parameter square",
        "license": LICENSE,
        "vertices": [{"label": f"v.{lab}.{k}", "point": corners[k]} for k in range(4)],
        "edges": [
            {"label": f"e.{lab}.0", "curve": row(0), "start": 0, "end": 1, "range": [0.0, 1.0]},
            {"label": f"e.{lab}.1", "curve": col(n_u - 1), "start": 1, "end": 2, "range": [0.0, 1.0]},
            {"label": f"e.{lab}.2", "curve": row(n_v - 1), "start": 3, "end": 2, "range": [0.0, 1.0]},
            {"label": f"e.{lab}.3", "curve": col(0), "start": 0, "end": 3, "range": [0.0, 1.0]},
        ],
        "coedges": [
            {"label": f"c.{lab}.0", "edge": 0, "sense": "same",
             "pcurve": {"type": "line2", "origin": [0.0, 0.0], "dir": [1.0, 0.0]}},
            {"label": f"c.{lab}.1", "edge": 1, "sense": "same",
             "pcurve": {"type": "line2", "origin": [1.0, 0.0], "dir": [0.0, 1.0]}},
            {"label": f"c.{lab}.2", "edge": 2, "sense": "reversed",
             "pcurve": {"type": "line2", "origin": [0.0, 1.0], "dir": [1.0, 0.0]}},
            {"label": f"c.{lab}.3", "edge": 3, "sense": "reversed",
             "pcurve": {"type": "line2", "origin": [0.0, 0.0], "dir": [0.0, 1.0]}},
        ],
        "loops": [{"label": f"l.{lab}", "coedges": [0, 1, 2, 3], "outer": True}],
        "faces": [{"label": f"f.{lab}", "loops": [0], "sense": "same", "surface": surf}],
        "shells": [{"closed": False, "faces": [0]}],
    }


def surface(ctrl, weights, knots_u, knots_v, deg_u, deg_v, n_u, n_v):
    return {"type": "nurbs", "degree_u": deg_u, "degree_v": deg_v, "knots_u": knots_u, "knots_v": knots_v,
            "n_u": n_u, "n_v": n_v, "ctrl": ctrl, "weights": weights, "periodic_u": False,
            "periodic_v": False}


QUARTER = [(Q(1), Q(0)), (Q(1), Q(1)), (Q(0), Q(1))]  # unit 90-degree arc, weights 1, S, 1
QUARTER_W = [1.0, S, 1.0]
HALF = [(Q(1), Q(0)), (Q(1), Q(1)), (Q(0), Q(1)), (Q(-1), Q(1)), (Q(-1), Q(0))]
HALF_W = [1.0, S, 1.0, S, 1.0]
K_QUAD = [0.0, 0.0, 0.0, 1.0, 1.0, 1.0]
K_HALF = [0.0, 0.0, 0.0, 0.5, 0.5, 1.0, 1.0, 1.0]
K_LIN = [0.0, 0.0, 1.0, 1.0]


def frame_json(origin, frame):
    return {"origin": f3(origin), "axis": f3(frame[2]), "ref_dir": f3(frame[0])}


def plane():
    o = (Q(1, 64), Q(-1, 32), Q(1, 128))
    side = Q(1, 25)
    ctrl = [f3(world(o, FRAME_A, side * i, side * j, Q(0))) for i in range(2) for j in range(2)]
    s = surface(ctrl, None, K_LIN, K_LIN, 1, 1, 2, 2)
    return s, dict(kind="plane", **frame_json(o, FRAME_A))


def cylinder(perturb=None):
    o = (Q(1, 10), Q(1, 20), Q(-3, 100))
    r, h = Q(1, 40), Q(1, 25)
    ctrl, w = [], []
    for i, (cx, cy) in enumerate(HALF):
        for j, z in enumerate((Q(0), h)):
            a, b = r * cx, r * cy
            if perturb is not None and (i, j) == (0, 0):
                a = a + perturb  # radially outward at the corner (local +X)
            ctrl.append(f3(world(o, FRAME_A, a, b, z)))
            w.append(HALF_W[i])
    s = surface(ctrl, w, K_HALF, K_LIN, 2, 1, 5, 2)
    return s, dict(kind="cylinder", radius=float(r), **frame_json(o, FRAME_A))


def cone():
    apex = (Q(-1, 50), Q(3, 100), Q(1, 16))
    tan_a = Q(1, 2)
    heights = (Q(1, 50), Q(3, 50))
    ctrl, w = [], []
    for i, (cx, cy) in enumerate(HALF):
        for h in heights:
            rho = h * tan_a
            ctrl.append(f3(world(apex, FRAME_B, rho * cx, rho * cy, h)))
            w.append(HALF_W[i])
    s = surface(ctrl, w, K_HALF, K_LIN, 2, 1, 5, 2)
    return s, dict(kind="cone", tan_half_angle=float(tan_a), **frame_json(apex, FRAME_B))


def sphere():
    o = (Q(1, 32), Q(1, 64), Q(-1, 16))
    r = Q(3, 100)
    # Meridian arc from latitude -45 to +45 degrees in (rho, z): ends (r s, -+r s), middle (r sqrt2, 0).
    s_q = Q(S)
    mer = [(r * s_q, -r * s_q), (r * Q(SQRT2), Q(0)), (r * s_q, r * s_q)]
    mer_w = [1.0, S, 1.0]
    ctrl, w = [], []
    for i, (cx, cy) in enumerate(QUARTER):
        for j, (rho, z) in enumerate(mer):
            ctrl.append(f3(world(o, FRAME_B, rho * cx, rho * cy, z)))
            w.append(QUARTER_W[i] * mer_w[j])
    s = surface(ctrl, w, K_QUAD, K_QUAD, 2, 2, 3, 3)
    return s, dict(kind="sphere", radius=float(r), **frame_json(o, FRAME_B))


def torus():
    o = (Q(-1, 32), Q(1, 16), Q(1, 64))
    big, small = Q(1, 20), Q(1, 80)
    tube = [(big + small, Q(0)), (big + small, small), (big, small)]  # tube angle 0 to 90 degrees
    tube_w = [1.0, S, 1.0]
    ctrl, w = [], []
    for i, (cx, cy) in enumerate(QUARTER):
        for j, (rho, z) in enumerate(tube):
            ctrl.append(f3(world(o, FRAME_A, rho * cx, rho * cy, z)))
            w.append(QUARTER_W[i] * tube_w[j])
    s = surface(ctrl, w, K_QUAD, K_QUAD, 2, 2, 3, 3)
    return s, dict(kind="torus", major_radius=float(big), minor_radius=float(small), tube="larger",
                   **frame_json(o, FRAME_A))


def torus_patch(o, frame, big, small, tube, tube_cos):
    """Quarter-turn torus patch (azimuth 0 to 90 degrees) over the tube arc `tube` (three
    (rho, z) control points, weights 1, sqrt(1/2), 1); `tube_cos` is the cosine of the tube angle
    at the arc's middle, i.e. at the face's centre sample, exactly."""
    tube_w = [1.0, S, 1.0]
    ctrl, w = [], []
    for i, (cx, cy) in enumerate(QUARTER):
        for j, (rho, z) in enumerate(tube):
            ctrl.append(f3(world(o, frame, rho * cx, rho * cy, z)))
            w.append(QUARTER_W[i] * tube_w[j])
    s = surface(ctrl, w, K_QUAD, K_QUAD, 2, 2, 3, 3)
    # Which principal curvature is the tube's at the centre: |k_tube| = 1/r against
    # |k_circ| = |cos(phi)| / (R + r cos(phi)) (exact rationals; GEO.NURBS.EVAL signs aside).
    k_tube = 1 / small
    k_circ = abs(tube_cos) / (big + small * tube_cos)
    tube_is = "larger" if k_tube > k_circ else "smaller"
    assert k_tube != k_circ
    return s, dict(kind="torus", major_radius=float(big), minor_radius=float(small), tube=tube_is,
                   **frame_json(o, frame))


def torus_inner():
    """Inner side (tube angle 135 to 225 degrees, centre at 180) of a fat torus, R = 3/100 <
    2 r = 4/100, so the circumferential curvature 1/(R - r) is larger than the tube's 1/r."""
    o = (Q(1, 64), Q(-1, 16), Q(1, 32))
    big, small = Q(3, 100), Q(1, 50)
    s_q, sq2 = Q(S), Q(SQRT2)
    tube = [(big - small * s_q, small * s_q), (big - small * sq2, Q(0)), (big - small * s_q, -small * s_q)]
    return torus_patch(o, FRAME_B, big, small, tube, Q(-1))


def torus_top():
    """Top of the tube (tube angle 45 to 135 degrees, centre at 90), where the circumferential
    curvature is zero."""
    o = (Q(1, 16), Q(1, 32), Q(-1, 64))
    big, small = Q(1, 25), Q(1, 100)
    s_q, sq2 = Q(S), Q(SQRT2)
    tube = [(big + small * s_q, small * s_q), (big, small * sq2), (big - small * s_q, small * s_q)]
    return torus_patch(o, FRAME_A, big, small, tube, Q(0))


def freeform():
    """Bicubic Bezier bump: boundary heights jitter only, the four inner points raised 8 mm."""
    o = (Q(1, 8), Q(-1, 8), Q(1, 32))
    side = Q(1, 20)
    state = 21

    def lcg():
        nonlocal state
        state = (state * 6364136223846793005 + 1442695040888963407) % (1 << 64)
        return Q(state >> 11, 1 << 53)  # uniform in [0, 1)

    ctrl = []
    for i in range(4):
        for j in range(4):
            inner = 1 <= i <= 2 and 1 <= j <= 2
            z = (Q(8, 1000) if inner else Q(0)) + (lcg() - Q(1, 2)) * Q(2, 1000)
            ctrl.append(f3(world(o, FRAME_B, side * i / 3, side * j / 3, z)))
    k3 = [0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0]
    return surface(ctrl, None, k3, k3, 3, 3, 4, 4)


# ---------------------------------------------------------------- self-check


def grid(n):
    return [Q(k, n - 1) for k in range(n)]


def check_face(body, g, limit):
    kind = g["kind"]
    s = body["faces"][0]["surface"]
    worst = Decimal(0)
    for u in grid(9):
        for v in grid(9):
            dd = dist_to_shape(kind, g, eval_surface(s, u, v))
            if dd > worst:
                worst = dd
    for e in body["edges"]:
        for t in grid(9):
            dd = dist_to_shape(kind, g, eval_curve(e["curve"], t))
            if dd > worst:
                worst = dd
    assert worst < limit, f"{kind}: NURBS deviates {worst} from the generating shape"
    return worst


EPS = Q(1, 1 << 20)


def out_normal_and_material(body, g):
    """Natural normal Su x Sv at the domain centre (1/2, 1/2), from exact central differences
    with step 2^-20 (exact rationals; the direction is right to O(step^2)), and the material side
    of the face (sense same) by the GEO.CAD.NOMINAL rule: Outside when that normal points to the
    shape's outer side (away from the axis of a cylinder or cone, the centre of a sphere, the tube
    circle of a torus). A plane has no outer side of its own: only the normal is written."""
    s = body["faces"][0]["surface"]
    h = Q(1, 2)
    pu = [a - b for a, b in zip(eval_surface(s, h + EPS, h), eval_surface(s, h - EPS, h))]
    pv = [a - b for a, b in zip(eval_surface(s, h, h + EPS), eval_surface(s, h, h - EPS))]
    n = (pu[1] * pv[2] - pu[2] * pv[1], pu[2] * pv[0] - pu[0] * pv[2], pu[0] * pv[1] - pu[1] * pv[0])
    nl = dsqrt(dot(n, n))
    unit_n = [float(dec(c) / nl) for c in n]
    if g["kind"] == "plane":
        return unit_n, None
    p = eval_surface(s, h, h)
    o, z = axis_frame(g)
    d = tuple(p[k] - o[k] for k in range(3))
    if g["kind"] == "sphere":
        outward = d
    else:
        hz = dot(d, z) / dot(z, z)
        radial = tuple(d[k] - hz * z[k] for k in range(3))
        if g["kind"] == "torus":
            rl = dsqrt(dot(radial, radial))
            big = Decimal(g["major_radius"])
            tube = tuple(dec(o[k]) + dec(radial[k]) / rl * big for k in range(3))
            outward = tuple(dec(p[k]) - tube[k] for k in range(3))
            side = sum_dec(dec(n[k]) * outward[k] for k in range(3))
            return unit_n, ("outside" if side > 0 else "inside")
        outward = radial
    side = dot(n, outward)
    assert side != 0
    return unit_n, ("outside" if side > 0 else "inside")


def sum_dec(xs):
    total = Decimal(0)
    for x in xs:
        total += x
    return total


def check_edge(curve, kind, g):
    worst = Decimal(0)
    for t in grid(9):
        dd = dist_to_shape(kind, g, eval_curve(curve, t))
        if dd > worst:
            worst = dd
    assert worst < Decimal("1e-15"), f"{kind} edge deviates {worst}"


def build():
    check_frames()
    bodies, expected = {}, {"faces": {}, "edges": {}}
    ids = {"plane": "72", "cylinder": "73", "cone": "74", "sphere": "75", "torus": "76", "cylinder_perturbed": "77",
           "torus_inner": "78", "torus_top": "79"}
    makers = {"plane": plane, "cylinder": cylinder, "cone": cone, "sphere": sphere, "torus": torus,
              "torus_inner": torus_inner, "torus_top": torus_top}
    tight = Decimal("1e-15")
    for name, make in makers.items():
        surf, g = make()
        body = patch_body(name, "7265636f672d7072696d2d30303030" + ids[name], surf)
        check_face(body, g, tight)
        bodies[name] = body
        normal, material = out_normal_and_material(body, g)
        expected["faces"][f"f.{name}"] = {"body": name, "out_normal": normal, "material": material, **g}
    # Edges of AC-1: the plane's first edge (a degree-1 NURBS line) and the cylinder's first edge
    # (a half circle in two rational quadratic spans) with their generating line and circle.
    pg = expected["faces"]["f.plane"]
    line = {"kind": "line", "origin": pg["origin"], "axis": pg["ref_dir"]}
    check_edge(bodies["plane"]["edges"][0]["curve"], "line", line)
    expected["edges"]["e.plane.0"] = {"body": "plane", **line}
    cg = expected["faces"]["f.cylinder"]
    circle = {"kind": "circle", "origin": cg["origin"], "axis": cg["axis"], "radius": cg["radius"]}
    check_edge(bodies["cylinder"]["edges"][0]["curve"], "circle", circle)
    expected["edges"]["e.cylinder.0"] = {"body": "cylinder", **circle}
    # AC-3: the corner control point moved 1e-6 m outward. The corner of the surface is that
    # control point (weight 1, clamped knots), so its distance to the cylinder is the deviation.
    surf, g = cylinder(perturb=Q(1, 1_000_000))
    body = patch_body("cylinder_perturbed", "7265636f672d7072696d2d30303030" + ids["cylinder_perturbed"], surf)
    corner = tuple(q(x) for x in surf["ctrl"][0])
    dev = dist_to_shape("cylinder", g, corner)
    assert Decimal("0.999e-6") < dev < Decimal("1.001e-6"), dev
    bodies["cylinder_perturbed"] = body
    expected["perturbed"] = {"body": "cylinder_perturbed", "face": "f.cylinder_perturbed",
                             "corner_deviation_m": float(dev), "generating": g}
    ff = patch_body("freeform", "7265636f672d667265656672656d3231", freeform())
    prims = {"description": "GEO.CAD.NOMINAL.RECOG AC-1 and AC-3: exact rational NURBS encodings of "
             "analytic primitives, one trimmed face per body", "license": LICENSE, "bodies": bodies}
    expected["description"] = ("Generating analytic values of tools/fixtures/nurbs_primitives.py (AC-1), "
                               "and the corner deviation of the perturbed cylinder (AC-3)")
    expected["license"] = LICENSE
    return prims, ff, expected


def dumps(obj):
    return json.dumps(obj, indent=1, sort_keys=True) + "\n"


def main():
    check = "--check" in sys.argv[1:]
    prims, ff, expected = build()
    files = {"nurbs_primitives.json": dumps(prims), "freeform.json": dumps(ff),
             "recog_expected.json": dumps(expected)}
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
