#!/usr/bin/env python3
"""Fixtures and oracle of KRN.ENV.MIC.CYL (maximum inscribed cylinder). CC-BY-4.0 project data.

The point generator is that of `synth.py`. A bore of radius R has five planted contacts on it, and
every other point is farther from the axis by at least G: form of up to A, and in some cases a taper.

# Oracle

R is the inscribed radius by construction: the planted axis has the empty radius R. That no axis in
the trust region (a fraction F of the radius about the least-squares axis, at both ends of the
points) has a larger one is checked on the contacts alone, in floats:

- `g_k = ((1 - s) u, s u)` for a contact at the place s (0 to 1) of the length in the direction u is
  minus the gradient of its distance in the two ends of the axis. Positive weights with `sum w g = 0`
  exist, so the planted axis is a strict local maximum, and with c the radius of the ball about 0 in
  the hull of the g_k no axis whose ends move by |d| <= 2 R c / Q is better (Q the largest (1 - s)^2 +
  s^2), by the inequality `|p - y| <= rho - u.e + |e|^2 / (2 rho)`.
- Beyond that, up to the farthest axis of the region, 40 000 seeded axes are tried and none is better.

The arc cases cover 90 degrees of the bore only: the largest empty cylinder there moves out of any
region on the open side.

Run: python fixtures/fit/make_mic_cyl_fixtures.py [--check]
"""

import itertools
import math
import random
from pathlib import Path

import synth

OUT = Path(__file__).resolve().parent / "mic-cyl-v1" / "cases.txt"
F = 0.2

Z = ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0])
T = 1.0 / 3.0
TILT = ([T, 2 * T, 2 * T], [2 * T, T, -2 * T], [-2 * T, 2 * T, -T])
# Contacts: quarter turns plus tan(half the rest), and place along the length.
SET1 = [(3.1875, 0.0), (1.8125, 0.3125), (0.625, 0.4375), (2.375, 0.9375), (3.6875, 0.9375)]
SET2 = [(3.25, 0.0625), (1.625, 0.0625), (0.8125, 0.5), (3.75, 0.625), (2.25, 0.9375)]

# id, n, seed, R, A, G, slope, length, centre, frame, contacts
BORES = [
    ("small", 60, 1, 0.005, 2e-5, 1e-6, 0.0, 0.02, [0.0, 0.0, 0.0], Z, SET1),
    ("lobed", 2000, 2, 0.01, 5e-5, 1e-6, 0.0, 0.03, [0.1, -0.2, 0.05], TILT, SET1),
    ("taper", 5000, 3, 0.0125, 1e-5, 2e-5, 5e-4, 0.05, [0.4, 0.3, -0.1], Z, SET2),
    ("long", 20000, 4, 0.004, 1e-5, 1e-6, 0.0, 0.1, [-0.3, 0.1, 0.2], TILT, SET2),
    ("short", 3000, 5, 0.02, 2e-5, 1e-6, 0.0, 0.012, [0.0, 0.5, 0.0], TILT, SET1),
    ("far", 2500, 6, 0.01, 3e-5, 1e-6, 0.0, 0.03, [700.0, -300.0, 50.0], TILT, SET1),
    ("many", 200000, 7, 0.015, 3e-5, 1e-6, 0.0, 0.06, [0.2, 0.2, 0.0], TILT, SET1),
]
ARCS = [
    ("arc-90", 2000, 8, 0.01, 1e-6, 0.03, [0.1, 0.0, 0.0], Z),
    ("arc-90-tilted", 4000, 9, 0.02, 3e-6, 0.05, [0.0, 0.2, 0.1], TILT),
]


def unit(t):
    """The direction at t: quarter turns and the tangent of half the rest, without a sine."""
    q, u = int(t), t - int(t)
    c, s = (1 - u * u) / (1 + u * u), 2 * u / (1 + u * u)
    return [(c, s), (-s, c), (-c, -s), (s, -c)][q]


def prove(contacts, r, length):
    g = []
    for t, s in contacts:
        c, n = unit(t)
        g.append([(1 - s) * c, (1 - s) * n, s * c, s * n])
    w = synth.solve([[v[k] for v in g] for k in range(4)] + [[1.0] * 5], [0.0] * 4 + [1.0])
    assert min(w) > 0.01, f"weights {w}"
    ball = 9.0
    for four in itertools.combinations(g, 4):
        n = synth.solve([list(v) for v in four], [1.0] * 4)
        ball = min(ball, 1 / math.hypot(*n))
    q = max((1 - s) ** 2 + s * s for _, s in contacts)
    done = 2 * r * ball / q
    # The least-squares axis is within the form of the planted one: a tenth of a region is ample.
    span = 1.1 * F * r
    rng = random.Random(5)
    pts = [(r * unit(t)[0], r * unit(t)[1], (s - 0.5) * length) for t, s in contacts]
    for _ in range(40000):
        x = []
        for _ in range(2):
            a, b = 2 * math.pi * rng.random(), span * math.sqrt(rng.random())
            x += [b * math.cos(a), b * math.sin(a)]
        if math.hypot(*x) <= 0.9 * done:
            continue
        d = (x[2] - x[0], x[3] - x[1], length)
        dd = sum(v * v for v in d)
        least = 9.0
        for p in pts:
            v = (p[0] - x[0], p[1] - x[1], p[2] + length / 2)
            s = sum(a * b for a, b in zip(v, d)) / dd
            least = min(least, math.dist(v, [s * a for a in d]))
        assert least < r, "a better axis"


def text():
    out = [
        "# KRN.ENV.MIC.CYL. Written by fixtures/fit/make_mic_cyl_fixtures.py (CC-BY-4.0). Do not edit.",
        "# Lines of points: see fixtures/fit/synth.py. Numbers are binary64 bits, metres.",
    ]
    for cid, n, seed, r, a, g, slope, length, c, frame, contacts in BORES:
        prove(contacts, r, length)
        base = r + g + abs(slope) * length / 2
        plants = {}
        for k, (t, s) in enumerate(contacts):
            x, y = unit(t)
            plants[synth.spread(k, n, 5)] = synth.on_axis(c, frame, r * x, r * y, (s - 0.5) * length)
        _, lines = synth.axial(n, seed, c, frame, length, base, slope, a, [1.0, 0.0], -2.0, plants)
        out += [f"case {cid}", *lines, f"radius {synth.hx(r)}", f"centre {synth.hexes(c)}"]
        out += [f"axis {synth.hexes(frame[0])}", "contacts " + " ".join(map(str, sorted(plants))), "end"]
    for cid, n, seed, r, a, length, c, frame in ARCS:
        _, lines = synth.axial(n, seed, c, frame, length, r, 0.0, a, [1.0, 0.0], 0.7071067811865476, {})
        out += [f"case {cid}", *lines, "refused unbounded_envelope", "end"]
    return "\n".join(out) + "\n"


if __name__ == "__main__":
    synth.main(OUT, text)
