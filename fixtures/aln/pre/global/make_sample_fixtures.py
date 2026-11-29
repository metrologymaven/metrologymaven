#!/usr/bin/env python3
"""Independent reference for ALN.PRE.GLOBAL.SAMPLE (CC0-1.0 project data).

Writes, next to this script:

- sphere_cloud.json: 4000 points on a sphere of radius 6 mm (AC-1, AC-2, AC-4);
- sphere_cloud_moved.json: the same points under an exact rigid motion (AC-2);
- box_mesh.json, cylinder_mesh.json: closed, outward-wound reference meshes (AC-3);
- sample-expected.json: the expected values the Rust tests in
  crates/fid-align-solve/tests/pre_sample.rs compare against.

Nothing here runs the Rust code. The script is stdlib only and uses no libm function: the
only non-arithmetic operation is math.sqrt, which IEEE 754 requires to be correctly rounded,
so every printed value is the same on every platform. Sums are explicit loops.

1. Construction. Points come from this script's own Philox4x32-10 (checked against the
   KRN.NUM.RNG known-answer file fixtures/num/rng-philox-kat-v1.txt): a uniform vector in
   the unit ball, rejected outside 0.2 <= |v| <= 1, projected to the sphere. The motion is the
   rotation of the quaternion (1, 2, 3, 4) / sqrt(30), whose matrix is exactly M / 30 for an
   integer matrix M, plus a translation; moved points are computed in exact rational
   arithmetic and rounded once. Circle points of the cylinder come from the rational
   parametrisation ((1 - t^2) / (1 + t^2), 2t / (1 + t^2)), rounded once.
2. AC-1 voxel selection: the pinned rule 5 of the module docs in CPython floats, then checked
   in exact rational arithmetic: every key equals the exact floor of (x - o) / v, and every
   chosen point is the exactly nearest to the exact voxel centre, with the runner-up at
   least 1e-9 voxel^2 further (so no rounding inside the documented formula can change it).
3. AC-2 descriptors: rule 9 of the module docs computed with this script's own normals (a
   textbook cyclic Jacobi on the 3 x 3 covariance about the mean, not the fid-num rotation
   order or scaling) and its own k-nearest search (a voxel-grid search with an explicit
   completeness test), for every fifth sample. The Rust test compares within 1e-9 per bin,
   the REQ-005 tolerance. The descriptor is discontinuous at three decision points (a
   16th/17th neighbour tie, the normal-gap threshold, a near-zero total weight), so the
   fixture is certified away from them: every normal-gap ratio used is checked to be at
   least twice the threshold, every 16th/17th distance pair to differ, and the smallest
   relative 16th/17th gap and the smallest total weight are recorded.
4. AC-3 geometry digests: rule 4 (area sampling with seed 9) and rule 5 for the box and
   cylinder meshes and the sphere cloud, hashed as documented in the test.
5. AC-4: the first 50 points with the default voxel (1 % of their own bounding-box
   diagonal) occupy 50 distinct voxels, so the expected error is insufficient_data{50}.

Usage: python make_sample_fixtures.py [--check]
"""

import hashlib
import json
import math
import os
import struct
import sys
from fractions import Fraction

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.normpath(os.path.join(HERE, "..", "..", "..", ".."))
MASK32 = 0xFFFFFFFF

# ---------------------------------------------------------------------------- Philox


def philox(ctr, key):
    c0, c1, c2, c3 = ctr
    k0, k1 = key
    for rnd in range(10):
        if rnd > 0:
            k0 = (k0 + 0x9E3779B9) & MASK32
            k1 = (k1 + 0xBB67AE85) & MASK32
        p0 = 0xD2511F53 * c0
        p1 = 0xCD9E8D57 * c2
        hi0, lo0 = p0 >> 32, p0 & MASK32
        hi1, lo1 = p1 >> 32, p1 & MASK32
        c0, c1, c2, c3 = hi1 ^ c1 ^ k0, lo1, hi0 ^ c3 ^ k1, lo0
    return [c0, c1, c2, c3]


def check_kat():
    n = 0
    with open(os.path.join(ROOT, "fixtures", "num", "rng-philox-kat-v1.txt"), encoding="utf-8") as fh:
        for line in fh:
            line = line.strip()
            if not line or line.startswith("#"):
                continue
            lhs, rhs = line.split("->")
            a = [int(x, 16) for x in lhs.split()]
            b = [int(x, 16) for x in rhs.split()]
            assert philox(a[0:4], a[4:6]) == b, line
            n += 1
    assert n >= 10, n


def uniform(seed, stream, index):
    w = philox([index & MASK32, index >> 32, stream & MASK32, stream >> 32], [seed & MASK32, seed >> 32])
    u = (w[1] << 32) | w[0]
    return float(u >> 11) * (1.0 / 9007199254740992.0)


AREA_STREAM = 0x414C4E2E50524553

# ---------------------------------------------------------------------------- construction

SPHERE_R = 0.006
SPHERE_C = (0.0125, -0.00725, 0.03)
SPHERE_N = 4000
GEN_SEED = 2026
GEN_STREAM = 1


def sphere_points():
    pts = []
    idx = 0
    while len(pts) < SPHERE_N:
        v = [2.0 * uniform(GEN_SEED, GEN_STREAM, idx + j) - 1.0 for j in range(3)]
        idx += 3
        r2 = (v[0] * v[0] + v[1] * v[1]) + v[2] * v[2]
        if r2 > 1.0 or r2 < 0.04:
            continue
        r = math.sqrt(r2)
        pts.append([SPHERE_C[j] + SPHERE_R * (v[j] / r) for j in range(3)])
    return pts


Q = (1, 2, 3, 4)
QN = 30
MOVE_T = (Fraction(1, 10), Fraction(-1, 5), Fraction(1, 20))


def rotation_int():
    w, x, y, z = Q
    return [
        [w * w + x * x - y * y - z * z, 2 * (x * y - w * z), 2 * (x * z + w * y)],
        [2 * (x * y + w * z), w * w - x * x + y * y - z * z, 2 * (y * z - w * x)],
        [2 * (x * z - w * y), 2 * (y * z + w * x), w * w - x * x - y * y + z * z],
    ]


def moved(pts):
    m = rotation_int()
    # Orthonormal and proper exactly: M M^T = 900 I, det M = 27000.
    for i in range(3):
        for j in range(3):
            s = 0
            for k in range(3):
                s += m[i][k] * m[j][k]
            assert s == (QN * QN if i == j else 0)
    out = []
    for p in pts:
        fp = [Fraction(c) for c in p]
        q = []
        for i in range(3):
            s = Fraction(0)
            for k in range(3):
                s += Fraction(m[i][k], QN) * fp[k]
            q.append(float(s + MOVE_T[i]))
        out.append(q)
    return out


def box_mesh():
    a, b, c = 0.04, 0.03, 0.02
    o = (0.005, -0.01, 0.0)
    v = []
    for k in range(8):
        v.append([o[0] + (a if k & 1 else 0.0), o[1] + (b if k & 2 else 0.0), o[2] + (c if k & 4 else 0.0)])
    quads = [(0, 2, 3, 1), (4, 5, 7, 6), (0, 1, 5, 4), (2, 6, 7, 3), (0, 4, 6, 2), (1, 3, 7, 5)]
    t = []
    for q0, q1, q2, q3 in quads:
        t.append([q0, q1, q2])
        t.append([q0, q2, q3])
    return v, t


def circle():
    pts = []
    for j in range(-6, 7):
        t = Fraction(j, 6)
        pts.append(((1 - t * t) / (1 + t * t), 2 * t / (1 + t * t)))
    for j in range(5, -6, -1):
        t = Fraction(j, 6)
        pts.append((-(1 - t * t) / (1 + t * t), 2 * t / (1 + t * t)))
    return pts


def cylinder_mesh():
    r = Fraction(15, 1000)
    h = 0.03
    cx, cy = Fraction(1, 100), Fraction(2, 100)
    ring = circle()
    n = len(ring)
    v = []
    for zc in (0.0, h):
        for (x, y) in ring:
            v.append([float(cx + r * x), float(cy + r * y), zc])
    cb = len(v)
    v.append([float(cx), float(cy), 0.0])
    ct = len(v)
    v.append([float(cx), float(cy), h])
    t = []
    for i in range(n):
        j = (i + 1) % n
        bi, bj, ti, tj = i, j, n + i, n + j
        t.append([bi, bj, tj])
        t.append([bi, tj, ti])
        t.append([cb, bj, bi])
        t.append([ct, ti, tj])
    return v, t


# ---------------------------------------------------------------------------- pinned rules


def sub(a, b):
    return [a[0] - b[0], a[1] - b[1], a[2] - b[2]]


def dot(a, b):
    return (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]


def cross(a, b):
    return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]


def area_sample(verts, tris, voxel, seed):
    cum = []
    acc = 0.0
    for ti, t in enumerate(tris):
        if t[0] == t[1] or t[1] == t[2] or t[0] == t[2]:
            continue
        a, b, c = verts[t[0]], verts[t[1]], verts[t[2]]
        cr = cross(sub(b, a), sub(c, a))
        a2 = math.sqrt(dot(cr, cr))
        if a2 <= 0.0:
            continue
        acc = acc + a2
        cum.append((acc, ti))
    q = (2.0 * acc) / (voxel * voxel)
    draws = int(math.ceil(q))
    if draws == 0:
        draws = 1
    pts, tri_of = [], []
    for i in range(draws):
        u0 = uniform(seed, AREA_STREAM, 3 * i)
        u1 = uniform(seed, AREA_STREAM, 3 * i + 1)
        u2 = uniform(seed, AREA_STREAM, 3 * i + 2)
        target = u0 * acc
        lo, hi = 0, len(cum)
        while lo < hi:
            mid = (lo + hi) // 2
            if cum[mid][0] <= target:
                lo = mid + 1
            else:
                hi = mid
        ti = cum[lo][1] if lo < len(cum) else cum[-1][1]
        t = tris[ti]
        a, b, c = verts[t[0]], verts[t[1]], verts[t[2]]
        r1 = math.sqrt(u1)
        wa, wb, wc = 1.0 - r1, r1 * (1.0 - u2), r1 * u2
        pts.append([(wa * a[k] + wb * b[k]) + wc * c[k] for k in range(3)])
        tri_of.append(ti)
    return pts, draws


def origin_of(pts):
    o = [pts[0][0], pts[0][1], pts[0][2]]
    for p in pts:
        for k in range(3):
            if p[k] < o[k]:
                o[k] = p[k]
    return o


def voxelize(pts, voxel):
    """Rule 5 in floats: returns [(key, index)] ascending, and the tie count."""
    o = origin_of(pts)
    best = {}
    for i, p in enumerate(pts):
        key, w = [], []
        for k in range(3):
            t = (p[k] - o[k]) / voxel
            assert 0.0 <= t <= 2.0 ** 50
            kk = int(t)
            key.append(kk)
            w.append((t - float(kk)) - 0.5)
        d = (w[0] * w[0] + w[1] * w[1]) + w[2] * w[2]
        key = tuple(key)
        cur = best.get(key)
        if cur is None or d < cur[0]:
            best[key] = (d, i, False)
        elif d == cur[0]:
            best[key] = (cur[0], cur[1], True)
    out = sorted((k, v[1]) for k, v in best.items())
    ties = 0
    for v in best.values():
        if v[2]:
            ties += 1
    return out, ties, o


def check_exact(pts, voxel, chosen, o):
    """Exact-arithmetic check of rule 5 on these points (module docstring, item 2)."""
    v = Fraction(voxel)
    fo = [Fraction(x) for x in o]
    groups = {}
    for i, p in enumerate(pts):
        t = [(Fraction(p[k]) - fo[k]) / v for k in range(3)]
        key = tuple(math.floor(x) for x in t)
        d = Fraction(0)
        for k in range(3):
            e = t[k] - key[k] - Fraction(1, 2)
            d += e * e
        groups.setdefault(key, []).append((d, i))
    assert sorted(groups) == [k for k, _ in chosen], "a float key differs from the exact floor"
    worst = None
    for key, idx in chosen:
        g = sorted(groups[key])
        assert g[0][1] == idx, ("not the exact nearest", key)
        if len(g) > 1:
            margin = g[1][0] - g[0][0]
            assert margin > Fraction(1, 10 ** 9), ("runner-up too close", key, float(margin))
            if worst is None or margin < worst:
                worst = margin
    return float(worst) if worst is not None else None


# ---------------------------------------------------------------------------- normals (own code)


def jacobi_smallest(c):
    """Cyclic Jacobi on a symmetric 3 x 3 list matrix: (eigenvalues ascending, smallest vector)."""
    a = [row[:] for row in c]
    v = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
    for _sweep in range(60):
        off = abs(a[0][1]) + abs(a[0][2]) + abs(a[1][2])
        scale = abs(a[0][0]) + abs(a[1][1]) + abs(a[2][2]) + off
        if off <= 1e-300 or off <= 1e-22 * scale:
            break
        for p, q in ((0, 1), (0, 2), (1, 2)):
            if a[p][q] == 0.0:
                continue
            theta = (a[q][q] - a[p][p]) / (2.0 * a[p][q])
            t = (1.0 if theta >= 0.0 else -1.0) / (abs(theta) + math.sqrt(theta * theta + 1.0))
            cs = 1.0 / math.sqrt(t * t + 1.0)
            sn = t * cs
            for k in range(3):
                akp, akq = a[k][p], a[k][q]
                a[k][p] = cs * akp - sn * akq
                a[k][q] = sn * akp + cs * akq
            for k in range(3):
                apk, aqk = a[p][k], a[q][k]
                a[p][k] = cs * apk - sn * aqk
                a[q][k] = sn * apk + cs * aqk
            for k in range(3):
                vkp, vkq = v[k][p], v[k][q]
                v[k][p] = cs * vkp - sn * vkq
                v[k][q] = sn * vkp + cs * vkq
    lam = [(a[i][i], i) for i in range(3)]
    lam.sort()
    j = lam[0][1]
    n = [v[0][j], v[1][j], v[2][j]]
    ln = math.sqrt(dot(n, n))
    return [x for x, _ in lam], [n[0] / ln, n[1] / ln, n[2] / ln]


class Grid:
    def __init__(self, pts, cell):
        self.pts = pts
        self.cell = cell
        self.o = origin_of(pts)
        self.cells = {}
        for i, p in enumerate(pts):
            self.cells.setdefault(self.key(p), []).append(i)

    def key(self, p):
        return tuple(int(math.floor((p[k] - self.o[k]) / self.cell)) for k in range(3))

    def ring(self, c, lo, hi):
        """Indices in the cells with Chebyshev distance in [lo, hi] from cell c."""
        out = []
        for dx in range(-hi, hi + 1):
            for dy in range(-hi, hi + 1):
                for dz in range(-hi, hi + 1):
                    if max(abs(dx), abs(dy), abs(dz)) < lo:
                        continue
                    out.extend(self.cells.get((c[0] + dx, c[1] + dy, c[2] + dz), ()))
        return out


def d2(p, q):
    dx, dy, dz = p[0] - q[0], p[1] - q[1], p[2] - q[2]
    return (dx * dx + dy * dy) + dz * dz


def knn17(grid, i):
    p = grid.pts[i]
    c = grid.key(p)
    cand = []
    lvl = 0
    while True:
        cand.extend((d2(grid.pts[j], p), j) for j in grid.ring(c, lvl, lvl))
        lvl += 1
        cand.sort()
        # Points outside the searched block are at least (lvl - 1) cells away (a cell index
        # can be off by one at a boundary through rounding), so the 17 found are final.
        if len(cand) >= 17 and cand[16][0] < ((lvl - 1) * grid.cell) ** 2:
            return cand[:17]
        assert lvl < 64


GAP_MIN = 1e-3


def normal_of(grid, i, memo, stats):
    if i in memo:
        return memo[i]
    nb = knn17(grid, i)
    assert nb[15][0] != nb[16][0], "16th/17th neighbour tie"
    stats["knn_gap_min"] = min(stats.get("knn_gap_min", 1.0), (nb[16][0] - nb[15][0]) / nb[16][0])
    idx = sorted(j for _, j in nb[:16])
    p = grid.pts[i]
    off = [sub(grid.pts[j], p) for j in idx]
    mean = [0.0, 0.0, 0.0]
    for d in off:
        for k in range(3):
            mean[k] += d[k]
    mean = [m / len(off) for m in mean]
    c = [[0.0] * 3 for _ in range(3)]
    for d in off:
        e = sub(d, mean)
        for a in range(3):
            for b in range(3):
                c[a][b] += e[a] * e[b]
    lam, n = jacobi_smallest(c)
    ratio = (lam[1] - lam[0]) / lam[2]
    assert ratio > 2 * GAP_MIN, ("normal gap too close to the threshold", i, ratio)
    stats["gap_ratio_min"] = min(stats.get("gap_ratio_min", 1.0), ratio)
    memo[i] = n
    return n


def soft(hist, block, f, w):
    f = 1.0 if f > 1.0 else f
    t = f * 10.0
    j = int(t)
    if j >= 10:
        hist[block * 11 + 10] += w
    else:
        fr = t - j
        hist[block * 11 + j] += w * (1.0 - fr)
        hist[block * 11 + j + 1] += w * fr


def descriptor(grid, i, voxel, memo, stats):
    p = grid.pts[i]
    n_p = normal_of(grid, i, memo, stats)
    r = 5.0 * voxel
    rr = r * r
    c = grid.key(p)
    reach = int(math.ceil(r / grid.cell)) + 1
    hits = sorted(j for j in grid.ring(c, 0, reach) if d2(grid.pts[j], p) <= rr)
    hist = [0.0] * 33
    total = 0.0
    used = 0
    for j in hits:
        if j == i:
            continue
        dd = d2(grid.pts[j], p)
        assert dd > 0.0
        n_q = normal_of(grid, j, memo, stats)
        d = sub(grid.pts[j], p)
        ln = math.sqrt(dot(d, d))
        e = [x / ln for x in d]
        s = ln / r
        if s >= 1.0:
            continue
        w = (4.0 * (s * s)) * (1.0 - s * s)
        soft(hist, 0, abs(dot(n_p, n_q)), w)
        soft(hist, 1, abs(dot(n_p, e)), w)
        soft(hist, 2, abs(dot(n_q, e)), w)
        total += w
        used += 1
    assert total > 0.0
    stats["total_weight_min"] = min(stats.get("total_weight_min", float("inf")), total)
    return [h / total for h in hist], used


# ---------------------------------------------------------------------------- digests


def geometry_digest(chosen, positions, voxel):
    h = hashlib.sha256()
    h.update(b"fid.aln.pre.sample.geometry/1")
    h.update(struct.pack(">Q", len(chosen)))
    h.update(struct.pack(">d", voxel))
    for (key, idx), pos in zip(chosen, positions):
        h.update(struct.pack(">qqqQ", key[0], key[1], key[2], idx))
        h.update(struct.pack(">ddd", pos[0], pos[1], pos[2]))
    return h.hexdigest()


def mesh_case(verts, tris, voxel, seed):
    base, draws = area_sample(verts, tris, voxel, seed)
    chosen, ties, _ = voxelize(base, voxel)
    return {
        "voxel": voxel,
        "seed": seed,
        "draws": draws,
        "samples": len(chosen),
        "voxel_ties": ties,
        "geometry_sha256": geometry_digest(chosen, [base[i] for _, i in chosen], voxel),
    }


def default_voxel(pts):
    lo = origin_of(pts)
    hi = [pts[0][0], pts[0][1], pts[0][2]]
    for p in pts:
        for k in range(3):
            if p[k] > hi[k]:
                hi[k] = p[k]
    h = [0.5 * hi[k] - 0.5 * lo[k] for k in range(3)]
    r = math.sqrt(dot(h, h))
    return r * 0.02


# ---------------------------------------------------------------------------- main


def dumps(doc):
    return json.dumps(doc, indent=1, sort_keys=True) + "\n"


def main():
    check = "--check" in sys.argv[1:]
    check_kat()
    pts = sphere_points()
    mv = moved(pts)
    bv, bt = box_mesh()
    cv, ct = cylinder_mesh()

    voxel = 0.001
    chosen, ties, o = voxelize(pts, voxel)
    margin = check_exact(pts, voxel, chosen, o)
    chosen_mv, ties_mv, o_mv = voxelize(mv, voxel)
    check_exact(mv, voxel, chosen_mv, o_mv)
    common = sorted(set(i for _, i in chosen) & set(i for _, i in chosen_mv))

    grid = Grid(pts, voxel)
    memo, stats = {}, {}
    desc = []
    for pos, (_, i) in enumerate(chosen):
        if pos % 5:
            continue
        dvals, used = descriptor(grid, i, voxel, memo, stats)
        desc.append({"source_index": i, "used": used, "bins": dvals})

    first50 = pts[:50]
    v50 = default_voxel(first50)
    chosen50, _, _ = voxelize(first50, v50)

    expected = {
        "about": "Expected values for crates/fid-align-solve/tests/pre_sample.rs, written by "
                 "make_sample_fixtures.py from its own models of rules 4, 5 and 9 (never from the Rust code).",
        "licence": "CC0-1.0",
        "ac1": {
            "fixture": "sphere_cloud.json",
            "voxel": voxel,
            "grid_origin": o,
            "voxel_ties": ties,
            "samples": [[k[0], k[1], k[2], i] for k, i in chosen],
            "exact_check": "every key is the exact floor and every choice the exact nearest; "
                           "smallest runner-up margin %.3e voxel^2" % margin,
        },
        "ac2": {
            "fixture": "sphere_cloud_moved.json",
            "quaternion": list(Q),
            "translation": [float(t) for t in MOVE_T],
            "moved_samples": len(chosen_mv),
            "common_source_indices": len(common),
            "descriptor_tolerance": 1e-9,
            "descriptors": desc,
            "gap_ratio_min": stats["gap_ratio_min"],
            "knn_rel_gap_min": stats["knn_gap_min"],
            "total_weight_min": stats["total_weight_min"],
        },
        "ac3": {
            "box": mesh_case(bv, bt, 0.002, 9),
            "cylinder": mesh_case(cv, ct, 0.002, 9),
            "sphere_cloud": {
                "voxel": voxel,
                "samples": len(chosen),
                "geometry_sha256": geometry_digest(chosen, [pts[i] for _, i in chosen], voxel),
            },
        },
        "ac4": {"points": 50, "default_voxel": v50, "samples": len(chosen50)},
    }
    assert len(chosen50) == 50, len(chosen50)
    assert len(chosen) >= 100

    outputs = {
        "sphere_cloud.json": dumps({
            "about": "4000 points on a sphere of radius 6 mm centred at (12.5, -7.25, 30) mm, metres "
                     "(ALN.PRE.GLOBAL.SAMPLE AC-1, AC-2, AC-4). Generated by make_sample_fixtures.py.",
            "licence": "CC0-1.0",
            "points": pts,
        }),
        "sphere_cloud_moved.json": dumps({
            "about": "sphere_cloud.json under x -> R x + t, R the rotation of the quaternion (1, 2, 3, 4) / "
                     "sqrt(30) (exactly M / 30), t = (0.1, -0.2, 0.05) m, exact then rounded once (AC-2).",
            "licence": "CC0-1.0",
            "points": mv,
        }),
        "box_mesh.json": dumps({
            "about": "Closed box 40 x 30 x 20 mm, corner (5, -10, 0) mm, 12 outward-wound triangles (AC-3).",
            "licence": "CC0-1.0",
            "vertices": bv,
            "triangles": bt,
        }),
        "cylinder_mesh.json": dumps({
            "about": "Closed cylinder radius 15 mm, height 30 mm, axis through (10, 20) mm along +Z; 24 rim "
                     "points from the rational circle parametrisation, 96 outward-wound triangles (AC-3).",
            "licence": "CC0-1.0",
            "vertices": cv,
            "triangles": ct,
        }),
        "sample-expected.json": dumps(expected),
    }
    bad = []
    for name, text in outputs.items():
        target = os.path.join(HERE, name)
        if check:
            try:
                with open(target, encoding="utf-8", newline="") as fh:
                    if fh.read() != text:
                        bad.append(name)
            except FileNotFoundError:
                bad.append(name)
        else:
            with open(target, "w", encoding="utf-8", newline="\n") as fh:
                fh.write(text)
    if bad:
        print("stale fixtures: " + ", ".join(bad))
        return 1
    print("ok: %d AC-1 samples (margin %.3e), %d moved, %d common, %d descriptors, gap ratio >= %.3f, "
          "knn rel gap >= %.3e, box %s, cylinder %s"
          % (len(chosen), margin, len(chosen_mv), len(common), len(desc), stats["gap_ratio_min"],
             stats["knn_gap_min"], expected["ac3"]["box"]["samples"], expected["ac3"]["cylinder"]["samples"]))
    return 0


if __name__ == "__main__":
    sys.exit(main())
