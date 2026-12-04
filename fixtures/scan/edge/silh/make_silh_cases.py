#!/usr/bin/env python3
"""Independent reference for SCAN.EDGE.EST.SILH (projected-silhouette edge method).
CC0-1.0 project data.

Stdlib only. Writes fixtures/scan/edge/silh/cases.txt: small meshes and clouds and the hit the
method must return at one station. The Rust test `crates/fid-scan-edge/tests/silh.rs` reads it;
nothing here comes from the crate. The method follows spec/scan/edge/est/silh/NODE.md and the
crate's `est::silh` module documentation, implemented here independently in exact rational
arithmetic (Fraction) on the binary values of the coordinates:

* Station: the first station of the edge x = 0, z = 0 along +y on the plane z = 0 with the
  material at x < 0 (the Rust test builds it with SCAN.EDGE.NOMEDGE and checks it is exactly
  p = 0, t = +y, n = +z, b = +x). So the station plane is y = 0 and u = x.
* Mesh: every triangle whose axis-aligned box lies within s of p is a candidate (the BVH sphere
  query is conservative; each case asserts that no box distance lies within 1e-9 of s, so the
  count is exactly these). Corner sides are the exact sign of y. All three corners on the plane:
  the cut is the three edges (0-1, 1-2, 2-0). Otherwise the cut points, in this order, are
  corner 0 if on the plane, the exact crossing of edge 0-1 if its corners lie strictly on
  opposite sides, corner 1, edge 1-2, corner 2, edge 2-0. Each cut segment is clipped to the
  ball |x - p| <= s: the clip points are the exact roots of the quadratic, evaluated in 60-digit
  decimals (Decimal.sqrt is correctly rounded, no platform libm). The winner is the largest
  exact u; ties to the lowest triangle index, then the first point in the order above; tied
  points (exactly equal u) and how many are another point are counted.
* Cloud: candidates are the samples in the box [p - s, p + s]; a sample qualifies when
  |x - p|^2 <= s^2 and |y| <= w exactly; the winner is the largest x, ties to the lowest index;
  the hit is the sample with y set to 0.

Robustness. The crate computes a crossing as a + l (b - a) in binary64 with l rounded, so its
crossing points differ from the exact ones by rounding. Each case is checked here to make the
expected result independent of that rounding: the crossings are also evaluated with Python
floats in the crate's documented order of operations, and the winner, the tie group and every
inside/outside decision must be the same for the exact and the rounded points; a clip point
must be the unique winner or lie more than 1e-9 below it. The script fails otherwise. Points
are compared by the test within 1e-12 m; for clouds (no arithmetic on the winner) exactly.

File format (LF, single spaces, lines starting with # are comments; every float is the
16 lowercase hex digits of its IEEE-754 bits, every expected value an exact decimal or a
40-digit decimal for a clip point):

  silh-cases 1
  case <name> mesh|cloud search=<hex> slab=<hex>|none
  v <x> <y> <z>                        a mesh vertex or a cloud sample, in index order
  t <i> <j> <k>                        a mesh triangle
  expect status=VALID candidates=<n> point=<x>,<y>,<z> u=<u> source=<src> tied=<n>
         tied_distinct=<n> qualifying=<n> limited=0|1 plane_offset=<d>
  expect status=NO_MATCH candidates=<n> reason=<code> count=<n>
  end

  src is triangle:<i>:vertex:<corner>, triangle:<i>:crossing:<edge>,
  triangle:<i>:search_boundary or sample:<i>.

Run:  python fixtures/scan/edge/silh/make_silh_cases.py [--check]
With --check nothing is written; the script exits non-zero if the file differs.
"""

import os
import struct
import sys
from decimal import Decimal, getcontext
from fractions import Fraction as F

getcontext().prec = 60

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "cases.txt")


def fl(x):
    """The nearest binary64 to the rational x (correctly rounded by CPython)."""
    return float(x)


def hexf(x):
    if x == 0.0:
        x = 0.0
    return "%016x" % struct.unpack(">Q", struct.pack(">d", x))[0]


def next_up(x):
    bits = struct.unpack(">Q", struct.pack(">d", x))[0]
    if x >= 0.0:
        bits += 1
    else:
        bits -= 1
    return struct.unpack(">d", struct.pack(">Q", bits))[0]


def dec(q, digits=40):
    """A decimal string of the rational q: exact when its expansion terminates, else rounded."""
    q = F(q)
    if q == 0:
        return "0"
    den = q.denominator
    twos = 0
    fives = 0
    while den % 2 == 0:
        den //= 2
        twos += 1
    while den % 5 == 0:
        den //= 5
        fives += 1
    if den == 1:
        k = twos if twos > fives else fives
        scaled = q * (F(10) ** k)
        n = scaled.numerator
        neg = n < 0
        if neg:
            n = -n
        s = str(n)
        if k > 0:
            if len(s) <= k:
                s = "0" * (k - len(s) + 1) + s
            s = s[: len(s) - k] + "." + s[len(s) - k :]
            s = s.rstrip("0").rstrip(".")
        return ("-" if neg else "") + s
    d = Decimal(q.numerator) / Decimal(q.denominator)
    return format(d, "." + str(digits) + "e")


def decd(d):
    if d == 0:
        return "0"
    return format(d, ".40e")


def sq(v):
    acc = F(0)
    for c in v:
        acc = acc + c * c
    return acc


def vsub(a, b):
    return [a[0] - b[0], a[1] - b[1], a[2] - b[2]]


def vdot(a, b):
    acc = F(0)
    for k in range(3):
        acc = acc + a[k] * b[k]
    return acc


def lerp_exact(a, b, l):
    return [a[k] + l * (b[k] - a[k]) for k in range(3)]


def crossing_rounded(a, b):
    """The crate's crossing in binary64, documented order (t = +y, p = 0)."""
    da = abs(a[1])
    db = abs(b[1])
    den = da + db
    if den > 0.0:
        l = da / den
    else:
        l = 0.5
    out = []
    for k in range(3):
        step = l * (b[k] - a[k])
        out.append(a[k] + step)
    return out


def sign(q):
    if q > 0:
        return 1
    if q < 0:
        return -1
    return 0


# ----------------------------------------------------------------------------- mesh reference


class Pt:
    """A candidate point: exact coordinates, the crate's rounded ones (None for a clip point)
    and its kind."""

    def __init__(self, exact, rounded, kind):
        self.exact = exact
        self.rounded = rounded
        self.kind = kind


def ball_roots(a, b, s):
    """The parameters l in [0, 1] where a + l (b - a) meets |x| = s, as Decimals (sorted)."""
    d = vsub(b, a)
    qa = sq(d)
    qb = 2 * vdot(a, d)
    qc = sq(a) - s * s
    disc = qb * qb - 4 * qa * qc
    if qa == 0 or disc < 0:
        return []
    r = Decimal(disc.numerator) / Decimal(disc.denominator)
    root = r.sqrt()
    da = Decimal(qa.numerator) / Decimal(qa.denominator)
    db = Decimal(qb.numerator) / Decimal(qb.denominator)
    return [(-db - root) / (2 * da), (-db + root) / (2 * da)]


def dpoint(a, b, l):
    out = []
    for k in range(3):
        ak = Decimal(a[k].numerator) / Decimal(a[k].denominator)
        bk = Decimal(b[k].numerator) / Decimal(b[k].denominator)
        out.append(ak + l * (bk - ak))
    return out


def clip(pa, pb, s, s2):
    """The candidates of cut segment pa pb within the ball (module docstring)."""
    ia = sq(pa.exact) <= s2
    ib = sq(pb.exact) <= s2
    for p, inside in ((pa, ia), (pb, ib)):
        if p.rounded is not None:
            ir = sq([F(c) for c in p.rounded]) <= s2
            assert ir == inside, "inside test depends on rounding"
            assert abs(sq(p.exact) - s2) > F(1, 10**9) or p.exact == [F(c) for c in p.rounded], "near sphere"
    if ia and ib:
        return [pa, pb]
    roots = ball_roots(pa.exact, pb.exact, s)
    if ia and not ib:
        return [pa, Pt(dpoint(pa.exact, pb.exact, roots[1]), None, ("search_boundary",))]
    if ib and not ia:
        return [Pt(dpoint(pa.exact, pb.exact, roots[0]), None, ("search_boundary",)), pb]
    if not roots or not (Decimal(0) < roots[0] < Decimal(1)) or not (Decimal(0) < roots[1] < Decimal(1)):
        return []
    assert roots[1] - roots[0] > Decimal("1e-6"), "grazing segment"
    return [
        Pt(dpoint(pa.exact, pb.exact, roots[0]), None, ("search_boundary",)),
        Pt(dpoint(pa.exact, pb.exact, roots[1]), None, ("search_boundary",)),
    ]


def box_dist2(tri):
    acc = F(0)
    for k in range(3):
        lo = tri[0][k]
        hi = tri[0][k]
        for v in tri[1:]:
            if v[k] < lo:
                lo = v[k]
            if v[k] > hi:
                hi = v[k]
        if lo > 0:
            acc = acc + lo * lo
        elif hi < 0:
            acc = acc + hi * hi
    return acc


def cut(tri_f):
    """The cut pieces of one triangle (floats in, Pt pieces out)."""
    ex = [[F(c) for c in v] for v in tri_f]
    sides = [sign(v[1]) for v in ex]
    if sides[0] == 0 and sides[1] == 0 and sides[2] == 0:
        p = [Pt(ex[k], list(tri_f[k]), ("vertex", k)) for k in range(3)]
        return [(p[0], p[1]), (p[1], p[2]), (p[2], p[0])]
    pts = []
    for k in range(3):
        j = (k + 1) % 3
        if sides[k] == 0:
            pts.append(Pt(ex[k], list(tri_f[k]), ("vertex", k)))
        if sides[k] * sides[j] < 0:
            a = ex[k]
            b = ex[j]
            l = abs(a[1]) / (abs(a[1]) + abs(b[1]))
            pts.append(Pt(lerp_exact(a, b, l), crossing_rounded(tri_f[k], tri_f[j]), ("crossing", k)))
    assert len(pts) <= 2
    if not pts:
        return []
    if len(pts) == 1:
        return [(pts[0],)]
    return [(pts[0], pts[1])]


def xval(c):
    if isinstance(c, Decimal):
        return c
    return Decimal(c.numerator) / Decimal(c.denominator)


def mesh_case(vertices, triangles, s):
    s_f = fl(s)
    s_ex = F(s_f)
    s2 = s_ex * s_ex
    cands = []
    for i, t in enumerate(triangles):
        tri = [[F(c) for c in vertices[k]] for k in t]
        d2 = box_dist2(tri)
        assert abs(d2 - s2) > F(1, 10**9), "box distance near s"
        if d2 <= s2:
            cands.append(i)
    points = []  # (triangle, Pt) in candidate order
    qualifying = 0
    beyond = 0
    for i in cands:
        tri_f = [vertices[k] for k in triangles[i]]
        pieces = cut(tri_f)
        if not pieces:
            continue
        found = []
        for piece in pieces:
            if len(piece) == 1:
                p = piece[0]
                inside = sq(p.exact) <= s2
                if p.rounded is not None:
                    assert (sq([F(c) for c in p.rounded]) <= s2) == inside
                if inside:
                    found.append(p)
            else:
                found.extend(clip(piece[0], piece[1], s_ex, s2))
        if found:
            qualifying += 1
            for p in found:
                points.append((i, p))
        else:
            beyond += 1
    if not points:
        return "status=NO_MATCH candidates=%d reason=no_cut_within_search count=%d" % (len(cands), beyond)
    # Exact decision.
    def winner(key):
        best = None
        group = []
        for idx, (i, p) in enumerate(points):
            u = key(p)
            if u is None:
                continue
            if best is None or u > best[0]:
                best = (u, idx)
                group = [idx]
            elif u == best[0]:
                group.append(idx)
        return best, group

    ex_best, ex_group = winner(lambda p: xval(p.exact[0]))
    # The crate's decision on its rounded points (clip points: the exact value stands in).
    def rounded_u(p):
        if p.rounded is None:
            return xval(p.exact[0])
        return Decimal(F(p.rounded[0]).numerator) / Decimal(F(p.rounded[0]).denominator)

    r_best, r_group = winner(rounded_u)
    assert ex_group == r_group, "tie group depends on rounding"
    wi, wp = points[ex_best[1]]
    for idx, (i, p) in enumerate(points):
        if idx in ex_group:
            if p.rounded is None:
                assert len(ex_group) == 1, "clip point in a tie"
            continue
        assert ex_best[0] - xval(p.exact[0]) > Decimal("1e-9"), "near tie"
    tied = len(ex_group) - 1
    distinct = 0
    for idx in ex_group[1:]:
        if [xval(c) for c in points[idx][1].exact] != [xval(c) for c in wp.exact]:
            distinct += 1
    kind = wp.kind
    if kind[0] == "search_boundary":
        src = "triangle:%d:search_boundary" % wi
        coords = [decd(c) for c in wp.exact]
        u = decd(wp.exact[0])
        limited = 1
    else:
        src = "triangle:%d:%s:%d" % (wi, kind[0], kind[1])
        coords = [dec(c) for c in wp.exact]
        u = dec(wp.exact[0])
        limited = 0
    off = coords[1]
    return (
        "status=VALID candidates=%d point=%s u=%s source=%s tied=%d tied_distinct=%d qualifying=%d "
        "limited=%d plane_offset=%s" % (len(cands), ",".join(coords), u, src, tied, distinct, qualifying, limited, off)
    )


# ----------------------------------------------------------------------------- cloud reference


def cloud_case(samples, s, w):
    s_ex = F(fl(s))
    w_ex = F(fl(w))
    s2 = s_ex * s_ex
    cands = []
    for i, x in enumerate(samples):
        ex = [F(c) for c in x]
        inbox = True
        for c in ex:
            if c < -s_ex or c > s_ex:
                inbox = False
        if inbox:
            cands.append(i)
    in_search = 0
    qualifying = 0
    best = None
    tied = 0
    distinct = 0
    for i in cands:
        ex = [F(c) for c in samples[i]]
        if sq(ex) > s2:
            continue
        in_search += 1
        if abs(ex[1]) > w_ex:
            continue
        qualifying += 1
        if best is None or ex[0] > F(samples[best][0]):
            best = i
            tied = 0
            distinct = 0
        elif ex[0] == F(samples[best][0]):
            tied += 1
            if list(samples[i]) != list(samples[best]):
                distinct += 1
    if best is None:
        return "status=NO_MATCH candidates=%d reason=no_sample_in_slab count=%d" % (len(cands), in_search)
    x = samples[best]
    point = [dec(F(x[0])), "0", dec(F(x[2]))]
    return (
        "status=VALID candidates=%d point=%s u=%s source=sample:%d tied=%d tied_distinct=%d qualifying=%d "
        "limited=0 plane_offset=%s" % (len(cands), ",".join(point), dec(F(x[0])), best, tied, distinct, qualifying,
                                       dec(F(x[1])))
    )


# ----------------------------------------------------------------------------- the cases


def extrude(profile, rows):
    """Vertices row-major: rows of (dx, y) applied to the (x, z) profile; cells split as
    [a, b, c] = [(r, k), (r, k+1), (r+1, k+1)] and [a, c, d] with d = (r+1, k)."""
    verts = []
    for dx, y in rows:
        for x, z in profile:
            verts.append((fl(F(x) + F(dx)), fl(F(y)), fl(F(z))))
    cols = len(profile)
    tris = []
    for r in range(len(rows) - 1):
        for k in range(cols - 1):
            a = r * cols + k
            b = a + 1
            c = a + cols + 1
            d = a + cols
            tris.append((a, b, c))
            tris.append((a, c, d))
    return verts, tris


def fv(*xs):
    return tuple(fl(F(x)) for x in xs)


def cases():
    out = []
    # A kinked crest: the silhouette is the kink, crossed on a vertical edge shared by two
    # triangles (a tie with itself).
    kink = [(-1, 0), (F(1, 2), 0), (F(3, 4), F(-1, 4)), (F(1, 2), F(-1, 2)), (-1, F(-1, 2))]
    v, t = extrude(kink, [(0, F(-3, 8)), (0, F(5, 8))])
    out.append(("kinked_crest", "mesh", 2, None, v, t))
    # A curved (rational-circle) round, the second row shifted 1/8 outward: the cut interpolates;
    # three distinct points tie at the outermost u (two vertical edges and a diagonal).
    arc = [(-1, 0), (0, 0), (F(7, 25), F(-1, 25)), (F(3, 5), F(-1, 5)), (F(4, 5), F(-2, 5)),
           (F(24, 25), F(-18, 25)), (1, -1), (1, F(-3, 2)), (-1, F(-3, 2))]
    v, t = extrude(arc, [(0, F(-1, 4)), (F(1, 8), F(3, 4))])
    out.append(("curved_skew", "mesh", 3, None, v, t))
    # A triangle lying in the station plane, closed off by two more (an open tetrahedron).
    v = [fv(F(-1, 2), 0, 0), fv(F(1, 4), 0, F(-1, 2)), fv(F(5, 8), 0, F(1, 4)), fv(0, 1, 0)]
    t = [(0, 1, 2), (0, 2, 3), (1, 3, 2)]
    out.append(("coplanar_triangle", "mesh", 2, None, v, t))
    # A slanted strip leaving the search sphere: the winner is the clip point.
    strip = [(F(-1, 2), F(-1, 8)), (F(1, 2), F(1, 8)), (F(3, 2), F(3, 8)), (3, F(3, 4))]
    v, t = extrude(strip, [(0, F(-1, 2)), (0, F(1, 2))])
    out.append(("clip_at_search", "mesh", F(3, 2), None, v, t))
    # A cut chord passing through the sphere with both ends outside: two clip points.
    v = [fv(F(-3, 2), F(-1, 2), F(1, 4)), fv(F(3, 2), F(-1, 2), F(1, 4)), fv(0, F(3, 2), F(1, 4))]
    t = [(0, 1, 2)]
    out.append(("chord_through_sphere", "mesh", 1, None, v, t))
    # The cut of a nearby triangle lies wholly beyond s; another triangle does not cut.
    v = [fv(F(1, 2), F(-9, 10), 0), fv(F(3, 2), F(1, 2), 0), fv(F(3, 2), F(-9, 10), 0),
         fv(0, F(1, 4), 0), fv(F(1, 2), F(1, 2), 0), fv(0, F(1, 2), F(1, 4))]
    t = [(0, 1, 2), (3, 4, 5)]
    out.append(("cut_beyond_search", "mesh", 1, None, v, t))
    # A mesh wholly on one side of the plane.
    v = [fv(0, F(1, 4), 0), fv(F(1, 2), F(1, 2), 0), fv(0, F(1, 2), F(1, 4))]
    out.append(("off_plane", "mesh", 1, None, v, [(0, 1, 2)]))
    # An edge in the plane at constant u: two distinct corners tie inside one triangle.
    v = [fv(F(1, 2), 0, F(1, 4)), fv(F(1, 2), 0, F(-1, 4)), fv(F(-1, 2), F(1, 2), 0)]
    out.append(("edge_in_plane_tie", "mesh", 2, None, v, [(0, 1, 2)]))
    # A sliver: corner 2 sits 2^-40 off the line of the crossing edge, on the plane.
    v = [fv(0, F(-1, 2), 0), fv(1, F(1, 2), 0), fv(F(1, 2), 0, F(1, 2**40))]
    out.append(("sliver", "mesh", 2, None, v, [(0, 1, 2)]))
    # Corners a subnormal away from the plane on both sides.
    tiny = F(1, 2**1074)
    v = [fv(F(1, 4), -tiny, 0), fv(F(3, 4), tiny, F(1, 2)), fv(F(1, 4), F(1, 2), 1)]
    out.append(("subnormal_sides", "mesh", 2, None, v, [(0, 1, 2)]))
    # Cloud: exact ball and slab boundaries, a distinct tie and a duplicate.
    q = 0.25
    v = [fv(F(3, 4), 0, 1), fv(1, F(1, 4), 0), (fl(F(11, 10)), next_up(q), 0.0), (next_up(1.25), 0.0, 0.0),
         fv(1, F(-1, 4), F(1, 4)), fv(F(-1, 2), F(1, 10), 0), fv(1, F(1, 4), 0), fv(F(6, 5), 0, F(9, 25))]
    out.append(("cloud_boundaries", "cloud", F(5, 4), F(1, 4), v, None))
    # Cloud on a rational circle, the outermost sample outside the slab.
    circle = [(0, 1), (F(7, 25), F(24, 25)), (F(3, 5), F(4, 5)), (F(4, 5), F(3, 5)), (F(24, 25), F(7, 25)), (1, 0)]
    ys = [F(-1, 8), 0, F(1, 16), F(-3, 16), F(3, 16), F(1, 4)]
    v = []
    for (sn, cs), y in zip(circle, ys):
        v.append(fv(sn / 2, y, (cs - 1) / 2))
    v.append(fv(F(3, 5), F(1, 4), F(-3, 10)))
    out.append(("cloud_circle", "cloud", 1, F(3, 16), v, None))
    # Samples within s but outside the slab, and one outside the box.
    v = [fv(F(1, 10), F(3, 10), 0), fv(F(1, 5), F(-3, 10), 0), fv(5, 5, 5)]
    out.append(("cloud_outside_slab", "cloud", 1, F(1, 4), v, None))
    # Nothing within s.
    v = [fv(3, 0, 0), fv(0, 3, 0)]
    out.append(("cloud_far", "cloud", 1, F(1, 4), v, None))
    return out


def render():
    lines = [
        "# SCAN.EDGE.EST.SILH reference cases, written by make_silh_cases.py (CC0-1.0). Do not edit.",
        "silh-cases 1",
    ]
    for name, kind, s, w, verts, tris in cases():
        slab = hexf(fl(w)) if w is not None else "none"
        lines.append("case %s %s search=%s slab=%s" % (name, kind, hexf(fl(s)), slab))
        for x in verts:
            lines.append("v %s %s %s" % (hexf(x[0]), hexf(x[1]), hexf(x[2])))
        if tris is not None:
            for a, b, c in tris:
                lines.append("t %d %d %d" % (a, b, c))
            lines.append("expect " + mesh_case(verts, tris, F(s)))
        else:
            lines.append("expect " + cloud_case(verts, F(s), F(w)))
        lines.append("end")
    return "\n".join(lines) + "\n"


def main():
    check = "--check" in sys.argv[1:]
    text = render()
    if check:
        with open(OUT, "r", encoding="utf-8", newline="") as f:
            old = f.read()
        if old != text:
            sys.stderr.write("cases.txt differs from the reference; rerun make_silh_cases.py\n")
            sys.exit(1)
        print("ok: cases.txt matches")
        return
    with open(OUT, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)
    print("wrote", OUT)


if __name__ == "__main__":
    main()
