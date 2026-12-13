#!/usr/bin/env python3
"""Reference data for GDT.FORM.CYL (cylindricity), stdlib only. Writes `cyl_known_mz.json`.

Each case is a cylinder zone of known width from `fixtures/fit/make_mz_cyl_fixtures.py`, which says
why the width is known: six contacts on its two cylinders that are a strict local minimum, proven in
exact rational arithmetic, and filler points strictly inside that follow a surface with lobing, taper
and bending, so that no other axis does as well.

- `shaft`: 2,000 points, radius 10 mm, 40 mm long, 5 um wide, all the way round.
- `half_shell`: 200 points on half the circumference, radius 25 mm, 20 mm long, 12 um wide.

With `--check` the file is rebuilt in memory and compared with the committed one. All data is
synthetic; CC0.
"""

import json
import sys
from fractions import Fraction as F
from pathlib import Path

HERE = Path(__file__).resolve().parent
OUT = HERE / "cyl_known_mz.json"
SEED = 0xC71D
sys.path.insert(0, str(HERE.parents[1] / "fit"))

import make_mz_cyl_fixtures as mz  # noqa: E402

ORIGIN = (F(1, 8), F(-1, 4), F(3, 16))


def case(name, count, radius, half_length, width, arc, seed):
    rng = mz.Lcg(seed)
    local = []
    for side, (c, s), t in mz.contacts(rng, arc):
        r = radius + side * width / 2
        local.append((side, r * c, r * s, half_length * t))
    for _ in range(count - 6):
        (c, s), t = mz.direction(arc * rng.unit()), rng.signed()
        r = radius + width / 2 * F(9, 10) * mz.SHAPES["mixed"](c, s, t, rng.signed())
        local.append((0, r * c, r * s, half_length * t))
    # Spread the contacts through the set, so that no test passes by looking at the first points.
    order = sorted(range(count), key=lambda i: (i * 7919 + 13) % 10007)
    return {
        "axis": [float(v) for v in mz.TILTED[2]],
        "inner_contacts": [k for k, i in enumerate(order) if local[i][0] < 0],
        "name": name,
        "outer_contacts": [k for k, i in enumerate(order) if local[i][0] > 0],
        "point_on_axis": [float(v) for v in mz.place(mz.TILTED, ORIGIN, F(0), F(0), F(0))],
        "points": [[float(v) for v in mz.place(mz.TILTED, ORIGIN, *local[i][1:])] for i in order],
        "radius_m": float(radius),
        "width_m": float(width),
    }


def build():
    mm, um = F(1, 1000), F(1, 1_000_000)
    doc = {
        "cases": [
            case("shaft", 2000, 10 * mm, 20 * mm, 5 * um, F(1), SEED),
            case("half_shell", 200, 25 * mm, 10 * mm, 12 * um, F(1, 2), SEED + 1),
        ],
        "license": "CC0-1.0",
        "schema": "fid-gdt-form-cyl-fixture/1",
        "seed": SEED,
    }
    text = json.dumps(doc, sort_keys=True, separators=(",", ":"))
    return (text.replace('{"axis', '\n{"axis').replace("],[", "],\n[") + "\n").encode("ascii")


def main():
    data = build()
    if "--check" not in sys.argv[1:]:
        OUT.write_bytes(data)
    elif not OUT.exists() or OUT.read_bytes().replace(b"\r\n", b"\n") != data:
        sys.exit(f"stale: {OUT.name}; run {Path(__file__).name}")
    print(f"ok: {OUT.name}")


if __name__ == "__main__":
    main()
