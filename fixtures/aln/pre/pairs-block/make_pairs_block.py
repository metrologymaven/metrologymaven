#!/usr/bin/env python3
"""Pairs for spec node ALN.PRE.PAIRS (project-generated, CC-BY-4.0, seed 3): writes pairs.json.

A block of 200 x 100 x 50 mm is moved by a known transform: 30 degrees about (1, 1, 1), then
(100, -50, 20) mm. The measured points are moved corners, the reference points the corners themselves, so
the expected alignment is the inverse of the move. `exact` has four pairs, `noisy` the same four with
0.1 mm of Gaussian noise on the measured side. All numbers are metres. Nothing here runs the Rust code.

  python fixtures/aln/pre/pairs-block/make_pairs_block.py [--check]
"""
import json
import random
import sys
from fractions import Fraction
from pathlib import Path

OUT = Path(__file__).resolve().with_name("pairs.json")
ROOT3 = Fraction(1732050807568877293527446341505872366943, 10 ** 39)
CORNERS = [[Fraction(x, 1000), Fraction(y, 1000), Fraction(z, 1000)] for x in (0, 200) for y in (0, 100) for z in (0, 50)]
SHIFT = [Fraction(1, 10), Fraction(-1, 20), Fraction(1, 50)]


def rotation():
    """30 degrees about (1, 1, 1): every entry is c + (1 - c)/3 or (1 - c)/3 -+ s/sqrt(3)."""
    c, s = ROOT3 / 2, Fraction(1, 2)
    third = (1 - c) / 3
    plus, minus = third + s / ROOT3, third - s / ROOT3
    return [[c + third, minus, plus], [plus, c + third, minus], [minus, plus, c + third]]


def main():
    r = rotation()
    moved = [[sum(r[i][k] * p[k] for k in range(3)) + SHIFT[i] for i in range(3)] for p in CORNERS]
    rng = random.Random(3)
    pick = [0, 3, 5, 6]
    floats = lambda p: [float(x) for x in p]
    pairs = lambda side: [{"measured": side[i], "reference": floats(CORNERS[i])} for i in pick]
    noisy = {i: [float(x) + rng.gauss(0, 1e-4) for x in moved[i]] for i in pick}
    doc = {"corners": [floats(p) for p in CORNERS], "moved": [floats(p) for p in moved],
           "exact": pairs([floats(p) for p in moved]), "noisy": pairs(noisy)}
    text = json.dumps(doc, indent=1) + "\n"
    if "--check" in sys.argv:
        sys.exit(0 if OUT.read_text() == text else "pairs.json is stale")
    OUT.write_text(text)


main()
