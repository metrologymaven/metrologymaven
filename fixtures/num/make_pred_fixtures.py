#!/usr/bin/env python3
"""Oracle of the exact geometric predicates (KRN.NUM.PRED.EXPAN, .ORIENT, .SPHERE, .ADOPT). CC-BY-4.0.

Every sign and every sum is computed with `fractions.Fraction` from the exact values of the binary64
inputs, by cofactors of the determinant as it is defined, not by the formulas of the Rust code. Writes
`fixtures/num/pred-expan-v1`, `pred-orient-v1`, `pred-sphere-v1` and `pred-selftest-v1`, each
`cases.txt`. With `--check` compares instead.

Numbers are the 16 hex digits of a binary64. An exact number is `<sign><odd integer in hex>p<exponent of
2>`, or `0`.

pred-expan-v1:
  sum|diff|product <a> <b> <rounded> <error>        the error-free transforms
  split <a> ok|refused
  grow <e> ; <b> = <exact>                          expansions, the smallest part first
  scale <e> ; <b> = <exact>
  add <e> ; <f> = <exact>
  compress <e> = <parts>|<exact>
  dyadic <a> <b> <c> <d> = <a b> <a b - c d> <nearest binary64 of it|inf>
  window <degree> <coordinates> = in|out
pred-orient-v1, pred-sphere-v1:
  <predicate> <coordinates> = <sign>                 orient2d, orient3d, plane_side, incircle, insphere
  orient2d_value <coordinates> = <nearest binary64|inf>
pred-selftest-v1:
  <predicate> <SHA-256 of the output words, little endian>

# Inputs of the self-test (pinned)

SplitMix64 with the seed `0x5EEDF00D50000000 + k` for predicate `k` in the order of `PREDICATES`; `u` is
the next word. Case `i` has the kind `i mod 8`, and each coordinate, in order, takes one word:

  0  sign `u >> 63`, biased exponent `1019 + (u >> 52) mod 8`, fraction the low 52 bits
  1  `(u mod 8) + ((u >> 32) mod 3) 2^-50`
  2  `(u mod 4) - 1`
  3  as 0 with the biased exponent `1923 + (u >> 52) mod 124`
  4  as 0 with the biased exponent 0
  5  as 0 with the biased exponent `1 + ((u >> 52) & 0x7ff) mod 2046`
  6  biased exponent `633 + (i mod 200)`, fraction `u mod 8`
  7  as 0; then two more words: coordinate `u mod n` becomes NaN, +inf or -inf by `u mod 3`

The output word is 0, 1 or 2 for -1, 0 or +1, the bits of the value of `orient2d_value`, or for an error
`0x7FF8DEADBEEF0000 | tag << 8 | (index + 1)` with the tag 1 for NaN and 2 for an infinity, and index + 1 = 0
for a value beyond binary64.
"""

import hashlib
import random
import struct
import sys
from fractions import Fraction as Q
from pathlib import Path

HERE = Path(__file__).parent
MASK = (1 << 64) - 1
MAX = Q(sys.float_info.max)
PREDICATES = ["orient2d", "orient2d_value", "orient3d", "plane_side", "incircle", "insphere"]
SIZE = {"orient2d": 6, "orient2d_value": 6, "orient3d": 12, "plane_side": 9, "incircle": 8, "insphere": 15}
CASES = 2000


def fl(bits):
    return struct.unpack("<d", struct.pack("<Q", bits & MASK))[0]


def bits(x):
    return struct.unpack("<Q", struct.pack("<d", x))[0]


def hx(x):
    return f"{bits(x):016x}"


def hexes(xs):
    return " ".join(hx(x) for x in xs)


def two(e):
    return Q(2) ** e


def exact(x):
    if x == 0:
        return "0"
    n, d = abs(x.numerator), x.denominator
    e = -(d.bit_length() - 1)
    while n % 2 == 0:
        n //= 2
        e += 1
    return f"{'-' if x < 0 else '+'}{n:x}p{e}"


def det(m):
    if len(m) == 1:
        return m[0][0]
    out = Q(0)
    for k, x in enumerate(m[0]):
        if x != 0:
            out += (-1) ** k * x * det([row[:k] + row[k + 1:] for row in m[1:]])
    return out


def points(x, dim):
    x = [Q(v) for v in x]
    return [x[k:k + dim] for k in range(0, len(x), dim)]


def minus(p, q):
    return [a - b for a, b in zip(p, q)]


def value(name, x):
    """The exact determinant of the predicate."""
    if name in ("orient2d", "orient2d_value"):
        a, b, c = points(x, 2)
        return det([minus(a, c), minus(b, c)])
    if name == "orient3d":
        a, b, c, d = points(x, 3)
        return det([minus(a, d), minus(b, d), minus(c, d)])
    if name == "plane_side":
        o, n, p = points(x, 3)
        return sum((a * b for a, b in zip(n, minus(p, o))), Q(0))
    *ps, last = points(x, 2 if name == "incircle" else 3)
    rows = [minus(p, last) for p in ps]
    return det([r + [sum(v * v for v in r)] for r in rows])


def sign(q):
    return (q > 0) - (q < 0)


def nearest(q):
    """The nearest binary64, the smallest subnormal instead of 0, or None beyond the largest."""
    if q == 0:
        return 0.0
    # Halfway from the largest to 2^1024 rounds to infinity.
    if abs(q) >= MAX + two(970):
        return None
    x = float(q)
    return x if x != 0 else (5e-324 if q > 0 else -5e-324)


# ---------------------------------------------------------------- expansions


def parts_of(rng, n):
    """An expansion: random numbers of up to 53 bits, each far below the next one."""
    out, e = [], rng.randint(-200, -100)
    for _ in range(n):
        width = rng.randint(1, 53)
        m = rng.getrandbits(width) | 1 | 1 << (width - 1)
        out.append(float(m * two(e)) * rng.choice([1, -1]))
        e += width + rng.randint(2, 5)
    return out


def total(e):
    return sum((Q(x) for x in e), Q(0))


def render_expan():
    rng = random.Random("pred-expan-v1")
    out = ["# KRN.NUM.PRED.EXPAN (CC-BY-4.0), generated by make_pred_fixtures.py; do not edit."]

    def usual():
        return rng.choice([1, -1]) * float((rng.getrandbits(52) | 1 << 52) * two(rng.randint(-120, 20)))

    for _ in range(300):
        a, b = usual(), usual()
        for name, q in (("sum", Q(a) + Q(b)), ("diff", Q(a) - Q(b)), ("product", Q(a) * Q(b))):
            x = float(q)
            out.append(f"{name} {hexes([a, b, x, float(q - Q(x)) + 0.0])}")
    for x in (0x7E3FFFFFFBFFFFFF, 0x7E3FFFFFFC000000, 0x7E2FFFFFFFFFFFFF, 0x7E30000000000000, 0x7FEFFFFFFBFFFFFF):
        out += [f"split {x:016x} ok", f"split {x | 1 << 63:016x} ok"]
    for x in (0x7FEFFFFFFC000000, 0x7FEFFFFFFFFFFFFF, 0xFFEFFFFFFFFFFFFF, 0xFFEFFFFFFC000000):
        out.append(f"split {x:016x} refused")
    out += [f"split {hx(usual())} ok" for _ in range(50)]
    for _ in range(200):
        e, f, b = parts_of(rng, rng.randint(1, 8)), parts_of(rng, rng.randint(1, 8)), usual()
        out.append(f"grow {hexes(e)} ; {hx(b)} = {exact(total(e) + Q(b))}")
        out.append(f"scale {hexes(e)} ; {hx(b)} = {exact(total(e) * Q(b))}")
        out.append(f"add {hexes(e)} ; {hexes(f)} = {exact(total(e) + total(f))}")
        out.append(f"compress {hexes(e)} = {exact(total(e))}")
    # AC-1: [2^-100, 1, 2^60] + [2^-53 - 2^-100, -2^60].
    e, f = [2.0**-100, 1.0, 2.0**60], [float(two(-53) - two(-100)), -(2.0**60)]
    out.append(f"add {hexes(e)} ; {hexes(f)} = {exact(total(e) + total(f))}")
    out.append(f"sum-compress {hexes(e)} ; {hexes(f)} = {hexes([2.0**-53, 1.0])}")
    extreme = [
        [0x1FF0000000000001, 0x1FF0000002000001, 0, 0],
        [0x7E70000000000000, 1, 0x3FF0000000000000, 0x3FF0000000000000],
        [0x5F30000000000000, 0x20B0000000000000, 0x3FF0000000000000, 0x3FF0000000000001],
        [0x7FEFFFFFFFFFFFFF, 0x7FEFFFFFFFFFFFFF, 1, 1],
        [0x7FEFFFFFFFFFFFFF, 0x3FF0000000000000, 1, 1],
        [1, 1, 1, 0x8000000000000001],
        [1, 0x3FE0000000000000, 0, 0],
        [0x8000000000000000, 0x7FEFFFFFFFFFFFFF, 0x8000000000000000, 0],
    ]
    rows = [[fl(b) for b in r] for r in extreme]
    for _ in range(400):
        rows.append([fl(rng.getrandbits(1) << 63 | rng.randint(0, 2046) << 52 | rng.getrandbits(52)) for _ in range(4)])
    for _ in range(100):
        # Results that are subnormal.
        a = fl(rng.randint(1, 600) << 52 | rng.getrandbits(52))
        rows.append([a, float(two(-1074 - rng.randint(0, 6)) / Q(a) if abs(two(-1074) / Q(a)) < MAX else 1), 0.0, 0.0])
    for a, b, c, d in rows:
        q = Q(a) * Q(b) - Q(c) * Q(d)
        x = nearest(q)
        out.append(f"dyadic {hexes([a, b, c, d])} = {exact(Q(a) * Q(b))} {exact(q)} {'inf' if x is None else hx(x)}")
    limits = {2: (-425, 500), 3: (-265, 330), 4: (-185, 245), 5: (-135, 195)}
    for d, (lo, hi) in limits.items():
        for x, word in (
            (two(lo), "in"), (two(lo) * (1 - two(-53)), "out"), (two(hi), "in"), (two(hi) * (1 + two(-52)), "out"),
            (Q(1), "in"), (Q(0), "in"), (two(-320), "in" if d == 2 else "out"), (two(-240), "in" if d < 4 else "out"),
            (two(-190), "in" if d < 4 else "out"), (two(-1074), "out"), (MAX, "out"),
        ):
            for s in (1, -1):
                out.append(f"window {d} {hexes([0.0, s * float(x), -0.0])} = {word}")
    return out


# ---------------------------------------------------------------- predicates


def flat(*ps):
    return [float(x) for p in ps for x in p]


def words(*ps):
    return [fl(x) for p in ps for x in p]


def orient_cases():
    t = lambda e: float(two(e))
    h = 0x3FF0000000000000
    two_d = [
        words((0x3FE0000000000010, 0x3FE0000000000010), (0x4028000000000000, 0x4028000000000001),
              (0x4038000000000000, 0x4038000000000001)),
        words((h + 1, h + 2), (h + 2, h + 3), (0, 0)),
        words((h, h), (h + 1, h + 2), (0x4340000000000000, 0x4340000000000000)),
        words((0x7E40000000000000, 0), (0x7E40000000000001, 0x7E40000000000000), (0, 0x7E40000000000000)),
        flat((1e155, 0), (1e155, 1e155), (0, 1e155)),
        flat((0, 0), (t(-1074), 0), (0, t(-1074))),
        words((0, 0), (0x7E70000000000000, 1), (0x7E70000000000000, 0)),
        words((0x3FF0000004AF4374, 0x3FF0000002000001), (0x3FF0000014000001, 0x3FF0000016AF4374),
              (0x3CA0000000000000, 0x3CA0000000000000)),
    ]
    n = 0xBFF0000000000002
    side = [
        words((0, 0, 0), (h + 1, n, 0), (h + 3, h + 2, 0)),
        flat((0, 0, 0), (1e200, 0, 0), (1e200, 1, 1)),
        flat((1e200, 0, 0), (-1e200, 1e200, 0), (0, 1e200, 0)),
        flat((0, 0, 0), (t(-1074), 0, 0), (-t(-1074), 5, 5)),
        flat((0, 0, 0), (t(1000), t(-1074), 0), (0, t(-1074), 7)),
        flat((0, 0, t(-1074)), (t(1000), t(1000), t(-1074)), (t(1000), -t(1000), 0)),
    ]
    b = two(-320)
    s = two(-372)
    d = (b, b, b)
    three = [
        flat((0, 0, 0), (1, 0, 0), (0, 1, 0), (0, 0, -1)),
        words((0x3FDFFFFFFFFFFFE0, 0x3FE0000000000000, 0x3FDFFFFFFFFFFFE0),
              (0x4028000000000000, 0x4028000000000001, 0x4027FFFFFFFFFFFF),
              (0x4028000000000000, 0x402A000000000000, 0x4026000000000000),
              (0x4038000000000000, 0x4038000000000001, 0x4037FFFFFFFFFFFF)),
        words((h, h, 0), (0x4000000000000000, h, h), (0x4008000000000000, 0x4000000000000000, 0x3FF888A86397F0A6),
              (0x4030000000000000, 0x4030004000000000, 0x4020000000000000)),
        words((h + 1, h + 2, 0), (h + 2, h + 3, 0), (0, 0, h), (0, 0, 0)),
        flat((t(-300), 0, -t(1000)), (t(-540), t(-300), 0), (0, t(-540), t(-300)), (0, 0, 0)),
        flat((t(-538), 0, 0), (0, t(-400), t(1020)), (0, t(-538), t(20)), (0, 0, 0)),
        flat((b + s, b, b), (b, b + s, b), (b, b, b + s), d),
        words((0x2BF0000002C18F47, 0x2BF00000006DA3F6, 0x2BF0000001EFBA66),
              (0x2BF0000002C18FA2, 0x2BF00000006DA441, 0x2BF0000001EFBA10),
              (0x2BF0000002C19004, 0x2BF00000006DA493, 0x2BF0000001EFB9C1), (0, 0, 0)),
        flat((0, 0, 0), (1e105, 0, 0), (0, 1e105, 0), (0, 0, -1e105)),
        flat((0, 0, 0), (t(-1074), 0, 0), (0, t(-1074), 0), (0, 0, -t(-1074))),
        flat((0, 0, 0), (t(1000), 0, 0), (0, t(1000), 0), (0, 0, -t(-1074))),
    ]
    return [("orient2d", x) for x in two_d] + [("orient2d_value", x) for x in two_d] + [
        ("plane_side", x) for x in side] + [("orient3d", x) for x in three]


def sphere_cases():
    t = lambda e: float(two(e))
    h = 0x3FF0000000000000
    b4, u4, b5, u5 = two(-240), two(-292), two(-190), two(-242)
    circle = [
        words((0x3FBA5E353F7CED92, 0x3FCA1CAC083126EA), (0x3FB89374BC6A7EFA, 0x3FC9FBE76C8B4396),
              (0x3FB8D4FDF3B645A2, 0x3FC916872B020C4A), (0x3FBA9FBE76C8B437, 0x3FC9374BC6A7EF9C)),
        words((0x40F86A3000000000, 0x40F86A4000000000), (0x40F869C000000000, 0x40F86A3000000000),
              (0x40F869D000000000, 0x40F869C000000000), (0x40F86A3FFFFFFFFD, 0x40F869CFFFFFFFFC)),
        flat((1, 0), (0, 1), (-1, 0), (t(-27), -1)),
        flat((t(500), 0), (t(-540), t(-200)), (0, -t(-540)), (0, 0)),
        flat((t(-538), 0), (t(510), t(-400)), (t(10), t(-538)), (0, 0)),
        flat((b4 + 2 * u4, b4), (b4 + 2 * u4, b4 + 2 * u4), (b4, b4 + 2 * u4), (b4 + u4, b4 + u4)),
        flat((1e80, 0), (0, 1e80), (-1e80, 0), (0, 0)),
        flat((t(-1074), 0), (0, t(-1074)), (-t(-1074), 0), (0, 0)),
        flat((t(500), 0), (0, t(500)), (-t(500), 0), (t(-500), -t(500))),
    ]
    third, tenth = 0x3FD3333333333333, 0x3FB999999999999A
    unit = [(1, 0, 0), (0, 1, 0), (-1, 0, 0), (0, 0, -1)]
    m = t(-1074)
    ball = [flat(*unit, (0, 0, z)) for z in (0, 1, 2)] + [
        words((0x3FBA5E353F7CED92, 0x3FCA1CAC083126EA, third), (0x3FB89374BC6A7EFA, 0x3FC9FBE76C8B4396, third),
              (0x3FB8D4FDF3B645A2, 0x3FC916872B020C4A, third), (tenth, 0x3FC999999999999A, 0x3FD2E147AE147AE1),
              (tenth + 1, 0x3FC999999999999A, 0x3FD3851EB851EB85)),
        words((0x4008CCCCCCCCCCCD, 0x4010CCCCCCCCCCCD, third), (0xC00F333333333333, 0x400999999999999A, third),
              (0xC007333333333333, 0xC00E666666666666, third), (tenth, 0x3FC999999999999A, 0xC012CCCCCCCCCCCD),
              (0x3FB9999999999996, 0x3FC999999999999A, 0x4015333333333331)),
        flat(*unit, (t(-27), 0, 1)),
        flat((t(500), 0, 0), (t(-540), t(-300), 0), (0, t(-540), t(-300)), (0, 0, t(-10)), (0, 0, 0)),
        flat((t(-538), 0, 0), (t(510), t(-400), 0), (t(10), t(-538), 0), (0, 0, -1), (0, 0, 0)),
        flat((b5 + 2 * u5, b5 + u5, b5 + u5), (b5 + u5, b5 + 2 * u5, b5 + u5), (b5, b5 + u5, b5 + u5),
             (b5 + u5, b5 + u5, b5), (b5 + u5, b5 + u5, b5 + u5)),
        flat((1e65, 0, 0), (0, 1e65, 0), (-1e65, 0, 0), (0, 0, -1e65), (0, 0, 0)),
        flat((m, 0, 0), (0, m, 0), (-m, 0, 0), (0, 0, -m), (0, 0, 0)),
        flat(*[[x * t(300) for x in p] for p in unit], (t(-300), 0, t(300))),
    ]
    return [("incircle", x) for x in circle] + [("insphere", x) for x in ball]


# Signs that the leaves state by hand, in the order of the cases above.
STATED = {
    "orient2d": [-1, -1, -1, 1, 1, 1, -1],
    "orient3d": [1, -1, -1, -1, -1, -1, 1, 1, 1, 1, 1],
    "incircle": [-1, -1, -1, -1, -1, 1, 1, 1, -1],
    "insphere": [1, 0, -1, -1, 1, -1, -1, -1, 1, 1, 1, -1],
}


def seeded(rng, name):
    """Points near a degenerate position, at a usual or an extreme scale."""
    n = SIZE[name]
    scale = 2.0 ** rng.choice([0, 0, 0, 0, 0, -3, 40, -40, -300, 200, -500, 330])
    kind = rng.randrange(4)
    ulp = lambda: rng.randint(-3, 3) * 2.0**-51
    if kind == 0:
        x = [rng.uniform(-2, 2) for _ in range(n)]
    elif kind == 1:
        move = rng.random() < 0.4
        x = [rng.randint(-2, 2) + (ulp() if move else 0.0) for _ in range(n)]
    elif name in ("incircle", "insphere"):
        # Points of the unit circle or sphere by rational parameters, moved.
        dim, x = (2, []) if name == "incircle" else (3, [])
        shift = [rng.choice([0.0, 0.5, 1024.0]) for _ in range(dim)]
        for _ in range(n // dim):
            s, u = Q(rng.randint(-20, 20), 8), Q(rng.randint(-20, 20), 8) if dim == 3 else Q(0)
            d = 1 + s * s + u * u
            p = [2 * s / d, (d - 2) / d] if dim == 2 else [2 * s / d, 2 * u / d, (d - 2) / d]
            x += [float(v) + a + (ulp() if kind == 3 else 0.0) for v, a in zip(p, shift)]
    elif name == "plane_side":
        nrm, o = [rng.uniform(-1, 1) for _ in range(3)], [rng.uniform(-1, 1) for _ in range(3)]
        d = [rng.uniform(-1, 1) for _ in range(2)]
        d.append(-(nrm[0] * d[0] + nrm[1] * d[1]) / nrm[2])
        x = o + nrm + [a + b + (ulp() if kind == 3 else 0.0) for a, b in zip(o, d)]
    else:
        # The last point is a combination of the others: on the line or the plane but for rounding.
        dim = 3 if name == "orient3d" else 2
        ps = [[rng.uniform(-2, 2) for _ in range(dim)] for _ in range(dim)]
        w = [rng.uniform(-1, 1) for _ in range(dim - 1)]
        w.append(1.0 - sum(w))
        x = [v for p in ps for v in p]
        x += [sum(a * p[k] for a, p in zip(w, ps)) + (ulp() if kind == 3 else 0.0) for k in range(dim)]
    return [v * scale for v in x]


def line_of(name, x):
    q = value(name, x)
    if name == "orient2d_value":
        v = nearest(q)
        return f"{name} {hexes(x)} = {'inf' if v is None else hx(v)}"
    return f"{name} {hexes(x)} = {sign(q)}"


def render_predicates(leaf, cases, names, count):
    rng = random.Random(leaf)
    out = [f"# KRN.NUM.PRED (CC-BY-4.0), {leaf}, generated by make_pred_fixtures.py; do not edit."]
    seen = {n: [] for n in STATED}
    for name, x in cases:
        out.append(line_of(name, x))
        if name in seen:
            seen[name].append(sign(value(name, x)))
    for name, got in seen.items():
        if got and got[:len(STATED[name])] != STATED[name]:
            raise SystemExit(f"{name}: {got} is not what the leaf states")
    for i in range(count):
        name = names[i % len(names)]
        out.append(line_of(name, seeded(rng, name)))
    return out


# ---------------------------------------------------------------- self-test


def words_from(state):
    while True:
        state = (state + 0x9E3779B97F4A7C15) & MASK
        z = state
        z = ((z ^ (z >> 30)) * 0xBF58476D1CE4E5B9) & MASK
        z = ((z ^ (z >> 27)) * 0x94D049BB133111EB) & MASK
        yield z ^ (z >> 31)


def selftest_input(i, n, gen):
    def made(u, biased):
        return fl(u & 1 << 63 | biased << 52 | u & ((1 << 52) - 1))

    kind, x = i % 8, []
    for _ in range(n):
        u = next(gen)
        top = u >> 52
        if kind in (0, 7):
            x.append(made(u, 1019 + top % 8))
        elif kind == 1:
            x.append(float(u % 8) + float((u >> 32) % 3) * 2.0**-50)
        elif kind == 2:
            x.append(float(u % 4) - 1.0)
        elif kind == 3:
            x.append(made(u, 1923 + top % 124))
        elif kind == 4:
            x.append(made(u, 0))
        elif kind == 5:
            x.append(made(u, 1 + (top & 0x7FF) % 2046))
        else:
            x.append(fl((633 + i % 200) << 52 | u % 8))
    if kind == 7:
        k = next(gen) % n
        x[k] = [float("nan"), float("inf"), float("-inf")][next(gen) % 3]
        return x, k
    return x, None


def fast_value(x):
    """The part of the contract of `orient2d_value` that is not the nearest number: far from a line, inside
    of the window, it is the rounded determinant (the leaf's guard, 1e-7 of the sum of magnitudes)."""
    if not all(v == 0 or 2.0**-425 <= abs(v) <= 2.0**500 for v in x):
        return None
    left, right = (x[0] - x[4]) * (x[3] - x[5]), (x[1] - x[5]) * (x[2] - x[4])
    d, total_ = left - right, abs(left) + abs(right)
    return d if total_ >= 2.0**-960 and abs(d) > 1e-7 * total_ else None


def render_selftest():
    out = ["# KRN.NUM.PRED.ADOPT (CC-BY-4.0), generated by make_pred_fixtures.py; do not edit."]
    for k, name in enumerate(PREDICATES):
        gen, h = words_from(0x5EEDF00D50000000 + k), hashlib.sha256()
        for i in range(CASES):
            x, bad = selftest_input(i, SIZE[name], gen)
            if bad is not None:
                word = 0x7FF8DEADBEEF0000 | (1 if x[bad] != x[bad] else 2) << 8 | (bad + 1)
            elif name == "orient2d_value":
                v = fast_value(x)
                v = nearest(value(name, x)) if v is None else v
                word = 0x7FF8DEADBEEF0200 if v is None else bits(v)
            else:
                word = sign(value(name, x)) + 1
            h.update(struct.pack("<Q", word))
        out.append(f"{name} {h.hexdigest()}")
    return out


def main():
    all_ = {
        "pred-expan-v1": render_expan(),
        "pred-orient-v1": render_predicates("pred-orient-v1", orient_cases(),
                                            ["orient2d", "orient2d_value", "orient3d", "plane_side"], 2000),
        "pred-sphere-v1": render_predicates("pred-sphere-v1", sphere_cases(), ["incircle", "insphere"], 2000),
        "pred-selftest-v1": render_selftest(),
    }
    bad = 0
    for name, lines in all_.items():
        path, text = HERE / name / "cases.txt", "\n".join(lines) + "\n"
        if "--check" in sys.argv[1:]:
            ok = path.exists() and path.read_text(encoding="utf-8") == text
            print(f"{path} is {'up to date' if ok else 'stale; rerun without --check'}")
            bad += not ok
        else:
            path.parent.mkdir(exist_ok=True)
            path.write_text(text, encoding="utf-8", newline="\n")
            print(f"wrote {path}")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
