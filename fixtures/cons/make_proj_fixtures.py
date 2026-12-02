#!/usr/bin/env python3
"""Independent reference for KRN.CONS.OPS.PROJ (fixture proj-v1, synthetic, CC-BY-4.0).

Writes fixtures/cons/proj-v1/:
  point_plane.tsv point_line.tsv line_plane.tsv circle_plane.tsv
      AC-1: 1 000 seeded cases per variant, inputs and closed-form references (decimal)
  point_plane.pins.tsv point_line.pins.tsv line_plane.pins.tsv circle_plane.pins.tsv
      AC-4: the binary64 bit pattern of every output of those cases (hex)
  degenerate.tsv
      REQ-002, REQ-003: seeded cases on both sides of the angular threshold
  pins.txt
      AC-4: declaration bytes, and digests of the canonical outputs of the 1 000 cases and
      of the same cases after replacing one input by the next case's

Nothing here runs the Rust code. Each case is computed twice, by two routes that share no
arithmetic:

  reference  The closed form in exact rational arithmetic (fractions.Fraction) on the exact
             values of the binary64 inputs: the foot of x on the plane through p0 with normal
             N is x - ((x - p0).N / N.N) N, the foot on the line through p with direction D
             is p + ((x - p).D / D.D) D, a projected direction is (N.N) D - (D.N) N, the
             major axis of a projected circle is M x N and its minor semi-axis
             r |M.N| / (|M| |N|). Square roots (unit vectors, distances) are taken in
             80-digit decimal. The result is rounded once to binary64.
  pin        The arithmetic pinned in crates/fid-construct/src/ops_proj.rs (its module
             documentation), repeated in CPython floats: IEEE-754 binary64, round to nearest
             even, never fused, with math.sqrt (correctly rounded) and the direction
             normalisation of fid_fit::contract::normalize_direction, whose norm is
             fid_num::red::norm2 (power-of-two scaling, Neumaier sum of squares).

The script refuses to write files in which a pin is not within 1e-12 (relative to the case
scale) of its reference. No libm function other than the square root is used, so the files
do not depend on the platform's libm; every branch on an angle is taken with a factor-two
guard band instead of an arctangent.

Cases: coordinates of mixed magnitude from 1 mm to 1 km, radii from 0.5 mm to 2 m, random
orientations; supplied directions carry either sign and one in four is not unit length. The
line cases keep at least 0.02 rad between the line and the plane normal; three circle cases
in four are ellipses between 0.02 rad from parallel and 0.02 rad from edge-on, the fourth is
parallel within the threshold (exactly, or tilted by 1e-9 to 1e-7 rad).

Sign rule shared by both routes (REQ-KRN.LSQ.TRAIT-007): a unit direction is negated when
its first non-zero component is negative. Cases whose computed direction would have a first
component below 1e-3 in magnitude are redrawn, because that rule is discontinuous there.

Run:  python fixtures/cons/make_proj_fixtures.py          (writes the fixture)
      python fixtures/cons/make_proj_fixtures.py --check  (fails if a file is stale)
Licence: CC-BY-4.0.
"""

from __future__ import annotations

import decimal
import hashlib
import json
import math
import struct
import sys
from decimal import Decimal as D
from fractions import Fraction as Q
from pathlib import Path

HERE = Path(__file__).resolve().parent / "proj-v1"
SEED = 20261201
N_CASES = 1000
MASK = (1 << 64) - 1

# Thresholds of the 1 000-case files (the tests use the same): radians, metres.
ANGULAR = 1e-6
DISTANCE = 1e-6
# Threshold of degenerate.tsv (AC-3's value).
ANGULAR_DEGENERATE = 1e-8

REL_TOL = 1e-12
FIRST_COMPONENT_GUARD = 1e-3
ID_SOURCE = "00000000-0000-7000-8000-000000000001"
ID_TARGET = "00000000-0000-7000-8000-000000000002"
ALGORITHM = "construct.project.{}@1.0.0"
ROLES = {
    "point_plane": ("point", "plane"),
    "point_line": ("point", "line"),
    "line_plane": ("line", "plane"),
    "circle_plane": ("circle", "plane"),
}
VARIANTS = tuple(ROLES)

decimal.getcontext().prec = 80


# ---------------------------------------------------------------- seeded generator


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
        return (self.next() >> 11) * math.ldexp(1.0, -53)

    def range(self, lo: float, hi: float) -> float:
        return lo + (hi - lo) * self.u()

    def pick(self, n: int) -> int:
        return self.next() % n


# Coordinates of mixed magnitude, 1 mm to 1 km, both signs.
SCALES = (1e-3, 1e-2, 1e-1, 1.0, 1e1, 1e2, 1e3)


def rand_point(rng: Rng) -> list[float]:
    return [(2.0 * rng.u() - 1.0) * SCALES[rng.pick(7)] for _ in range(3)]


def rand_unit(rng: Rng) -> list[float]:
    while True:
        v = [2.0 * rng.u() - 1.0 for _ in range(3)]
        q = dot3(v, v)
        if 0.01 <= q <= 1.0:
            length = math.sqrt(q)
            return [x / length for x in v]


def rand_perp(rng: Rng, n: list[float]) -> list[float]:
    """A unit vector perpendicular to the unit vector n (to rounding)."""
    while True:
        v = rand_unit(rng)
        k = dot3(v, n)
        t = [v[i] - k * n[i] for i in range(3)]
        q = dot3(t, t)
        if q >= 0.01:
            length = math.sqrt(q)
            return [x / length for x in t]


def supplied(rng: Rng, unit: list[float], exact: bool = False) -> list[float]:
    """The direction as a caller might supply it: either sign, and for one case in four not
    unit length. With exact=True the length factor is a power of two, so the supplied
    direction stays exactly parallel to `unit`."""
    sign = 1.0 if rng.pick(2) == 0 else -1.0
    if exact:
        factor = math.ldexp(1.0, rng.pick(5) - 2)
    elif rng.pick(4) == 0:
        factor = rng.range(0.25, 4.0)
    else:
        factor = 1.0
    return [x * sign * factor for x in unit]


# ---------------------------------------------------------------- binary64 route (pins)


def add3(a, b):
    return [a[0] + b[0], a[1] + b[1], a[2] + b[2]]


def sub3(a, b):
    return [a[0] - b[0], a[1] - b[1], a[2] - b[2]]


def scale3(a, s):
    return [a[0] * s, a[1] * s, a[2] * s]


def dot3(a, b):
    return ((a[0] * b[0]) + (a[1] * b[1])) + (a[2] * b[2])


def cross3(a, b):
    return [(a[1] * b[2]) - (a[2] * b[1]), (a[2] * b[0]) - (a[0] * b[2]), (a[0] * b[1]) - (a[1] * b[0])]


def pos0(v):
    """`x + 0.0` per component: a -0.0 becomes +0.0."""
    return [x + 0.0 for x in v]


def red_norm2(xs):
    """fid_num::red::norm2 for one block (at most 256 elements)."""
    m = 0.0
    for x in xs:
        if abs(x) > m:
            m = abs(x)
    if m == 0.0:
        return 0.0
    e = math.frexp(m)[1] - 1  # 2^e <= m < 2^(e + 1)
    if e > 1022:
        d1, d2 = math.ldexp(1.0, -1022), math.ldexp(1.0, 1022 - e)
    elif e >= -1022:
        d1, d2 = math.ldexp(1.0, -e), 1.0
    else:
        d1, d2 = math.ldexp(1.0, 1022), math.ldexp(1.0, -e - 1022)
    s, c = -0.0, -0.0
    for x in xs:
        y = x * d1 * d2
        term = y * y
        t = s + term
        if abs(s) >= abs(term):
            c += (s - t) + term
        else:
            c += (term - t) + s
        s = t
    total = s if c == 0.0 else s + c
    r = math.sqrt(total)
    if e >= -1022:
        return r * math.ldexp(1.0, e)
    return r * math.ldexp(1.0, e + 1022) * math.ldexp(1.0, -1022)


def norm3(a):
    """The length the constructions take: fid_num::red::norm2."""
    return red_norm2(a)


def normalize_direction(d):
    """fid_fit::contract::normalize_direction: unit length, then the sign rule."""
    length = red_norm2(d)
    if length < sys.float_info.min:
        raise ValueError("direction without length")
    u = [x / length for x in d]
    for x in u:
        if x != 0.0:
            if x < 0.0:
                u = [-y for y in u]
            break
    return pos0(u)


class Ambiguous(Exception):
    """An angle within the guard band of a threshold: the case is not usable."""


def at_most(sin, cos, threshold):
    """Whether atan2(sin, cos) <= threshold, decided without an arctangent. tan is
    increasing, so the answer is certain outside a factor-two band around the threshold."""
    if sin <= cos * (0.5 * threshold):
        return True
    if sin >= cos * (2.0 * threshold):
        return False
    raise Ambiguous


def foot_on_plane(x, p0, n):
    s = dot3(sub3(x, p0), n) + 0.0
    return pos0(sub3(x, scale3(n, s))), s


def pin_point_plane(src, tgt, _threshold):
    x = src
    p0, n = tgt
    n = normalize_direction(n)
    c, s = foot_on_plane(x, p0, n)
    return ("point", {"c": c}, s)


def pin_point_line(src, tgt, _threshold):
    x = src
    p, d = tgt
    u = normalize_direction(d)
    w = sub3(x, p)
    t = dot3(w, u)
    c = pos0(add3(p, scale3(u, t)))
    dist = norm3(cross3(w, u)) + 0.0
    return ("point", {"c": c}, dist)


def pin_line_plane(src, tgt, threshold):
    p, d = src
    p0, n = tgt
    u = normalize_direction(d)
    n = normalize_direction(n)
    cr = cross3(u, n)
    sin, cos = norm3(cr), min(abs(dot3(u, n)), 1.0)
    if at_most(sin, cos, threshold):
        return ("undefined", "projects_to_point", None)
    d_proj = normalize_direction(cross3(n, cr))
    p_proj, s = foot_on_plane(p, p0, n)
    return ("line3", {"p": p_proj, "d": d_proj}, s)


def pin_circle_plane(src, tgt, threshold):
    c, m, r = src
    p0, n = tgt
    m = normalize_direction(m)
    n = normalize_direction(n)
    cr = cross3(m, n)
    sin, cos = norm3(cr), min(abs(dot3(m, n)), 1.0)
    if at_most(sin, cos, threshold):
        centre, s = foot_on_plane(c, p0, n)
        return ("circle3", {"c": centre, "n": n, "r": r}, s)
    # phi = atan2(cos, sin) < threshold is ill-conditioned; the band excludes phi == threshold.
    if at_most(cos, sin, threshold):
        return ("ill_conditioned", "angle", None)
    b = r * cos + 0.0
    if b <= 0.0:
        return ("undefined", "zero_length", None)
    # n x ((m x n) x n): m x n with the component its rounding leaves along n removed.
    d = normalize_direction(cross3(n, cross3(cr, n)))
    centre, s = foot_on_plane(c, p0, n)
    return ("ellipse", {"c": centre, "n": n, "d": d, "a": r, "b": b}, s)


PIN = {
    "point_plane": pin_point_plane,
    "point_line": pin_point_line,
    "line_plane": pin_line_plane,
    "circle_plane": pin_circle_plane,
}


def canonical_feature(kind, f):
    """FittedFeature::canonical as ConstructedElement::feature applies it: directions are
    normalised once more, everything else is copied."""
    out = dict(f)
    for key in ("d", "n"):
        if key in out:
            out[key] = normalize_direction(out[key])
    out["kind"] = kind
    return out


def hx(x: float) -> str:
    return f"{struct.unpack('<Q', struct.pack('<d', x))[0]:016x}"


def canon(v) -> str:
    return json.dumps(v, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def digest(data: bytes) -> str:
    return "sha256:" + hashlib.sha256(data).hexdigest()


def element_bytes(feature) -> bytes:
    """The canonical bytes of a constructed feature (construct.element@1)."""
    enc = {k: (v if k == "kind" else [hx(x) for x in v] if isinstance(v, list) else hx(v)) for k, v in feature.items()}
    return canon({"feature": enc, "format": "construct.element@1"}).encode("utf-8")


# Order of the values of a feature in a pins row and in a reference row.
LAYOUT = {
    "point": ("c",),
    "line3": ("p", "d"),
    "circle3": ("c", "n", "r"),
    "ellipse": ("c", "n", "d", "a", "b"),
}


def flat(kind, f) -> list[float]:
    out: list[float] = []
    for key in LAYOUT[kind]:
        out.extend(f[key] if isinstance(f[key], list) else [f[key]])
    return out


# ---------------------------------------------------------------- exact route (references)


def q3(v):
    return [Q(x) for x in v]


def qdot(a, b):
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]


def qsub(a, b):
    return [a[0] - b[0], a[1] - b[1], a[2] - b[2]]


def qadd(a, b):
    return [a[0] + b[0], a[1] + b[1], a[2] + b[2]]


def qscale(a, s):
    return [a[0] * s, a[1] * s, a[2] * s]


def qcross(a, b):
    return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]


def dec(q: Q) -> D:
    return D(q.numerator) / D(q.denominator)


def dsqrt(q: Q) -> D:
    return dec(q).sqrt()


def fl(x) -> float:
    """Rounds an exact rational or an 80-digit decimal to the nearest binary64 (+0.0 for 0)."""
    return float(x) + 0.0


def sign_rule(v) -> int:
    for x in v:
        if x != 0:
            return -1 if x < 0 else 1
    raise ValueError("direction without length")


def ref_unit(v) -> list[float]:
    """The unit vector of an exact direction, sign rule applied."""
    length = dsqrt(qdot(v, v))
    sigma = sign_rule(v)
    return [fl(sigma * dec(x) / length) for x in v]


def ref_foot_on_plane(x, p0, n):
    """Exact foot of x on the plane (p0, n) and the signed distance along the sign-ruled normal."""
    nn = qdot(n, n)
    sn = qdot(qsub(x, p0), n)
    foot = qsub(x, qscale(n, sn / nn))
    s = sign_rule(n) * dec(sn) / dsqrt(nn)
    return [fl(c) for c in foot], fl(s)


def tan2_between(a, b):
    """tan^2 of the angle in [0, pi/2] between two exact directions (None for pi/2)."""
    cr = qcross(a, b)
    dp = qdot(a, b)
    if dp == 0:
        return None
    return qdot(cr, cr) / (dp * dp)


def band(tan2, threshold) -> str:
    """'within' (angle below 0.75 threshold), 'outside' (above 1.5 threshold); anything
    between is refused. For the thresholds used here tan(t) = t to 13 digits."""
    if tan2 is None:
        return "outside"
    t2 = Q(threshold) * Q(threshold)
    if tan2 < t2 * Q(9, 16):
        return "within"
    if tan2 > t2 * Q(9, 4):
        return "outside"
    raise Ambiguous


def datan_small(x: D) -> D:
    """atan(x) for |x| < 1e-3 by its Taylor series, to about 70 digits."""
    if abs(x) >= D("1e-3"):
        raise ValueError("argument too large for the series")
    total, term, x2, k = x, x, x * x, 1
    while True:
        term = -term * x2
        k += 2
        add = term / k
        if abs(add) < D("1e-75"):
            return total
        total += add


def ref_point_plane(src, tgt, _threshold):
    c, s = ref_foot_on_plane(q3(src), q3(tgt[0]), q3(tgt[1]))
    return ("point", {"c": c}, s)


def ref_point_line(src, tgt, _threshold):
    x, p, d = q3(src), q3(tgt[0]), q3(tgt[1])
    dd = qdot(d, d)
    w = qsub(x, p)
    foot = qadd(p, qscale(d, qdot(w, d) / dd))
    cr = qcross(w, d)
    return ("point", {"c": [fl(c) for c in foot]}, fl(dsqrt(qdot(cr, cr) / dd)))


def ref_line_plane(src, tgt, threshold):
    p, d, p0, n = q3(src[0]), q3(src[1]), q3(tgt[0]), q3(tgt[1])
    if band(tan2_between(d, n), threshold) == "within":
        return ("undefined", "projects_to_point", None)
    direction = qsub(qscale(d, qdot(n, n)), qscale(n, qdot(d, n)))
    foot, s = ref_foot_on_plane(p, p0, n)
    return ("line3", {"p": foot, "d": ref_unit(direction)}, s)


def ref_circle_plane(src, tgt, threshold):
    c, m, r, p0, n = q3(src[0]), q3(src[1]), src[2], q3(tgt[0]), q3(tgt[1])
    centre, s = ref_foot_on_plane(c, p0, n)
    tan2 = tan2_between(m, n)
    if band(tan2, threshold) == "within":
        return ("circle3", {"c": centre, "n": ref_unit(n), "r": r}, s)
    # Edge-on: the angle left is atan(|m.n| / |m x n|), whose tan^2 is 1 / tan2.
    cr = qcross(m, n)
    inv = Q(0) if tan2 is None else 1 / tan2
    if band(inv, threshold) == "within":
        phi = datan_small(dec(abs(qdot(m, n))) / dsqrt(qdot(cr, cr)))
        return ("ill_conditioned", "angle", fl(phi))
    b = D(r) * dec(abs(qdot(m, n))) / dsqrt(qdot(m, m) * qdot(n, n))
    return ("ellipse", {"c": centre, "n": ref_unit(n), "d": ref_unit(cr), "a": r, "b": fl(b)}, s)


REF = {
    "point_plane": ref_point_plane,
    "point_line": ref_point_line,
    "line_plane": ref_line_plane,
    "circle_plane": ref_circle_plane,
}


# ---------------------------------------------------------------- cases


def positions(variant, src, tgt) -> list[float]:
    """The position coordinates of a case's inputs (and the radius), for the case scale."""
    out = list(src) if variant.startswith("point") else list(src[0])
    out += list(tgt[0])
    if variant == "circle_plane":
        out.append(src[2])
    return out


def case_scale(variant, src, tgt) -> float:
    return max(abs(x) for x in positions(variant, src, tgt))


def tan_to(d, n) -> float:
    """Binary64 estimate of tan of the angle between two unit directions (for acceptance)."""
    c = abs(dot3(d, n))
    s = norm3(cross3(d, n))
    return math.inf if c == 0.0 else s / c


def first_component_ok(result) -> bool:
    """Every direction the construction computes (not copies from an input) clear of the
    sign rule's discontinuity."""
    kind, f, _ = result
    if kind in ("line3", "ellipse"):
        return abs(f["d"][0]) >= FIRST_COMPONENT_GUARD
    return True


def tilted(rng: Rng, n, k):
    """A direction at tan(angle) = k from the unit vector n, as a caller might supply it."""
    t = rand_perp(rng, n)
    return supplied(rng, [n[j] + k * t[j] for j in range(3)])


def near_perp(rng: Rng, n, k):
    """A direction at tan(angle) = k from perpendicular to the unit vector n."""
    t = rand_perp(rng, n)
    return supplied(rng, [t[j] + k * n[j] for j in range(3)])


def gen_plane(rng: Rng):
    return (rand_point(rng), supplied(rng, rand_unit(rng)))


def gen_point_plane(rng: Rng, _i: int):
    return rand_point(rng), gen_plane(rng)


def gen_point_line(rng: Rng, _i: int):
    return rand_point(rng), (rand_point(rng), supplied(rng, rand_unit(rng)))


def gen_line_plane(rng: Rng, _i: int):
    while True:
        n = rand_unit(rng)
        d = rand_unit(rng)
        # At least 0.02 rad between the line and the plane normal (any angle up to in-plane).
        if tan_to(d, n) < 0.02:
            continue
        src = (rand_point(rng), supplied(rng, d))
        tgt = (rand_point(rng), supplied(rng, n))
        if first_component_ok(ref_line_plane(src, tgt, ANGULAR)):
            return src, tgt


def gen_circle_plane(rng: Rng, i: int):
    while True:
        n = rand_unit(rng)
        n_supplied = supplied(rng, n)
        if i % 4 == 3:
            # One case in four is parallel within the threshold: alternately a normal exactly
            # parallel to the plane's (a power-of-two multiple of it, either sign) and one
            # tilted by 1e-9 to 1e-7 rad.
            if (i // 4) % 2 == 0:
                m = supplied(rng, n_supplied, exact=True)
            else:
                m = tilted(rng, n, rng.range(1e-9, 1e-7))
        else:
            m = rand_unit(rng)
            # Between 0.02 rad from parallel and 0.02 rad from edge-on.
            if not 0.02 <= tan_to(m, n) <= 50.0:
                continue
            m = supplied(rng, m)
        src = (rand_point(rng), m, rng.range(0.0005, 2.0))
        tgt = (rand_point(rng), n_supplied)
        if first_component_ok(ref_circle_plane(src, tgt, ANGULAR)):
            return src, tgt


GEN = {
    "point_plane": gen_point_plane,
    "point_line": gen_point_line,
    "line_plane": gen_line_plane,
    "circle_plane": gen_circle_plane,
}


def canonical_pin(pin):
    kind, f, s = pin
    return (kind, canonical_feature(kind, f), s)


# The largest difference between a pin and its reference over the 1 000-case files, as a
# multiple of the 1e-12 tolerance (reported on stdout, written to no file).
WORST = [0.0]


def check_close(variant, name, src, tgt, pin, ref, tan=None) -> None:
    """The self-check: a pin within 1e-12 (relative) of its reference, with the tolerances the
    tests use. `tan` (degenerate.tsv only) loosens a computed direction by its conditioning."""
    scale = case_scale(variant, src, tgt)
    kind, f, s = pin
    rkind, rf, rs = ref
    if kind != rkind:
        raise SystemExit(f"{name}: pin is {kind}, reference is {rkind}")
    dir_tol = REL_TOL + (0.0 if tan is None else 16.0 * sys.float_info.epsilon * max(1.0, 1.0 / tan))
    checks = [("distance", abs(s - rs), REL_TOL * scale)]
    for key in LAYOUT[kind]:
        a, b = f[key], rf[key]
        if key in ("c", "p"):
            checks.append((key, norm3(sub3(a, b)), REL_TOL * scale))
        elif key in ("d", "n"):
            checks.append((key, norm3(sub3(a, b)), REL_TOL if key == "n" else dir_tol))
        elif key == "b" and tan is not None:
            checks.append((key, abs(a - b), REL_TOL * f["a"]))
        else:
            checks.append((key, abs(a - b), REL_TOL * b))
    for key, err, tol in checks:
        if err > tol:
            raise SystemExit(f"{name}: {key} differs by {err:e} (tolerance {tol:e})")
        if tan is None:
            WORST[0] = max(WORST[0], err / tol)


def gen_cases(variant: str, rng: Rng):
    cases = []
    for i in range(N_CASES):
        src, tgt = GEN[variant](rng, i)
        pin = canonical_pin(PIN[variant](src, tgt, ANGULAR))
        ref = REF[variant](src, tgt, ANGULAR)
        check_close(variant, f"{variant} case {i}", src, tgt, pin, ref)
        cases.append((src, tgt, pin, ref))
    return cases


# ---------------------------------------------------------------- files


def num(x: float) -> str:
    return repr(float(x))


def flat_inputs(variant, src, tgt) -> list[float]:
    if variant.startswith("point"):
        vals = list(src)
    elif variant == "line_plane":
        vals = list(src[0]) + list(src[1])
    else:
        vals = list(src[0]) + list(src[1]) + [src[2]]
    return vals + list(tgt[0]) + list(tgt[1])


HEADER = [
    "# KRN.CONS.OPS.PROJ fixture proj-v1 (synthetic, CC-BY-4.0).",
    "# Written by fixtures/cons/make_proj_fixtures.py from its own generator; do not edit.",
]

COLUMNS = {
    "point_plane": "x(3) p0(3) n(3) | ref_c(3) ref_s",
    "point_line": "x(3) p(3) d(3) | ref_c(3) ref_dist",
    "line_plane": "p(3) d(3) p0(3) n(3) | ref_p(3) ref_d(3) ref_s",
    "circle_plane": "c(3) m(3) r p0(3) n(3) | kind ref_c(3) ref_n(3) ref_d(3) ref_a ref_b ref_s",
}
PIN_COLUMNS = {
    "point_plane": "c(3) s",
    "point_line": "c(3) dist",
    "line_plane": "p(3) d(3) s",
    "circle_plane": "kind c(3) n(3) d(3) a b s",
}


def circle_row(kind, f, s, fmt) -> list[str]:
    """circle_plane rows have one shape: kind 0 (circle: d = 0, a = b = r) or 1 (ellipse)."""
    if kind == "circle3":
        vals = f["c"] + f["n"] + [0.0, 0.0, 0.0, f["r"], f["r"]]
        return ["0"] + [fmt(x) for x in vals + [s]]
    return ["1"] + [fmt(x) for x in flat(kind, f) + [s]]


def make_reference_file(variant, cases) -> str:
    lines = HEADER + [
        f"# {ALGORITHM.format(variant)}: {len(cases)} seeded cases, SI metres, tab-separated decimals.",
        f"# columns: {COLUMNS[variant]}",
        "# ref_*: the exact closed form of the inputs' binary64 values, rounded to binary64;",
        "# directions are unit and sign-normalised; supplied directions n, d, m have either sign",
        "# and one in four is not unit length. s is the signed distance from the input's point",
        "# (x, p or c) to the plane, positive along the sign-normalised normal; dist >= 0.",
    ]
    if variant == "circle_plane":
        lines += [
            f"# kind 0: a circle (planes parallel within {ANGULAR!r} rad; ref_d = 0, ref_a = ref_b = r);"
            " kind 1: an ellipse.",
            "# The kind 0 cases are tilted by at most 1e-7 rad, so the exact projection's minor semi-axis",
            "# r cos(tilt) differs from r by less than 1e-14 r.",
        ]
    for src, tgt, _pin, (kind, f, s) in cases:
        ins = [num(x) for x in flat_inputs(variant, src, tgt)]
        outs = circle_row(kind, f, s, num) if variant == "circle_plane" else [num(x) for x in flat(kind, f) + [s]]
        lines.append("\t".join(ins + outs))
    return "\n".join(lines) + "\n"


def make_pins_file(variant, cases) -> str:
    lines = HEADER + [
        f"# {ALGORITHM.format(variant)}: binary64 bit patterns (16 hex digits) of the outputs of the",
        f"# cases of {variant}.tsv, same order, thresholds {ANGULAR!r} rad and {DISTANCE!r} m.",
        f"# columns: {PIN_COLUMNS[variant]}",
        "# Computed in CPython floats by the arithmetic pinned in fid_construct::ops_proj, not by",
        "# running it. An output that differs in any bit on any platform fails the tests.",
    ]
    for _src, _tgt, (kind, f, s), _ref in cases:
        row = circle_row(kind, f, s, hx) if variant == "circle_plane" else [hx(x) for x in flat(kind, f) + [s]]
        lines.append("\t".join(row))
    return "\n".join(lines) + "\n"


def params_bytes() -> str:
    return canon(
        {
            "angular_threshold": hx(ANGULAR),
            "distance_threshold": hx(DISTANCE),
            "format": "construct.params@1",
            "values": [],
        }
    )


def decl_bytes(variant) -> str:
    source, target = ROLES[variant]
    return canon(
        {
            "algorithm": ALGORITHM.format(variant),
            "format": "construct.dependency_decl@1",
            "inputs": [{"id": ID_SOURCE, "role": source}, {"id": ID_TARGET, "role": target}],
            "params_digest": digest(params_bytes().encode("utf-8")),
        }
    )


def stream_digest(variant, pairs) -> str:
    """sha256 of the canonical element bytes of each evaluation, each followed by a newline."""
    data = b""
    for k, (src, tgt) in enumerate(pairs):
        try:
            pin = PIN[variant](src, tgt, ANGULAR)
        except Ambiguous:
            raise SystemExit(f"{variant}: replaced case {k} is within a threshold guard band; change SEED")
        if pin[0] not in LAYOUT:
            raise SystemExit(f"{variant}: replaced case {k} is {pin[0]}; change SEED")
        data += element_bytes(canonical_pin(pin)[1]) + b"\n"
    return digest(data)


def make_pins_txt(all_cases) -> str:
    lines = HEADER + [
        "# AC-4 pins, one key=value per line. Inputs: element IDs",
        f"# {ID_SOURCE} (first input) and {ID_TARGET} (second),",
        f"# thresholds {ANGULAR!r} rad and {DISTANCE!r} m, no named values.",
        "# <variant>.decl: the canonical dependency declaration.",
        "# <variant>.outputs: sha256 of the canonical element bytes of cases 0..N-1, each followed",
        "#   by one newline. .replace_source: the same with the first input of case i replaced by",
        "#   that of case (i + 1) mod N; .replace_target: with the second input replaced likewise.",
        f"cases={N_CASES}",
        f"params_bytes={params_bytes()}",
    ]
    for variant in VARIANTS:
        cases = all_cases[variant]
        n = len(cases)
        own = [(c[0], c[1]) for c in cases]
        rep_src = [(cases[(i + 1) % n][0], cases[i][1]) for i in range(n)]
        rep_tgt = [(cases[i][0], cases[(i + 1) % n][1]) for i in range(n)]
        lines += [
            f"{variant}.decl={decl_bytes(variant)}",
            f"{variant}.outputs={stream_digest(variant, own)}",
            f"{variant}.replace_source={stream_digest(variant, rep_src)}",
            f"{variant}.replace_target={stream_digest(variant, rep_tgt)}",
        ]
    return "\n".join(lines) + "\n"


# ---------------------------------------------------------------- degenerate cases


def degenerate_row(variant, group, src, tgt, threshold) -> str:
    """One line of degenerate.tsv. Raises Ambiguous for a case to redraw."""
    pin = PIN[variant](src, tgt, threshold)
    ref = REF[variant](src, tgt, threshold)
    kind, f, s = ref
    head = [variant, group, num(threshold)] + [num(x) for x in flat_inputs(variant, src, tgt)]
    if kind in ("undefined", "ill_conditioned"):
        if pin[:2] != ref[:2]:
            raise SystemExit(f"degenerate {variant} {group}: pin {pin[:2]} vs reference {ref[:2]}")
        return "\t".join(head + [kind, f] + ([] if s is None else [num(s)]))
    if kind not in ("line3", "ellipse"):
        raise SystemExit(f"degenerate {variant} {group}: unexpected {kind}")
    # tan of the angle that conditions the computed direction: line to normal, or plane to plane.
    tan2 = tan2_between(q3(src[1]), q3(tgt[1]))
    tan = math.inf if tan2 is None else fl(dsqrt(tan2))
    if not first_component_ok(ref):
        raise Ambiguous
    check_close(variant, f"degenerate {variant} {group}", src, tgt, canonical_pin(pin), ref, tan=tan)
    name = "line" if kind == "line3" else "ellipse"
    return "\t".join(head + [name] + [num(x) for x in flat(kind, f) + [s, tan]])


def gen_degenerate(rng: Rng) -> str:
    thr = ANGULAR_DEGENERATE
    lines = HEADER + [
        "# Seeded cases on both sides of the angular threshold (REQ-KRN.CONS.OPS.PROJ-002, -003).",
        "# variant group angular_threshold inputs... outcome values... (tab-separated, decimal)",
        "# inputs: line_plane p(3) d(3) p0(3) n(3); circle_plane c(3) m(3) r p0(3) n(3)",
        "# outcome values:",
        "#   undefined <reason>",
        "#   ill_conditioned angle <ref_value>   the angle left before edge-on, radians",
        "#   line ref_p(3) ref_d(3) ref_s tan",
        "#   ellipse ref_c(3) ref_n(3) ref_d(3) ref_a ref_b ref_s tan",
        "# tan: tangent of the angle between the line and the plane normal (line_plane) or between",
        "# the two planes (circle_plane). The direction a construction computes is conditioned by",
        "# 1 / tan when that angle is small, so it is compared within 1e-12 + 16 eps max(1, 1 / tan);",
        "# ref_b within 1e-12 ref_a.",
        "# groups (angles as multiples of the threshold):",
        "#   perpendicular_exact    d = +-2^j n, bit for bit       -> undefined projects_to_point",
        "#   perpendicular_ac3      1e-10 rad from the normal      -> undefined projects_to_point",
        "#   perpendicular_within   0.01 to 0.45                   -> undefined projects_to_point",
        "#   perpendicular_outside  2.2 to 100                     -> line",
        "#   edge_on_exact          m perpendicular to n (rounded) -> ill_conditioned angle",
        "#   edge_on_within         0.01 to 0.45 from edge-on      -> ill_conditioned angle",
        "#   edge_on_outside        2.2 to 100 from edge-on        -> ellipse",
        "#   parallel_outside       2.2 to 100 from parallel       -> ellipse",
    ]

    def emit(variant, group, count, source):
        done = 0
        for _attempt in range(100 * count):
            if done == count:
                return
            n = rand_unit(rng)
            n_supplied = supplied(rng, n)
            src = (rand_point(rng),) + source(n, n_supplied)
            tgt = (rand_point(rng), n_supplied)
            try:
                lines.append(degenerate_row(variant, group, src, tgt, thr))
            except Ambiguous:
                continue
            done += 1
        if done != count:
            raise SystemExit(f"degenerate {variant} {group}: too many redraws")

    def line(direction):
        return lambda n, n_supplied: (direction(n, n_supplied),)

    def circle(normal):
        return lambda n, n_supplied: (normal(n, n_supplied), rng.range(0.0005, 2.0))

    def within():
        return thr * rng.range(0.01, 0.45)

    def outside():
        return thr * rng.range(2.2, 100.0)

    emit("line_plane", "perpendicular_exact", 25, line(lambda _n, ns: supplied(rng, ns, exact=True)))
    emit("line_plane", "perpendicular_ac3", 25, line(lambda n, _ns: tilted(rng, n, 1e-10)))
    emit("line_plane", "perpendicular_within", 25, line(lambda n, _ns: tilted(rng, n, within())))
    emit("line_plane", "perpendicular_outside", 50, line(lambda n, _ns: tilted(rng, n, outside())))
    emit("circle_plane", "edge_on_exact", 25, circle(lambda n, _ns: supplied(rng, rand_perp(rng, n))))
    emit("circle_plane", "edge_on_within", 25, circle(lambda n, _ns: near_perp(rng, n, within())))
    emit("circle_plane", "edge_on_outside", 50, circle(lambda n, _ns: near_perp(rng, n, outside())))
    emit("circle_plane", "parallel_outside", 50, circle(lambda n, _ns: tilted(rng, n, outside())))
    return "\n".join(lines) + "\n"


# ---------------------------------------------------------------- main


def gen_all() -> dict[str, bytes]:
    rng = Rng(SEED)
    all_cases = {variant: gen_cases(variant, rng) for variant in VARIANTS}
    kinds = [c[3][0] for c in all_cases["circle_plane"]]
    if kinds.count("circle3") != N_CASES // 4 or kinds.count("ellipse") != N_CASES - N_CASES // 4:
        raise SystemExit("circle_plane: unexpected mix of circles and ellipses")
    files = {}
    for variant in VARIANTS:
        files[f"{variant}.tsv"] = make_reference_file(variant, all_cases[variant])
        files[f"{variant}.pins.tsv"] = make_pins_file(variant, all_cases[variant])
    files["pins.txt"] = make_pins_txt(all_cases)
    files["degenerate.tsv"] = gen_degenerate(rng)
    return {name: text.encode("utf-8") for name, text in files.items()}


def main(argv: list[str]) -> int:
    check = "--check" in argv[1:]
    files = gen_all()
    summary = (
        f"{len(files)} files, {N_CASES} cases per variant, "
        f"worst pin-to-reference difference {WORST[0] * REL_TOL:.1e} relative"
    )
    if check:
        stale = [name for name, data in files.items() if not (HERE / name).exists() or (HERE / name).read_bytes() != data]
        extra = sorted(p.name for p in HERE.iterdir() if p.name not in files) if HERE.exists() else []
        if stale or extra:
            print(f"cons/proj-v1 fixtures out of date: {', '.join(stale + extra)}", file=sys.stderr)
            return 1
        print(f"cons/proj-v1 fixtures: ok ({summary})")
        return 0
    HERE.mkdir(parents=True, exist_ok=True)
    for name, data in files.items():
        (HERE / name).write_bytes(data)
    print(f"wrote cons/proj-v1 fixtures ({summary})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
