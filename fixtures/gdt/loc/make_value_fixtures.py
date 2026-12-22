#!/usr/bin/env python3
"""Independent references for GDT.LOC.LRES, GDT.LOC.ORIENT.ZONE and GDT.LOC.POS.RFS, stdlib only.

Writes four files next to this script. Every expected value follows from the generating geometry
or from a search that shares nothing with the Rust code:

- `lres_rotated_drf.json`: a frame turned 30 degrees about z and a hole centre at (0.02, -0.01, 0)
  mm from its nominal along the axes of the frame.
- `orient_plane_tilted.json`: a plane tilted 0.0002 rad about x over 50 mm. The spread along z is
  `50 mm * sin(0.0002)`. The part also stands at a 3-4-5 angle, which must not matter. The
  `turned` cases are scattered faces square to the only datum: their least width over the free
  rotation is the least over all pairs of points of the width across that pair, since the
  narrowest slab touches two points on one side.
- `orient_axis_bowed.json`: points of a bowed axis. Seen along the datum axis three of them lie on
  a known circle, none in a half of it, and the others inside.
- `pos_hole_offset.json`: an axis with a known offset and tilt, a centre point, and axes that one
  datum plane lets move along one line, whose least zone is found by a ternary search in 40 digits
  (the greatest distance to a moving line is convex).

`--check` compares with the committed files byte for byte. Invented geometry, metres, CC0.
"""

import json
import random
import struct
import sys
from decimal import Decimal as D
from decimal import getcontext
from pathlib import Path

getcontext().prec = 45
HERE = Path(__file__).resolve().parent
MM = D("0.001")


def hx(x):
    return "0x" + struct.pack(">d", float(x) + 0.0).hex()


def v3(p):
    return [hx(c) for c in p]


def sincos(x):
    term, s, k = x, D(0), 1
    while abs(term) > D(10) ** -50:
        s += term
        term = -term * x * x / ((k + 1) * (k + 2))
        k += 2
    return s, (1 - s * s).sqrt()


def dot(a, b):
    return sum((x * y for x, y in zip(a, b)), D(0))


def add(a, b, t=D(1)):
    return [x + t * y for x, y in zip(a, b)]


def unit(v):
    n = dot(v, v).sqrt()
    return [x / n for x in v]


IDENTITY = ([D(0)] * 3, [[D(1), D(0), D(0)], [D(0), D(1), D(0)], [D(0), D(0), D(1)]])
# x and y of the part turned by the 3-4-5 angle, and the part somewhere on the table.
TURNED = (
    [D("0.5"), D("-0.25"), D("0.125")],
    [[D("0.6"), D("0.8"), D(0)], [D("-0.8"), D("0.6"), D(0)], [D(0), D(0), D(1)]],
)


def to_world(frame, p):
    origin, axes = frame
    out = origin
    for c, a in zip(p, axes):
        out = add(out, a, c)
    return out


def frame_json(frame, free):
    return {"origin": v3(frame[0]), "axes": [v3(a) for a in frame[1]], "free": free}


def lres():
    s, c = D("0.5"), D("0.75").sqrt()
    frame = ([D("0.1"), D("0.2"), D("0.3")], [[c, s, D(0)], [-s, c, D(0)], [D(0), D(0), D(1)]])
    want = [D("0.02") * MM, D("-0.01") * MM, D(0)]
    nominal = to_world(frame, [D("0.03"), D("0.04"), D(0)])
    return {
        "about": "GDT.LOC.LRES AC-1: hole centre off its nominal in a frame turned 30 degrees (make_value_fixtures.py). CC0.",
        "drf": frame_json(frame, []),
        "actual": v3(add(nominal, [dot([a[k] for a in frame[1]], want) for k in range(3)])),
        "nominal": v3(nominal),
        "dev_drf": v3(want),
    }


def least_width(points):
    """The least width of points in the plane, over all pairs."""
    best = None
    for i, p in enumerate(points):
        for q in points[:i]:
            n = unit([p[1] - q[1], q[0] - p[0]])
            h = [dot(n, r) for r in points]
            w = max(h) - min(h)
            best = w if best is None else min(best, w)
    return best


def plane():
    s, c = sincos(D("0.0002"))
    grid = [(D(x) * MM * 10, D(y) * MM * 10) for x in range(4) for y in range(6)]
    face = [[x, y * c, y * s] for x, y in grid]
    cases = []
    for name, frame in (("identity", IDENTITY), ("turned_part", TURNED)):
        cases.append({
            "name": name,
            "drf": frame_json(frame, []),
            "direction": v3([D(0), D(0), D(1)]),
            "points": [v3(to_world(frame, p)) for p in face],
            "value_m": hx(50 * MM * s),
        })
    rng = random.Random(20261222)
    for k in range(6):
        # A face 40 x 20 mm at some angle about z, with 5 um of scatter across it.
        sa, ca = sincos(D(rng.randrange(-14000, 14000)) / 10000)
        pts = []
        for _ in range(14 + 3 * k):
            u = D(rng.randrange(0, 40000)) * MM / 1000
            z = D(rng.randrange(0, 20000)) * MM / 1000
            e = D(rng.randrange(-5000, 5000)) * MM / 1000000
            pts.append([float(u * ca - e * sa), float(u * sa + e * ca), float(z)])
        exact = [[D(x) for x in p] for p in pts]
        cases.append({
            "name": f"free_rotation_{k}",
            "drf": frame_json(IDENTITY, ["tx", "ty", "rz"]),
            "direction": v3([D(0), D(1), D(0)]),
            "points": [v3(p) for p in pts],
            "value_m": hx(least_width([p[:2] for p in exact])),
        })
    return {"about": "GDT.LOC.ORIENT.ZONE AC-1, AC-3, AC-4 (make_value_fixtures.py). CC0.", "cases": cases}


def bowed():
    # On a circle of radius 0.013 mm about (0.004, -0.007) mm at 0, 112.6 and 247.4 degrees
    # (5-12-13 triangles), the others within it.
    centre = [D("0.004"), D("-0.007")]
    seen = [("0.013", "0"), ("0.004", "0.006"), ("-0.005", "0.012"), ("0.001", "-0.002"), ("-0.005", "-0.012")]
    points = [[(centre[0] + D(x)) * MM, (centre[1] + D(y)) * MM, 5 * i * MM] for i, (x, y) in enumerate(seen)]
    return {
        "about": "GDT.LOC.ORIENT.ZONE AC-2: a bowed axis inside a known circle (make_value_fixtures.py). CC0.",
        "drf": frame_json(TURNED, []),
        "direction": v3([D(0), D(0), D(1)]),
        "points": [v3(to_world(TURNED, p)) for p in points],
        "value_m": hx(D("0.026") * MM),
    }


def ends(a, b):
    """The derived axis between two ends: middle, direction and length."""
    d = add(b, a, D(-1))
    return add(a, d, D("0.5")), unit(d), dot(d, d).sqrt()


def one_line(points, u):
    """The least greatest distance of points in a plane from a point that moves along u."""

    def far(t):
        return max(dot(add(p, u, -t), add(p, u, -t)) for p in points)

    lo, hi = D(-1), D(1)
    for _ in range(260):
        a, b = lo + (hi - lo) / 3, hi - (hi - lo) / 3
        if far(a) <= far(b):
            hi = b
        else:
            lo = a
    return 2 * far((lo + hi) / 2).sqrt()


def position():
    hole = [30 * MM, 20 * MM, D(0)]
    up = [D(0), D(0), D(1)]
    cases = []

    def case(name, frame, free, low, high, value, driving, deviation, angle):
        mid, d, length = ends(to_world(frame, add(hole, low)), to_world(frame, add(hole, high)))
        cases.append({
            "name": name,
            "drf": frame_json(frame, free),
            "true_point": v3(hole),
            "true_direction": v3(up),
            "axis": {"point": v3(mid), "direction": v3(d), "extent": hx(length)},
            "value_m": hx(value),
            "driving_index": driving,
            "deviation": v3(deviation),
            "direction_rad": None if angle is None else hx(angle),
        })

    x, y, h = D("0.03") * MM, D("0.04") * MM, 16 * MM
    for name, frame in (("offset", IDENTITY), ("offset_turned_part", TURNED)):
        # Both ends are as far away; which one drives is decided by rounding.
        case(name, frame, [], [x, y, 2 * MM], [x, y, 2 * MM + h], D("0.1") * MM, None, [x, y, D(0)], D(0))
    top = D("0.06") * MM
    # atan(t) = t - t^3 / 3 + t^5 / 5, with t = 0.06 / 16.
    t = top / h
    angle = t - t**3 / 3 + t**5 / 5 - t**7 / 7
    low, high = [D(0)] * 3, [top, D(0), h]
    case("tilted", IDENTITY, [], low, high, D("0.12") * MM, 1, [top / 2, D(0), D(0)], angle)
    # Datum A alone: the zone goes to the middle of the two ends.
    case("datum_a_only", IDENTITY, ["tx", "ty", "rz"], low, high, top, None, [top / 2, D(0), D(0)], angle)
    rng = random.Random(7)
    for k in range(8):
        p, q = ([D(rng.randrange(-90, 90)) / 1000 * MM for _ in range(2)] for _ in range(2))
        free, u = (["tx"], [D(1), D(0)]) if k % 2 else (["ty"], [D(0), D(1)])
        case(f"one_free_{k}", IDENTITY, free, p + [D(0)], q + [h], one_line([p, q], u), None,
             [(p[0] + q[0]) / 2, (p[1] + q[1]) / 2, D(0)], None)
    centre = [D("0.02") * MM, D("0.03") * MM, D("0.06") * MM]
    ball = {
        "drf": frame_json(TURNED, []),
        "true_point": v3(hole),
        "centre": v3(to_world(TURNED, add(hole, centre))),
        "value_m": hx(D("0.14") * MM),
        "deviation": v3(centre),
    }
    return {
        "about": "GDT.LOC.POS.RFS AC-1 to AC-4 (make_value_fixtures.py). CC0.",
        "cases": cases,
        "centre": ball,
    }


def main():
    files = {
        "lres_rotated_drf.json": lres(),
        "orient_plane_tilted.json": plane(),
        "orient_axis_bowed.json": bowed(),
        "pos_hole_offset.json": position(),
    }
    stale = []
    for name, doc in files.items():
        text = json.dumps(doc, indent=1, sort_keys=True) + "\n"
        path = HERE / name
        if "--check" in sys.argv[1:]:
            if not path.exists() or path.read_text() != text:
                stale.append(name)
        else:
            path.write_text(text)
    if stale:
        sys.exit("stale: " + ", ".join(stale))


if __name__ == "__main__":
    main()
