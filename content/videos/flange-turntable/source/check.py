#!/usr/bin/env python3
"""Compares the band counts of the software's result with counts from the known truth.

    python3 check.py ANIMATION_MANIFEST.json

The expected deviation of a scan point is computed here without the software: the distance from the
displaced, noisy point to the exact shape (planes, cylinders and the fillet), signed by side. The
software measured to a fine tessellation of that shape, so points close to a band edge may differ.
Needs numpy and scipy.
"""
import json
import sys

import numpy as np

import make_part as part


def signed_distance(p):
    """To the solid of revolution with its bolt holes: positive outside."""
    r, z = np.hypot(p[:, 0], p[:, 1]), p[:, 2]
    c, f = part.CHAMFER, part.FILLET
    corner = (part.HUB + f, part.THICK + f)
    turn = np.linspace(0, np.pi / 2, 4001)
    outline = [(part.BORE, 0), (part.RIM - c, 0), (part.RIM, c), (part.RIM, part.THICK - c),
               (part.RIM - c, part.THICK)]
    outline += [(corner[0] - f * np.sin(t), corner[1] - f * np.cos(t)) for t in turn]
    outline += [(part.HUB, part.TOP - c), (part.HUB - c, part.TOP), (part.BORE, part.TOP)]
    a = np.array(outline)
    b = np.roll(a, -1, axis=0)
    best = np.full(len(p), np.inf)
    inside = np.zeros(len(p), bool)
    for (ar, az), (br, bz) in zip(a, b):
        d = np.array([br - ar, bz - az])
        t = np.clip(((r - ar) * d[0] + (z - az) * d[1]) / (d @ d), 0, 1)
        best = np.minimum(best, np.hypot(r - ar - t * d[0], z - az - t * d[1]))
        crosses = (az > z) != (bz > z)
        if d[1] != 0:
            inside ^= crosses & (r < ar + (z - az) * d[0] / d[1])
    out = np.where(inside, -best, best)
    for i in range(part.HOLES):
        x, y = part.PITCH_R * np.cos(2 * np.pi * i / part.HOLES), part.PITCH_R * np.sin(2 * np.pi * i / part.HOLES)
        hole = part.HOLE_R - np.hypot(p[:, 0] - x, p[:, 1] - y)
        # Inside the hole the nearest surface is its wall or its rim.
        above = np.maximum(np.maximum(-z, z - part.THICK), 0)
        out = np.where(hole > 0, np.hypot(hole, above), np.maximum(out, np.where(z <= part.THICK, hole, out)))
    return out


def main(path):
    rng = np.random.default_rng(part.SEED)
    part.build(2.0, 900, 180, 0.0, rng)
    p, n, _ = part.build(1.05, 420, 60, 0.0037, rng)
    p = part.errors(p, n) + rng.normal(0, part.TRUTH["noise_sigma_mm"], len(p))[:, None] * n
    d = signed_distance(p)
    rows = json.load(open(path, encoding="utf-8"))["legend"]["rows"]
    edges = [float(r["lower"]) for r in rows if r["lower"]][::-1]
    want = np.bincount(np.searchsorted(edges, d, side="right"), minlength=len(rows))[::-1]
    print(f"{'band (mm)':>18} {'software':>9} {'truth':>9}")
    worst = 0
    for r, w in zip(rows, want):
        got = int(r["count"])
        worst = max(worst, abs(got - w))
        print(f"{r['lower'] or 'below':>9}{r['upper'] or 'above':>9} {got:>9} {w:>9}")
    moved = sum(abs(int(r["count"]) - w) for r, w in zip(rows, want)) / 2
    print(f"{len(d)} points; about {moved:.0f} in another band ({100 * moved / len(d):.2f} %); "
          f"largest planted deviation {d.max():.3f} mm")
    # The two calculations share no code, so agreement within half a percent is the check.
    sys.exit(0 if moved <= 0.005 * len(d) else 1)


if __name__ == "__main__":
    main(sys.argv[1])
