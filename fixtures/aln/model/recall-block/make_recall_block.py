#!/usr/bin/env python3
"""Generator of the ALN.MODEL.LIB fixture recall-block (CC-BY-4.0 project data).

A block of 200 x 100 x 50 mm is meshed with 50 x 50 x 25 cells, 20,000 triangles. Run 1 has it where it
was made; in run 2 it is turned by 5 degrees about Z and then shifted by (10, -5, 2) mm. A 3-2-1 needs
three planes only, so block.json holds 24 mesh vertices of each of the faces `top` (z = 50 mm), `side`
(y = 0) and `end` (x = 0), drawn with seed 2, for both runs, with the eight corners of both. A test fits
the planes to the vertices. Lengths are metres.

Stdlib only. Run:  python fixtures/aln/model/recall-block/make_recall_block.py [--check]
"""

import json
import math
import random
import sys
from pathlib import Path

OUT = Path(__file__).resolve().parent / "block.json"
SIZE = (0.2, 0.1, 0.05)
CELLS = (50, 50, 25)
SHIFT = (0.010, -0.005, 0.002)
FACES = {"top": (2, 1), "side": (1, 0), "end": (0, 0)}  # axis, 1 on the far side


def moved(p):
    s, c = math.sin(math.radians(5)), math.cos(math.radians(5))
    return [c * p[0] - s * p[1] + SHIFT[0], s * p[0] + c * p[1] + SHIFT[1], p[2] + SHIFT[2]]


def face(axis, far):
    u, v = [k for k in range(3) if k != axis]
    out = []
    for i in range(CELLS[u] + 1):
        for j in range(CELLS[v] + 1):
            p = [0.0, 0.0, 0.0]
            p[axis] = far * SIZE[axis]
            p[u], p[v] = SIZE[u] * i / CELLS[u], SIZE[v] * j / CELLS[v]
            out.append(p)
    return out


def main():
    assert 4 * sum(CELLS[a] * CELLS[b] for a, b in ((0, 1), (1, 2), (0, 2))) == 20_000
    rng = random.Random(2)
    first = {name: rng.sample(face(*where), 24) for name, where in FACES.items()}
    corners = [[x * SIZE[0], y * SIZE[1], z * SIZE[2]] for x in (0, 1) for y in (0, 1) for z in (0, 1)]
    runs = [
        {"faces": first, "corners": corners},
        {"faces": {k: [moved(p) for p in v] for k, v in first.items()}, "corners": [moved(p) for p in corners]},
    ]
    made = json.dumps({"runs": runs}, indent=1) + "\n"
    if "--check" in sys.argv:
        sys.exit(0 if OUT.read_text() == made else "block.json differs")
    OUT.write_text(made)


if __name__ == "__main__":
    main()
