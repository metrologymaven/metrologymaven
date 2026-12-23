#!/usr/bin/env python3
"""Fixtures of KRN.CONS.DERIV.SECT.MODEL, written with exact rational arithmetic (standard library
only) and independent of the crate. CC-BY-4.0. `--check` compares instead of writing.

planes.tsv    plane normals and reference directions with the frame to 25 digits (Decimal, 50 digits)
branches.txt  sets of branches in some order, direction and start, their canonical form, and the
              SHA-256 of the canonical bytes with the plane z = 0 (frame x, y, z), whose encoding is
              written out here from the text of the module
"""
import hashlib, json, random, struct, sys
from decimal import Decimal, getcontext
from fractions import Fraction
from pathlib import Path

getcontext().prec = 50
OUT = Path(__file__).resolve().parent / "sect-model-v1"


def bits(x):
    return struct.pack(">d", x + 0.0).hex()


def frame(n, ref):
    n = [Decimal(x) for x in n]
    dot = lambda a, b: sum(x * y for x, y in zip(a, b))
    unit = lambda a: [x / dot(a, a).sqrt() for x in a]
    n = unit(n)
    if ref is None:
        k = min(range(3), key=lambda i: (abs(n[i]), i))
        ref = [Decimal(int(i == k)) for i in range(3)]
    ref = [Decimal(x) for x in ref]
    u = unit([r - dot(ref, n) * m for r, m in zip(ref, n)])
    v = [n[1] * u[2] - n[2] * u[1], n[2] * u[0] - n[0] * u[2], n[0] * u[1] - n[1] * u[0]]
    return n, u, v


def planes():
    rows = ["# normal, reference direction or -, then n, u, v"]
    third = 1 / 3
    cases = [([third, 2 / 3, 2 / 3], None), ([-third, -2 / 3, -2 / 3], None), ([0.0, 0.0, 1.0], None),
             ([0.0, 0.0, -1.0], None), ([1.0, 1.0, 1.0], None), ([3.0, -4.0, 12.0], [1.0, 0.0, 0.0]),
             ([-3.0, 4.0, -12.0], [1.0, 0.0, 0.0]), ([0.0, 0.0, 5.0], [1.0, 1.0, 7.0]),
             ([1e-6, 0.0, 1.0], [0.0, 0.0, 2.0]), ([1e-200, 2e-200, 0.0], [0.0, 1.0, 0.0])]
    for n, ref in cases:
        cells = [" ".join(map(repr, n)), "-" if ref is None else " ".join(map(repr, ref))]
        cells += [" ".join(f"{x:.25f}" for x in axis) for axis in frame(n, ref)]
        rows.append("\t".join(cells))
    return "\n".join(rows) + "\n"


def canonical(closed, uv, src):
    uv = [(a + 0.0, b + 0.0) for a, b in uv]
    m = len(uv)
    if not closed:
        if uv[::-1] < uv and uv[-1] <= uv[0]:
            return uv[::-1], src[::-1]
        return uv, src
    k = min(range(m), key=lambda i: uv[i:] + uv[:i])
    uv, src = uv[k:] + uv[:k], src[k:] + src[:k]
    q = [(Fraction(a), Fraction(b)) for a, b in uv]
    area = sum(a[0] * b[1] - b[0] * a[1] for a, b in zip(q, q[1:] + q[:1]))
    if area < 0 or (area == 0 and uv[-1] < uv[1]):
        uv, src = [uv[0]] + uv[:0:-1], src[::-1]
    return uv, src


def digest(branches):
    num = lambda v: [bits(x) for x in v]
    doc = {
        "branches": [{"kind": "closed" if c else "open", "source_ids": [str(i) for i in s],
                      "uv": [num(p) for p in uv], "xyz": [num((*p, 0.0)) for p in uv]}
                     for c, uv, s in branches],
        "format": "construct.section_result@1",
        "plane": {"normal": num((0.0, 0.0, 1.0)), "origin": num((0.0, 0.0, 0.0)),
                  "u_axis": num((1.0, 0.0, 0.0)), "v_axis": num((0.0, 1.0, 0.0))},
    }
    return hashlib.sha256(json.dumps(doc, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def cases():
    rng = random.Random(1812)
    e = 2.0 ** -52
    square = [(0.0, 0.0), (0.0, 1.0), (1.0, 1.0), (1.0, 0.0)]
    yield "clockwise_square", [(True, square, [1, 2, 3, 4])]
    # The smallest vertex lies between collinear neighbours on two sides of the corner.
    yield "collinear_edges", [(True, [(0.0, 0.0), (0.0, 0.25), (0.0, 0.5), (0.0, 1.0), (1.0, 1.0), (1.0, 0.0),
                                      (0.5, 0.0), (0.25, 0.0)], list(range(8)))]
    # Its area is about 1e-16 of the products it is made of.
    yield "thin_triangle", [(True, [(0.5, 0.5), (12.0, 12.0 + 8 * e), (24.0, 24.0 + 16 * e)], [7, 8, 9])]
    yield "thin_triangle_other_way", [(True, [(24.0, 24.0 + 16 * e), (12.0, 12.0 + 8 * e), (0.5, 0.5)], [7, 8, 9])]
    # The curve runs out along a line and back over it before it encloses anything.
    yield "spike_at_the_start", [(True, [(-1.0, 0.0), (0.0, 0.0), (0.0, 1e-17), (1e-17, 0.0), (0.0, 0.0)],
                                  [1, 2, 3, 4, 5])]
    yield "no_area", [(True, [(2.0, 2.0), (1.0, 1.0), (0.0, 0.0), (1.5, 1.5)], [1, 2, 3, 4])]
    yield "open_backwards", [(False, [(3.0, 0.0), (2.0, 1.0), (-0.0, 0.0)], [5, 6])]
    yield "open_loop", [(False, [(0.0, 0.0), (1.0, 5.0), (1.0, 2.0), (0.0, 0.0)], [5, 6, 7])]
    mixed = []
    for k in range(12):
        n = rng.randrange(3, 9)
        turns = sorted(rng.random() for _ in range(n))
        ring = [(rng.uniform(1, 2), t) for t in turns]
        # A star-shaped polygon from a rational circle, so that no libm function is used.
        points = []
        for r, t in ring:
            h = 2 * t - 1
            c, s = (1 - h * h) / (1 + h * h), 2 * h / (1 + h * h)
            points.append((r * c + 5 * (k % 3), r * s - k))
        if k % 2:
            points.reverse()
        cut = rng.randrange(n)
        points = points[cut:] + points[:cut]
        closed = k % 3 != 2
        mixed.append((closed, points, [rng.randrange(100) for _ in range(n if closed else n - 1)]))
    yield "mixed", mixed
    rng.shuffle(mixed)
    yield "mixed_shuffled", list(mixed)


def branches():
    rows = ["# case, then branches as given (in) and canonical (out): kind, sources, points; then the digest"]
    text = lambda tag, b: "\t".join([tag, "closed" if b[0] else "open", " ".join(map(str, b[2])),
                                     " ".join(f"{bits_signed(x)}" for p in b[1] for x in p)])
    for name, given in cases():
        rows.append(f"case\t{name}")
        rows += [text("in", b) for b in given]
        done = [(c, *canonical(c, uv, s)) for c, uv, s in given]
        done.sort(key=lambda b: (not b[0], b[1], b[2]))
        rows += [text("out", b) for b in done]
        rows.append(f"digest\t{digest(done)}")
    return "\n".join(rows) + "\n"


def bits_signed(x):
    return struct.pack(">d", x).hex()


def main():
    OUT.mkdir(exist_ok=True)
    bad = 0
    for name, text in [("planes.tsv", planes()), ("branches.txt", branches())]:
        path = OUT / name
        if "--check" in sys.argv:
            bad |= path.read_text() != text
        else:
            path.write_text(text)
    sys.exit(bad)


main()
