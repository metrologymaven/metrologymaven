#!/usr/bin/env python3
"""Independent reference generator for KRN.CONS.OPS.INTLIN (fixture intlin-v1, AC-1..AC-4, CC-BY-4.0).

Synthetic, project-authored data. Nothing here runs the Rust code (standard library only).

Writes `fixtures/cons/intlin-v1/`:
  - `line_line_3d.tsv`:  1,000 seeded pairs of 3D lines (a quarter truly skew, a quarter 1 km away)
  - `line_line_2d.tsv`:  1,000 seeded pairs of 2D lines
  - `line_plane.tsv`:    1,000 seeded line and plane pairs
  - `plane_plane.tsv`:   1,000 seeded plane pairs
  - `plane3.tsv`:        1,000 seeded plane triples
  - `plane3_perp.tsv`:   400 seeded triples of mutually perpendicular planes in general position
  - `plane3_flat.tsv`:   seeded triples of planes through one point whose normals are coplanar to
                         rounding (the three-plane solve at a zero angular threshold)
  - `skew.tsv`:          100 seeded pairs of 3D lines with a 0.3 mm common perpendicular (AC-2)
  - `near_parallel.tsv`: seeded near-parallel inputs of every variant (AC-3, REQ-003)
  - `pins.tsv`:          parameter and declaration bytes and cross-target digests (AC-4)

Every number in a fixture is the 16-hex-digit bit pattern of an IEEE-754 binary64 value, so
both sides hold bit-identical inputs. Inputs are built with +, -, *, / and sqrt only (correctly
rounded in every IEEE-754 environment), from a splitmix64 stream; no libm function touches a
written byte, so the files are the same on every machine.

Two independent layers:

1. **Exact oracle** (the AC-1 references). The inputs are taken as the exact rationals they
   are, and the closed forms are evaluated with `fractions.Fraction`: closest points of two
   lines by Cramer's rule on the normal equations, line and plane by one division, the line of
   two planes by its direction and its point nearest the origin, three planes by Cramer's
   rule. Square roots and arctangents (skew distance, unit direction, angles) use 256-bit
   fixed-point integer arithmetic. Each reference is then rounded once to binary64.

2. **IEEE-754 model** (the AC-4 pins). A second implementation follows the arithmetic the leaf
   pins (`fid_construct::ops_intlin` module documentation, with `fid_num::red::norm2`,
   `fid_num::red::dot`, `fid_fit::contract::normalize_direction` and the column-pivoted
   Householder least squares of `fid_num::la::lstsq` as their own leaves pin them) in CPython
   floats, which are binary64 with round-to-nearest-even and never fused. Its output bytes are
   digested with SHA-256; a test asserts the same digests on x86-64, ARM64 and wasm32. The
   model is checked here against the exact oracle to the AC-1 tolerance, so a wrong model
   cannot produce a pin.

   The model never calls an arctangent: for the seeded cases every measured sine is above
   1e-6 while the threshold is 1e-8, so the outcome does not depend on how the angle rounds.
   For the near-parallel cases the measured angle is `atan2(sin, cos)` with `sin / cos` below
   2^-27 (or `asin(x)` with `x` below 2^-26), where the correctly rounded result is the rounded
   quotient (or `x`) itself: the series remainder (`x^3 / 3`, or `x^3 / 6`) is below half an
   ulp. Each such value is confirmed here with the 256-bit arctangent before it is written.

   The model makes the leaf's exact tests in both of their forms: on the directions and normals
   as supplied, scaled by a power of two (`f_pow2_scaled`), and on the unit vectors. No seeded
   case of the AC-1 files or of `near_parallel.tsv` is undefined, so these tests decide no pin
   there; `plane3_flat.tsv` is drawn so that none of them fires and the outcome is decided by
   the solve alone.

Run: python3 fixtures/cons/make_intlin_fixtures.py [--check] [--verbose]
Licence: CC-BY-4.0.
"""

from __future__ import annotations

import hashlib
import json
import math
import struct
import sys
from fractions import Fraction as Q
from pathlib import Path

HERE = Path(__file__).resolve().parent / "intlin-v1"
SEED = 20261201
N_CASES = 1000
N_SKEW = 100
N_NEAR = 40
N_PERP = 400
N_FLAT_OK = 16  # plane3_flat.tsv: rows the zero-tolerance solve answers
N_FLAT_SOLVE = 8  # plane3_flat.tsv: rows whose factor is exactly singular

ANGULAR = 1e-8  # rad, the angular threshold of every fixture run
DISTANCE = 1e-6  # m, the distance threshold of every fixture run
SKEW_GAP = 3e-4  # m, the common perpendicular of skew.tsv (AC-2)
TOL = Q(1, 10**12)  # AC-1: 1e-12 relative to max(1 m, |reference point|)
SIN_MIN = 0.02  # smallest sine of a condition angle in the seeded AC-1 cases (about 1.1 degrees)
ROBUST = 1e-6  # every measured sine of a pinned case is above this (threshold 1e-8)
PERP_ANGLE_TOL = 1e-7  # rad: how far below pi/2 the measured angle of perpendicular planes may be

# The line-line rule as the leaf pins it on the wire: the named count `rule` of the parameters.
RULE_PARAM = "rule"
RULES = {"default": 0.0, "strict": 1.0}  # common_perpendicular_midpoint, strict

ALG = {
    "line_line": "construct.intersect.line_line@1.0.0",
    "line_plane": "construct.intersect.line_plane@1.0.0",
    "plane_plane": "construct.intersect.plane_plane@1.0.0",
    "plane3": "construct.intersect.plane3@1.0.0",
}
ROLES = {
    "line_line": ["first", "second"],
    "line_plane": ["line", "plane"],
    "plane_plane": ["first", "second"],
    "plane3": ["first", "second", "third"],
}
ELEMENT_IDS = ["00000000-0000-7000-8000-00000000000%d" % k for k in (1, 2, 3)]

MASK = (1 << 64) - 1
TWO_M53 = math.ldexp(1.0, -53)
TWO_M27 = math.ldexp(1.0, -27)
TWO_M26 = math.ldexp(1.0, -26)


# ---------------------------------------------------------------- seeded generator (floats)


class Rng:
    """splitmix64; u() = (next() >> 11) * 2^-53."""

    def __init__(self, seed: int) -> None:
        self.state = seed & MASK

    def next(self) -> int:
        self.state = (self.state + 0x9E3779B97F4A7C15) & MASK
        z = self.state
        z = ((z ^ (z >> 30)) * 0xBF58476D1CE4E5B9) & MASK
        z = ((z ^ (z >> 27)) * 0x94D049BB133111EB) & MASK
        return z ^ (z >> 31)

    def u(self) -> float:
        return (self.next() >> 11) * TWO_M53

    def rng(self, lo: float, hi: float) -> float:
        return lo + (hi - lo) * self.u()

    def sign(self) -> float:
        return 1.0 if self.u() < 0.5 else -1.0


def add(a, b):
    return [a[0] + b[0], a[1] + b[1], a[2] + b[2]]


def sub(a, b):
    return [a[0] - b[0], a[1] - b[1], a[2] - b[2]]


def scale(a, s):
    return [a[0] * s, a[1] * s, a[2] * s]


def dot(a, b):
    return (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]


def cross(a, b):
    return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]


def norm(a):
    return math.sqrt(dot(a, a))


def unit(a):
    n = norm(a)
    return [a[0] / n, a[1] / n, a[2] / n]


def unit3(rng: Rng):
    while True:
        v = [rng.rng(-1.0, 1.0), rng.rng(-1.0, 1.0), rng.rng(-1.0, 1.0)]
        n = norm(v)
        if 0.1 <= n <= 1.0:
            return [v[0] / n, v[1] / n, v[2] / n]


def perp_unit(rng: Rng, u):
    """A seeded unit vector perpendicular to the unit vector `u` (to rounding)."""
    while True:
        v = unit3(rng)
        w = sub(v, scale(u, dot(v, u)))
        if norm(w) >= 0.3:
            return unit(w)


def origin(rng: Rng, far: bool):
    """A point within 10 m of the origin, or of a point about 1 km from it."""
    base = scale(unit3(rng), rng.rng(900.0, 1100.0)) if far else [0.0, 0.0, 0.0]
    return add(base, [rng.rng(-10.0, 10.0), rng.rng(-10.0, 10.0), rng.rng(-10.0, 10.0)])


def dress(rng: Rng, u):
    """The direction as an input sees it: not unit length, either sign."""
    return scale(u, rng.rng(0.5, 2.0) * rng.sign())


def dir_pair(rng: Rng):
    """Two unit directions whose angle has a sine of at least about SIN_MIN: half of the pairs
    are independent directions, half have a tangent drawn from [SIN_MIN, 1]."""
    u1 = unit3(rng)
    if rng.u() < 0.5:
        while True:
            u2 = unit3(rng)
            if norm(cross(u1, u2)) >= SIN_MIN:
                return u1, u2
    t = perp_unit(rng, u1)
    return u1, unit(add(u1, scale(t, rng.rng(SIN_MIN, 1.0))))


def in_plane(rng: Rng, x, n, reach: float):
    """A seeded point of the plane through `x` with unit normal `n` (to rounding)."""
    t1 = perp_unit(rng, n)
    t2 = cross(n, t1)
    return add(x, add(scale(t1, rng.rng(-reach, reach)), scale(t2, rng.rng(-reach, reach))))


# ---------------------------------------------------------------- exact oracle (rationals)

PBITS = 256
ONE = 1 << PBITS


def qv(v):
    return [Q(x) for x in v]


def qadd(a, b):
    return [x + y for x, y in zip(a, b)]


def qsub(a, b):
    return [x - y for x, y in zip(a, b)]


def qscale(a, s):
    return [x * s for x in a]


def qdot(a, b):
    return sum(x * y for x, y in zip(a, b))


def qcross(a, b):
    return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]


def fx(q: Q) -> int:
    """A non-negative rational as a fixed-point integer (floor, 2^-256 resolution)."""
    return (q.numerator << PBITS) // q.denominator


def fx_mul(a: int, b: int) -> int:
    return (a * b) >> PBITS


def fx_div(a: int, b: int) -> int:
    return (a << PBITS) // b


def fx_sqrt(a: int) -> int:
    return math.isqrt(a << PBITS)


def fx_atan_series(z: int) -> int:
    """atan(z) for 0 <= z <= 1/4 by its Taylor series."""
    z2 = fx_mul(z, z)
    term = z
    total = z
    k = 1
    while term:
        term = fx_mul(term, z2)
        k += 2
        total += -(term // k) if (k // 2) % 2 else term // k
    return total


FX_PI = 16 * fx_atan_series(ONE // 5) - 4 * fx_atan_series(ONE // 239)  # Machin


def fx_atan(z: int) -> int:
    """atan(z) for z >= 0: halve the angle until z <= 1/8, then the series."""
    if z > ONE:
        return FX_PI // 2 - fx_atan(fx_div(ONE, z))
    halvings = 0
    while z > ONE >> 3:
        z = fx_div(z, ONE + fx_sqrt(ONE + fx_mul(z, z)))
        halvings += 1
    return fx_atan_series(z) << halvings


def fx_angle(sin2: Q, cos2: Q) -> int:
    """atan2(sqrt(sin2), sqrt(cos2)) for non-negative rationals, not both zero."""
    if cos2 == 0:
        return FX_PI // 2
    return fx_atan(fx_sqrt(fx(sin2 / cos2)))


def fx_float(a: int) -> float:
    return float(Q(a, ONE))


def q_sqrt(q: Q) -> Q:
    """sqrt of a non-negative rational to about 2^-256."""
    return Q(fx_sqrt(fx(q)), ONE)


def angle_between(d1, d2) -> int:
    """The unoriented angle between two rational directions, in [0, pi/2]."""
    c = qcross(d1, d2)
    b = qdot(d1, d2)
    return fx_angle(qdot(c, c), b * b)


def exact_line_line(p1, d1, p2, d2):
    """(midpoint of the common perpendicular, skew distance squared, angle) of two 3D lines."""
    p1, d1, p2, d2 = qv(p1), qv(d1), qv(p2), qv(d2)
    w = qsub(p2, p1)
    a, b, c = qdot(d1, d1), qdot(d1, d2), qdot(d2, d2)
    d, e = qdot(d1, w), qdot(d2, w)
    det = a * c - b * b
    s = (c * d - b * e) / det
    t = (b * d - a * e) / det
    q1 = qadd(p1, qscale(d1, s))
    q2 = qadd(p2, qscale(d2, t))
    n = qcross(d1, d2)
    gap2 = qdot(w, n) ** 2 / qdot(n, n)
    return qscale(qadd(q1, q2), Q(1, 2)), gap2, angle_between(d1, d2)


def exact_line_line_2d(p1, d1, p2, d2):
    """(intersection point, angle) of two 2D lines."""
    p1, d1, p2, d2 = [Q(x) for x in p1], [Q(x) for x in d1], [Q(x) for x in p2], [Q(x) for x in d2]
    w = [p2[0] - p1[0], p2[1] - p1[1]]
    den = d1[0] * d2[1] - d1[1] * d2[0]
    s = (w[0] * d2[1] - w[1] * d2[0]) / den
    b = d1[0] * d2[0] + d1[1] * d2[1]
    return [p1[0] + s * d1[0], p1[1] + s * d1[1]], fx_angle(den * den, b * b)


def exact_line_plane(p, d, q, n):
    """(intersection point, angle between line and plane)."""
    p, d, q, n = qv(p), qv(d), qv(q), qv(n)
    dn = qdot(n, d)
    t = qdot(n, qsub(q, p)) / dn
    c = qcross(n, d)
    return qadd(p, qscale(d, t)), fx_angle(dn * dn, qdot(c, c))


def exact_plane_plane(p1, n1, p2, n2):
    """(point of the intersection line nearest the origin, unit direction, angle)."""
    p1, n1, p2, n2 = qv(p1), qv(n1), qv(p2), qv(n2)
    l = qcross(n1, n2)
    l2 = qdot(l, l)
    h1, h2 = qdot(n1, p1), qdot(n2, p2)
    x = qscale(qadd(qscale(qcross(n2, l), h1), qscale(qcross(l, n1), h2)), 1 / l2)
    first = next(c for c in l if c != 0)
    sgn = 1 if first > 0 else -1
    d = [sgn * (1 if c > 0 else -1) * q_sqrt(c * c / l2) if c != 0 else Q(0) for c in l]
    return x, d, angle_between(n1, n2)


def exact_plane3(p1, n1, p2, n2, p3, n3):
    """(common point, [angle12, angle13, angle23, smallest line-to-plane angle])."""
    p1, n1, p2, n2, p3, n3 = qv(p1), qv(n1), qv(p2), qv(n2), qv(p3), qv(n3)
    c23, c31, c12 = qcross(n2, n3), qcross(n3, n1), qcross(n1, n2)
    det = qdot(n1, c23)
    h1, h2, h3 = qdot(n1, p1), qdot(n2, p2), qdot(n3, p3)
    x = qscale(qadd(qadd(qscale(c23, h1), qscale(c31, h2)), qscale(c12, h3)), 1 / det)
    phis = []
    for nk, cij in ((n1, c23), (n2, c31), (n3, c12)):
        sin2 = det * det / (qdot(nk, nk) * qdot(cij, cij))
        phis.append(fx_angle(sin2, 1 - sin2))
    return x, [angle_between(n1, n2), angle_between(n1, n3), angle_between(n2, n3), min(phis)]


# ---------------------------------------------------------------- IEEE-754 model (floats)

MIN_POSITIVE = 2.2250738585072014e-308


def f_fixed_sum(terms):
    """fid_num::red: one block of Neumaier summation started from (-0.0, -0.0)."""
    assert len(terms) <= 256
    if not terms:
        return 0.0
    s = -0.0
    c = -0.0
    for x in terms:
        t = s + x
        if abs(s) >= abs(x):
            c += (s - t) + x
        else:
            c += (x - t) + s
        s = t
    return s if c == 0.0 else s + c


def f_dot(a, b):
    """fid_num::red::dot."""
    return f_fixed_sum([x * y for x, y in zip(a, b)])


def f_norm2(xs):
    """fid_num::red::norm2: scale by the power of two of the largest magnitude."""
    m = 0.0
    for x in xs:
        if abs(x) > m:
            m = abs(x)
    if m == 0.0:
        return 0.0
    e = math.frexp(m)[1] - 1
    if e > 1022:
        d1, d2 = math.ldexp(1.0, -1022), math.ldexp(1.0, 1022 - e)
    elif e >= -1022:
        d1, d2 = math.ldexp(1.0, -e), 1.0
    else:
        d1, d2 = math.ldexp(1.0, 1022), math.ldexp(1.0, -e - 1022)
    squares = []
    for x in xs:
        y = x * d1 * d2
        squares.append(y * y)
    r = math.sqrt(f_fixed_sum(squares))
    if e >= -1022:
        return r * math.ldexp(1.0, e)
    return r * math.ldexp(1.0, e + 1022) * math.ldexp(1.0, -1022)


def f_normalize(d):
    """fid_fit::contract::normalize_direction: unit length, first non-zero component positive."""
    length = f_norm2(d)
    assert length >= MIN_POSITIVE
    u = [x / length for x in d]
    first = next((x for x in u if x != 0.0), None)
    if first is not None and first < 0.0:
        u = [-x for x in u]
    return [x + 0.0 for x in u]


def f_pow2_scaled(d):
    """The leaf's second form of a direction or normal: the vector as supplied, multiplied by the
    power of two that brings its largest magnitude into [1, 2) (the exponent rule of
    `f_norm2`, in two normal factors when that power is not a normal number)."""
    m = 0.0
    for x in d:
        if abs(x) > m:
            m = abs(x)
    if m == 0.0:
        return list(d)
    e = math.frexp(m)[1] - 1
    if e > 1022:
        f1, f2 = math.ldexp(1.0, -1022), math.ldexp(1.0, 1022 - e)
    elif e >= -1022:
        f1, f2 = math.ldexp(1.0, -e), 1.0
    else:
        f1, f2 = math.ldexp(1.0, 1022), math.ldexp(1.0, -e - 1022)
    return [x * f1 * f2 for x in d]


def f_lstsq(rows, b):
    """fid_num::la::lstsq for a square system under a relative tolerance of zero: Householder
    QR with column pivoting (largest remaining column norm, ties to the lowest index), then
    Q^T b and back substitution. None when a diagonal entry of R is exactly zero."""
    m, n = len(rows), len(rows[0])
    big = max(abs(x) for x in b)
    assert big == 0.0 or big >= MIN_POSITIVE
    w = [[rows[i][j] for i in range(m)] for j in range(n)]  # column-major
    tau = []
    perm = list(range(n))
    for k in range(n):
        best, best_norm = k, f_norm2(w[k][k:])
        for j in range(k + 1, n):
            c = f_norm2(w[j][k:])
            if c > best_norm:
                best, best_norm = j, c
        if best != k:
            w[k], w[best] = w[best], w[k]
            perm[k], perm[best] = perm[best], perm[k]
        if best_norm == 0.0:
            tau.append(0.0)
            continue
        alpha = w[k][k]
        beta = -best_norm if alpha > 0.0 else best_norm
        u0 = alpha - beta
        v = [1.0] + [w[k][i] / u0 for i in range(k + 1, m)]
        t = (beta - alpha) / beta
        tau.append(t)
        w[k][k] = beta
        w[k][k + 1 :] = v[1:]
        for j in range(k + 1, n):
            col = w[j][k:]
            s = t * f_dot(v, col)
            w[j][k:] = [ci - s * vi for ci, vi in zip(col, v)]
    if any(w[i][i] == 0.0 for i in range(n)):
        return None
    c = list(b)
    for k in range(n):
        t = tau[k]
        if t == 0.0:
            continue
        v = [1.0] + [w[k][i] for i in range(k + 1, m)]
        seg = c[k:]
        s = t * f_dot(v, seg)
        c[k:] = [ci - s * vi for ci, vi in zip(seg, v)]
    y = [0.0] * n
    for i in reversed(range(n)):
        s = f_dot([w[j][i] for j in range(i + 1, n)], y[i + 1 :])
        y[i] = (c[i] - s) / w[i][i]
    x = [0.0] * n
    for i in range(n):
        x[perm[i]] = y[i]
    return x


def hx(x: float) -> str:
    return struct.pack(">d", x).hex()


def canon(v) -> bytes:
    """RFC 8785 canonical JSON for these values (ASCII strings only, no numbers)."""
    return json.dumps(v, sort_keys=True, separators=(",", ":")).encode("ascii")


def point_bytes(c) -> bytes:
    return canon({"feature": {"c": [hx(x) for x in c], "kind": "point"}, "format": "construct.element@1"})


def line_bytes(p, d) -> bytes:
    feature = {"d": [hx(x) for x in d], "kind": "line3", "p": [hx(x) for x in p]}
    return canon({"feature": feature, "format": "construct.element@1"})


def is_zero(v) -> bool:
    return v[0] == 0.0 and v[1] == 0.0 and v[2] == 0.0


def m_sin_cos(u1, u2):
    l = cross(u1, u2)
    return l, f_norm2(l), abs(dot(u1, u2))


def ok(c, body: bytes, angles, **more):
    """A model success. `angles`: what the leaf measures, in its check order, as
    ("atan2", sine, cosine) or ("asin", sine)."""
    return {"kind": "ok", "point": c, "bytes": body, "angles": angles, **more}


def undefined(reason: str, by: str = "exact", **more):
    """A model refusal. `by`: "exact" for one of the exact tests (on the vectors as supplied or
    on the unit vectors), "solve" for a factor of the three-plane solve that is exactly singular."""
    return {"kind": "undefined", "reason": reason, "by": by, **more}


def m_line_line(p1, d1, p2, d2):
    """Model of construct.intersect.line_line (default rule) on 3D lines."""
    u1, u2 = f_normalize(d1), f_normalize(d2)
    r1, r2 = f_pow2_scaled(d1), f_pow2_scaled(d2)
    l, sin, cos = m_sin_cos(u1, u2)
    w = sub(p2, p1)
    if is_zero(cross(r1, r2)) or sin == 0.0:
        return undefined("coincident" if is_zero(cross(w, r1)) else "parallel")
    lh = [l[0] / sin, l[1] / sin, l[2] / sin]
    skew = abs(dot(w, lh)) + 0.0
    s = dot(cross(w, u2), lh) / sin
    t = dot(cross(w, u1), lh) / sin
    q1 = add(p1, scale(u1, s))
    q2 = add(p2, scale(u2, t))
    c = [x + 0.0 for x in scale(add(q1, q2), 0.5)]
    return ok(c, point_bytes(c), [("atan2", sin, cos)], skew=skew)


def embed(v2):
    return [v2[0], v2[1], 0.0]


def m_line_line_2d(p1, d1, p2, d2):
    """Two 2D lines are the 3D lines in the plane z = 0."""
    r = m_line_line(embed(p1), embed(d1), embed(p2), embed(d2))
    if r["kind"] == "ok":
        assert hx(r["point"][2]) == hx(0.0) and hx(r["skew"]) == hx(0.0)
    return r


def m_line_plane(p, d, q, n):
    u, nn = f_normalize(d), f_normalize(n)
    rd, rn = f_pow2_scaled(d), f_pow2_scaled(n)
    dn = dot(nn, u)
    if dot(rn, rd) == 0.0 or dn == 0.0:
        return undefined("parallel")
    cos = f_norm2(cross(nn, u))
    t = dot(nn, sub(q, p)) / dn
    c = [x + 0.0 for x in add(p, scale(u, t))]
    return ok(c, point_bytes(c), [("atan2", abs(dn), cos)])


def m_plane_plane(p1, n1, p2, n2):
    u1, u2 = f_normalize(n1), f_normalize(n2)
    r1, r2 = f_pow2_scaled(n1), f_pow2_scaled(n2)
    l, sin, cos = m_sin_cos(u1, u2)
    w = sub(p2, p1)
    if is_zero(cross(r1, r2)) or sin == 0.0:
        return undefined("coincident" if dot(r1, w) == 0.0 else "parallel")
    lh = [l[0] / sin, l[1] / sin, l[2] / sin]
    k = dot(u2, w) / sin
    xa = add(p1, scale(cross(lh, u1), k))
    tau = dot(xa, lh)
    p = [x + 0.0 for x in sub(xa, scale(lh, tau))]
    d = f_normalize([x + 0.0 for x in lh])
    return ok(p, line_bytes(p, d), [("atan2", sin, cos)], dir=d)


def m_plane3(p1, n1, p2, n2, p3, n3):
    u1, u2, u3 = f_normalize(n1), f_normalize(n2), f_normalize(n3)
    r1, r2, r3 = f_pow2_scaled(n1), f_pow2_scaled(n2), f_pow2_scaled(n3)
    _, s12, k12 = m_sin_cos(u1, u2)
    _, s13, k13 = m_sin_cos(u1, u3)
    c23, s23, k23 = m_sin_cos(u2, u3)
    x23 = cross(r2, r3)
    pairs = ((cross(r1, r2), s12, r1, p1, p2), (cross(r1, r3), s13, r1, p1, p3), (x23, s23, r2, p2, p3))
    for x, sin, ri, pi, pj in pairs:
        if is_zero(x) or sin == 0.0:
            return undefined("coincident" if dot(ri, sub(pj, pi)) == 0.0 else "parallel")
    det = dot(u1, c23)
    if dot(r1, x23) == 0.0 or det == 0.0:
        return undefined("parallel")
    smax = max(max(s12, s13), s23)
    quotient = abs(det) / smax  # can round to one unit in the last place above 1
    angles = [("atan2", s12, k12), ("atan2", s13, k13), ("atan2", s23, k23), ("asin", min(quotient, 1.0))]
    rhs = [0.0, dot(u2, sub(p2, p1)), dot(u3, sub(p3, p1))]
    y = f_lstsq([u1, u2, u3], rhs)
    if y is None:
        # The leaf checks the four angles before it solves: it reaches this refusal only under
        # an angular threshold that every one of them passes.
        return undefined("parallel", by="solve", angles=angles)
    c = [x + 0.0 for x in add(p1, y)]
    return ok(c, point_bytes(c), angles, quotient=quotient)


MODELS = {
    "line_line_3d": (m_line_line, 2),
    "line_line_2d": (m_line_line_2d, 2),
    "line_plane": (m_line_plane, 2),
    "plane_plane": (m_plane_plane, 2),
    "plane3": (m_plane3, 3),
    "plane3_perp": (m_plane3, 3),
    "skew": (m_line_line, 2),
}


def robust_ok(r) -> bool:
    """A success whose every measured sine is far above the threshold: the outcome cannot
    depend on how an arctangent rounds."""
    return r["kind"] == "ok" and all(a[1] > ROBUST for a in r["angles"]) and all(math.isfinite(x) for x in r["point"])


def libm_angle(a) -> float:
    """The measured angle with the platform's libm: for tolerance checks only, never written."""
    return math.atan2(a[1], a[2]) if a[0] == "atan2" else math.asin(a[1])


def tiny_angle(a):
    """The measured angle where its bits do not depend on the arctangent's implementation: the
    rounded quotient below 2^-27 (atan2) or the argument below 2^-26 (asin). None otherwise.

    Checked here with the 256-bit arctangent: the correctly rounded result is that value."""
    if a[0] == "atan2":
        if a[2] == 0.0 or a[1] / a[2] >= TWO_M27:
            return None
        value, exact = a[1] / a[2], fx_atan(fx(Q(a[1]) / Q(a[2])))
    else:
        if a[1] >= TWO_M26:
            return None
        value, exact = a[1], fx_atan(fx(Q(a[1]) / q_sqrt(1 - Q(a[1]) ** 2)))
    assert fx_float(exact) == value, (a, fx_float(exact))
    return value


# ---------------------------------------------------------------- checks of the model


def err_ratio(got, exact, scale_by_point: bool = True) -> float:
    """|got - exact| / (1e-12 * max(1, |exact|)) with the difference taken exactly."""
    err2 = sum((Q(g) - e) ** 2 for g, e in zip(got, exact))
    size2 = max(Q(1), sum(e * e for e in exact)) if scale_by_point else Q(1)
    return math.sqrt(float(err2 / (TOL * TOL * size2)))


WORST: dict[str, float] = {}
# plane3_perp.tsv: cases whose quotient |det| / max sij rounds above 1, and the largest
# difference between the measured and the exact angle (radians).
PERP = {"above_one": 0, "worst": 0.0}


def note(key: str, ratio: float) -> None:
    WORST[key] = max(WORST.get(key, 0.0), ratio)
    assert ratio <= 0.25, (key, ratio)  # at least a factor 4 inside the AC-1 tolerance


# ---------------------------------------------------------------- seeded cases


def gen_line_line_3d(rng: Rng, i: int, gap: float | None = None):
    far = i % 4 == 3
    x = origin(rng, far)
    u1, u2 = dir_pair(rng)
    n = unit(cross(u1, u2))
    if gap is None:
        gap = rng.rng(1e-6, 1e-2) if i % 4 == 1 or i % 8 == 7 else 0.0
    p1 = add(sub(x, scale(n, 0.5 * gap)), scale(u1, rng.rng(-2.0, 2.0)))
    p2 = add(add(x, scale(n, 0.5 * gap)), scale(u2, rng.rng(-2.0, 2.0)))
    return [p1, dress(rng, u1)], [p2, dress(rng, u2)]


def unit2(rng: Rng):
    while True:
        v = [rng.rng(-1.0, 1.0), rng.rng(-1.0, 1.0)]
        n = math.sqrt(v[0] * v[0] + v[1] * v[1])
        if 0.1 <= n <= 1.0:
            return [v[0] / n, v[1] / n]


def gen_line_line_2d(rng: Rng, i: int):
    far = i % 4 == 3
    if far:
        b = unit2(rng)
        r = rng.rng(900.0, 1100.0)
        x = [b[0] * r + rng.rng(-10.0, 10.0), b[1] * r + rng.rng(-10.0, 10.0)]
    else:
        x = [rng.rng(-10.0, 10.0), rng.rng(-10.0, 10.0)]
    while True:
        u1, u2 = unit2(rng), unit2(rng)
        if abs(u1[0] * u2[1] - u1[1] * u2[0]) >= SIN_MIN:
            break
    a1, a2 = rng.rng(-2.0, 2.0), rng.rng(-2.0, 2.0)
    p1 = [x[0] + a1 * u1[0], x[1] + a1 * u1[1]]
    p2 = [x[0] + a2 * u2[0], x[1] + a2 * u2[1]]
    k1, k2 = rng.rng(0.5, 2.0) * rng.sign(), rng.rng(0.5, 2.0) * rng.sign()
    return [p1, [u1[0] * k1, u1[1] * k1]], [p2, [u2[0] * k2, u2[1] * k2]]


def gen_line_plane(rng: Rng, i: int):
    x = origin(rng, i % 4 == 3)
    n = unit3(rng)
    while True:
        u = unit3(rng)
        if abs(dot(n, u)) >= SIN_MIN:
            break
    p = add(x, scale(u, rng.rng(-2.0, 2.0)))
    q = in_plane(rng, x, n, 2.0)
    return [p, dress(rng, u)], [q, dress(rng, n)]


def gen_plane_plane(rng: Rng, i: int):
    x = origin(rng, i % 4 == 3)
    n1, n2 = dir_pair(rng)
    p1 = in_plane(rng, x, n1, 2.0)
    p2 = in_plane(rng, x, n2, 2.0)
    return [p1, dress(rng, n1)], [p2, dress(rng, n2)]


def gen_plane3(rng: Rng, i: int):
    x = origin(rng, i % 4 == 3)
    while True:
        n1, n2, n3 = unit3(rng), unit3(rng), unit3(rng)
        s12, s13, s23 = norm(cross(n1, n2)), norm(cross(n1, n3)), norm(cross(n2, n3))
        if min(s12, s13, s23) >= SIN_MIN and abs(dot(n1, cross(n2, n3))) / max(s12, s13, s23) >= SIN_MIN:
            break
    planes = []
    for n in (n1, n2, n3):
        planes.append([in_plane(rng, x, n, 2.0), dress(rng, n)])
    return planes


def gen_plane3_perp(rng: Rng, i: int):
    """Three mutually perpendicular planes in general position (three datum planes): normals
    orthonormal to rounding, each of its own length and sign, each plane through its own point."""
    x = origin(rng, i % 4 == 3)
    n1 = unit3(rng)
    n2 = perp_unit(rng, n1)
    n3 = unit(cross(n1, n2))
    return [[in_plane(rng, x, n, 2.0), dress(rng, n)] for n in (n1, n2, n3)]


def flat(elements):
    return [x for el in elements for part in el for x in part]


def row(values) -> str:
    return "\t".join(hx(v) for v in values)


def build_regular(name: str, gen, n_cases: int, seed_salt: int, **kwargs):
    """The cases of one AC-1 file: inputs, exact references, model outputs."""
    rng = Rng(SEED + seed_salt)
    model, _ = MODELS[name]
    cases = []
    for i in range(n_cases):
        elements = gen(rng, i, **kwargs)
        r = model(*[part for el in elements for part in el])
        assert robust_ok(r), (name, i, r)
        cases.append((elements, r))
    return cases


def check_point(name: str, got, exact) -> None:
    note(name + ".point", err_ratio(got, exact))


def lines_for(name: str, cases):
    """Rows of one AC-1 file, with the model checked against the exact oracle."""
    out = []
    for i, (elements, r) in enumerate(cases):
        args = [part for el in elements for part in el]
        if name in ("line_line_3d", "skew"):
            m, gap2, ang = exact_line_line(*args)
            check_point(name, r["point"], m)
            gap = q_sqrt(gap2)
            size = max(Q(1), q_sqrt(sum(c * c for c in m)))
            note(name + ".skew", float(abs(Q(r["skew"]) - gap) / (TOL * size)))
            if name == "skew":
                assert abs(gap - Q(SKEW_GAP)) < Q(1, 10**11), (i, float(gap))
            expected = [float(c) for c in m] + [float(gap), fx_float(ang)]
        elif name == "line_line_2d":
            x, ang = exact_line_line_2d(*args)
            check_point(name, r["point"][:2], x)
            expected = [float(c) for c in x] + [fx_float(ang)]
        elif name == "line_plane":
            x, ang = exact_line_plane(*args)
            check_point(name, r["point"], x)
            expected = [float(c) for c in x] + [fx_float(ang)]
        elif name == "plane_plane":
            x, d, ang = exact_plane_plane(*args)
            check_point(name, r["point"], x)
            note(name + ".dir", err_ratio(r["dir"], d, scale_by_point=False))
            expected = [float(c) for c in x] + [float(c) for c in d] + [fx_float(ang)]
        else:
            x, angles = exact_plane3(*args)
            check_point(name, r["point"], x)
            ang = min(angles)
            expected = [float(c) for c in x] + [fx_float(ang)]
        measured = min(libm_angle(a) for a in r["angles"])
        if name == "plane3_perp":
            # Perpendicular to rounding: every exact angle is within 1e-15 rad of pi/2. The
            # measured one is an arcsine of a quotient next to 1, where one unit in the last
            # place of the quotient is about 1.5e-8 rad: it is at most pi/2 and not more than
            # PERP_ANGLE_TOL below it. A quotient that rounds above 1 is limited to 1.
            assert all(abs(fx_float(a) - math.pi / 2) <= 1e-15 for a in angles), (name, i)
            assert 0.0 <= math.pi / 2 - measured <= PERP_ANGLE_TOL, (name, i, measured)
            PERP["above_one"] += r["quotient"] > 1.0
            PERP["worst"] = max(PERP["worst"], abs(measured - fx_float(ang)))
        else:
            # The measured angle is not pinned (no arctangent in the model); the platform's
            # arctangent of the model's sine and cosine must still agree with the reference.
            assert abs(measured - fx_float(ang)) <= 1e-12, (name, i)
        assert fx_float(ang) > 100.0 * ANGULAR, (name, i)
        out.append(row(flat(elements) + expected))
    if name == "plane3_perp":
        # The cases must exercise the limit: without it the arcsine has no value for them.
        assert PERP["above_one"] >= len(cases) // 20, PERP
    return out


def digests(name: str, cases):
    """Pins of one file: first outcomes, and outcomes after replacing input k by the next
    case's input k (the replace-then-evaluate inputs of the KRN.CONS.DECL harness)."""
    model, arity = MODELS[name]
    pins = []
    first = hashlib.sha256()
    for _, r in cases:
        first.update(r["bytes"] + b"\n")
    pins.append((name + ".outputs", "sha256:" + first.hexdigest()))
    for k in range(arity):
        h = hashlib.sha256()
        for i, (elements, _) in enumerate(cases):
            mixed = list(elements)
            mixed[k] = cases[(i + 1) % len(cases)][0][k]
            r = model(*[part for el in mixed for part in el])
            assert robust_ok(r), (name, k, i)
            h.update(r["bytes"] + b"\n")
        pins.append((f"{name}.replace.{k}", "sha256:" + h.hexdigest()))
    if name in ("line_line_3d", "skew"):
        h = hashlib.sha256()
        for _, r in cases:
            h.update(hx(r["skew"]).encode("ascii") + b"\n")
        pins.append((name + ".skew", "sha256:" + h.hexdigest()))
    return pins


# ---------------------------------------------------------------- near-parallel cases

EPS = [1e-12, 3e-12, 1e-11, 1e-10, 1e-9, 5e-9, 2e-8, 1e-7, 1e-6, 1e-4]


def near_line_line_3d(rng: Rng, j: int, eps: float):
    x = origin(rng, j % 4 == 3)
    u1 = unit3(rng)
    u2 = unit(add(u1, scale(perp_unit(rng, u1), eps)))
    p1 = add(x, scale(u1, rng.rng(-2.0, 2.0)))
    p2 = add(add(x, scale(perp_unit(rng, u1), rng.rng(-1.0, 1.0))), scale(u2, rng.rng(-2.0, 2.0)))
    return [p1, dress(rng, u1)], [p2, dress(rng, u2)]


def near_line_line_2d(rng: Rng, j: int, eps: float):
    x = [rng.rng(-10.0, 10.0), rng.rng(-10.0, 10.0)]
    u1 = unit2(rng)
    t = [-u1[1], u1[0]]
    v = [u1[0] + eps * t[0], u1[1] + eps * t[1]]
    n = math.sqrt(v[0] * v[0] + v[1] * v[1])
    u2 = [v[0] / n, v[1] / n]
    a1, a2, b = rng.rng(-2.0, 2.0), rng.rng(-2.0, 2.0), rng.rng(-1.0, 1.0)
    p1 = [x[0] + a1 * u1[0], x[1] + a1 * u1[1]]
    p2 = [x[0] + b * t[0] + a2 * u2[0], x[1] + b * t[1] + a2 * u2[1]]
    k1, k2 = rng.rng(0.5, 2.0) * rng.sign(), rng.rng(0.5, 2.0) * rng.sign()
    return [p1, [u1[0] * k1, u1[1] * k1]], [p2, [u2[0] * k2, u2[1] * k2]]


def near_line_plane(rng: Rng, j: int, eps: float):
    x = origin(rng, j % 4 == 3)
    n = unit3(rng)
    u = unit(add(perp_unit(rng, n), scale(n, eps)))
    p = add(add(x, scale(u, rng.rng(-2.0, 2.0))), scale(n, rng.rng(-1.0, 1.0)))
    q = in_plane(rng, x, n, 2.0)
    return [p, dress(rng, u)], [q, dress(rng, n)]


def near_plane_plane(rng: Rng, j: int, eps: float):
    x = origin(rng, j % 4 == 3)
    n1 = unit3(rng)
    n2 = unit(add(n1, scale(perp_unit(rng, n1), eps)))
    p1 = in_plane(rng, x, n1, 2.0)
    p2 = add(in_plane(rng, x, n2, 2.0), scale(n1, rng.rng(-1.0, 1.0)))
    return [p1, dress(rng, n1)], [p2, dress(rng, n2)]


def near_plane3_pair(rng: Rng, j: int, eps: float):
    """Two of three planes nearly parallel (the pair rotates through 12, 13, 23)."""
    x = origin(rng, j % 4 == 3)
    na = unit3(rng)
    nb = unit(add(na, scale(perp_unit(rng, na), eps)))
    while True:
        nc = unit3(rng)
        if norm(cross(na, nc)) >= 0.3:
            break
    a, b = [(0, 1), (0, 2), (1, 2)][j % 3]
    normals = [None, None, None]
    normals[a], normals[b] = na, nb
    normals[3 - a - b] = nc
    return [[in_plane(rng, x, n, 2.0), dress(rng, n)] for n in normals]


def near_plane3_prism(rng: Rng, j: int, eps: float):
    """No two planes nearly parallel, but the three normals nearly coplanar."""
    x = origin(rng, j % 4 == 3)
    while True:
        n1, n2 = unit3(rng), unit3(rng)
        if norm(cross(n1, n2)) >= 0.5 and dot(n1, n2) >= -0.5:
            break
    m = unit(cross(n1, n2))
    n3 = unit(add(add(scale(n1, rng.rng(0.3, 1.0)), scale(n2, rng.rng(0.3, 1.0))), scale(m, eps)))
    assert min(norm(cross(n1, n3)), norm(cross(n2, n3))) >= 0.1
    return [[in_plane(rng, x, n, 2.0), dress(rng, n)] for n in (n1, n2, n3)]


NEAR_GROUPS = [
    ("line_line_3d", near_line_line_3d, m_line_line),
    ("line_line_2d", near_line_line_2d, m_line_line_2d),
    ("line_plane", near_line_plane, m_line_plane),
    ("plane_plane", near_plane_plane, m_plane_plane),
    ("plane3_pair", near_plane3_pair, m_plane3),
    ("plane3_prism", near_plane3_prism, m_plane3),
]


def near_expectation(group: str, elements, r):
    """(expect, exact decisive angle as fixed point, model value or None), or None when an angle
    is too close to the threshold for a robust decision.

    The decisive angle is the first one below the threshold in the leaf's check order, or the
    smallest one when none is (the condition angle a success reports)."""
    args = [part for el in elements for part in el]
    threshold = fx(Q(ANGULAR))
    if group.startswith("plane3"):
        _, angles = exact_plane3(*args)
    elif group == "line_line_3d":
        angles = [exact_line_line(*args)[2]]
    elif group == "line_line_2d":
        angles = [exact_line_line_2d(*args)[1]]
    elif group == "line_plane":
        angles = [exact_line_plane(*args)[1]]
    else:
        angles = [exact_plane_plane(*args)[2]]
    assert len(angles) == len(r["angles"])
    if any(threshold * 9 // 10 <= ang <= threshold * 11 // 10 for ang in angles):
        return None  # a decision within 10 % of the threshold: the caller draws another case
    for ang, measured in zip(angles, r["angles"]):
        # The measured angle agrees with the exact one to the rounding of the unit vectors.
        assert abs(libm_angle(measured) - fx_float(ang)) <= 1e-15, (group, measured, fx_float(ang))
        if ang < threshold:
            return "ill_conditioned", ang, tiny_angle(measured)
    return "ok", min(angles), None


def build_near():
    rng = Rng(SEED + 7)
    lines = []
    counts = {}
    for group, gen, model in NEAR_GROUPS:
        for j in range(N_NEAR):
            eps = EPS[j % len(EPS)]
            while True:
                elements = gen(rng, j, eps)
                r = model(*[part for el in elements for part in el])
                assert r["kind"] == "ok", (group, j, r)  # no exactly parallel input
                expectation = near_expectation(group, elements, r)
                if expectation is not None:
                    break
            expect, ang, value = expectation
            counts[(group, expect)] = counts.get((group, expect), 0) + 1
            numbers = [x for el in elements for part in el for x in part]
            tail = [hx(fx_float(ang)), hx(value) if value is not None else "-"]
            lines.append("\t".join([group, expect] + [hx(v) for v in numbers] + tail))
    for group, _, _ in NEAR_GROUPS:
        assert counts.get((group, "ill_conditioned"), 0) >= 10 and counts.get((group, "ok"), 0) >= 4, counts
    return lines, counts


# ---------------------------------------------------------------- the three-plane solve


def flat_planes(rng: Rng, j: int):
    """Three planes through one point whose normals are coplanar to rounding: the third normal
    is a rounded combination of the other two. No two of the planes are nearly parallel."""
    x = origin(rng, j % 4 == 3)
    while True:
        n1, n2 = unit3(rng), unit3(rng)
        if norm(cross(n1, n2)) >= 0.5 and dot(n1, n2) >= -0.5:
            break
    n3 = unit(add(scale(n1, rng.rng(0.3, 1.0)), scale(n2, rng.rng(0.3, 1.0))))
    return [[x, dress(rng, n)] for n in (n1, n2, n3)]


def build_flat():
    """Rows of plane3_flat.tsv: what the three-plane solve does once no angle check stands in
    front of it (a zero angular threshold), on planes that are degenerate to rounding.

    The three planes share one point, so the exact answer is that point and the right-hand side
    of the leaf's solve is zero: whenever the factor is not exactly singular the result is the
    point, bit for bit. The leaf solves under a relative tolerance of zero, so only an exactly
    singular factor is refused (`undefined`, reason `parallel`); which rows those are is decided
    by this model of `fid_num::la::lstsq`. Rows for which one of the leaf's exact tests fires (a
    floating-point product or sum that is exactly zero) are not kept: every row is decided by
    the solve. Under the fixture threshold every row is ill-conditioned, and the value reported
    is the measured angle between the line of two planes and the third, which is below 2^-26
    and so equal to its sine bit for bit."""
    rng = Rng(SEED + 9)
    quota = {"ok": N_FLAT_OK, "undefined": N_FLAT_SOLVE}
    kept = {"ok": 0, "undefined": 0}
    lines = []
    drawn = 0
    while kept != quota:
        drawn += 1
        assert drawn <= 2000, kept
        elements = flat_planes(rng, drawn)
        args = [part for el in elements for part in el]
        r = m_plane3(*args)
        if r["kind"] == "undefined" and r["by"] != "solve":
            continue
        expect = r["kind"]
        if kept[expect] == quota[expect]:
            continue
        point = [c + 0.0 for c in elements[0][0]]
        if expect == "ok":
            assert [hx(c) for c in r["point"]] == [hx(c) for c in point], (drawn, r["point"], point)
        # The exact inputs: three planes with one common point, the stored one. A draw whose
        # normals are exactly coplanar has no such point (the oracle divides by the triple
        # product) and is not kept.
        try:
            exact, angles = exact_plane3(*args)
        except ZeroDivisionError:
            continue
        assert exact == qv(point), drawn
        threshold = fx(Q(ANGULAR))
        assert all(a > 5000000 * threshold for a in angles[:3]) and angles[3] < threshold // 1000, (drawn, angles)
        # The leaf's four angles, in check order: the pairwise ones pass, the last one decides.
        measured = r["angles"]
        assert all(a[0] == "atan2" and a[1] > ROBUST for a in measured[:3]) and measured[3][0] == "asin", drawn
        value = tiny_angle(measured[3])
        assert value is not None and 0.0 < value < 1e-15 and abs(value - fx_float(angles[3])) <= 1e-15, (drawn, value)
        kept[expect] += 1
        lines.append("\t".join([expect] + [hx(v) for v in flat(elements)] + [hx(fx_float(angles[3])), hx(value)]))
    return lines


# ---------------------------------------------------------------- hand-written test cases


def check_hand_cases() -> None:
    """The hand-written cases of `crates/fid-construct/tests/ops_intlin.rs` that assert a result
    bit for bit, or an outcome that depends on how a product rounds: the model and the exact
    oracle give that result too. Nothing is written."""
    o, x, y, z = [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]
    tiny = 1e-15

    def bits(v):
        return [hx(c) for c in v]

    def vectors(rows):
        return [[struct.unpack(">d", bytes.fromhex(word))[0] for word in row.split()] for row in rows]

    # Inputs 1e-15 rad from parallel that meet at the origin: no exact test fires, the element
    # is exact, the measured sine is 1e-15 and the cosine 1, and atan2(1e-15, 1) rounds to 1e-15.
    near = ("atan2", tiny, 1.0)
    assert tiny_angle(near) == tiny and tiny_angle(("asin", tiny)) == tiny
    r = m_line_line(o, x, [2.0, 2.0 * tiny, 0.0], [1.0, tiny, 0.0])
    assert r["kind"] == "ok" and bits(r["point"]) == bits(o) and r["angles"] == [near] and hx(r["skew"]) == hx(0.0), r
    r = m_line_line_2d([0.0, 0.0], [1.0, 0.0], [2.0, 2.0 * tiny], [1.0, tiny])
    assert r["kind"] == "ok" and bits(r["point"]) == bits(o) and r["angles"] == [near], r
    r = m_line_plane([-1.0, 0.0, -tiny], [1.0, 0.0, tiny], o, z)
    assert r["kind"] == "ok" and bits(r["point"]) == bits(o) and r["angles"] == [near], r
    r = m_plane_plane(o, z, o, [tiny, 0.0, 1.0])
    assert r["kind"] == "ok" and bits(r["point"]) == bits(o) and bits(r["dir"]) == bits(y) and r["angles"] == [near], r
    r = m_plane3(o, z, o, [tiny, 0.0, 1.0], o, y)
    assert r["kind"] == "ok" and bits(r["point"]) == bits(o), r
    assert r["angles"][0] == near and r["angles"][3] == ("asin", tiny) and min(a[1] for a in r["angles"][1:3]) == 1.0, r

    # The planes x = 0, y = 0 and the plane through (0, 0, 1) with normal (1, 1, 1e-13): the
    # point (0, 0, 1), and a measured angle equal to the exact one rounded.
    tilted = (o, x, o, y, z, [1.0, 1.0, 1e-13])
    r = m_plane3(*tilted)
    exact, angles = exact_plane3(*tilted)
    assert r["kind"] == "ok" and bits(r["point"]) == bits(z) and exact == qv(z), r
    assert tiny_angle(r["angles"][3]) == fx_float(min(angles)) and all(a[1] > 0.5 for a in r["angles"][:3]), r

    # Three planes through (1, 2, 3) with orthonormal normals in general position: the point,
    # exact angles within 1e-15 rad of pi/2, and a quotient that rounds above 1.
    c = [1.0, 2.0, 3.0]
    n = vectors([
        "bfd1892ad783a7c0 3fe9d3ada7125b38 bfe0bc70641462fa",
        "bfcd0887ea4a86ce bfe2a5833d2c7dbf bfe8f8f2ae0394c7",
        "bfede83e1b99cbec bfb85eb890c5f2f8 3fd5ef3747a610c4",
    ])
    r = m_plane3(c, n[0], c, n[1], c, n[2])
    exact, angles = exact_plane3(c, n[0], c, n[1], c, n[2])
    assert r["kind"] == "ok" and bits(r["point"]) == bits(c) and exact == qv(c) and r["quotient"] > 1.0, r
    assert all(abs(fx_float(a) - math.pi / 2) <= 1e-15 for a in angles), angles

    # Three planes through the origin, named in the review of the first build: the normals are
    # not exactly coplanar (their exact triple product is not zero), yet the triple product of
    # the normals as supplied rounds to exactly zero, so an exact test of the leaf refuses the
    # planes (reason parallel) before any angle is checked and before the solve.
    n = vectors([
        "bfe0b611c40e668e 3fd6edbb0e6ab6ca 3fe8c3d6a4ffa854",
        "3fd86ac54c2c55bc bfeb819da5c4b3f7 bfd5c2172ee0a595",
        "3fb2894db3d89d0e bfeefc52e63b8bd5 3fce998745636d2a",
    ])
    r = m_plane3(o, n[0], o, n[1], o, n[2])
    assert r == undefined("parallel", by="exact"), r
    assert qdot(qv(n[0]), qcross(qv(n[1]), qv(n[2]))) != 0

    # Inputs that are not exactly degenerate although their unit vectors are, so that only the
    # leaf's tests on the unit vectors refuse them. a is (2, 1, 0) with its first component one
    # unit in the last place smaller: not parallel to (2, 1, 0) or (6, 3, 0) and not
    # perpendicular to (1, -2, 0) as supplied (those products are exact and not zero), while
    # the unit vectors are exactly parallel, or perpendicular, in binary64.
    a = vectors(["3fffffffffffffff 3ff0000000000000 0000000000000000"])[0]
    b, b3, n = [2.0, 1.0, 0.0], [6.0, 3.0, 0.0], [1.0, -2.0, 0.0]
    assert 2.0 - a[0] == math.ldexp(1.0, -52)
    for other in (b, b3):
        assert not is_zero(cross(f_pow2_scaled(a), f_pow2_scaled(other)))
        assert m_sin_cos(f_normalize(a), f_normalize(other))[1] == 0.0
    assert dot(f_pow2_scaled(n), f_pow2_scaled(a)) != 0.0 and dot(f_normalize(n), f_normalize(a)) == 0.0
    on = [2.0 * a[0], 2.0, 0.0]  # a point of the line through the origin along a
    parallel, coincident = undefined("parallel"), undefined("coincident")
    assert m_line_line(o, a, z, b) == parallel and m_line_line(o, a, z, b3) == parallel
    assert m_line_line(o, a, on, b3) == coincident
    assert m_line_line_2d(o[:2], a[:2], [0.0, 1.0], b3[:2]) == parallel
    assert m_line_line_2d(o[:2], a[:2], on[:2], b[:2]) == coincident
    assert m_line_plane(z, a, o, n) == parallel
    assert m_plane_plane(o, a, x, b3) == parallel and m_plane_plane(o, a, z, b3) == coincident
    assert m_plane3(o, a, x, b3, o, z) == parallel and m_plane3(o, a, o, z, x, b3) == parallel
    assert m_plane3(o, z, o, a, x, b3) == parallel and m_plane3(o, a, z, b3, o, z) == coincident
    # Three planes with no parallel pair: the triple product of the normals (1, 1, 0), (0, 1, 1)
    # and (1 + 2^-52, 2, 1) is 2^-52, that of their unit normals is exactly zero.
    n = [[1.0, 1.0, 0.0], [0.0, 1.0, 1.0], vectors(["3ff0000000000001 4000000000000000 3ff0000000000000"])[0]]
    assert qdot(qv(n[0]), qcross(qv(n[1]), qv(n[2]))) == Q(1, 2**52)
    r3 = [f_pow2_scaled(v) for v in n]
    u3 = [f_normalize(v) for v in n]
    assert dot(r3[0], cross(r3[1], r3[2])) != 0.0 and dot(u3[0], cross(u3[1], u3[2])) == 0.0
    assert all(m_sin_cos(u3[i], u3[j])[1] > 0.4 for i, j in ((0, 1), (0, 2), (1, 2)))
    assert m_plane3(o, n[0], o, n[1], z, n[2]) == parallel


# ---------------------------------------------------------------- declarations (AC-4, REQ-001)


def params_bytes(rule: str | None = None) -> bytes:
    """The canonical parameter bytes (`construct.params@1`, KRN.CONS.DECL) of the fixture
    thresholds: without a named value, or with the line-line rule named (`rule`, a count)."""
    values = [] if rule is None else [{"kind": "count", "name": RULE_PARAM, "unit": "1", "value": hx(RULES[rule])}]
    return canon({"angular_threshold": hx(ANGULAR), "distance_threshold": hx(DISTANCE),
                  "format": "construct.params@1", "values": values})


def decl_bytes(variant: str, params_digest: str) -> bytes:
    inputs = [{"id": eid, "role": role} for eid, role in zip(ELEMENT_IDS, ROLES[variant])]
    return canon({"algorithm": ALG[variant], "format": "construct.dependency_decl@1", "inputs": inputs,
                  "params_digest": params_digest})


# ---------------------------------------------------------------- files

LINE_LINE_3D = (
    "p1(3) d1(3) p2(3) d2(3) -> midpoint(3) skew_distance angle",
    "midpoint: of the common perpendicular. angle: between the two lines.",
)
HEADERS = {
    "line_line_3d": LINE_LINE_3D,
    "line_line_2d": ("p1(2) d1(2) p2(2) d2(2) -> point(2) angle", "angle: between the two lines."),
    "line_plane": (
        "line.p(3) line.d(3) plane.p(3) plane.n(3) -> point(3) angle",
        "angle: between the line and the plane.",
    ),
    "plane_plane": (
        "p1(3) n1(3) p2(3) n2(3) -> line.p(3) line.d(3) angle",
        "line.p: the point of the line nearest the origin. line.d: unit, first non-zero component positive."
        " angle: between the planes.",
    ),
    "plane3": (
        "p1(3) n1(3) p2(3) n2(3) p3(3) n3(3) -> point(3) angle",
        "angle: the smallest of the three pairwise angles and of the angles between the line of two planes"
        " and the third.",
    ),
    "plane3_perp": (
        "p1(3) n1(3) p2(3) n2(3) p3(3) n3(3) -> point(3) angle",
        "Three mutually perpendicular planes (normals orthonormal to rounding). angle: as in plane3.tsv,"
        " exact, within 1e-15 rad of pi/2; the measured angle is up to 1e-7 rad below pi/2.",
    ),
    "skew": LINE_LINE_3D,
}


def head(name: str, *what: str) -> list[str]:
    return [
        f"# KRN.CONS.OPS.INTLIN fixture intlin-v1, {name}.tsv (synthetic, CC-BY-4.0).",
        "# Written by fixtures/cons/make_intlin_fixtures.py; do not edit.",
        *[f"# {line}" for line in what],
        "# Every number is the bit pattern of an IEEE-754 binary64 value in hexadecimal; SI metres and radians.",
    ]


def gen_all() -> dict[str, bytes]:
    check_hand_cases()
    files: dict[str, bytes] = {}
    pins = [
        ("seed", str(SEED)),
        ("angular_threshold", hx(ANGULAR)),
        ("distance_threshold", hx(DISTANCE)),
        ("skew_gap", hx(SKEW_GAP)),
    ]
    p_digest = "sha256:" + hashlib.sha256(params_bytes()).hexdigest()
    pins.append(("params_digest", p_digest))
    for variant in ("line_line", "line_plane", "plane_plane", "plane3"):
        pins.append(("decl." + variant, decl_bytes(variant, p_digest).decode("ascii")))
    # The same thresholds with the line-line rule named: the wire name and encoding of `rule`.
    for rule in ("default", "strict"):
        named = params_bytes(rule)
        named_digest = "sha256:" + hashlib.sha256(named).hexdigest()
        pins.append((f"params.rule_{rule}", named.decode("ascii")))
        pins.append((f"params_digest.rule_{rule}", named_digest))
        pins.append((f"decl.line_line.rule_{rule}", decl_bytes("line_line", named_digest).decode("ascii")))

    regular = [
        ("line_line_3d", gen_line_line_3d, N_CASES, 1, {}),
        ("line_line_2d", gen_line_line_2d, N_CASES, 2, {}),
        ("line_plane", gen_line_plane, N_CASES, 3, {}),
        ("plane_plane", gen_plane_plane, N_CASES, 4, {}),
        ("plane3", gen_plane3, N_CASES, 5, {}),
        ("plane3_perp", gen_plane3_perp, N_PERP, 8, {}),
        ("skew", gen_line_line_3d, N_SKEW, 6, {"gap": SKEW_GAP}),
    ]
    for name, gen, n_cases, salt, kwargs in regular:
        cases = build_regular(name, gen, n_cases, salt, **kwargs)
        columns, meaning = HEADERS[name]
        lines = head(name, f"{n_cases} seeded cases, one per line: {columns}", meaning) + lines_for(name, cases)
        files[name + ".tsv"] = ("\n".join(lines) + "\n").encode("ascii")
        pins.append((name + ".cases", str(n_cases)))
        pins += digests(name, cases)

    near, _ = build_near()
    what = (
        "group expect inputs -> angle value. expect: ill_conditioned (the angle is below the 1e-8 rad"
        " threshold) or ok."
    )
    extra = [
        "# inputs: as in the group's file (plane3_pair and plane3_prism: as plane3.tsv). angle: the exact",
        "# decisive angle (the first one below the threshold in check order, else the smallest). value: the",
        "# bit pattern the measured angle must have, or - where it is not pinned.",
    ]
    files["near_parallel.tsv"] = ("\n".join(head("near_parallel", what) + extra + near) + "\n").encode("ascii")
    pins.append(("near_parallel.cases", str(len(near))))

    flat_rows = build_flat()
    what = (
        "expect inputs -> angle value. Three planes through one point (p1 = p2 = p3) whose normals are"
        " coplanar to rounding; inputs as plane3.tsv."
    )
    extra = [
        "# expect: the outcome at a zero angular threshold. ok: the point p1, bit for bit. undefined: reason",
        "# parallel, because the factor of the solve is exactly singular. angle: the exact angle between the",
        "# line of two planes and the third. value: the bit pattern of the measured angle, which is what the",
        "# ok rows report at a zero threshold and what every row reports as ill-conditioned at 1e-8 rad.",
    ]
    files["plane3_flat.tsv"] = ("\n".join(head("plane3_flat", what) + extra + flat_rows) + "\n").encode("ascii")
    pins.append(("plane3_flat.cases", str(len(flat_rows))))
    pins.append(("plane3_flat.ok", str(N_FLAT_OK)))

    pin_lines = [
        "# KRN.CONS.OPS.INTLIN fixture intlin-v1, pins.tsv (synthetic, CC-BY-4.0).",
        "# Written by fixtures/cons/make_intlin_fixtures.py from its own IEEE-754 model; do not edit.",
        "# key<TAB>value. <file>.outputs: SHA-256 of every case's canonical output bytes, each followed",
        "# by a line feed, in file order. <file>.replace.<k>: the same after replacing input k of each case",
        "# by input k of the next case (cyclically). <file>.skew: SHA-256 of the 16 hex digits of every",
        "# case's skew distance, each followed by a line feed. decl.<variant>: the canonical declaration",
        "# bytes for element IDs 00000000-0000-7000-8000-00000000000{1,2,3} under these thresholds.",
        "# params.rule_<rule>, params_digest.rule_<rule>, decl.line_line.rule_<rule>: the canonical parameter",
        "# bytes, their digest and the line_line declaration when the same thresholds also name the rule",
        "# (default: common_perpendicular_midpoint, count 0; strict: count 1). <file>.cases: the number of",
        "# cases in the file; plane3_flat.ok: how many of the cases of plane3_flat.tsv expect ok.",
    ]
    pin_lines += [f"{k}\t{v}" for k, v in pins]
    files["pins.tsv"] = ("\n".join(pin_lines) + "\n").encode("ascii")
    return files


def main(argv: list[str]) -> int:
    check = "--check" in argv[1:]
    files = gen_all()
    # The largest error of the model against the exact oracle, as a fraction of the tolerance.
    summary = f"{len(files)} files, model within {max(WORST.values()):.3f} of the AC-1 tolerance"
    if "--verbose" in argv[1:]:
        for key in sorted(WORST):
            print(f"  {key}: {WORST[key]:.4f} of the tolerance")
        print(f"  plane3_perp: {PERP['above_one']} of {N_PERP} quotients round above 1;"
              f" measured angle at most {PERP['worst']:.3e} rad from the exact one")
    if check:
        drift = [name for name, data in files.items() if not (HERE / name).exists() or (HERE / name).read_bytes() != data]
        if drift:
            print(f"cons/intlin-v1 fixtures out of date: {', '.join(drift)}", file=sys.stderr)
            return 1
        print(f"cons/intlin-v1 fixtures: ok ({summary})")
        return 0

    HERE.mkdir(parents=True, exist_ok=True)
    for name, data in files.items():
        (HERE / name).write_bytes(data)
    print(f"wrote cons/intlin-v1 fixtures ({summary})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
