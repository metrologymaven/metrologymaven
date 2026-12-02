#!/usr/bin/env python3
"""Independent reference for KRN.CONS.OPS.OFFS (fixture offs-v1, CC-BY-4.0 project data).

Writes fixtures/cons/offs-v1/
  plane_normal.tsv         AC-1/AC-4: 1 000 seeded cases of construct.offset.plane_normal@1.0.0
  point_dir.tsv            AC-1/AC-4: 1 000 seeded cases of construct.offset.point_dir@1.0.0
  line_dir.tsv             AC-1/AC-4: 1 000 seeded cases of construct.offset.line_dir@1.0.0
  circle_axial.tsv         AC-1/AC-4: 1 000 seeded cases of construct.offset.circle_axial@1.0.0
  circle_radial.tsv        AC-1/AC-4: 1 000 seeded cases of construct.offset.circle_radial@1.0.0
  circle_radial_limit.tsv  AC-2: radii one step either side of zero, and the 5 mm circle
  pins.txt                 AC-3/AC-4: canonical parameter and declaration bytes, digests;
                           REQ-001: what the direction rule does to a canonical direction

Synthetic data, not a measurement. Nothing here runs the Rust code (stdlib only). Each case
carries two expected results, computed separately:

  ref  the closed form p + distance * v / |v| (canonical sign), evaluated in exact rational
       arithmetic (fractions.Fraction; the one square root to 320 bits with math.isqrt) and
       rounded once to the nearest binary64. AC-1 compares against it within 1e-12 relative.
  pin  the binary64 result of the operation sequence the kernel pins: the direction rule of
       KRN.LSQ.TRAIT (unit length by the KRN.NUM.RED norm, first non-zero component positive),
       then q = (p + distance * u) + 0.0 per coordinate, evaluated in CPython floats (IEEE-754
       binary64, round to nearest even, never fused; math.sqrt is correctly rounded). The
       Rust tests assert these bits, and the digests in pins.txt, on every platform CI runs.

This script itself checks every pin against its exact closed form (within 1e-12 relative, the
largest deviation is written to pins.txt), so the pinned sequence is verified here too.

The direction rule is not idempotent: applied to a direction that is already canonical, it can
move a component by a few binary64 steps. An element a project holds is canonical, and the
kernel applies the rule to the direction of every result, so the orientation of such an element
is unchanged by an offset only up to those steps. pins.txt records, per variant whose result has
a direction, how many of the file's canonical directions the rule changes and the largest change
(the `recanonical` keys); the Rust tests must find the same counts on canonical inputs.

Authored quantities: a distance is an integer number of nanometres and a radius an integer
number of micrometres; each becomes SI metres by one correctly rounded division.

Generator: splitmix64, seed SEED; u() = (next() >> 11) * 2^-53; below(n) = next() % n.
Every number in the files is the 16-hex-digit bit pattern of a binary64.

Run:  python fixtures/cons/make_offs_fixtures.py          (writes the fixtures)
      python fixtures/cons/make_offs_fixtures.py --check  (fails if a fixture is stale)
"""

import hashlib
import json
import math
import struct
import sys
from fractions import Fraction
from pathlib import Path

HERE = Path(__file__).parent / "offs-v1"
SEED = 20261201
MASK = (1 << 64) - 1
N_CASES = 1000
N_LIMIT = 40
PREC = 320
TOL = Fraction(1, 10**12)

ANGULAR = 1e-6
DISTANCE = 1e-6
ID1 = "00000000-0000-7000-8000-000000000001"
ID2 = "00000000-0000-7000-8000-000000000002"

ALG = {
    "plane_normal": "construct.offset.plane_normal@1.0.0",
    "point_dir": "construct.offset.point_dir@1.0.0",
    "line_dir": "construct.offset.line_dir@1.0.0",
    "circle_axial": "construct.offset.circle_axial@1.0.0",
    "circle_radial": "construct.offset.circle_radial@1.0.0",
}
ROLES = {
    "plane_normal": ["plane"],
    "point_dir": ["point", "direction"],
    "line_dir": ["line", "direction"],
    "circle_axial": ["circle"],
    "circle_radial": ["circle"],
}

MAGNITUDES = [1e-3, 1e-2, 1e-1, 1.0, 10.0, 100.0, 1000.0]
AXES = [
    [0.0, 0.0, 1.0],
    [0.0, 0.0, -1.0],
    [0.0, 1.0, 0.0],
    [0.0, -1.0, 0.0],
    [1.0, 0.0, 0.0],
    [-1.0, 0.0, 0.0],
    [-0.0, 0.0, -2.5],
    [0.0, -0.0, 4.0],
    [0.0, 3.0, -4.0],
    [-3.0, 0.0, 4.0],
    [0.0, -5.0, 12.0],
    [2.0, -2.0, 1.0],
]


# ---------------------------------------------------------------- generator


class Rng:
    def __init__(self, seed):
        self.state = seed & MASK

    def next(self):
        self.state = (self.state + 0x9E3779B97F4A7C15) & MASK
        z = self.state
        z = ((z ^ (z >> 30)) * 0xBF58476D1CE4E5B9) & MASK
        z = ((z ^ (z >> 27)) * 0x94D049BB133111EB) & MASK
        return z ^ (z >> 31)

    def u(self):
        return (self.next() >> 11) * math.ldexp(1.0, -53)

    def below(self, n):
        return self.next() % n


def location(rng, i):
    """A point: mixed magnitudes from 1 mm to 1 km, both signs; two fixed special points."""
    if i % 25 == 5:
        return [-0.0, 0.0, -0.0]
    if i % 25 == 17:
        return [1000.0, -999.999, 0.001]
    return [(2.0 * rng.u() - 1.0) * MAGNITUDES[rng.below(7)] for _ in range(3)]


def ball(rng):
    while True:
        a = 2.0 * rng.u() - 1.0
        b = 2.0 * rng.u() - 1.0
        c = 2.0 * rng.u() - 1.0
        s = (a * a + b * b) + c * c
        if 1e-4 <= s <= 1.0 and min(abs(a), abs(b), abs(c)) >= 1e-6:
            return [a, b, c]


def direction(rng, k, i):
    """A direction vector of class k (0..6), as an element may supply it: mostly not unit length.

    0 random (norm 0.01 to 1); 1 short (x 1e-3); 2 long (x 250); 3 divided by its float norm
    (unit length within rounding); 4 in the yz plane (x = 0); 5 from the AXES table
    (axis-aligned, negative zeros, integer triples); 6 first component negative (the
    canonical direction is the opposite vector).
    """
    if k == 5:
        return list(AXES[(i // 7) % len(AXES)])
    v = ball(rng)
    if k == 1:
        v = [x * 1e-3 for x in v]
    elif k == 2:
        v = [x * 250.0 for x in v]
    elif k == 3:
        n = math.sqrt((v[0] * v[0] + v[1] * v[1]) + v[2] * v[2])
        v = [x / n for x in v]
    elif k == 4:
        v[0] = 0.0
    elif k == 6:
        v[0] = -abs(v[0])
    return v


def distance_nm(rng, i):
    """An authored distance in nanometres: 0, 1 mm, 5 mm, or 1 nm to 10 m, either sign."""
    k = i % 10
    if k == 0:
        return 0
    sign = -1 if rng.below(2) else 1
    if k == 1:
        return sign * 1_000_000
    if k == 2:
        return sign * 5_000_000
    lo = 10 ** rng.below(10)
    return sign * (lo + rng.below(9 * lo))


def metres(count, per_metre):
    """The authored quantity count / per_metre in SI metres: one correctly rounded division."""
    return float(Fraction(count, per_metre))


def radius_um(rng):
    """An authored radius in micrometres: 0.5 mm to 0.5 m."""
    return 500 + rng.below(499_500)


# ---------------------------------------------------------------- exact closed form (ref)


def sqrt_frac(x):
    """sqrt(x) for a positive Fraction, as a Fraction with relative error below 2^-PREC."""
    n, d = x.numerator, x.denominator
    return Fraction(math.isqrt((n * d) << (2 * PREC)), d << PREC)


def exact_unit(v):
    """The exact canonical unit direction of the float vector v: v / |v|, negated when the
    first non-zero component of v is negative."""
    fv = [Fraction(x) for x in v]
    length = sqrt_frac(fv[0] * fv[0] + fv[1] * fv[1] + fv[2] * fv[2])
    sign = 1
    for x in fv:
        if x != 0:
            sign = -1 if x < 0 else 1
            break
    return [sign * x / length for x in fv]


def exact_translate(p, v, d):
    eu = exact_unit(v)
    return [Fraction(p[i]) + Fraction(d) * eu[i] for i in range(3)]


# ---------------------------------------------------------------- pinned binary64 sequence (pin)


def bits(x):
    return struct.unpack("<Q", struct.pack("<d", x))[0]


def hx(x):
    return f"{bits(x):016x}"


def exponent(m):
    """e with 2^e <= m < 2^(e + 1), for finite m > 0 (subnormals included)."""
    b = bits(m)
    biased = (b >> 52) & 0x7FF
    if biased == 0:
        return (b.bit_length() - 1) - 1074
    return biased - 1023


def norm2(xs):
    """KRN.NUM.RED norm: scale by 2^-e (e the exponent of the largest magnitude), sum the
    squares in index order with Neumaier compensation from (-0.0, -0.0), take the square
    root, scale back by 2^e."""
    m = 0.0
    for x in xs:
        if abs(x) > m:
            m = abs(x)
    if m == 0.0:
        return 0.0
    e = exponent(m)
    if e > 1022:
        d1, d2 = math.ldexp(1.0, -1022), math.ldexp(1.0, 1022 - e)
    elif e >= -1022:
        d1, d2 = math.ldexp(1.0, -e), 1.0
    else:
        d1, d2 = math.ldexp(1.0, 1022), math.ldexp(1.0, -e - 1022)
    s = -0.0
    c = -0.0
    for x in xs:
        y = x * d1 * d2
        t = y * y
        nxt = s + t
        if abs(s) >= abs(t):
            c = c + ((s - nxt) + t)
        else:
            c = c + ((t - nxt) + s)
        s = nxt
    r = math.sqrt(s if c == 0.0 else s + c)
    if e >= -1022:
        return r * math.ldexp(1.0, e)
    return r * math.ldexp(1.0, e + 1022) * math.ldexp(1.0, -1022)


def unit(v):
    """KRN.LSQ.TRAIT direction rule: each component divided by the norm; all negated when
    the first component that is not zero is negative; then -0.0 becomes +0.0."""
    length = norm2(v)
    u = [x / length for x in v]
    for x in u:
        if x != 0.0:
            if x < 0.0:
                u = [-y for y in u]
            break
    return [x + 0.0 for x in u]


def translate(p, u, d):
    return [(p[i] + d * u[i]) + 0.0 for i in range(3)]


def position(x):
    """The place of the finite float x on the ordered line of binary64 values (both zeros at
    0), so the distance between two places is the number of binary64 steps between them."""
    b = bits(x)
    magnitude = b & ((1 << 63) - 1)
    return -magnitude if b >> 63 else magnitude


class Recanonical:
    """What the direction rule does to directions that are already canonical: how many it
    changes, and the largest change of a component in binary64 steps."""

    def __init__(self):
        self.changed = 0
        self.max_steps = 0

    def add(self, u):
        """u is a canonical direction, unit(v) of a supplied v."""
        again = unit(u)
        worst = max(abs(position(a) - position(b)) for a, b in zip(u, again))
        if worst:
            self.changed += 1
        self.max_steps = max(self.max_steps, worst)


# ---------------------------------------------------------------- pin against ref


class Deviation:
    """The largest |pin - exact| / scale seen, as an exact Fraction."""

    def __init__(self):
        self.worst = Fraction(0)

    def check(self, pin, exact, scale, what):
        dev = abs(Fraction(pin) - exact)
        assert dev <= TOL * scale, (what, pin, float(exact))
        if scale:
            self.worst = max(self.worst, dev / scale)


def location_scale(p, d):
    return max(abs(Fraction(x)) for x in list(p) + [d])


def check_direction(dev, v, pin_u, what):
    eu = exact_unit(v)
    for i in range(3):
        # The pinned and the exact direction agree on which components are zero, so the
        # sign rule reads the same component in both.
        assert (pin_u[i] == 0.0) == (eu[i] == 0), what
        dev.check(pin_u[i], eu[i], Fraction(1), what)
    return [float(x) for x in eu]


def check_location(dev, p, v, d, pin_q, what):
    eq = exact_translate(p, v, d)
    scale = location_scale(p, d)
    for i in range(3):
        dev.check(pin_q[i], eq[i], scale, what)
    return [float(x) for x in eq]


# ---------------------------------------------------------------- canonical bytes and outcomes


def canon(v):
    return json.dumps(v, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def digest(text):
    return "sha256:" + hashlib.sha256(text.encode("utf-8")).hexdigest()


def params_bytes(d):
    return canon(
        {
            "angular_threshold": hx(ANGULAR),
            "distance_threshold": hx(DISTANCE),
            "format": "construct.params@1",
            "values": [{"kind": "length", "name": "distance", "unit": "m", "value": hx(d)}],
        }
    )


def decl_bytes(variant, d):
    ids = [ID1, ID2]
    inputs = [{"id": ids[k], "role": role} for k, role in enumerate(ROLES[variant])]
    return canon(
        {
            "algorithm": ALG[variant],
            "format": "construct.dependency_decl@1",
            "inputs": inputs,
            "params_digest": digest(params_bytes(d)),
        }
    )


def element(kind, **fields):
    feature = {"kind": kind}
    for name, value in fields.items():
        feature[name] = hx(value) if isinstance(value, float) else [hx(x) for x in value]
    return canon({"feature": feature, "format": "construct.element@1"})


def outcome(variant, inputs, d):
    """The canonical element bytes the pinned sequence gives for one evaluation, or the
    error line `error:undefined:non_positive_radius`."""
    if variant == "plane_normal":
        (p, n), = inputs
        u = unit(n)
        return element("plane", p=translate(p, u, d), n=u)
    if variant == "point_dir":
        c, (_, _, v) = inputs
        return element("point", c=translate(c, unit(v), d))
    if variant == "line_dir":
        (p, ld), (_, _, v) = inputs
        return element("line3", p=translate(p, unit(v), d), d=unit(ld))
    c, n, r = inputs[0]
    if variant == "circle_axial":
        u = unit(n)
        return element("circle3", c=translate(c, u, d), n=u, r=r)
    # circle_radial: the sign of the exact sum decides (the binary64 sum has the same sign).
    if Fraction(r) + Fraction(d) <= 0:
        return "error:undefined:non_positive_radius"
    return element("circle3", c=[x + 0.0 for x in c], n=unit(n), r=r + d)


def harness_digest(variant, cases):
    """SHA-256 over, for each case in order, the outcome of its inputs and then of its inputs
    with input k replaced by input k of the next case (cyclically), each followed by LF."""
    h = hashlib.sha256()
    for i, (inputs, d) in enumerate(cases):
        nxt = cases[(i + 1) % len(cases)][0]
        h.update((outcome(variant, inputs, d) + "\n").encode("utf-8"))
        for k in range(len(inputs)):
            mixed = list(inputs)
            mixed[k] = nxt[k]
            h.update((outcome(variant, mixed, d) + "\n").encode("utf-8"))
    return "sha256:" + h.hexdigest()


# ---------------------------------------------------------------- the five case files


def row(*groups):
    out = []
    for g in groups:
        if isinstance(g, str):
            out.append(g)
        elif isinstance(g, float):
            out.append(hx(g))
        else:
            out.extend(hx(x) for x in g)
    return "\t".join(out)


def direction_element(rng, i):
    """A direction element: its kind (line or plane), location and direction or normal."""
    kind = "line" if rng.below(2) == 0 else "plane"
    return (kind, location(rng, i + 11), direction(rng, (i // 7) % 7, i))


def gen_plane_normal(rng, dev):
    lines = ["# p(3) n(3) distance | ref: p(3) n(3) | pin: p(3) n(3)"]
    cases = []
    directions = []
    for i in range(N_CASES):
        p = location(rng, i)
        n = direction(rng, i % 7, i)
        d = metres(distance_nm(rng, i), 10**9)
        u = unit(n)
        q = translate(p, u, d)
        ref_u = check_direction(dev, n, u, ("plane_normal", i))
        ref_q = check_location(dev, p, n, d, q, ("plane_normal", i))
        lines.append(row(p, n, d, ref_q, ref_u, q, u))
        cases.append(([(p, n)], d))
        directions.append(u)
    return lines, cases, directions


def gen_point_dir(rng, dev):
    lines = ["# c(3) direction: kind p(3) v(3) distance | ref: c(3) | pin: c(3)"]
    cases = []
    for i in range(N_CASES):
        c = location(rng, i)
        kind, ep, v = direction_element(rng, i * 7)
        d = metres(distance_nm(rng, i), 10**9)
        q = translate(c, unit(v), d)
        check_direction(dev, v, unit(v), ("point_dir", i))
        ref_q = check_location(dev, c, v, d, q, ("point_dir", i))
        lines.append(row(c, kind, ep, v, d, ref_q, q))
        cases.append(([c, (kind, ep, v)], d))
    return lines, cases, []


def gen_line_dir(rng, dev):
    lines = ["# p(3) d(3) direction: kind p(3) v(3) distance | ref: p(3) d(3) | pin: p(3) d(3)"]
    cases = []
    directions = []
    for i in range(N_CASES):
        p = location(rng, i)
        ld = direction(rng, i % 7, i)
        kind, ep, v = direction_element(rng, i)
        d = metres(distance_nm(rng, i), 10**9)
        q = translate(p, unit(v), d)
        lu = unit(ld)
        check_direction(dev, v, unit(v), ("line_dir", i))
        ref_lu = check_direction(dev, ld, lu, ("line_dir", i))
        ref_q = check_location(dev, p, v, d, q, ("line_dir", i))
        lines.append(row(p, ld, kind, ep, v, d, ref_q, ref_lu, q, lu))
        cases.append(([(p, ld), (kind, ep, v)], d))
        directions.append(lu)
    return lines, cases, directions


def gen_circle_axial(rng, dev):
    lines = ["# c(3) n(3) r distance | ref: c(3) n(3) r | pin: c(3) n(3) r"]
    cases = []
    directions = []
    for i in range(N_CASES):
        c = location(rng, i)
        n = direction(rng, i % 7, i)
        r = metres(radius_um(rng), 10**6)
        d = metres(distance_nm(rng, i), 10**9)
        u = unit(n)
        q = translate(c, u, d)
        ref_u = check_direction(dev, n, u, ("circle_axial", i))
        ref_q = check_location(dev, c, n, d, q, ("circle_axial", i))
        lines.append(row(c, n, r, d, ref_q, ref_u, r, q, u, r))
        cases.append(([(c, n, r)], d))
        directions.append(u)
    return lines, cases, directions


def gen_circle_radial(rng, dev):
    lines = ["# c(3) n(3) r distance | ref: c(3) n(3) r | pin: c(3) n(3) r"]
    cases = []
    directions = []
    for i in range(N_CASES):
        c = location(rng, i)
        n = direction(rng, i % 7, i)
        r_um = radius_um(rng)
        r_nm = 1000 * r_um
        k = i % 5
        if k == 0:
            d_nm = 0
        elif k == 1:
            d_nm = 1 + rng.below(10**9)
        elif k == 2:
            d_nm = -(1 + rng.below(r_nm - 1))
        elif k == 3:
            d_nm = -(r_nm - (1 + rng.below(999)))
        else:
            d_nm = 1 + rng.below(1000)
        r = metres(r_um, 10**6)
        d = metres(d_nm, 10**9)
        exact_r = Fraction(r) + Fraction(d)
        assert exact_r > 0, ("circle_radial", i)
        u = unit(n)
        new_r = r + d
        ref_u = check_direction(dev, n, u, ("circle_radial", i))
        dev.check(new_r, exact_r, max(Fraction(r), abs(Fraction(d))), ("circle_radial", i))
        same_c = [x + 0.0 for x in c]
        lines.append(row(c, n, r, d, same_c, ref_u, float(exact_r), same_c, u, new_r))
        cases.append(([(c, n, r)], d))
        directions.append(u)
    return lines, cases, directions


# ---------------------------------------------------------------- AC-2 limit cases


def step(x, up):
    """The binary64 next to the positive normal x, above (up) or below it."""
    return struct.unpack("<d", struct.pack("<Q", bits(x) + (1 if up else -1)))[0]


def gen_limit(rng):
    lines = [
        "# c(3) n(3) r distance expected radius",
        "# expected: ok (radius = r + distance, exact here) or non_positive_radius (radius -).",
    ]

    def add(c, n, r, d):
        exact_r = Fraction(r) + Fraction(d)
        if exact_r > 0:
            assert Fraction(r + d) == exact_r
            lines.append(row(c, n, r, d, "ok", r + d))
        else:
            lines.append(row(c, n, r, d, "non_positive_radius", "-"))

    # The AC-2 circle: radius 5 mm, radial offsets of -6 mm, -5 mm and -4 mm.
    r5 = metres(5000, 10**6)
    for mm in (-6, -5, -4):
        add([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], r5, metres(mm, 10**3))
    for i in range(N_LIMIT):
        c = location(rng, i)
        n = direction(rng, i % 7, i)
        r = metres(radius_um(rng), 10**6)
        add(c, n, r, -r)
        add(c, n, r, -step(r, True))
        add(c, n, r, -step(r, False))
        add(c, n, r, -2.0 * r)
        add(c, n, r, -0.5 * r)
    return lines


# ---------------------------------------------------------------- pins.txt


def gen_pins(all_cases, deviations, recanonical):
    d1 = metres(1, 10**3)
    d2 = metres(2, 10**3)
    assert digest(params_bytes(d1)) != digest(params_bytes(d2))
    rows = [
        ("params.1mm.bytes", params_bytes(d1)),
        ("params.1mm.digest", digest(params_bytes(d1))),
        ("params.2mm.bytes", params_bytes(d2)),
        ("params.2mm.digest", digest(params_bytes(d2))),
    ]
    for variant in ALG:
        rows.append((f"{variant}.decl.1mm.bytes", decl_bytes(variant, d1)))
        rows.append((f"{variant}.decl.2mm.bytes", decl_bytes(variant, d2)))
    for variant in ALG:
        rows.append((f"{variant}.harness.digest", harness_digest(variant, all_cases[variant])))
    for variant in ALG:
        rows.append((f"{variant}.max_deviation", f"{float(deviations[variant].worst):.3e}"))
    for variant, again in recanonical.items():
        rows.append((f"{variant}.recanonical.changed", str(again.changed)))
        rows.append((f"{variant}.recanonical.max_steps", str(again.max_steps)))
    head = [
        "# KRN.CONS.OPS.OFFS fixture offs-v1: canonical bytes and digests (synthetic, CC-BY-4.0).",
        "# Written by make_offs_fixtures.py; do not edit. One key=value per line.",
        f"# params: angular_threshold {ANGULAR!r} rad, distance_threshold {DISTANCE!r} m, distance 1 mm or 2 mm;",
        f"# decl: the declaration under those parameters for elements {ID1} and {ID2}.",
        "# harness.digest: SHA-256 over, for each case of the variant's file in order, the canonical element",
        "# bytes of its result and of its result with input k replaced by input k of the next case (cyclically),",
        "# each followed by LF; a refused evaluation is the line error:undefined:non_positive_radius.",
        "# max_deviation: the largest |pin - closed form| over the file, relative to the largest input magnitude",
        "# (location coordinates and distance; 1 for a direction; radius and distance for circle_radial).",
        "# recanonical (variants whose result has a direction; REQ-001 for an element that is already canonical):",
        "# of the file's cases, `changed` is the number whose canonical direction (the pin) the direction rule",
        "# changes when it is applied once more, as the kernel does to every result; `max_steps` is the largest",
        "# such change of one component, in binary64 steps.",
    ]
    return head + [f"{k}={v}" for k, v in rows]


# ---------------------------------------------------------------- main


def build():
    rng = Rng(SEED)
    files = {}
    all_cases = {}
    deviations = {}
    recanonical = {}
    for variant, gen in [
        ("plane_normal", gen_plane_normal),
        ("point_dir", gen_point_dir),
        ("line_dir", gen_line_dir),
        ("circle_axial", gen_circle_axial),
        ("circle_radial", gen_circle_radial),
    ]:
        deviations[variant] = Deviation()
        lines, cases, directions = gen(rng, deviations[variant])
        assert len(cases) == N_CASES
        # The canonical direction of each result; none for point_dir, whose result is a point.
        assert len(directions) == (0 if variant == "point_dir" else N_CASES)
        if directions:
            recanonical[variant] = Recanonical()
            for u in directions:
                recanonical[variant].add(u)
        head = [
            f"# KRN.CONS.OPS.OFFS fixture offs-v1: {ALG[variant]} (synthetic, CC-BY-4.0).",
            "# Written by make_offs_fixtures.py; do not edit. Tab-separated; every number is the bit pattern",
            "# of a binary64 in hex; metres. ref = exact closed form rounded once; pin = the pinned binary64",
            "# operation sequence (see the generator).",
        ]
        files[f"{variant}.tsv"] = head + lines
        all_cases[variant] = cases
    limit_head = [
        "# KRN.CONS.OPS.OFFS fixture offs-v1: construct.offset.circle_radial@1.0.0 at the limit (synthetic, CC-BY-4.0).",
        "# Written by make_offs_fixtures.py; do not edit. Tab-separated; numbers are binary64 bit patterns in hex.",
    ]
    files["circle_radial_limit.tsv"] = limit_head + gen_limit(rng)
    files["pins.txt"] = gen_pins(all_cases, deviations, recanonical)
    return {name: ("\n".join(lines) + "\n").encode("utf-8") for name, lines in files.items()}


def main():
    files = build()
    check = "--check" in sys.argv[1:]
    stale = False
    for name, data in files.items():
        path = HERE / name
        if check:
            if not path.exists() or path.read_bytes() != data:
                print(f"stale: fixtures/cons/offs-v1/{name}")
                stale = True
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
            print(f"wrote fixtures/cons/offs-v1/{name} ({len(data)} bytes)")
    if stale:
        sys.exit(1)
    if check:
        print(f"cons/offs-v1 fixtures: ok ({len(files)} files, {N_CASES} cases per variant)")


if __name__ == "__main__":
    main()
