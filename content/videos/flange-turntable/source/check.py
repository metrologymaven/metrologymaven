#!/usr/bin/env python3
"""Checks the software's result against the known truth, without using the software.

    python3 check.py ANIMATION_MANIFEST.json commands.jsonl points.json

1. A least-squares fit of the scan to the exact shape is solved here from the planted errors. A fit
   gives way a little to real errors, so the fitted pose is not the true one. How far each planted
   error pushes it alone, without noise, is computed as well. The pose the software found must be the same as the one found here.
2. The distance of every scan point, in that pose, to the exact shape (planes, cylinders and the
   fillet) is computed here, and the points in each band are counted. The counts must agree with the
   legend, except for points close to a band edge, because the two fits differ a little. Counted in the
   pose of the software, only the fine triangles that it measures to are left as a reason.
3. The distance that the software recorded for every single point (points.json, from points.py) is
   compared with the distance of that point to the exact shape, in the pose that the software used.

Needs numpy and scipy.
"""
import json
import sys

import numpy as np

import make_part as part

# The triangles of the nominal lie at most this far from the exact shape, in the fillet.
TOLERANCE_UM = 1.0
ERRORS = ["flange_warp_mm", "bump_mm", "bore_oversize_mm"]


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


def fitted(exact, normal, displaced):
    """Where the point-to-plane best fit puts the displaced points: small rotation and shift."""
    a = np.c_[np.cross(exact, normal), normal]
    b = -((displaced - exact) * normal).sum(axis=1)
    w = np.linalg.lstsq(a, b, rcond=None)[0]
    return displaced + np.cross(w[:3], displaced) + w[3:]


def corners(p):
    """Points whose nearest surface is an edge of the shape have no one normal; the fit leaves them out."""
    r, z = np.hypot(p[:, 0], p[:, 1]), p[:, 2]
    c = part.CHAMFER
    on = np.zeros(len(p), bool)
    for er, ez in [(part.BORE, 0), (part.RIM - c, 0), (part.RIM, c), (part.RIM, part.THICK - c),
                   (part.RIM - c, part.THICK), (part.HUB, part.TOP - c), (part.HUB - c, part.TOP),
                   (part.BORE, part.TOP)]:
        on |= np.hypot(r - er, z - ez) < 1e-6
    for i in range(part.HOLES):
        x, y = part.PITCH_R * np.cos(2 * np.pi * i / part.HOLES), part.PITCH_R * np.sin(2 * np.pi * i / part.HOLES)
        rim = np.abs(np.hypot(p[:, 0] - x, p[:, 1] - y) - part.HOLE_R) < 1e-6
        on |= rim & ((np.abs(z) < 1e-6) | (np.abs(z - part.THICK) < 1e-6))
    return on


def pull_of(exact, n, keep, name):
    """How far the fit moves away from the true pose when this is the only error."""
    kept = {k: part.TRUTH[k] for k in ERRORS}
    part.TRUTH.update({k: v if k == name else 0.0 for k, v in kept.items()})
    p = part.errors(exact, n)[keep]
    part.TRUTH.update(kept)
    return 1000 * np.linalg.norm(fitted(exact[keep], n[keep], p) - p, axis=1).max()


def main(path, log, points):
    rng = np.random.default_rng(part.SEED)
    part.build(2.0, 900, 180, 0.0, rng)
    exact, n, _ = part.build(1.05, 420, 60, 0.0037, rng)
    p = part.errors(exact, n) + rng.normal(0, part.TRUTH["noise_sigma_mm"], len(exact))[:, None] * n
    keep = ~corners(exact)
    mine = fitted(exact[keep], n[keep], p[keep])
    # The same motion for every point, from three far apart ones, would do; all of them are simpler.
    a = np.c_[p[keep], np.ones(keep.sum())]
    move = np.linalg.lstsq(a, mine, rcond=None)[0]
    mine = np.c_[p, np.ones(len(p))] @ move

    for line in open(log, encoding="utf-8"):
        entry = json.loads(line)
        if entry["command"] == "fid align run-bestfit":
            t = entry["answer"]["result"]["transform"]
    pose = part.TRUTH["pose_scan_from_part"]
    scan = p @ part.rotation(pose["rotation_deg_xyz"]).T + np.array(pose["translation_mm"])
    theirs = scan @ np.array(t["r"], float).T + 1000 * np.array(t["t"], float)
    pull = np.linalg.norm(mine - p, axis=1).max()
    apart = np.linalg.norm(theirs - mine, axis=1).max()
    print(f"the planted errors pull the best fit {pull * 1000:.2f} micrometres from the true pose at most;")
    alone = ", ".join(f"{k.removesuffix('_mm')} {pull_of(exact, n, keep, k):.2f}" for k in ERRORS)
    print(f"each one alone, without noise: {alone};")
    print(f"the software's fit is at most {apart * 1000:.2f} micrometres from the one computed here")

    d = signed_distance(mine)
    rows = json.load(open(path, encoding="utf-8"))["legend"]["rows"]
    edges = [float(r["lower"]) for r in rows if r["lower"]][::-1]

    def count(distances):
        return np.bincount(np.searchsorted(edges, distances, side="right"), minlength=len(rows))[::-1]

    want, there = count(d), count(signed_distance(theirs))
    print(f"{'band (mm)':>18} {'software':>9} {'here':>9} {'here, in the pose of the software':>34}")
    for r, w, t in zip(rows, want, there):
        print(f"{r['lower'] or 'below':>9}{r['upper'] or 'above':>9} {int(r['count']):>9} {w:>9} {t:>34}")
    moved = sum(abs(int(r["count"]) - w) for r, w in zip(rows, want)) / 2
    print(f"{len(d)} points; about {moved:.0f} in another band ({100 * moved / len(d):.2f} %)")

    said = json.load(open(points, encoding="utf-8"))
    bins = np.array(said["bins"])
    if len(bins) != len(theirs) or bins.min() < 1 or bins.max() >= said["edges"]:
        sys.exit("points.json does not have a distance for every point")
    # The middle of the band; the distance is at most half a band away from it.
    recorded = 1e6 * (said["lowest_m"] + (bins - 0.5) * said["step_m"])
    half = 1e6 * said["step_m"] / 2
    off = np.abs(recorded - 1000 * signed_distance(theirs)) + half
    print(f"every one of the {len(off)} recorded distances is within {off.max():.2f} micrometres of the exact one")
    print(f"(root mean square {np.sqrt((off ** 2).mean()):.2f}; allowed {TOLERANCE_UM})")
    sys.exit(0 if moved <= 0.005 * len(d) and apart <= 0.001 and off.max() <= TOLERANCE_UM else 1)


if __name__ == "__main__":
    main(*sys.argv[1:])
