#!/usr/bin/env python3
"""Generator of the ALN.DATUM.ELEM.LEVELS fixtures (CC0 project data).

Each file holds pairs of a measured and a nominal feature with a priority. The part was displaced by the
inverse of `pose`: 2 mm along (2, -1, 2)/3 and 1 degree about (1, 2, 2)/3, so the alignment that maps the
measured features onto the nominal ones is `pose`. A plane is [point, normal], a cylinder [point, axis], a
sphere and a point [centre]. Lengths are metres.

- plane_cyl_point.json: the plane z = 0.05, the cylinder along its normal through (0.03, 0.02) and the point
  (0.15, 0.02, 0.05), as priorities 1, 2, 3. `noisy` has the same with 10 um of noise on every location and
  0.1 mrad on every direction (seed 13).
- two_planes_sphere.json: the planes z = 0 and y = 0 at priority 1, a sphere at priority 2.
- parallel_planes.json: the planes z = 0 and z = 0.05 at priorities 1 and 2.

Stdlib only. Run:  python fixtures/aln/datum/elem/make_elements.py [--check]
"""

import json
import math
import random
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent


def pose():
    u, a = [1 / 3, 2 / 3, 2 / 3], math.radians(1)
    s, k = math.sin(a), 2 * math.sin(a / 2) ** 2
    x, y, z = u
    r = [
        [1 - k * (y * y + z * z), k * x * y - s * z, k * x * z + s * y],
        [k * x * y + s * z, 1 - k * (x * x + z * z), k * y * z - s * x],
        [k * x * z - s * y, k * y * z + s * x, 1 - k * (x * x + y * y)],
    ]
    return r, [0.002 * v for v in (2 / 3, -1 / 3, 2 / 3)]


R, T = pose()


def back(p, shift):
    q = [a - b for a, b in zip(p, shift)]
    return [math.fsum(R[i][k] * q[i] for i in range(3)) for k in range(3)]


def displaced(kind, feature, rng=None):
    out = [back(feature[0], T)] + [back(d, [0, 0, 0]) for d in feature[1:]]
    if rng:
        out[0] = [x + rng.gauss(0, 1e-5) for x in out[0]]
        for d in out[1:]:
            d[:] = [x + rng.gauss(0, 1e-4) for x in d]
            size = math.sqrt(math.fsum(x * x for x in d))
            d[:] = [x / size for x in d]
    return out


def case(features, rng=None):
    return [
        {"type": kind, "priority": level, "nominal": f, "measured": displaced(kind, f, rng)}
        for kind, level, f in features
    ]


def main():
    part = [
        ("plane", 1, [[0.1, 0.05, 0.05], [0.0, 0.0, 1.0]]),
        ("cylinder", 2, [[0.03, 0.02, 0.01], [0.0, 0.0, 1.0]]),
        ("point", 3, [[0.15, 0.02, 0.05]]),
    ]
    files = {
        "plane_cyl_point.json": {"pairs": case(part), "noisy": case(part, random.Random(13))},
        "two_planes_sphere.json": {
            "pairs": case(
                [
                    ("plane", 1, [[0.05, 0.05, 0.0], [0.0, 0.0, 1.0]]),
                    ("plane", 1, [[0.05, 0.0, 0.05], [0.0, 1.0, 0.0]]),
                    ("sphere", 2, [[0.08, 0.03, 0.02]]),
                ]
            )
        },
        "parallel_planes.json": {
            "pairs": case(
                [("plane", 1, [[0.05, 0.05, 0.0], [0.0, 0.0, 1.0]]), ("plane", 2, [[0.05, 0.05, 0.05], [0.0, 0.0, 1.0]])]
            )
        },
    }
    for name, doc in files.items():
        made = json.dumps({"pose": {"r": R, "t": T}, **doc}, indent=1) + "\n"
        path = HERE / name
        if "--check" not in sys.argv:
            path.write_text(made)
        elif path.read_text() != made:
            sys.exit(f"{name} differs")


if __name__ == "__main__":
    main()
