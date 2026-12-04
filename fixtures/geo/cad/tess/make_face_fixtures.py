#!/usr/bin/env python3
"""GEO.CAD.TESS.FACE fixtures (independent Python reference, CC-BY-4.0).

Writes, next to this script:
  stretched_patch.json  one open face: a bicubic B-spline patch 40 x 40 mm whose parameter
                        domain is [0, 1000] x [0, 1] (a 1:1000 parametrisation aspect), a dome
                        of height 4 mm on every boundary row plus seeded interior control-point
                        offsets (SplitMix64, seed 17), bounded by its four boundary iso-curves
                        with imported line pcurves (AC-3)
  bowtie_loop.json      one planar face whose single loop of four line edges crosses itself
                        (a bow tie) (AC-4)
  face_expected.json    the hand-labelled expectations the tests read: per face of the
                        analytic set (fixtures/geo/cad/tess/analytic_set, written by
                        make_tess_fixtures.py) whether the spec's rules let it be meshed, the
                        washer's hole circles (AC-2), the AC-3 angle bound and the AC-4 reason

Run:  python fixtures/geo/cad/tess/make_face_fixtures.py          (writes everything)
      python fixtures/geo/cad/tess/make_face_fixtures.py --check  (fails if anything is stale)

Stdlib only; never runs the Rust code. Every number written is either a binary64 computed
here by explicit loops of + - * / on exact inputs (so CPython's IEEE arithmetic gives the same
bits on every platform; no libm function is called) or a hand-written constant.

The expectations are labelled from the spec, not computed by a mesher:
- A face is meshable when GEO.CAD.TOPO.TRIM can decide it. Its module documentation says a
  doubly periodic face with a seam is undecidable (`DoublyPeriodicSeam`), so the analytic
  set's torus (one loop of a u and a v seam circle, each used twice) must fail with
  `FaceFailed { reason: Trim }`. The plate whose hole circle lies 1e-6 m above its plane
  (written for GEO.CAD.TOPO.TESS.EDGE's gap report) has a hole edge that GEO.CAD.TOPO.PCURVE
  cannot invert within its 1e-8 m tolerance (`PcurveFailed`), so TRIM cannot decide it and it
  must fail the same way. Every other face (planes, the washer's cylinders, the sphere) must
  be meshed. These two faces are the AC-1 gap the leaf records under Open questions.
- AC-2: the washer's planar faces have a hole of radius 8 mm about the z axis.
- AC-3: no triangle of the stretched patch has a 3-D angle below 5 degrees.
- AC-4: the bow tie gives `SelfIntersectingBoundary`.
- AC-5: the digests are a regression pin taken from the Rust output (the one value here not
  derived independently, labelled as such in the JSON): the test asserts the same bytes on
  Linux x86-64, macOS ARM64, Windows x86-64 and wasm32.
"""

import json
import math
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
LICENSE = "CC-BY-4.0"
SEED = 17
MASK = (1 << 64) - 1


def die(msg):
    raise SystemExit("make_face_fixtures: " + msg)


class SplitMix64:
    def __init__(self, seed):
        self.s = seed & MASK

    def next(self):
        self.s = (self.s + 0x9E3779B97F4A7C15) & MASK
        z = self.s
        z = ((z ^ (z >> 30)) * 0xBF58476D1CE4E5B9) & MASK
        z = ((z ^ (z >> 27)) * 0x94D049BB133111EB) & MASK
        return z ^ (z >> 31)

    def unit(self):
        """A binary64 in [0, 1): the top 53 bits times 2^-53 (exact)."""
        return (self.next() >> 11) / 9007199254740992.0


def frame(o, z, x):
    return {"origin": list(o), "axis": list(z), "ref_dir": list(x)}


def nurbs_curve(degree, knots, ctrl):
    return {"type": "nurbs", "degree": degree, "knots": list(knots), "ctrl": [list(p) for p in ctrl],
            "weights": None, "periodic": False}


def line2(origin, direction):
    return {"type": "line2", "origin": list(origin), "dir": list(direction)}


# ================================================================ stretched patch

SIDE = 0.04
DOME = 0.004
NOISE = 0.0005
U1 = 1000.0
KU = [0.0, 0.0, 0.0, 0.0, U1, U1, U1, U1]
KV = [0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0]
BUMP = [0.0, 1.0, 1.0, 0.0]


def stretched_patch():
    rng = SplitMix64(SEED)
    net = []  # net[i][j], i along u, j along v
    for i in range(4):
        row = []
        for j in range(4):
            x = (SIDE * i) / 3.0
            y = (SIDE * j) / 3.0
            z = DOME * (BUMP[i] + BUMP[j])
            if 0 < i < 3 and 0 < j < 3:
                z = z + NOISE * rng.unit()
            row.append((x, y, z))
        net.append(row)
    ctrl = [list(net[i][j]) for i in range(4) for j in range(4)]  # row-major, i * n_v + j
    corners = [net[0][0], net[3][0], net[3][3], net[0][3]]
    vertices = [{"point": list(p), "label": lab} for p, lab in zip(corners, ["v00", "v10", "v11", "v01"])]
    edges = [
        dict(start=0, end=1, range=[0.0, U1], curve=nurbs_curve(3, KU, [net[i][0] for i in range(4)]), label="e-v0"),
        dict(start=1, end=2, range=[0.0, 1.0], curve=nurbs_curve(3, KV, [net[3][j] for j in range(4)]), label="e-u1"),
        dict(start=3, end=2, range=[0.0, U1], curve=nurbs_curve(3, KU, [net[i][3] for i in range(4)]), label="e-v1"),
        dict(start=0, end=3, range=[0.0, 1.0], curve=nurbs_curve(3, KV, [net[0][j] for j in range(4)]), label="e-u0"),
    ]
    coedges = [
        dict(edge=0, sense="same", pcurve=line2((0.0, 0.0), (1.0, 0.0)), label="c-v0"),
        dict(edge=1, sense="same", pcurve=line2((U1, 0.0), (0.0, 1.0)), label="c-u1"),
        dict(edge=2, sense="reversed", pcurve=line2((0.0, 1.0), (1.0, 0.0)), label="c-v1"),
        dict(edge=3, sense="reversed", pcurve=line2((0.0, 0.0), (0.0, 1.0)), label="c-u0"),
    ]
    surface = {"type": "nurbs", "degree_u": 3, "degree_v": 3, "knots_u": KU, "knots_v": KV, "n_u": 4, "n_v": 4,
               "ctrl": ctrl, "weights": None, "periodic_u": False, "periodic_v": False}
    return {
        "description": "bicubic B-spline patch 40 x 40 mm on the parameter domain [0, 1000] x [0, 1] (1:1000 "
                       "aspect), dome 4 mm on the boundary rows plus seeded interior offsets (seed 17), "
                       "four iso-curve edges with imported line pcurves, one open face (AC-3)",
        "license": LICENSE,
        "body_id": "57a7c4ed57a7c4ed57a7c4ed57a7c4ed",
        "seed": SEED,
        "vertices": vertices,
        "edges": edges,
        "coedges": coedges,
        "loops": [dict(coedges=[0, 1, 2, 3], outer=True, label="l-outer")],
        "faces": [dict(surface=surface, sense="same", loops=[0], label="f-patch")],
        "shells": [{"faces": [0], "closed": False}],
    }


# ================================================================ bow tie

def bowtie():
    s = 0.02
    pts = [(0.0, 0.0, 0.0), (s, s, 0.0), (s, 0.0, 0.0), (0.0, s, 0.0)]
    labels = ["v0", "v1", "v2", "v3"]
    z = (0.0, 0.0, 1.0)
    edges = []
    for k in range(4):
        a, b = pts[k], pts[(k + 1) % 4]
        d = (b[0] - a[0], b[1] - a[1], 0.0)
        # |d|: math.sqrt is the IEEE 754 correctly rounded square root on every platform (not
        # a libm approximation), so the bits are platform-independent.
        sq = d[0] * d[0] + d[1] * d[1]
        length = math.sqrt(sq)
        u = (d[0] / length, d[1] / length, 0.0)
        edges.append(dict(start=k, end=(k + 1) % 4, range=[0.0, length],
                          curve=dict(type="line", **frame(a, z, u)), label="e%d%d" % (k, (k + 1) % 4)))
    return {
        "description": "planar face 20 x 20 mm whose loop v0 -> v1 -> v2 -> v3 crosses itself at (10, 10) mm "
                       "(bow tie) (AC-4)",
        "license": LICENSE,
        "body_id": "b0b71eb0b71eb0b71eb0b71eb0b71e00",
        "vertices": [{"point": list(p), "label": lab} for p, lab in zip(pts, labels)],
        "edges": edges,
        "coedges": [dict(edge=k, sense="same", pcurve=None, label="c%d" % k) for k in range(4)],
        "loops": [dict(coedges=[0, 1, 2, 3], outer=True, label="l-bowtie")],
        "faces": [dict(surface=dict(type="plane", **frame((0.0, 0.0, 0.0), z, (1.0, 0.0, 0.0))), sense="same",
                       loops=[0], label="f-bowtie")],
        "shells": [{"faces": [0], "closed": False}],
    }


# ================================================================ expectations

# AC-5 regression pins (see the module docstring): recorded from the Rust output, never
# computed here, and asserted on every CI target.
AC5_PINS = {
    "sphere f-sphere": "b1b88e886ecad3da",
    "washer f-top": "7f50bdcf64a3476b",
    "washer f-outer-cyl": "35657f6c93a8eb95",
    "cube f-zlo": "74cb49616306d582",
}


def expected():
    return {
        "description": "GEO.CAD.TESS.FACE expectations, hand-labelled from the spec rules (see "
                       "make_face_fixtures.py). Do not edit.",
        "license": LICENSE,
        "chordal_m": 1e-5,
        "angular_rad": 0.2,
        "vertex_on_surface_m": 1e-9,
        "analytic_set": {
            "cube": {"meshed": ["f-xhi", "f-xlo", "f-yhi", "f-ylo", "f-zhi", "f-zlo"], "failed": {}},
            "cube_reversed": {"meshed": ["f-xhi", "f-xlo", "f-yhi", "f-ylo", "f-zhi", "f-zlo"], "failed": {}},
            "washer": {"meshed": ["f-bottom", "f-inner-cyl", "f-outer-cyl", "f-top"], "failed": {}},
            "washer_reversed": {"meshed": ["f-bottom", "f-inner-cyl", "f-outer-cyl", "f-top"], "failed": {}},
            "sphere": {"meshed": ["f-sphere"], "failed": {}},
            "torus": {"meshed": [], "failed": {"f-torus": {"reason": "Trim", "undecidable": "DoublyPeriodicSeam"}}},
            "plate_offset": {"meshed": [], "failed": {"f-plate": {"reason": "Trim", "undecidable": "PcurveFailed"}}},
        },
        "ac2": {"body": "washer", "faces": ["f-bottom", "f-top"], "hole_radius_m": 0.008, "outer_radius_m": 0.02},
        "ac3": {"min_angle_deg": 5.0},
        "ac4": {"reason": "SelfIntersectingBoundary"},
        "ac5": {
            "note": "REGRESSION PIN, not an oracle: FNV-1a 64 of the canonical mesh text of "
                    "tests/tess_face.rs, recorded from the Rust output; the test asserts it on "
                    "every CI target, so agreement shows the bytes are identical across targets",
            "fnv1a64": AC5_PINS,
        },
    }


def dump(obj):
    return json.dumps(obj, indent=1, sort_keys=False) + "\n"


def main():
    check = "--check" in sys.argv[1:]
    out = {
        "stretched_patch.json": dump(stretched_patch()),
        "bowtie_loop.json": dump(bowtie()),
        "face_expected.json": dump(expected()),
    }
    stale = []
    for name, text in out.items():
        path = HERE / name
        if check:
            have = path.read_bytes().decode("utf-8") if path.exists() else None
            if have != text:
                stale.append(name)
        else:
            path.write_bytes(text.encode("utf-8"))
    if stale:
        die("stale: " + ", ".join(stale) + " (run without --check)")
    if check:
        print("make_face_fixtures: ok")


if __name__ == "__main__":
    main()
