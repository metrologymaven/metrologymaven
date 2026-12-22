#!/usr/bin/env python3
"""Reference data for spec node ALN.QA.CMP (project-authored, CC-BY-4.0): writes cmp-pairs.json.

Every case plants a transform A and the difference D from it, so B = A D. The entries of A and B are
rounded to binary64 and stored as bits. The expected translation is computed in exact fractions from
those bits: x = A^-1 p, then D(x) - x = A^-1 (B x - p) in A's frame, with the inverse of the matrix by
cofactors, not by its transpose. The expected angle and axis are the planted ones. Nothing here runs the
Rust code.

  python fixtures/aln/qa/make_cmp_pairs.py           # rewrite the file
  python fixtures/aln/qa/make_cmp_pairs.py --check   # fail if it is stale
"""
import json
import struct
import sys
from decimal import Decimal as D, getcontext
from fractions import Fraction as F
from pathlib import Path

getcontext().prec = 60
OUT = Path(__file__).resolve().with_name("cmp-pairs.json")
PI = D("3.14159265358979323846264338327950288419716939937510582097494459")


def sincos(x):
    s, c, term, k = D(0), D(0), D(1), 0
    while abs(term) > D(10) ** -58 or k < 4:
        if k % 2 == 0:
            c += term if k % 4 == 0 else -term
        else:
            s += term if k % 4 == 1 else -term
        k += 1
        term = term * x / k
    return s, c


def rotation(axis, angle):
    n = sum(D(a) * D(a) for a in axis).sqrt()
    x, y, z = (D(a) / n for a in axis)
    s, c = sincos(angle)
    k = 1 - c
    r = [[c + x * x * k, x * y * k - z * s, x * z * k + y * s],
         [y * x * k + z * s, c + y * y * k, y * z * k - x * s],
         [z * x * k - y * s, z * y * k + x * s, c + z * z * k]]
    return r, [x, y, z]


def mul(a, b):
    return [[sum(a[i][k] * b[k][j] for k in range(3)) for j in range(3)] for i in range(3)]


def app(m, v):
    return [sum(m[i][k] * v[k] for k in range(3)) for i in range(3)]


def inverse(m):
    c = [[m[(j + 1) % 3][(i + 1) % 3] * m[(j + 2) % 3][(i + 2) % 3]
          - m[(j + 1) % 3][(i + 2) % 3] * m[(j + 2) % 3][(i + 1) % 3] for j in range(3)] for i in range(3)]
    det = sum(m[0][k] * c[k][0] for k in range(3))
    return [[x / det for x in row] for row in c]


def bits(x):
    return "%016x" % struct.unpack(">Q", struct.pack(">d", float(x)))[0]


def case(name, a, d, at):
    (ax, an, at_, as_), (dx, dn, dt, ds) = a, d
    ra, _ = rotation(ax, D(an))
    rd, axis = rotation(dx, D(dn))
    rb = mul(ra, rd)
    ta = [D(x) for x in at_]
    tb = [p + q for p, q in zip([D(as_) * x for x in app(ra, [D(x) for x in dt])], ta)]
    sa, sb = D(as_), D(as_) * D(ds)
    doubles = lambda m: [[float(x) for x in row] for row in m]
    ra, rb, ta, tb, sa, sb = doubles(ra), doubles(rb), [float(x) for x in ta], [float(x) for x in tb], float(sa), float(sb)
    p = [float(x) for x in at]
    ea = [[F(x) * F(sa) for x in row] for row in ra]
    eb = [[F(x) * F(sb) for x in row] for row in rb]
    back = inverse(ea)
    x = app(back, [F(u) - F(v) for u, v in zip(p, ta)])
    there = [u + F(v) for u, v in zip(app(eb, x), tb)]
    shift = app(back, [u - F(v) for u, v in zip(there, p)])
    length = sum(v * v for v in shift)
    length = (D(length.numerator) / D(length.denominator)).sqrt()
    side = lambda r, t, s: {"r": [[bits(x) for x in row] for row in r], "t": [bits(x) for x in t], "s": bits(s)}
    rigid = as_ == "1" and ds == "1"
    return {"name": name, "a": side(ra, ta, sa), "b": side(rb, tb, sb), "at": [bits(x) for x in p],
            "translation": [bits(x) for x in shift], "length": bits(length), "angle": bits(D(dn)),
            "axis": [bits(x) for x in axis] if D(dn) > D("1e-15") else None,
            "scale_ratio": None if rigid else bits(F(sb) / F(sa))}


def cases():
    unit = ((0, 0, 1), "0", ("0", "0", "0"), "1")
    far = ((1, -2, 3), "2.5", ("0.7", "-0.3", "0.45"), "1")
    none = ("0", "0", "0")
    turn = lambda deg: str(PI * D(deg) / 180)
    o, p = ("0", "0", "0"), ("1", "0", "0")
    return [
        case("identity", unit, unit, o),
        case("translation", unit, ((0, 0, 1), "0", ("0.001", "-0.002", "0.0005"), "1"), o),
        case("micro_rotation_origin", unit, ((0, 0, 1), "1e-6", none, "1"), o),
        case("micro_rotation_at_1m", unit, ((0, 0, 1), "1e-6", none, "1"), p),
        case("quarter", unit, ((1, 0, 0), turn("90"), none, "1"), ("0", "0.25", "0")),
        case("nearly_half", unit, ((1, 1, 0), turn("179.9"), ("0", "0", "0.01"), "1"), p),
        case("scale", unit, ((0, 0, 1), "0", none, "1.00001"), p),
        case("placed_micro", far, ((2, 1, -1), "1e-6", ("1e-5", "0", "-2e-5"), "1"), ("0.5", "0.1", "0.2")),
        case("placed_quarter", far, ((0, 1, 0), turn("90"), ("0.1", "0.2", "0"), "1"), ("0.5", "0.1", "0.2")),
        case("placed_nearly_half", far, ((-1, 2, 2), turn("179.9"), none, "1"), ("0.5", "0.1", "0.2")),
        case("placed_scale", ((1, -2, 3), "2.5", ("0.7", "-0.3", "0.45"), "2"),
             ((1, 0, 0), "0.25", ("0.01", "0", "0"), "1.00001"), ("0.5", "0.1", "0.2")),
    ]


if __name__ == "__main__":
    text = json.dumps({"cases": cases()}, indent=1) + "\n"
    if "--check" in sys.argv:
        sys.exit(0 if OUT.read_text() == text else "cmp-pairs.json is stale")
    OUT.write_text(text)
