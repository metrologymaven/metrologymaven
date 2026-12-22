#!/usr/bin/env python3
"""Reference values for unc.op.linear@1.0.0 (UNC.MODEL.CONTRIB.LIN), and two budgets. CC-BY-4.0.

    python fixtures/unc/model/contrib/make_linear_cases.py [--check]

Written from the spec card, without the Rust code. Every value is computed with rational numbers from the
exact values of the binary inputs. linear_cases.json has:

- cases: factors and values with the exact sum, rounded to the nearest double, and the sum of the sizes of the
  terms, rounded up. The crate has to be within 2.001 * 2^-53 of the latter.
- budgets: the combined variance of a sum with standard uncertainties and correlations, as a decimal with 40
  digits of its square root. Standard library only.
"""

import json
import random
import struct
import sys
from decimal import Decimal, localcontext
from fractions import Fraction
from pathlib import Path

PATH = Path(__file__).resolve().parent / "linear_cases.json"
SEED = 0x4C494E  # "LIN"


def bits(x):
    return struct.pack(">d", x).hex()


def nearest(q):
    return q.numerator / q.denominator  # Python rounds this division correctly.


def up(q):
    x = nearest(q)
    return x if Fraction(x) >= q else struct.unpack(">d", (struct.unpack(">Q", struct.pack(">d", x))[0] + 1).to_bytes(8, "big"))[0]


def case(name, c, x):
    terms = [Fraction(a) * Fraction(b) for a, b in zip(c, x)]
    return {"name": name, "c": [bits(a) for a in c], "x": [bits(b) for b in x], "y": bits(nearest(sum(terms)) + 0.0),
            "size": bits(up(sum(map(abs, terms))))}


def cases():
    rng = random.Random(SEED)
    out = [
        case("one term", [1.0], [0.025]),
        case("value and deviation", [1.0, -1.0], [0.025, 2.3e-6]),
        case("temperature", [1.0, -2.3e-6], [0.2, 1.5]),
        case("all cancel", [1.0, 1.0, -2.0], [0.1, 0.1, 0.1]),
        case("small rest", [1.0, 1.0, 1.0], [1e16, 1.0, -1e16]),
        case("order does not hide", [1.0] * 4, [1.0, 1e100, 1.0, -1e100]),
        case("zero values", [1.0, -3.0], [0.0, -0.0]),
        case("64 terms", [(-1.0) ** i * (i + 1) for i in range(64)], [1.0 / (i + 1) for i in range(64)]),
    ]
    for i in range(60):
        n = rng.randint(1, 64)
        c = [rng.uniform(-1, 1) * 10.0 ** rng.randint(-6, 6) or 1.0 for _ in range(n)]
        x = [rng.uniform(-1, 1) * 10.0 ** rng.randint(-9, 2) for _ in range(n)]
        out.append(case(f"seeded {i}", c, x))
    return out


def budget(name, c, u, rho):
    n = len(c)
    w = [Fraction(a) * Fraction(b) for a, b in zip(c, u)]
    r = [[Fraction(1) if i == j else Fraction(rho.get((min(i, j), max(i, j)), 0.0)) for j in range(n)] for i in range(n)]
    v = sum(w[i] * w[j] * r[i][j] for i in range(n) for j in range(n))
    with localcontext() as context:
        context.prec = 60
        root = (Decimal(v.numerator) / Decimal(v.denominator)).sqrt()
        context.prec = 40
        root = +root
    return {"name": name, "c": [bits(a) for a in c], "u": [bits(a) for a in u],
            "rho": [[i, j, bits(x)] for (i, j), x in sorted(rho.items())], "u_c": format(root, "e")}


def budgets():
    return [
        # A diameter: indication, probe, form and temperature. In m, m, m and K.
        budget("diameter", [1.0, 2.0, 1.0, -2.875e-7], [4e-7, 1.5e-7, 2.5e-7, 0.3], {}),
        # The same probe in two diameters whose difference is reported: most of it cancels.
        budget("difference", [1.0, -1.0], [3e-7, 4e-7], {(0, 1): 0.9}),
        budget("sum", [1.0, 1.0], [3e-7, 4e-7], {(0, 1): 0.9}),
    ]


def main():
    data = json.dumps({"cases": cases(), "budgets": budgets()}, indent=1) + "\n"
    if "--check" in sys.argv[1:]:
        fresh = PATH.is_file() and PATH.read_text() == data
        print("ok" if fresh else f"stale: {PATH.name}")
        return int(not fresh)
    PATH.write_text(data)
    print("written")
    return 0


if __name__ == "__main__":
    sys.exit(main())
