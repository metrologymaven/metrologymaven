#!/usr/bin/env python3
"""Independent reference for SCAN.EDGE.EST.TANG (tangency-break edge method).
CC0-1.0 project data.

Stdlib only. Writes fixtures/scan/edge/tang/cases.txt: small clouds and meshes and the hit the
method must return at one station. The Rust test `crates/fid-scan-edge/tests/tang.rs` reads it;
nothing here comes from the crate. The method follows spec/scan/edge/est/tang/NODE.md and the
crate's `est::tang` module documentation, implemented here independently in exact rational
arithmetic (Fraction) on the binary values of the inputs, with angles in 60-digit decimals:

* Station: the first station of the edge x = 0, z = 0 along +y on the plane z = 0 with the
  material at x < 0 (the Rust test builds it with SCAN.EDGE.NOMEDGE and checks it is exactly
  p = 0, t = +y, n = +z, b = +x). So the station plane is y = 0, u = x and v = z.
* Cloud: the candidates are the samples in the box [-s, s]^3. A slab sample has
  x^2 + y^2 + z^2 <= s^2 and |y| <= w (exact). Its normal is its measured normal m.
* Mesh: the candidates are the triangles whose axis-aligned box lies within s of p (the BVH
  sphere query is conservative; each case asserts that no squared box distance lies within a
  relative 1e-6 of s^2, so the count is exactly these). Each is cut by the plane y = 0 (corner
  sides by the exact sign of y; cut points in the order corner 0 if on the plane, the exact
  crossing of edge 0-1 if its corners lie strictly on opposite sides, corner 1, edge 1-2,
  corner 2, edge 2-0). The sample is the midpoint of the two cut points; the centroid
  (a + b + c) / 3 when all corners lie in the plane; none when there are fewer than two cut
  points. Its normal is the face normal (b - a) x (c - a); a triangle whose cross product is
  the zero vector has none and is counted as skipped when its sample is a slab sample.
* The usable samples are ordered by exact x, then x, y, z, then the normal's components, then
  the lowest index. The angle of a sample is
  acos(m_z / |m|) (m . n with n = +z), here acos(c) = 2 atan(sqrt((1 - c) / (1 + c))) with atan
  by argument halving and its Taylor series and Decimal.sqrt (correctly rounded): no platform
  libm (the crate evaluates the same angle as atan2(|m x n|, m . n)). A sample exceeds when its angle is greater than theta (the exact binary value of the
  parameter; the default is the double nearest pi/6, pi by Machin's formula).
* The run start i is the first sample starting k consecutive exceeding samples; with fewer than
  k + 1 usable samples the hit is NO_MATCH too_few_samples, with no run no_tangency_break, with
  i = 0 break_at_first_sample. Otherwise lambda = (theta - a(i-1)) / (a(i) - a(i-1)) and the
  point is x(i-1) + lambda (x(i) - x(i-1)) with y set to 0 (the projection onto the plane).

Robustness. The crate rounds the angles (fid-num atan2), and for meshes the cut points and face
normals. Each case is checked here so that its expected result does not depend on that: every
usable angle lies more than 1e-9 rad from theta, every mesh sample more than 1e-12 m from the
ball and slab boundaries, and distinct mesh samples differ in x by more than 1e-12 m. The
script fails otherwise. The test compares points, lambda and angles within 1e-12.

File format (LF, single spaces, lines starting with # are comments; every input float is the
16 lowercase hex digits of its IEEE-754 bits, every expected real a 40-digit decimal):

  tang-cases 1
  case <name> cloud|mesh search=<hex> slab=<hex> theta=<hex>|default persistence=<n>|default
  v <x> <y> <z> [<nx> <ny> <nz>]        a cloud sample with its normal, or a mesh vertex
  t <i> <j> <k>                         a mesh triangle
  expect status=VALID candidates=<n> point=<x>,<y>,<z> u=<u> v=<v> lambda=<l>
         before=<src> start=<src> before_angle=<a> start_angle=<a> usable=<n> no_normal=<n>
         tied_before=<n> tied_start=<n>
  expect status=NO_MATCH candidates=<n> reason=<code> usable=<n> needed=<n> no_normal=<n>
  end

  src is sample:<i> or triangle:<i>; needed is k + 1 (written for every NO_MATCH).

Run:  python fixtures/scan/edge/tang/make_tang_cases.py [--check]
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

FRAC_PI_6_BITS = 0x3FE0C152382D7366
FRAC_PI_4_BITS = 0x3FE921FB54442D18


def hexf(x):
    if x == 0.0:
        x = 0.0
    return "%016x" % struct.unpack(">Q", struct.pack(">d", x))[0]


def from_bits(b):
    return struct.unpack(">d", struct.pack(">Q", b))[0]


def dec_of(q):
    q = F(q)
    return Decimal(q.numerator) / Decimal(q.denominator)


def decd(d):
    if d == 0:
        return "0"
    return format(d, ".40e")


# ----------------------------------------------------------------------------- 60-digit angles


def atan_small(x):
    """atan(x) for a Decimal |x| <= 0.1 by its Taylor series."""
    x2 = x * x
    term = x
    total = x
    k = 1
    eps = Decimal(10) ** -70
    while True:
        term = -term * x2
        add = term / (2 * k + 1)
        total = total + add
        if abs(add) < eps:
            break
        k = k + 1
    return total


def atan(x):
    """atan(x) for a Decimal x >= 0: halve the angle until x <= 0.1, then the series."""
    doublings = 0
    while x > Decimal("0.1"):
        x = x / (1 + (1 + x * x).sqrt())
        doublings = doublings + 1
    return atan_small(x) * (2 ** doublings)


def acos(c):
    """acos(c) for a Decimal c in (-1, 1]."""
    assert Decimal(-1) < c <= Decimal(1)
    if c == 1:
        return Decimal(0)
    return 2 * atan(((1 - c) / (1 + c)).sqrt())


PI = 16 * atan(Decimal(1) / 5) - 4 * atan(Decimal(1) / 239)
assert struct.unpack(">Q", struct.pack(">d", float(PI / 6)))[0] == FRAC_PI_6_BITS
assert struct.unpack(">Q", struct.pack(">d", float(PI / 4)))[0] == FRAC_PI_4_BITS


def angle_of(m):
    """acos(m_z / |m|) of an exact normal m."""
    n2 = F(0)
    for c in m:
        n2 = n2 + c * c
    assert n2 > 0
    length = dec_of(n2).sqrt()
    c = dec_of(m[2]) / length
    if c > 1:
        c = Decimal(1)
    return acos(c)


# ----------------------------------------------------------------------------- the reference


def inside(x, s):
    acc = F(0)
    for c in x:
        acc = acc + c * c
    return acc <= s * s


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


def cross(a, b):
    return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]


def sub(a, b):
    return [a[0] - b[0], a[1] - b[1], a[2] - b[2]]


def decide(samples, candidates, theta, k, no_normal):
    """samples: (x exact, normal exact, source string, index), the usable slab samples."""
    usable = len(samples)
    needed = k + 1
    if usable < needed:
        return "status=NO_MATCH candidates=%d reason=too_few_samples usable=%d needed=%d no_normal=%d" % (
            candidates, usable, needed, no_normal)
    # Exact u (= x), then the coordinates, then the normal, then the index.
    order = sorted(samples, key=lambda s: (s[0][0], s[0][0], s[0][1], s[0][2], s[1][0], s[1][1], s[1][2], s[3]))
    th = dec_of(theta)
    angles = []
    for s in order:
        a = angle_of(s[1])
        assert abs(a - th) > Decimal("1e-9"), "angle too close to theta"
        angles.append(a)
    start = None
    run = 0
    for j in range(usable):
        if angles[j] > th:
            if run == 0:
                first = j
            run = run + 1
            if run >= k:
                start = first
                break
        else:
            run = 0
    if start is None:
        return "status=NO_MATCH candidates=%d reason=no_tangency_break usable=%d needed=%d no_normal=%d" % (
            candidates, usable, needed, no_normal)
    if start == 0:
        return "status=NO_MATCH candidates=%d reason=break_at_first_sample usable=%d needed=%d no_normal=%d" % (
            candidates, usable, needed, no_normal)
    b = start - 1
    a0 = angles[b]
    a1 = angles[start]
    lam = (th - a0) / (a1 - a0)
    x0 = [dec_of(c) for c in order[b][0]]
    x1 = [dec_of(c) for c in order[start][0]]
    pt = [x0[c] + lam * (x1[c] - x0[c]) for c in range(3)]
    pt[1] = Decimal(0)

    def ties(i):
        n = 0
        for j in range(usable):
            if j != i and order[j][0][0] == order[i][0][0]:
                n = n + 1
        return n

    return (
        "status=VALID candidates=%d point=%s,%s,%s u=%s v=%s lambda=%s before=%s start=%s before_angle=%s "
        "start_angle=%s usable=%d no_normal=%d tied_before=%d tied_start=%d"
        % (candidates, decd(pt[0]), decd(pt[1]), decd(pt[2]), decd(pt[0]), decd(pt[2]), decd(lam),
           order[b][2], order[start][2], decd(a0), decd(a1), usable, no_normal, ties(b), ties(start))
    )


def cloud_case(verts, s, w, theta, k):
    candidates = 0
    samples = []
    for i, v in enumerate(verts):
        x = [F(c) for c in v[:3]]
        if all(-s <= c <= s for c in x):
            candidates = candidates + 1
        else:
            continue
        if not inside(x, s) or abs(x[1]) > w:
            continue
        m = [F(c) for c in v[3:]]
        samples.append((x, m, "sample:%d" % i, i))
    return decide(samples, candidates, theta, k, 0)


def cut_sample(tri):
    """The sample of a triangle cut by the plane y = 0: the midpoint of its cut segment, its
    centroid if it lies in the plane, None if it misses or only touches the plane."""
    side = [sgn(v[1]) for v in tri]
    if side == [0, 0, 0]:
        return [(tri[0][j] + tri[1][j] + tri[2][j]) / 3 for j in range(3)]
    pts = []
    for k in range(3):
        a = tri[k]
        b = tri[(k + 1) % 3]
        if side[k] == 0:
            pts.append(a)
        if side[k] * side[(k + 1) % 3] < 0:
            l = abs(a[1]) / (abs(a[1]) + abs(b[1]))
            pts.append([a[j] + l * (b[j] - a[j]) for j in range(3)])
    if len(pts) < 2:
        return None
    assert len(pts) == 2
    return [(pts[0][j] + pts[1][j]) / 2 for j in range(3)]


def sgn(q):
    if q > 0:
        return 1
    if q < 0:
        return -1
    return 0


def mesh_case(verts, tris, s, w, theta, k):
    vx = [[F(c) for c in v] for v in verts]
    candidates = 0
    samples = []
    no_normal = 0
    xs = []
    for ti, (a, b, c) in enumerate(tris):
        tri = [vx[a], vx[b], vx[c]]
        d2 = box_dist2(tri)
        assert abs(d2 - s * s) > F(1, 10**6) * s * s, "box distance near the search radius"
        if d2 > s * s:
            continue
        candidates = candidates + 1
        cen = cut_sample(tri)
        if cen is None:
            continue
        r2 = F(0)
        for q in cen:
            r2 = r2 + q * q
        margin = F(1, 10**12)
        assert abs(dec_of(r2).sqrt() - dec_of(s)) > dec_of(margin), "sample near the ball"
        assert abs(abs(cen[1]) - w) > margin, "sample near the slab boundary"
        if not inside(cen, s) or abs(cen[1]) > w:
            continue
        nrm = cross(sub(tri[1], tri[0]), sub(tri[2], tri[0]))
        if nrm == [0, 0, 0]:
            no_normal = no_normal + 1
            continue
        for other in xs:
            assert other == cen[0] or abs(other - cen[0]) > margin, "samples too close in x"
        xs.append(cen[0])
        samples.append((cen, nrm, "triangle:%d" % ti, ti))
    return decide(samples, candidates, theta, k, no_normal)


# ----------------------------------------------------------------------------- the cases

# Rational unit normals in the x-z plane, (sin a, 0, cos a), with their angle a to +z.
N0 = (F(0), F(1))          # 0 deg
N16 = (F(7, 25), F(24, 25))  # 16.26 deg
N22 = (F(5, 13), F(12, 13))  # 22.62 deg
N28 = (F(8, 17), F(15, 17))  # 28.07 deg
N36 = (F(3, 5), F(4, 5))     # 36.87 deg
N43 = (F(20, 29), F(21, 29))  # 43.60 deg
N53 = (F(4, 5), F(3, 5))     # 53.13 deg
N67 = (F(12, 13), F(5, 13))  # 67.38 deg
N73 = (F(24, 25), F(7, 25))  # 73.74 deg


def sample(x, y, z, nrm):
    return (float(F(x)), float(F(y)), float(F(z)), float(nrm[0]), 0.0, float(nrm[1]))


def cases():
    out = []
    # A spike (one sample above 30 degrees) before the real run; samples given out of u order,
    # one off the plane inside the slab, one beyond the slab, one beyond the search.
    profile = [(-6, N0), (-5, N0), (-4, N16), (-3, N22), (-2, N36), (-1, N28), (0, N22), (1, N43), (2, N53),
               (3, N67), (4, N73)]
    v = []
    for j, (q, nrm) in reversed(list(enumerate(profile))):
        z = F(-q * q, 64) if q > 0 else F(0)
        y = F(1, 32) if j % 3 == 0 else F(0)
        v.append(sample(F(q, 8), y, z, nrm))
    v.append(sample(F(1, 16), F(3, 16), 0, N73))   # beyond the slab (|y| > w)
    v.append(sample(F(9, 8), 0, 0, N73))           # beyond the search (|x| > s), outside the box
    v.append(sample(F(7, 8), F(7, 8), 0, N73))     # in the box, beyond the search
    out.append(("cloud_spike_then_run", "cloud", F(1), F(1, 8), None, None, v, None))
    out.append(("cloud_spike_k1", "cloud", F(1), F(1, 8), None, 1, v, None))
    out.append(("cloud_theta45_k2", "cloud", F(1), F(1, 8), FRAC_PI_4_BITS, 2, v, None))
    # Three rows at y = -w, 0 and +w (both slab bounds included) and one row just beyond: equal u
    # within a column, decided by index; the break column has a sample below theta in its middle.
    w = F(1, 16)
    beyond = F(from_bits(struct.unpack(">Q", struct.pack(">d", float(w)))[0] + 1))
    cols = [(-3, [N0, N0, N0, N36]), (-2, [N16, N16, N16, N16]), (-1, [N22, N28, N22, N22]),
            (0, [N36, N22, N43, N0]), (1, [N43, N36, N53, N0]), (2, [N53, N53, N53, N53]),
            (3, [N67, N67, N67, N67])]
    v = []
    for q, ns in cols:
        for y, nrm in zip([-w, F(0), w, beyond], ns):
            v.append(sample(F(q, 8), y, F(-q, 16) + y / 2, nrm))
    v.append(sample(F(1, 2), 0, 0, N0))   # exactly on the search sphere (s = 1/2): included
    out.append(("cloud_ties_and_bounds", "cloud", F(1, 2), w, None, None, v, None))
    # Fewer than k + 1 usable samples.
    v = [sample(F(-1, 8), 0, 0, N0), sample(0, 0, 0, N43), sample(F(1, 8), 0, 0, N53),
         sample(F(1, 4), F(1, 2), 0, N53)]
    out.append(("cloud_too_few", "cloud", F(1), F(1, 8), None, None, v, None))
    # No run of three above 30 degrees (two runs of two).
    v = [sample(F(q, 8), 0, 0, nrm) for q, nrm in [(-2, N0), (-1, N36), (0, N43), (1, N22), (2, N53), (3, N67),
                                                     (4, N28)]]
    out.append(("cloud_no_break", "cloud", F(1), F(1, 8), None, None, v, None))
    # The run starts at the innermost sample.
    v = [sample(F(q, 8), 0, 0, nrm) for q, nrm in [(-2, N36), (-1, N43), (0, N53), (1, N22)]]
    out.append(("cloud_first_sample", "cloud", F(1), F(1, 8), None, None, v, None))
    # A folded strip: a polyline in x-z swept over y in [-d, d], two triangles per cell wound
    # outward, plus a triangle with a repeated vertex (no face normal) in the slab.
    poly = [(-8, 0), (-4, 0), (0, -1), (3, -3), (5, -6), (6, -8), (7, -11)]
    d = F(1, 16)
    verts = []
    for (px, pz) in poly:
        verts.append((float(F(px, 16)), float(-d), float(F(pz, 16))))
    for (px, pz) in poly:
        verts.append((float(F(px, 16)), float(d), float(F(pz, 16))))
    m = len(poly)
    tris = []
    for j in range(m - 1):
        a, b2, c, dd = j, j + 1, m + j + 1, m + j
        tris.append((a, b2, c))
        tris.append((a, c, dd))
    tris.append((1, 1, m + 2))
    out.append(("mesh_strip", "mesh", F(1), F(1, 16), None, None, verts, tris))
    out.append(("mesh_strip_theta45_k1", "mesh", F(1), F(1, 16), FRAC_PI_4_BITS, 1, verts, tris))
    # The same strip with a search that keeps only the inner cells.
    out.append(("mesh_strip_small_search", "mesh", F(3, 16), F(1, 16), None, None, verts, tris))
    # The strip plus a triangle lying in the station plane (its sample is its centroid, normal
    # along y: 90 degrees) among the inner cells, and a triangle touching the plane at one corner
    # (no cut segment, no sample).
    extra = list(verts)
    base = len(extra)
    for q in [(F(-27, 64), 0, F(1, 8)), (F(-25, 64), 0, F(1, 8)), (F(-26, 64), 0, F(5, 32)),
              (F(-11, 32), 0, F(1, 5)), (F(-21, 64), F(1, 32), F(1, 5)), (F(-23, 64), F(1, 32), F(3, 16))]:
        extra.append(tuple(float(F(c)) for c in q))
    more = tris + [(base, base + 1, base + 2), (base + 3, base + 4, base + 5)]
    out.append(("mesh_coplanar_and_touching", "mesh", F(1), F(1, 16), None, None, extra, more))
    out.append(("mesh_coplanar_k1", "mesh", F(1), F(1, 16), None, 1, extra, more))
    return out


def render():
    lines = [
        "# SCAN.EDGE.EST.TANG reference cases, written by make_tang_cases.py (CC0-1.0). Do not edit.",
        "tang-cases 1",
    ]
    for name, kind, s, w, theta_bits, k, verts, tris in cases():
        theta = from_bits(theta_bits if theta_bits is not None else FRAC_PI_6_BITS)
        kk = k if k is not None else 3
        lines.append("case %s %s search=%s slab=%s theta=%s persistence=%s" % (
            name, kind, hexf(float(s)), hexf(float(w)), hexf(theta) if theta_bits is not None else "default",
            str(k) if k is not None else "default"))
        for x in verts:
            lines.append("v " + " ".join(hexf(c) for c in x))
        if tris is not None:
            for a, b, c in tris:
                lines.append("t %d %d %d" % (a, b, c))
            lines.append("expect " + mesh_case(verts, tris, F(s), F(w), F(theta), kk))
        else:
            lines.append("expect " + cloud_case(verts, F(s), F(w), F(theta), kk))
        lines.append("end")
    return "\n".join(lines) + "\n"


def main():
    check = "--check" in sys.argv[1:]
    text = render()
    if check:
        with open(OUT, "r", encoding="utf-8", newline="") as f:
            old = f.read()
        if old != text:
            sys.stderr.write("cases.txt differs from the reference; rerun make_tang_cases.py\n")
            sys.exit(1)
        print("ok: cases.txt matches")
        return
    with open(OUT, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)
    print("wrote", OUT)


if __name__ == "__main__":
    main()
