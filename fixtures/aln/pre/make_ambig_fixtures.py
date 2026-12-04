#!/usr/bin/env python3
"""Independent reference for ALN.PRE.AMBIG (CC-BY-4.0 project data).

Writes, next to this script:

- candidates-box.json: 8 prealignment candidates for a 200 x 100 x 50 mm box (AC-1);
- candidates-cyl4.json: 4 candidates for a part with 4-fold symmetry about +Z (AC-2..AC-5);
- ambig-cases.json: the cases run by crates/fid-align-solve/tests/pre_ambig.rs, each with
  its hints and options and either the expected error (code and message) or the expected
  outcome summary and the SHA-256 of the expected canonical JSON;
- expected/<case>.json: the expected canonical JSON of each successful case (AC-6).

Nothing here runs the Rust code. Three independent parts:

1. Construction. Every pose is S o E o P_true: P_true = (I, t0) places the measured part,
   E is a small perturbation (rotations of a few hundredths of a degree to 0.2 degree and
   offsets below 0.4 mm) and S an exact quarter- or half-turn about an axis through the
   reference bounding-box centre c. Rotations are products of elemental rotations evaluated
   in `decimal` (60 digits; sine and cosine from the 90-digit Taylor oracle `d_trig` of
   fixtures/num/make_fn_fixtures.py, which knows nothing about any libm; quarter turns are
   exact integers) and rounded entrywise to binary64. Each rotation is checked to be
   orthonormal and proper within 1e-15 (GEO.FRAME accepts 1e-12).
2. Labels. Each case's outcome, ranking, removals and merges are hand-labelled from the
   leaf's rules (REQ-001..006) and the construction above, and every decision behind them is
   checked here in exact arithmetic (fractions.Fraction on the exact values of the doubles;
   cosines of the tolerances from `d_trig`): up deviations and pose distances must lie on the
   labelled side of their tolerance with a margin of at least 10 % of the tolerance, so no
   implementation that rounds within its documented bound can decide differently. Every up
   deviation, pose rotation and pose translation the model computes is also checked against
   the exact value (`d_atan` of make_fn_fixtures.py on exact rationals) within the accuracy
   the module docs state (25 u, 80 u, 100 u * scale), and every allowed-axes swing against
   the swing of a 60-digit decimal Shepperd quaternion of the exact matrix (labelled side of
   the tolerance by 10 %, value within 64 u); the worst ratio is printed.
3. Predicted bytes (AC-6). A model of the evaluation order pinned in the module docs of
   crates/fid-align-solve/src/pre_ambig.rs in CPython floats (IEEE-754 binary64, round to
   nearest even, no FMA), with the fid-geo-frame expressions it uses (dot3 products,
   Shepperd quaternion, Rodrigues matrix) and with sin, cos, hypot and atan2 from the
   bit-exact Python model of the fid-num vendored libm in fixtures/num/make_fn_fixtures.py
   (`m_sin`, `m_cos`, `m_hypot`, `m_atan2`; that model is itself checked against fid-num by
   the KRN.NUM.FN golden digests). The model must reproduce the hand labels; its canonical
   JSON is the expected output, so a byte match in CI on every target shows each target
   computes exactly the documented algorithm.

Stdlib only. Run:  python fixtures/aln/pre/make_ambig_fixtures.py [--check]
"""

import hashlib
import importlib.util
import json
import math
import struct
import sys
from decimal import Decimal, localcontext
from fractions import Fraction
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent.parent


def _load(name, rel):
    spec = importlib.util.spec_from_file_location(name, ROOT / rel)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


FN = _load("make_fn_fixtures", "fixtures/num/make_fn_fixtures.py")

PREC = 60
TAU = FN.fb(0x401921FB54442D18)  # core::f64::consts::TAU
PI = FN.fb(0x400921FB54442D18)  # core::f64::consts::PI
DEG = PI / 180.0  # DEFAULT_POSE_ROTATION_TOL, one rounding as in Rust
ANGLE_FLOOR = 1.0 / 17592186044416.0  # 2^-44
TRANSLATION_FLOOR_REL = 1.0 / 17592186044416.0
TRANSLATION_FLOOR_ABS = FN.fb(0x0010000000000000) / 1125899906842624.0  # 2^-1072
SCORE_REL_FLOOR = 2.0 ** -51
SCORE_ABS_FLOOR = TRANSLATION_FLOOR_ABS
SCALE_EXP_LIMIT = 1523
SCHEMA = "fid.prealign-ambig/1"
DEFAULTS = {
    "score_rel_tol": 0.02,
    "pose_translation_tol": 1e-3,
    "pose_rotation_tol": DEG,
    "axis_tol": 1e-6,
}


def bits(x):
    return struct.unpack(">Q", struct.pack(">d", x))[0]


def fb(u):
    return struct.unpack(">d", struct.pack(">Q", u))[0]


def hexf(x):
    return "%016x" % bits(x + 0.0)


def unhex(s):
    return fb(int(s, 16))


# ------------------------------------------------------------------ part 1: construction


def dsin_cos_deg(deg):
    """sin and cos of `deg` degrees (Decimal), from the d_trig Taylor oracle."""
    with localcontext() as c:
        c.prec = PREC + 20
        x = Decimal(deg) * FN.D_PI / 180
    # d_trig takes a double-like Decimal; pass the exact Decimal argument.
    return d_trig_exact(x, "sin"), d_trig_exact(x, "cos")


def d_trig_exact(xd, which):
    with localcontext() as c:
        c.prec = 700
        half_pi = FN.D_PI / 2
        k = (xd / half_pi).to_integral_value()
        r = xd - k * half_pi
    with localcontext() as c:
        c.prec = PREC + 20
        s, co = FN.d_sin_cos(+r)
        q = int(k) % 4
        return +([s, co, -s, -co][q] if which == "sin" else [co, -s, -co, s][q])


def elem(axis, deg):
    """Elemental rotation about 'x', 'y' or 'z' by `deg` degrees, exact for quarter turns."""
    if deg % 90 == 0:
        q = (deg // 90) % 4
        s, c = [(0, 1), (1, 0), (0, -1), (-1, 0)][q]
        s, c = Decimal(s), Decimal(c)
    else:
        s, c = dsin_cos_deg(deg)
    z, o = Decimal(0), Decimal(1)
    if axis == "x":
        return [[o, z, z], [z, c, -s], [z, s, c]]
    if axis == "y":
        return [[c, z, s], [z, o, z], [-s, z, c]]
    return [[c, -s, z], [s, c, z], [z, z, o]]


def total(terms, start):
    """Sum of exact (Fraction) or Decimal terms by an explicit loop, in order."""
    acc = start
    for x in terms:
        acc += x
    return acc


def dmul(a, b):
    with localcontext() as c:
        c.prec = PREC
        return [[total((a[i][k] * b[k][j] for k in range(3)), Decimal(0)) for j in range(3)] for i in range(3)]


def dvec(m, v):
    with localcontext() as c:
        c.prec = PREC
        return [total((m[i][k] * v[k] for k in range(3)), Decimal(0)) for i in range(3)]


def dprod(*rots):
    out = [[Decimal(int(i == j)) for j in range(3)] for i in range(3)]
    for r in rots:
        out = dmul(out, r)
    return out


def check_rotation_exact(r):
    """|R^T R - I| and |det - 1| of the rounded matrix, in exact rationals."""
    f = [[Fraction(x) for x in row] for row in r]
    worst = Fraction(0)
    for i in range(3):
        for j in range(3):
            g = total((f[k][i] * f[k][j] for k in range(3)), Fraction(0)) - (1 if i == j else 0)
            worst = max(worst, abs(g))
    det = (f[0][0] * (f[1][1] * f[2][2] - f[1][2] * f[2][1]) - f[0][1] * (f[1][0] * f[2][2] - f[1][2] * f[2][0])
           + f[0][2] * (f[1][0] * f[2][1] - f[1][1] * f[2][0]))
    assert worst < Fraction(1, 10**15) and abs(det - 1) < Fraction(1, 10**15), (worst, det)


def make_pose(g, e_rot, e_off, t0, c):
    """S o E o P_true with S(y) = G (y - c) + c, E(y) = R_E y + e, P_true(x) = x + t0."""
    rot = dmul(g, e_rot)
    with localcontext() as ctx:
        ctx.prec = PREC
        inner = dvec(e_rot, [Decimal(x) for x in t0])
        inner = [inner[i] + Decimal(e_off[i]) - Decimal(c[i]) for i in range(3)]
        t = dvec(g, inner)
        t = [t[i] + Decimal(c[i]) for i in range(3)]
    r = [[float(x) for x in row] for row in rot]
    check_rotation_exact(r)
    return r, [float(x) for x in t]


BOX_C = ["0.1", "0.05", "0.025"]
BOX_T0 = ["0.2135", "-0.0874", "0.0312"]
# label, quarter-turn rotation G, perturbation rotation (list of (axis, deg)), offset e, score
BOX = [
    ("rz000", [], [("z", "0.2"), ("x", "0.1")], ["0.0002", "-0.0001", "0.00005"], "0.981"),
    ("rz180", [("z", 180)], [], ["0", "0", "0"], "0.979"),
    ("rz090", [("z", 90)], [("y", "0.15")], ["0.0003", "0", "0"], "0.412"),
    ("rz270", [("z", 270)], [("z", "0.1")], ["0", "0.0002", "0"], "0.405"),
    ("rx180", [("x", 180)], [("z", "0.1")], ["0", "0", "0.0001"], "0.978"),
    ("ry180", [("y", 180)], [], ["0", "0", "0"], "0.976"),
    ("rx090", [("x", 90)], [], ["0", "0", "0"], "0.301"),
    ("rym090", [("y", -90)], [("z", "0.2")], ["-0.0001", "0", "0"], "0.296"),
]
CYL_C = ["0.04", "0.04", "0.012"]
CYL_T0 = ["-0.0153", "0.0712", "0.0048"]
CYL = [
    ("k0", [], [("z", "0.01"), ("x", "0.005")], ["0.00002", "0.00001", "0"], "0.962"),
    ("k1", [("z", 90)], [("z", "0.02")], ["-0.00003", "0", "0.00001"], "0.958"),
    ("k2", [("z", 180)], [("y", "0.008")], ["0", "0.00004", "0"], "0.955"),
    ("k3", [("z", 270)], [("x", "-0.006"), ("z", "0.015")], ["0.00001", "-0.00002", "0.00003"], "0.951"),
]


def build_fixture(rows, c, t0, description):
    cands = []
    for label, quarters, pert, off, score in rows:
        g = dprod(*[elem(a, d) for a, d in quarters])
        e_rot = dprod(*[elem(a, Decimal(d)) for a, d in pert])
        r, t = make_pose(g, e_rot, off, t0, c)
        s = float(Decimal(score))
        cands.append({
            "label": label,
            "construction": "G = %s, E = %s, e = (%s) m" % (
                " ".join("R%s(%s deg)" % (a, d) for a, d in quarters) or "I",
                " ".join("R%s(%s deg)" % (a, d) for a, d in pert) or "I", ", ".join(off)),
            "r": [hexf(x) for row in r for x in row],
            "t": [hexf(x) for x in t],
            "score": hexf(s),
            "inlier_fraction": hexf(s),
        })
    return {
        "schema": "fid.test.prealign-candidates/1",
        "description": description,
        "licence": "CC-BY-4.0",
        "reference_centre": [hexf(float(Decimal(x))) for x in c],
        "t0": [hexf(float(Decimal(x))) for x in t0],
        "candidates": cands,
    }


# ------------------------------------------------------------------ part 3: the model


def pow2(k):
    b = k + 1023
    b = 1 if b < 1 else (2046 if b > 2046 else b)
    return fb(b << 52)


def scale2(x, k):
    if k > 1023:
        return (x * pow2(1023)) * pow2(k - 1023)
    if k < -1022:
        return (x * pow2(-1022)) * pow2(k + 1022)
    return x * pow2(k)


def biased_exp(x):
    return (bits(x) >> 52) & 0x7FF


def max_exp(v):
    m = 0
    for x in v:
        e = biased_exp(x)
        if e > m:
            m = e
    return m


def prescale(v):
    w, k = list(v), 0
    if max_exp(w) == 0:
        w = [scale2(x, 54) for x in w]
        k = 54
    shift = 1023 - max_exp(w)
    return [scale2(x, shift) for x in w], k + shift


def tmax(a, b):
    return b if a < b else a


def norm3(e):
    if all(x == 0.0 for x in e):
        return 0.0
    s, k = prescale(e)
    return scale2(math.sqrt((s[0] * s[0] + s[1] * s[1]) + s[2] * s[2]), -k)


def max_abs(v):
    m = 0.0
    for x in v:
        m = tmax(m, abs(x))
    return m


def dot3(a0, a1, a2, b0, b1, b2):
    return (a0 * b0 + a1 * b1) + a2 * b2


def mat_mul(a, b):
    return [[dot3(a[i][0], a[i][1], a[i][2], b[0][j], b[1][j], b[2][j]) for j in range(3)] for i in range(3)]


def mat_vec(r, x):
    return [dot3(r[i][0], r[i][1], r[i][2], x[0], x[1], x[2]) for i in range(3)]


def mat_t_vec(r, x):
    return [dot3(r[0][i], r[1][i], r[2][i], x[0], x[1], x[2]) for i in range(3)]


def transpose(r):
    return [[r[0][i], r[1][i], r[2][i]] for i in range(3)]


def sub3(a, b):
    return [a[0] - b[0], a[1] - b[1], a[2] - b[2]]


def add3(a, b):
    return [a[0] + b[0], a[1] + b[1], a[2] + b[2]]


IDENTITY = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]


def rodrigues(axis, angle):
    ax, ay, az = axis
    n = FN.m_hypot(FN.m_hypot(ax, ay), az)
    ux, uy, uz = ax / n, ay / n, az / n
    c, s = FN.m_cos(angle), FN.m_sin(angle)
    cc = 1.0 - c
    return [
        [c + (ux * ux) * cc, (ux * uy) * cc - uz * s, (ux * uz) * cc + uy * s],
        [(uy * ux) * cc + uz * s, c + (uy * uy) * cc, (uy * uz) * cc - ux * s],
        [(uz * ux) * cc - uy * s, (uz * uy) * cc + ux * s, c + (uz * uz) * cc],
    ]


def quaternion(m):
    tr = (m[0][0] + m[1][1]) + m[2][2]
    branch, best = 0, tr
    for b, d in [(1, m[0][0]), (2, m[1][1]), (3, m[2][2])]:
        if d > best:
            best, branch = d, b
    if branch == 0:
        w = 0.5 * math.sqrt(1.0 + tr)
        f = 0.25 / w
        q = (w, (m[2][1] - m[1][2]) * f, (m[0][2] - m[2][0]) * f, (m[1][0] - m[0][1]) * f)
    elif branch == 1:
        x = 0.5 * math.sqrt(((1.0 + m[0][0]) - m[1][1]) - m[2][2])
        f = 0.25 / x
        q = ((m[2][1] - m[1][2]) * f, x, (m[0][1] + m[1][0]) * f, (m[0][2] + m[2][0]) * f)
    elif branch == 2:
        y = 0.5 * math.sqrt(((1.0 - m[0][0]) + m[1][1]) - m[2][2])
        f = 0.25 / y
        q = ((m[0][2] - m[2][0]) * f, (m[0][1] + m[1][0]) * f, y, (m[1][2] + m[2][1]) * f)
    else:
        z = 0.5 * math.sqrt(((1.0 - m[0][0]) - m[1][1]) + m[2][2])
        f = 0.25 / z
        q = ((m[1][0] - m[0][1]) * f, (m[0][2] + m[2][0]) * f, (m[1][2] + m[2][1]) * f, z)
    if q[0] < 0.0:
        q = tuple(-x for x in q)
    return q


def up_deviation(r, d):
    rd = mat_vec(r, d)
    c0 = d[1] * rd[2] - d[2] * rd[1]
    c1 = d[2] * rd[0] - d[0] * rd[2]
    c2 = d[0] * rd[1] - d[1] * rd[0]
    s = math.sqrt((c0 * c0 + c1 * c1) + c2 * c2)
    co = (d[0] * rd[0] + d[1] * rd[1]) + d[2] * rd[2]
    return FN.m_atan2(s, co)


def off_axis(r, axes):
    """Swing angle away from the rotations about the allowed axes (module rule 4)."""
    w, x, y, z = quaternion(r)
    aw2, na2 = w * w, 0.0
    for allowed, comp in zip(axes, (x, y, z)):
        if allowed:
            aw2 += comp * comp
        else:
            na2 += comp * comp
    return 2.0 * FN.m_atan2(math.sqrt(na2), math.sqrt(aw2))


class Refused(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code
        self.message = message


def model(cands, centre, hints, opts):
    """The pinned algorithm; returns (outcome dict, trace) or raises Refused."""
    # Rule 1 (only the hint shapes the cases use, plus the zero up vector).
    up = None
    if "up" in hints:
        d = hints["up"]["direction"]
        if all(x == 0.0 for x in d):
            raise Refused("invalid_hints", "invalid_hints{up.direction: zero_length}")
        up = (prescale(d)[0], hints["up"]["tolerance"] + 0.0)
    axes = hints.get("axes")
    sym = hints.get("symmetry")
    ops, kind, order, point, axis = [], "none", 1, [0.0, 0.0, 0.0], None
    if sym is not None and sym["kind"] == "rotational":
        n = sym["order"]
        axis = prescale(sym["axis"])[0]
        ops = [IDENTITY] + [rodrigues(axis, (TAU * float(k)) / float(n)) for k in range(1, n)]
        kind, order, point = "rotational", n, sym["point"]
    elif sym is not None:
        axis = prescale(sym["normal"])[0]
        ops, kind, order, point = [IDENTITY], "mirror", 2, sym["point"]
    o = dict(DEFAULTS)
    o.update(opts)
    checks = {"hint": 0, "pose": 0, "score": 0}
    trace = {"up": [], "axes": [], "pairs": [], "scores": []}

    # Rule 4.
    up_tol = tmax(up[1], ANGLE_FLOOR) if up else 0.0
    axis_tol = tmax(o["axis_tol"], ANGLE_FLOOR)
    removed, survivors = [], []
    for i, (r, t, s, f) in enumerate(cands):
        reason = None
        if up:
            checks["hint"] += 1
            dev = up_deviation(r, up[0])
            trace["up"].append((i, dev, up_tol))
            if dev > up_tol:
                reason = ("up_direction", dev, up_tol)
        if reason is None and axes is not None:
            checks["hint"] += 1
            off = off_axis(r, axes)
            trace["axes"].append((i, off, axis_tol))
            if off > axis_tol:
                reason = ("rotation_axis", off, axis_tol)
        if reason:
            removed.append({"index": str(i), "reason": reason[0], "value": hexf(reason[1]),
                            "tolerance": hexf(reason[2])})
        else:
            survivors.append((i, r, t, s + 0.0, f + 0.0))
    if not survivors:
        raise Refused("no_candidate_matches_hints", "no_candidate_matches_hints{candidates: %d, removed: %d}"
                      % (len(cands), len(removed)))

    # Rule 6.
    def pbytes(r, t):
        return b"".join(struct.pack(">Q", bits(x + 0.0)) for x in [v for row in r for v in row] + list(t))

    keyed = sorted(((i, r, t, s, f, pbytes(r, t)) for i, r, t, s, f in survivors), key=lambda k: (-k[3], k[5], k[0]))
    ties = []
    for a, b in zip(keyed, keyed[1:]):
        if bits(a[3]) == bits(b[3]):
            ties.append({"first": str(a[0]), "second": str(b[0]),
                         "by": "input_index" if a[5] == b[5] else "pose_bytes"})

    symmetric = kind != "none"
    e_max = max_exp(centre)
    if symmetric:
        e_max = max(e_max, max_exp(point))
    for k in keyed:
        e_max = max(e_max, max_exp(k[2]))
    sigma = e_max - SCALE_EXP_LIMIT if e_max > SCALE_EXP_LIMIT else 0

    def sc(v):
        return [scale2(x, -sigma) for x in v]

    c_s = sc(centre)
    p_s = sc(point) if symmetric else [0.0, 0.0, 0.0]
    base_mag = max_abs(c_s) + 2.0 * max_abs(p_s)
    t_tol = scale2(o["pose_translation_tol"], -sigma)
    r_tol = tmax(o["pose_rotation_tol"], ANGLE_FLOOR)
    prep = []
    for k in keyed:
        t = sc(k[2])
        prep.append({"r": k[1], "t": t, "mag": max_abs(t), "m0": mat_t_vec(k[1], sub3(c_s, t))})

    def image(x, s):
        if s is None:
            return x["m0"], x["r"]
        u = add3(mat_t_vec(s, sub3(c_s, p_s)), p_s)
        return mat_t_vec(x["r"], sub3(u, x["t"])), mat_mul(s, x["r"])

    def compare(m, w, x_mag, y):
        dist = norm3(sub3(m, y["m0"]))
        mm = mat_mul(y["r"], transpose(w))
        a = [mm[2][1] - mm[1][2], mm[0][2] - mm[2][0], mm[1][0] - mm[0][1]]
        sn = 0.5 * math.sqrt((a[0] * a[0] + a[1] * a[1]) + a[2] * a[2])
        cs = 0.5 * (((mm[0][0] + mm[1][1]) + mm[2][2]) - 1.0)
        angle = FN.m_atan2(sn, cs)
        scale = (base_mag + x_mag) + y["mag"]
        t_eff = tmax(tmax(t_tol, TRANSLATION_FLOOR_REL * scale), TRANSLATION_FLOOR_ABS)
        return dist, angle, (dist <= t_eff and angle <= r_tol), t_eff

    # Rule 7.
    kept, merged = [], []
    if symmetric:
        if len(keyed) > 64:
            raise Refused("too_many_candidates", "too_many_candidates{%d > 64}" % len(keyed))
        for pos, x in enumerate(prep):
            images = [image(x, None if k == 0 else s) for k, s in enumerate(ops)]
            found = None
            for kj in kept:
                for k, (m, w) in enumerate(images):
                    checks["pose"] += 1
                    dist, angle, within, t_eff = compare(m, w, x["mag"], prep[kj])
                    trace["pairs"].append((keyed[pos][0], keyed[kj][0], k, dist, angle, t_eff, r_tol, within))
                    if within:
                        found = (kj, k, dist, angle)
                        break
                if found:
                    break
            if found:
                kj, k, dist, angle = found
                merged.append({"index": str(keyed[pos][0]), "into": str(keyed[kj][0]), "operation": str(k),
                               "translation": hexf(scale2(dist, sigma)), "rotation": hexf(angle)})
            else:
                kept.append(pos)
    else:
        kept = list(range(len(keyed)))

    # Rule 8.
    ci = o.get("candidate_index")
    if ci is not None and ci >= len(kept):
        raise Refused("candidate_out_of_range", "candidate_out_of_range{index: %d, count: %d}" % (ci, len(kept)))

    # Rule 9.
    contenders = []
    best = keyed[kept[0]]
    for rank in range(1, len(kept)):
        cand = keyed[kept[rank]]
        checks["score"] += 1
        gap = best[3] - cand[3]
        b = abs(best[3])
        tol = tmax(tmax(o["score_rel_tol"] * b, SCORE_REL_FLOOR * b), SCORE_ABS_FLOOR)
        trace["scores"].append((cand[0], gap, tol))
        if not gap <= tol:
            continue
        checks["pose"] += 1
        x = prep[kept[rank]]
        dist, angle, within, t_eff = compare(x["m0"], x["r"], x["mag"], prep[kept[0]])
        trace["pairs"].append((cand[0], best[0], 0, dist, angle, t_eff, r_tol, within))
        if not within:
            contenders.append(rank)
    if ci is not None:
        outcome, selected = "chosen_by_user", [ci]
    elif not contenders:
        outcome, selected = "unique", [0]
    else:
        outcome, selected = "ambiguous", [0] + contenders

    ranked = []
    for p in kept:
        i, r, t, s, f, _ = keyed[p]
        ranked.append({"index": str(i), "inlier_fraction": hexf(f), "score": hexf(s),
                       "pose": {"r": [hexf(v) for row in r for v in row], "t": [hexf(v) for v in t]}})
    sym_doc = {"kind": kind, "operations": str(len(ops)), "order": str(order)}
    if kind != "none":
        sym_doc["axis" if kind == "rotational" else "normal"] = [hexf(v) for v in axis]
        sym_doc["point"] = [hexf(v) for v in point]
    hints_doc = {
        "up": ({"kind": "up", "direction": [hexf(v) for v in up[0]], "tolerance": hexf(up_tol)} if up
               else {"kind": "none"}),
        "allowed_axes": ({"kind": "axes", "allowed": "".join(a for a, on in zip("xyz", axes) if on)}
                         if axes is not None else {"kind": "none"}),
        "symmetry": sym_doc,
        "roi": {"kind": "none"},
    }
    tol_doc = {
        "reference_centre": [hexf(v) for v in centre],
        "score_rel_tol": hexf(tmax(o["score_rel_tol"], SCORE_REL_FLOOR)),
        "score_abs_floor": hexf(SCORE_ABS_FLOOR),
        "pose_translation_tol": hexf(o["pose_translation_tol"]),
        "translation_floor_rel": hexf(TRANSLATION_FLOOR_REL),
        "translation_floor_abs": hexf(TRANSLATION_FLOOR_ABS),
        "translation_scale_exponent": str(sigma),
        "pose_rotation_tol": hexf(r_tol),
        "axis_tol": hexf(axis_tol),
    }
    doc = {
        "checks": {k: str(v) for k, v in checks.items()},
        "contenders": [str(r) for r in contenders],
        "hints": hints_doc,
        "merged": merged,
        "merged_by_symmetry": str(len(merged)),
        "outcome": outcome,
        "ranked": ranked,
        "removed": removed,
        "removed_by_hints": str(len(removed)),
        "returned": [str(r) for r in selected],
        "schema": SCHEMA,
        "tolerances": tol_doc,
        "ties": ties,
    }
    return doc, trace


# ------------------------------------------------------------------ part 2: exact checks


def cos_tol(tol):
    """cos(tol) for a double tol, as a Fraction (60 digits)."""
    with localcontext() as c:
        c.prec = PREC
        return Fraction(d_trig_exact(Decimal(tol), "cos"))


def margin_ok(value, tol, within):
    """value <= tol when `within`, value > tol otherwise, each by at least 10 % of tol."""
    if within:
        return value <= tol * Fraction(9, 10)
    return value >= tol * Fraction(11, 10)


def exact_up_check(r, d, tol, removed):
    """The exact angle between d and R d against tol, through cosines (no libm)."""
    fr = [[Fraction(x) for x in row] for row in r]
    fd = [Fraction(x) for x in d]
    rd = [total((fr[i][k] * fd[k] for k in range(3)), Fraction(0)) for i in range(3)]
    dot = total((fd[i] * rd[i] for i in range(3)), Fraction(0))
    n2 = total((x * x for x in fd), Fraction(0)) * total((x * x for x in rd), Fraction(0))
    # cos(angle) = dot / sqrt(n2); compare with cos(tol * 1.1) and cos(tol * 0.9).
    if removed:
        bound = cos_tol(tol * 1.1)
        return dot < 0 or dot * dot < bound * bound * n2
    bound = cos_tol(tol * 0.9)
    return dot > 0 and dot * dot > bound * bound * n2


def exact_pair(x, y, s, centre, point):
    """Exact (translation, cos rotation) of S o P_x against P_y; S an exact quarter turn."""
    rx = [[Fraction(v) for v in row] for row in x[0]]
    ry = [[Fraction(v) for v in row] for row in y[0]]
    tx, ty = [Fraction(v) for v in x[1]], [Fraction(v) for v in y[1]]
    c = [Fraction(v) for v in centre]
    p = [Fraction(v) for v in point]
    fs = [[Fraction(v) for v in row] for row in s]
    q = [c[i] - p[i] for i in range(3)]
    u = [total((fs[k][i] * q[k] for k in range(3)), Fraction(0)) + p[i] for i in range(3)]
    mx = [total((rx[k][i] * (u[k] - tx[k]) for k in range(3)), Fraction(0)) for i in range(3)]
    my = [total((ry[k][i] * (c[k] - ty[k]) for k in range(3)), Fraction(0)) for i in range(3)]
    d2 = total(((mx[i] - my[i]) ** 2 for i in range(3)), Fraction(0))
    w = [[total((fs[i][k] * rx[k][j] for k in range(3)), Fraction(0)) for j in range(3)] for i in range(3)]
    tr = total((ry[i][k] * w[i][k] for i in range(3) for k in range(3)), Fraction(0))
    return d2, (tr - 1) / 2


U = Fraction(1, 2**53)
WORST = {"up": Fraction(0), "axes": Fraction(0), "rotation": Fraction(0), "translation": Fraction(0)}


def dec(fr):
    with localcontext() as c:
        c.prec = PREC
        return Decimal(fr.numerator) / Decimal(fr.denominator)


def d_atan2(y, x):
    """atan2 for Decimal y >= 0 (no libm)."""
    with localcontext() as c:
        c.prec = PREC
        if x > 0:
            return FN.d_atan(y / x)
        if x < 0:
            return FN.D_PI - FN.d_atan(y / -x)
        return FN.D_PI / 2 if y > 0 else Decimal(0)


def dsqrt(fr):
    with localcontext() as c:
        c.prec = PREC
        return dec(fr).sqrt()


def check_bound(kind, got, exact, bound):
    """|got - exact| <= bound (the accuracy the module docs state), recording the worst ratio."""
    with localcontext() as c:
        c.prec = PREC
        err = abs(Decimal(got) - exact)
        ratio = Fraction(err) / bound if bound else Fraction(0)
    assert ratio <= 1, (kind, got, exact, bound)
    if ratio > WORST[kind]:
        WORST[kind] = ratio


def exact_up_angle(r, d):
    fr = [[Fraction(x) for x in row] for row in r]
    fd = [Fraction(x) for x in d]
    rd = [total((fr[i][k] * fd[k] for k in range(3)), Fraction(0)) for i in range(3)]
    cr = [fd[1] * rd[2] - fd[2] * rd[1], fd[2] * rd[0] - fd[0] * rd[2], fd[0] * rd[1] - fd[1] * rd[0]]
    sn = dsqrt(total((x * x for x in cr), Fraction(0)))
    co = dec(total((fd[i] * rd[i] for i in range(3)), Fraction(0)))
    return d_atan2(sn, co)


def exact_pair_angle(x, y, s):
    """The exact rotation angle of R_y (S R_x)^T by the module's axial/trace formula."""
    rx = [[Fraction(v) for v in row] for row in x[0]]
    ry = [[Fraction(v) for v in row] for row in y[0]]
    fs = [[Fraction(v) for v in row] for row in s]
    w = [[total((fs[i][k] * rx[k][j] for k in range(3)), Fraction(0)) for j in range(3)] for i in range(3)]
    m = [[total((ry[i][k] * w[j][k] for k in range(3)), Fraction(0)) for j in range(3)] for i in range(3)]
    a = [m[2][1] - m[1][2], m[0][2] - m[2][0], m[1][0] - m[0][1]]
    with localcontext() as c:
        c.prec = PREC
        sn = dsqrt(total((v * v for v in a), Fraction(0))) / 2
        cs = dec((m[0][0] + m[1][1] + m[2][2] - 1) / 2)
    return d_atan2(sn, cs)


def exact_swing(r, axes):
    """2 atan2(sqrt(na2), sqrt(aw2)) on the decimal Shepperd quaternion of the exact matrix."""
    with localcontext() as c:
        c.prec = PREC
        m = [[Decimal(v) for v in row] for row in r]
        tr = m[0][0] + m[1][1] + m[2][2]
        branch, best = 0, tr
        for b, d in [(1, m[0][0]), (2, m[1][1]), (3, m[2][2])]:
            if d > best:
                best, branch = d, b
        if branch == 0:
            w = (1 + tr).sqrt() / 2
            f = 1 / (4 * w)
            q = (w, (m[2][1] - m[1][2]) * f, (m[0][2] - m[2][0]) * f, (m[1][0] - m[0][1]) * f)
        elif branch == 1:
            x = (1 + m[0][0] - m[1][1] - m[2][2]).sqrt() / 2
            f = 1 / (4 * x)
            q = ((m[2][1] - m[1][2]) * f, x, (m[0][1] + m[1][0]) * f, (m[0][2] + m[2][0]) * f)
        elif branch == 2:
            y = (1 - m[0][0] + m[1][1] - m[2][2]).sqrt() / 2
            f = 1 / (4 * y)
            q = ((m[0][2] - m[2][0]) * f, (m[0][1] + m[1][0]) * f, y, (m[1][2] + m[2][1]) * f)
        else:
            z = (1 - m[0][0] - m[1][1] + m[2][2]).sqrt() / 2
            f = 1 / (4 * z)
            q = ((m[1][0] - m[0][1]) * f, (m[0][2] + m[2][0]) * f, (m[1][2] + m[2][1]) * f, z)
        aw2, na2 = q[0] * q[0], Decimal(0)
        for allowed, comp in zip(axes, q[1:]):
            if allowed:
                aw2 += comp * comp
            else:
                na2 += comp * comp
        return 2 * d_atan2(na2.sqrt(), aw2.sqrt())


def inf_norm(v):
    m = Fraction(0)
    for x in v:
        m = max(m, abs(Fraction(x)))
    return m


def quarter_z(k):
    return [[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
            [[-1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0]],
            [[0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]][k % 4]


def exact_checks(cands, centre, hints, opts, trace):
    o = dict(DEFAULTS)
    o.update(opts)
    if "up" in hints:
        for i, dev, tol in trace["up"]:
            removed = dev > tol
            assert margin_ok(Fraction(dev), Fraction(tol), not removed), (i, dev, tol)
            assert exact_up_check(cands[i][0], hints["up"]["direction"], tol, removed), ("exact up", i)
            # Module docs: the up deviation is within about 25 u of the exact angle.
            check_bound("up", dev, exact_up_angle(cands[i][0], hints["up"]["direction"]), 25 * U)
    for i, off, tol in trace["axes"]:
        # The swing angle of the exact matrix (decimal Shepperd quaternion, d_atan), on the
        # labelled side of the tolerance by 10 %, and the computed value within 64 u of it.
        exact = exact_swing(cands[i][0], hints["axes"])
        removed = off > tol
        with localcontext() as ctx:
            ctx.prec = PREC
            dtol = Decimal(tol)
            assert (exact >= dtol * Decimal("1.1")) if removed else (exact <= dtol * Decimal("0.9")), (i, off, tol)
        check_bound("axes", off, exact, 64 * U)
    for i, gap, tol in trace["scores"]:
        assert margin_ok(Fraction(gap), Fraction(tol), gap <= tol), ("score", i, gap, tol)
    sym = hints.get("symmetry")
    n = sym["order"] if sym and sym["kind"] == "rotational" else 1
    point = sym["point"] if sym else [0.0, 0.0, 0.0]
    for xi, yi, k, dist, angle, t_eff, r_tol, within in trace["pairs"]:
        assert n in (1, 2, 4), n
        s = quarter_z(k * (4 // n)) if n > 1 else IDENTITY
        d2, cos_rot = exact_pair(cands[xi], cands[yi], s, centre, point)
        # Module docs: rotation within about 80 u, translation within about 100 u * scale.
        check_bound("rotation", angle, exact_pair_angle(cands[xi], cands[yi], s), 80 * U)
        scale = inf_norm(centre) + 2 * inf_norm(point) + inf_norm(cands[xi][1]) + inf_norm(cands[yi][1])
        check_bound("translation", dist, dsqrt(d2), 100 * U * scale)
        t = Fraction(o["pose_translation_tol"])
        t_in = d2 <= (t * Fraction(9, 10)) ** 2
        t_out = d2 >= (t * Fraction(11, 10)) ** 2
        r_in = cos_rot >= cos_tol(o["pose_rotation_tol"] * 0.9)
        r_out = cos_rot <= cos_tol(o["pose_rotation_tol"] * 1.1)
        if within:
            assert t_in and r_in, ("pair within", xi, yi, k, dist, angle)
            assert margin_ok(Fraction(dist), Fraction(t_eff), True), ("model margin t", xi, yi, k)
            assert margin_ok(Fraction(angle), Fraction(r_tol), True), ("model margin r", xi, yi, k)
        else:
            assert t_out or r_out, ("pair distinct", xi, yi, k, dist, angle)
            assert margin_ok(Fraction(dist), Fraction(t_eff), False) or margin_ok(
                Fraction(angle), Fraction(r_tol), False), ("model pair margin", xi, yi, k)


# ------------------------------------------------------------------ the cases

Z = [0.0, 0.0, 1.0]
TEN_DEG = 10 * DEG


def up(direction, tol):
    return {"up": {"direction": direction, "tolerance": tol}}


CASES = [
    # name, fixture, hints, options, expected label
    ("ac1_box_up_z", "box", up(Z, TEN_DEG), {},
     {"outcome": "ambiguous", "ranked": [0, 1, 2, 3], "selected": [0, 1], "removed": [4, 5, 6, 7], "merged": []}),
    ("box_no_hints", "box", {}, {},
     {"outcome": "ambiguous", "ranked": [0, 1, 4, 5, 2, 3, 6, 7], "selected": [0, 1, 2, 3], "removed": [],
      "merged": []}),
    ("box_up_z_tight", "box", up(Z, 0.05 * DEG), {},
     {"outcome": "unique", "ranked": [1, 3], "selected": [0], "removed": [0, 2, 4, 5, 6, 7], "merged": []}),
    ("box_axes_z", "box", {"axes": [False, False, True]}, {},
     {"outcome": "unique", "ranked": [1, 3], "selected": [0], "removed": [0, 2, 4, 5, 6, 7], "merged": []}),
    ("box_up_z_rot2", "box", dict(up(Z, TEN_DEG), symmetry="rot2"), {},
     {"outcome": "unique", "ranked": [0, 2], "selected": [0], "removed": [4, 5, 6, 7],
      "merged": [(1, 0, 1), (3, 2, 1)]}),
    ("ac2_cyl4_rot4", "cyl4", {"symmetry": "rot4"}, {},
     {"outcome": "unique", "ranked": [0], "selected": [0], "removed": [], "merged": [(1, 0, 3), (2, 0, 2), (3, 0, 1)]}),
    ("ac3_cyl4_no_hints", "cyl4", {}, {},
     {"outcome": "ambiguous", "ranked": [0, 1, 2, 3], "selected": [0, 1, 2, 3], "removed": [], "merged": []}),
    ("ac4_cyl4_choose_2", "cyl4", {}, {"candidate_index": 2},
     {"outcome": "chosen_by_user", "ranked": [0, 1, 2, 3], "selected": [2], "removed": [], "merged": []}),
    ("ac4_cyl4_choose_9", "cyl4", {}, {"candidate_index": 9},
     {"error": "candidate_out_of_range", "message": "candidate_out_of_range{index: 9, count: 4}"}),
    ("ac5_cyl4_zero_up", "cyl4", up([0.0, 0.0, 0.0], TEN_DEG), {},
     {"error": "invalid_hints", "message": "invalid_hints{up.direction: zero_length}"}),
    ("cyl4_mirror", "cyl4", {"symmetry": "mirror"}, {},
     {"outcome": "ambiguous", "ranked": [0, 1, 2, 3], "selected": [0, 1, 2, 3], "removed": [], "merged": []}),
    ("cyl4_up_z_rot4", "cyl4", dict(up(Z, DEG), symmetry="rot4"), {},
     {"outcome": "unique", "ranked": [0], "selected": [0], "removed": [], "merged": [(1, 0, 3), (2, 0, 2), (3, 0, 1)]}),
    ("cyl4_tilted_up", "cyl4", up([1.0, 0.0, 0.0], TEN_DEG), {},
     {"outcome": "unique", "ranked": [0], "selected": [0], "removed": [1, 2, 3], "merged": []}),
]


def symmetry_hint(name, centre):
    if name == "rot2":
        return {"kind": "rotational", "order": 2, "axis": Z, "point": centre}
    if name == "rot4":
        return {"kind": "rotational", "order": 4, "axis": Z, "point": centre}
    return {"kind": "mirror", "normal": [1.0, 0.0, 0.0], "point": centre}


def case_json(hints, opts, centre):
    """The case's hints and options in the fixture file's spelling (floats as hex)."""
    h = {}
    if "up" in hints:
        h["up"] = {"direction": [hexf(x) for x in hints["up"]["direction"]], "tolerance": hexf(hints["up"]["tolerance"])}
    if "axes" in hints:
        h["axes"] = "".join(a for a, on in zip("xyz", hints["axes"]) if on)
    if "symmetry" in hints:
        s = hints["symmetry"]
        h["symmetry"] = {"kind": s["kind"], "point": [hexf(x) for x in s["point"]]}
        if s["kind"] == "rotational":
            h["symmetry"]["order"] = str(s["order"])
            h["symmetry"]["axis"] = [hexf(x) for x in s["axis"]]
        else:
            h["symmetry"]["normal"] = [hexf(x) for x in s["normal"]]
    o = {k: (str(v) if k == "candidate_index" else hexf(v)) for k, v in opts.items()}
    return h, o


def main():
    check = "--check" in sys.argv[1:]
    fixtures = {
        "box": ("candidates-box.json", build_fixture(BOX, BOX_C, BOX_T0,
                "8 prealignment candidates for a 200 x 100 x 50 mm box with its corner at the reference "
                "origin (bounding-box centre (0.1, 0.05, 0.025) m): the four turns about Z (+Z stays up) and "
                "four tilted poses, each S o E o P_true with small perturbations E. Scores are inlier fractions.")),
        "cyl4": ("candidates-cyl4.json", build_fixture(CYL, CYL_C, CYL_T0,
                 "4 prealignment candidates for a part with 4-fold rotational symmetry about the +Z line through "
                 "its bounding-box centre (0.04, 0.04, 0.012) m: the quarter turns S_k o E_k o P_true with "
                 "perturbations E_k below 0.02 degree and 0.05 mm. Scores are inlier fractions.")),
    }
    outputs = {}
    for key, (fname, doc) in fixtures.items():
        outputs[fname] = json.dumps(doc, indent=2, sort_keys=True) + "\n"
    case_rows = []
    for name, fx, hints, opts, label in CASES:
        doc = fixtures[fx][1]
        centre = [unhex(x) for x in doc["reference_centre"]]
        cands = []
        for c in doc["candidates"]:
            r = [unhex(x) for x in c["r"]]
            cands.append(([r[0:3], r[3:6], r[6:9]], [unhex(x) for x in c["t"]], unhex(c["score"]),
                          unhex(c["inlier_fraction"])))
        hints = dict(hints)
        if "symmetry" in hints:
            hints["symmetry"] = symmetry_hint(hints["symmetry"], centre)
        h_json, o_json = case_json(hints, opts, centre)
        row = {"name": name, "fixture": fixtures[fx][0], "hints": h_json, "options": o_json}
        try:
            out, trace = model(cands, centre, hints, opts)
        except Refused as e:
            assert label.get("error") == e.code and label["message"] == e.message, (name, e.message)
            row["expect"] = {"error": e.code, "message": e.message}
            case_rows.append(row)
            continue
        assert "error" not in label, (name, "expected an error")
        got = {
            "outcome": out["outcome"],
            "ranked": [int(c["index"]) for c in out["ranked"]],
            "selected": [int(s) for s in out["returned"]],
            "removed": [int(r["index"]) for r in out["removed"]],
            "merged": [(int(m["index"]), int(m["into"]), int(m["operation"])) for m in out["merged"]],
        }
        assert got == label, (name, got, label)
        exact_checks(cands, centre, hints, opts, trace)
        body = json.dumps(out, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode("ascii")
        outputs["expected/%s.json" % name] = body
        row["expect"] = {
            "outcome": out["outcome"],
            "ranked": [c["index"] for c in out["ranked"]],
            "selected": out["returned"],
            "removed": out["removed_by_hints"],
            "merged": out["merged_by_symmetry"],
            "sha256": "sha256:" + hashlib.sha256(body).hexdigest(),
            "file": "expected/%s.json" % name,
        }
        case_rows.append(row)
    outputs["ambig-cases.json"] = json.dumps(
        {"schema": "fid.test.prealign-ambig-cases/1", "licence": "CC-BY-4.0",
         "generator": "fixtures/aln/pre/make_ambig_fixtures.py", "cases": case_rows},
        indent=2, sort_keys=True) + "\n"
    bad = []
    for rel, content in sorted(outputs.items()):
        data = content if isinstance(content, bytes) else content.encode("utf-8")
        target = HERE / rel
        if check:
            if not target.exists() or target.read_bytes() != data:
                bad.append(rel)
        else:
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
    if bad:
        print("stale fixtures:", ", ".join(bad))
        sys.exit(1)
    print("ok: %d files%s; worst error / documented bound: %s" % (
        len(outputs), " checked" if check else " written",
        ", ".join("%s %.3f" % (k, float(v)) for k, v in sorted(WORST.items()))))


if __name__ == "__main__":
    main()
