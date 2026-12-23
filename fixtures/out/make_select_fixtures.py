#!/usr/bin/env python3
"""Tagged points for KRN.OUT.SEL (AC-1), CC-BY-4.0.

Writes `sel-tagged-v1/points.tsv`: 3000 seeded points `x y z tag`, 1000 with each of the tags 1 (probe),
2 (section) and 3 (surface), in a seeded order. The expected index set of a tag is the list of the lines
that end with it: the tag of a point stands beside it, so there is nothing to compute.

Run: python3 fixtures/out/make_select_fixtures.py [--check]
"""

import random
import sys
from pathlib import Path

PATH = Path(__file__).resolve().parent / "sel-tagged-v1" / "points.tsv"


def build() -> str:
    rng = random.Random(20261222)
    tags = [1 + i % 3 for i in range(3000)]
    rng.shuffle(tags)
    rows = ("\t".join(repr(round(rng.uniform(-0.2, 0.2), 6)) for _ in range(3)) + f"\t{t}" for t in tags)
    return "\n".join(rows) + "\n"


if __name__ == "__main__":
    text = build()
    if "--check" in sys.argv:
        same = PATH.exists() and PATH.read_text(encoding="utf-8") == text
        print("sel-tagged-v1 matches" if same else "sel-tagged-v1 differs")
        sys.exit(0 if same else 1)
    PATH.parent.mkdir(exist_ok=True)
    PATH.write_text(text, encoding="utf-8")
