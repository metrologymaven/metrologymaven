#!/usr/bin/env python3
"""Fixture of KRN.CONS.DERIV.SECT.MESH, written with exact rational and 70-digit decimal arithmetic
(standard library only) and independent of the crate. CC-BY-4.0. `--check` compares instead of writing.

cases.txt     per case: the plane (origin and normal), vertices and triangles, all coordinates as bits;
              then the expected branches with their points to 25 digits, or `misses`

Sides come from exact fractions of the given bits. Points are where the exact edge meets the exact
plane. Chains here follow neighbours in dictionaries, for meshes without junctions only.
"""
import struct, sys
from decimal import Decimal, getcontext
from fractions import Fraction as F
from pathlib import Path

getcontext().prec = 70
OUT = Path(__file__).resolve().parent / "sect-mesh-v1"


def bits(x):
    return struct.pack(">d", x).hex()


def real(h):
    return struct.unpack(">d", bytes.fromhex(h))[0]


def dec(x):
    return Decimal(x.numerator) / Decimal(x.denominator)


def box(lo, hi, first=0):
    v = [[(lo, hi)[i >> k & 1][k] for k in range(3)] for i in range(8)]
    quads = [(0, 2, 3, 1), (4, 5, 7, 6), (0, 1, 5, 4), (2, 6, 7, 3), (0, 4, 6, 2), (1, 3, 7, 5)]
    return v, [[first + q[a] for a in t] for q in quads for t in ((0, 1, 2), (0, 2, 3))]


def tube(rings, n, first=0):
    """Rings of n points on a rational circle, joined by walls; no caps."""
    v, t = [], []
    for r, z in rings:
        for k in range(n):
            # Rational points of the circle, going once around.
            q = k % (n // 4) / (n // 4)
            c, s = (1 - q * q) / (1 + q * q), 2 * q / (1 + q * q)
            for _ in range(k // (n // 4)):
                c, s = -s, c
            v.append([r * c, r * s, z])
    for i in range(len(rings) - 1):
        for k in range(n):
            a, b = first + i * n + k, first + i * n + (k + 1) % n
            t += [[a, b, b + n], [a, b + n, a + n]]
    return v, t


def capped(rings, n):
    v, t = tube(rings, n)
    low, top = len(v), len(v) + 1
    v += [[0.0, 0.0, rings[0][1]], [0.0, 0.0, rings[-1][1]]]
    last = (len(rings) - 1) * n
    for k in range(n):
        t += [[low, (k + 1) % n, k], [top, last + k, last + (k + 1) % n]]
    return v, t


def cases():
    third = 1 / 3
    cube = box([0.0] * 3, [0.1] * 3)
    yield "oblique_cube", [0.05] * 3, [third, 2 * third, 2 * third], *cube
    yield "outside", [0.0, 0.0, 0.101], [0.0, 0.0, 1.0], *cube
    # The lowest corner lies in the plane, and so do whole faces of the next two.
    yield "touches_from_above", [0.0, 0.0, 0.0], [0.0, 0.0, 1.0], *cube
    yield "touches_from_below", [0.0, 0.0, 0.1], [0.0, 0.0, 1.0], *cube
    yield "corner", [0.0, 0.0, 0.0], [1.0, 2.0, 2.0], *cube
    v, t = capped([(0.03, 0.0), (0.03, 0.02), (0.05, 0.02), (0.05, 0.04)], 16)
    yield "ring_in_plane", [0.0, 0.0, 0.02], [0.0, 0.0, 1.0], v, t
    v, t = capped([(0.03, 0.0), (0.03, 0.02), (0.03, 0.04)], 16)
    flat = [[a, a, b] for a, b in zip(range(16, 32), range(32, 48))] + [[a, b, b] for a, b in zip(range(16), range(16, 32))]
    yield "ring_and_flat_triangles", [0.0, 0.0, 0.02], [0.0, 0.0, 1.0], v, flat + t
    yield "flat_triangles_cut", [0.0, 0.0, 0.01], [0.0, 0.0, 1.0], v, flat + t
    v, t = tube([(0.03, 0.0), (0.03, 0.05)], 16)
    yield "open_tube_lengthwise", [0.001, 0.0, 0.0], [1.0, 0.0, 0.0], v, t
    v, t = box([-0.05] * 3, [0.05] * 3)
    w, s = box([-0.02] * 3, [0.02] * 3, 8)
    yield "box_in_box", [0.0, 0.0, 0.003], [0.0, 0.0, 1.0], v + w, t + [[a, c, b] for a, b, c in s]
    # Rounded distances of these ends are 0 and 0, not 0 and 0, or of the same sign.
    n = [real(h) for h in ("3fd11acee560242a", "3fe11acee560242a", "3fe9a8365810363f")]
    for name, low, high in [
        ("rounds_to_zero", ("4000000000000003", "bfe5555555555557"), ("4000000000000003", "bfe555555555555a")),
        ("rounds_to_one_zero", ("4000000000000002", "bfe5555555555557"), ("4000000000000002", "bfe5555555555559")),
        ("rounds_to_one_side", ("4000000000000002", "bfe5555555555557"), ("4000000000000002", "bfe555555555555b")),
    ]:
        a, b = ([real(x), 3.0, real(z)] for x, z in (low, high))
        # A solid with that edge; its other vertices are far from the plane.
        v = [a, b, [2.0, 1.0, -3.0], [3.0, 5.0, 4.0], [5.0, -1.0, -1.0]]
        yield name, [1.0] * 3, n, v, [[0, 1, 2], [0, 3, 1], [1, 3, 4], [3, 2, 4], [2, 1, 4], [2, 3, 0]]


def section(o, n, v, t):
    o, n = [F(x) for x in o], [F(x) for x in n]
    v = [[F(x) for x in p] for p in v]
    d = [sum(a * (b - c) for a, b, c in zip(n, p, o)) for p in v]
    links = {}
    for tri in t:
        ends = set()
        for a, b in zip(tri, tri[1:] + tri[:1]):
            if (d[a] < 0) != (d[b] < 0):
                s = d[a] / (d[a] - d[b])
                ends.add(tuple(x + s * (y - x) for x, y in zip(v[a], v[b])))
        if len(ends) == 2:
            a, b = ends
            links.setdefault(a, set()).add(b)
            links.setdefault(b, set()).add(a)
    size = lambda a: sum(x * x for x in a).sqrt()
    n = [dec(x) for x in n]
    n = [x / size(n) for x in n]
    k = min(range(3), key=lambda i: (abs(n[i]), i))
    u = [Decimal(int(i == k)) - n[k] * n[i] for i in range(3)]
    u = [x / size(u) for x in u]
    w = [n[1] * u[2] - n[2] * u[1], n[2] * u[0] - n[0] * u[2], n[0] * u[1] - n[1] * u[0]]
    # Values that differ only by the 70-digit rounding are the same.
    flat = lambda p: tuple(sum((dec(x) - dec(c)) * e for x, c, e in zip(p, o, axis)).quantize(Decimal(1).scaleb(-50))
                           for axis in (u, w))
    done, out = set(), []
    for start in sorted(links, key=lambda p: (len(links[p]) != 1, flat(p))):
        if start in done:
            continue
        assert len(links[start]) <= 2
        chain = [start]
        done.add(start)
        while True:
            after = sorted((p for p in links[chain[-1]] if p not in done), key=flat)
            if not after:
                break
            chain.append(after[0])
            done.add(after[0])
        closed = len(chain) > 2 and chain[0] in links[chain[-1]]
        if closed:
            q = [flat(p) for p in chain]
            if sum(a[0] * b[1] - b[0] * a[1] for a, b in zip(q, q[1:] + q[:1])) < 0:
                chain = chain[:1] + chain[:0:-1]
        out.append((not closed, [flat(p) for p in chain], chain))
    out.sort(key=lambda b: b[:2])
    return [(not opened, points) for opened, _, points in out]


def text():
    rows = ["# plane, vertices and triangles, then the expected branches or `misses`"]
    for name, o, n, v, t in cases():
        rows.append(f"case\t{name}")
        rows.append("plane\t" + " ".join(map(bits, o + n)))
        rows.append("vertices\t" + " ".join(bits(x) for p in v for x in p))
        rows.append("triangles\t" + " ".join(str(i) for q in t for i in q))
        found = section(o, n, v, t)
        rows += [("closed" if c else "open") + "\t" + " ".join(f"{dec(x):.25f}" for p in points for x in p)
                 for c, points in found]
        if not found:
            rows.append("misses")
    return "\n".join(rows) + "\n"


def main():
    n = [Decimal(real(h)) for h in ("3fd11acee560242a", "3fe11acee560242a", "3fe9a8365810363f")]
    assert abs(sum(x * x for x in n).sqrt() - 1) < Decimal(2) ** -52
    path = OUT / "cases.txt"
    if "--check" in sys.argv:
        sys.exit(path.read_text() != text())
    OUT.mkdir(exist_ok=True)
    path.write_text(text())


main()
