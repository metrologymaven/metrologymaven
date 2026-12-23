#!/usr/bin/env python3
"""Reference values for unc.op.product@1.0.0 (UNC.MODEL.CONTRIB.PROD). CC-BY-4.0.

    python fixtures/unc/model/contrib/make_product_cases.py [--check]

Written from the spec card, without the Rust code. Every value is computed with rational numbers from the
exact values of the binary inputs. Each case has a factor, values and powers, the exact product and its partial
derivatives, rounded to the nearest double. Standard library only.
"""

import json
import random
import struct
import sys
from fractions import Fraction
from pathlib import Path

PATH = Path(__file__).resolve().parent / "product_cases.json"
SEED = 0x50524F44  # "PROD"


def bits(x):
    return struct.pack(">d", x).hex()


def nearest(q):
    return q.numerator / q.denominator + 0.0  # Python rounds this division correctly.


def product(f, x, p):
    y = Fraction(f)
    for a, b in zip(x, p):
        y *= Fraction(a) ** b
    return y


def case(name, f, x, p):
    slopes = []
    for i, power in enumerate(p):
        less = [b - (i == j) for j, b in enumerate(p)]
        slopes.append(power * product(f, x, less))
    return {"name": name, "f": bits(f), "x": [bits(a) for a in x], "p": [str(b) for b in p],
            "y": bits(nearest(product(f, x, p))), "d": [bits(nearest(s)) for s in slopes]}


def cases():
    rng = random.Random(SEED)
    out = [
        case("one value", 1.0, [0.025], [1]),
        case("expansion", 1.0, [0.1, 1.15e-5, 2.0], [1, 1, 1]),
        case("ratio", 1.0, [0.0251, 0.025], [1, -1]),
        case("reciprocal", 3.0, [7.0], [-1]),
        case("square", 1.0, [-0.003], [2]),
        case("a zero above the line", 2.0, [0.0, 3.0], [1, 1]),
        case("a zero squared", 2.0, [0.0, 3.0], [2, -1]),
        case("two zeros", 1.0, [0.0, 0.0], [1, 1]),
        case("16 values", -1.0, [1.0 + i / 7 for i in range(16)], [(-1) ** i * (i % 4 + 1) for i in range(16)]),
        case("large over large", 1.0, [1e100, 1e99], [2, -2]),
    ]
    for i in range(60):
        n = rng.randint(1, 16)
        x = [(rng.uniform(0.1, 1) * rng.choice([-1, 1])) * 10.0 ** rng.randint(-3, 3) for _ in range(n)]
        p = [rng.choice([-4, -3, -2, -1, 1, 2, 3, 4]) for _ in range(n)]
        out.append(case(f"seeded {i}", rng.uniform(0.1, 10), x, p))
    return out


def main():
    data = json.dumps({"cases": cases()}, indent=1) + "\n"
    if "--check" in sys.argv[1:]:
        fresh = PATH.is_file() and PATH.read_text() == data
        print("ok" if fresh else f"stale: {PATH.name}")
        return int(not fresh)
    PATH.write_text(data)
    print("written")
    return 0


if __name__ == "__main__":
    sys.exit(main())
