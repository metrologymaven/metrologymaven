#!/usr/bin/env python3
"""What pose uncertainty the fixture `two_scans_relief` allows (SCAN.CLOUD.REG.PAIR). Standard
library only, independent of the crate. CC0-1.0. Prints the table that the node quotes.

The part is z = A sin(x / 6 mm) cos(y / 5 mm) with A = 4 mm. Scan 0 covers x in [0, 120] mm and
scan 1 x in [78, 198] mm, both y in [0, 80] mm, with points every 0.25 mm (481 by 321), moved in the
plane by up to a fifth of that, and with noise sigma = 10 um along the normal. The test generates the
points from this description and seed 71; this script needs only the design positions.

A point-to-plane residual is n . (dp + dw x r) + noise of both scans, so the least-squares covariance
of the six pose errors is 2 sigma^2 (J^T J)^-1 with rows (n, r x n), r from the centre of the overlap.
"""
from math import cos, sin, sqrt

A, U, V, SIGMA, STEP = 0.004, 0.006, 0.005, 1e-5, 0.00025


def row(x, y, centre):
    zx = A / U * cos(x / U) * cos(y / V)
    zy = -A / V * sin(x / U) * sin(y / V)
    size = sqrt(zx * zx + zy * zy + 1)
    n = (-zx / size, -zy / size, 1 / size)
    r = (x - centre[0], y - centre[1], A * sin(x / U) * cos(y / V) - centre[2])
    return n + (r[1] * n[2] - r[2] * n[1], r[2] * n[0] - r[0] * n[2], r[0] * n[1] - r[1] * n[0])


def inverse(m):
    n = len(m)
    a = [list(r) + [float(i == j) for j in range(n)] for i, r in enumerate(m)]
    for i in range(n):
        p = max(range(i, n), key=lambda k: abs(a[k][i]))
        a[i], a[p] = a[p], a[i]
        a[i] = [v / a[i][i] for v in a[i]]
        for k in range(n):
            if k != i:
                f = a[k][i]
                a[k] = [v - f * w for v, w in zip(a[k], a[i])]
    return [r[n:] for r in a]


NX, NY, SHIFT = 481, 321, 312
points = [(STEP * (SHIFT + i), STEP * j) for j in range(NY) for i in range(NX - SHIFT)]
centre = (STEP * (SHIFT + NX - 1) / 2, STEP * (NY - 1) / 2, 0.0)
rows = [row(x, y, centre) for x, y in points]
cov = inverse([[sum(r[i] * r[j] for r in rows) for j in range(6)] for i in range(6)])
sd = [SIGMA * sqrt(2 * cov[k][k]) for k in range(6)]
print(f"overlap {len(points)} of {NX * NY} points, {len(points) / (NX * NY):.3f}")
print("position sd  " + " ".join(f"{1e6 * v:.3f}" for v in sd[:3]) + " um")
print("rotation sd  " + " ".join(f"{1e6 * v:.3f}" for v in sd[3:]) + " urad")
