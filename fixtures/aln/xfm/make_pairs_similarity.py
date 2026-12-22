#!/usr/bin/env python3
"""Generator of the ALN.XFM.SCALE fixture pairs-similarity (CC-BY-4.0 project data).

Point pairs under known similarity transforms, reference = s R measured + t, with s in {0.5, 0.999988, 1,
1.000012, 2} and 4 to 1,000 points within 1 m of the origin, drawn with seed 11. The rotation comes from
an integer quaternion, so R is rational and every target is one correctly rounded division.

Stdlib only. Run:  python fixtures/aln/xfm/make_pairs_similarity.py [--check]
"""

import json
import random
import sys
from fractions import Fraction as F
from pathlib import Path

OUT = Path(__file__).resolve().parent / "pairs-similarity.json"
CASES = [("0.5", 4), ("0.999988", 10), ("1", 40), ("1.000012", 200), ("2", 1000)]


def rotation(rng):
    w, x, y, z = (rng.randint(-9, 9) or 1 for _ in range(4))
    n = w * w + x * x + y * y + z * z
    return [
        [F(w * w + x * x - y * y - z * z, n), F(2 * (x * y - w * z), n), F(2 * (x * z + w * y), n)],
        [F(2 * (x * y + w * z), n), F(w * w - x * x + y * y - z * z, n), F(2 * (y * z - w * x), n)],
        [F(2 * (x * z - w * y), n), F(2 * (y * z + w * x), n), F(w * w - x * x - y * y + z * z, n)],
    ]


def main():
    rng = random.Random(11)
    cases = []
    for scale, count in CASES:
        r, s = rotation(rng), F(scale)
        t = [F(rng.randint(-1000, 1000), 1000) for _ in range(3)]
        measured = [[F(rng.randint(-10000, 10000), 10000) for _ in range(3)] for _ in range(count)]
        reference = [[s * sum(a * b for a, b in zip(row, p)) + d for row, d in zip(r, t)] for p in measured]
        floats = lambda rows: [[float(x) for x in row] for row in rows]
        cases.append(
            {
                "scale": float(s),
                "r": floats(r),
                "t": [float(x) for x in t],
                "measured": floats(measured),
                "reference": floats(reference),
            }
        )
    made = json.dumps({"cases": cases}, separators=(",", ":")).replace('{"scale"', '\n{"scale"') + "\n"
    if "--check" in sys.argv:
        sys.exit(0 if OUT.read_text() == made else "pairs-similarity.json differs")
    OUT.write_text(made)


if __name__ == "__main__":
    main()
