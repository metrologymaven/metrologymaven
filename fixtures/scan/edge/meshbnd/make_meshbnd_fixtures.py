#!/usr/bin/env python3
"""Independent reference for SCAN.EDGE.MESHBND (edge extraction, mesh free-boundary method).
CC-BY-4.0 project data.

Stdlib only. Writes three actual meshes and the expected hits:

  fixtures/scan/edge_plate_trimmed/mesh.txt    the 200 x 100 mm plate of
                                               fixtures/scan/edge_plate/body.txt meshed with its
                                               +x edge trimmed 0.5 mm short (x = 0.0995) and the
                                               whole sheet raised 0.1 mm (z = 0.0001); free
                                               boundary, interior vertices jittered (seed 53)
  fixtures/scan/edge_plate_notch/mesh.txt      the same with a 20 mm missing section of the +x
                                               edge (|y| < 0.01, 5 mm deep: x > 0.0945)
  fixtures/scan/edge/meshbnd/cylinder_mesh.txt the cylinder face of
                                               fixtures/scan/edge_cylinder_trim/body.txt meshed
                                               at radius 0.0401 (raised 0.1 mm) from z = -0.0095
                                               (0.5 mm above the bottom circle) to z = -0.001,
                                               chords at jittered angles (seed 53)
  fixtures/scan/edge/meshbnd/cases.txt         the cases and their expected hits

The Rust test `crates/fid-scan-edge/tests/meshbnd.rs` reads these files; nothing here comes from
the crate. The method follows spec/scan/edge/meshbnd/NODE.md and the crate's `extract` module
documentation, implemented here differently:

* Free boundary edges: a dict from the undirected vertex pair (lo, hi) of every triangle with
  three distinct vertex indexes to its uses; an edge used once is free. Edge index = position
  in ascending (lo, hi) order.
* Stations: the NOMEDGE rules (s_i = i d; open chain while s_i <= L + tol; a station within tol
  of a junction belongs to the later piece, at its start; tol = 1e-12 + 1e-12 L), evaluated
  exactly: lines in rational arithmetic, the circle with sine and cosine by Taylor series and
  pi by Machin's formula in 60-digit decimals (no platform libm).
* Candidates: every free boundary edge whose axis-aligned box lies within the search distance
  s of the station point (the BVH sphere query is conservative, so it returns at least these;
  a station is only "robust" when no box distance lies within 1e-9 m of s, so the count is
  exactly these).
* Crossing with the plane through p normal to t, in exact rational arithmetic (Fraction) on
  the binary values of the vertices: both ends on the plane -> the segment point nearest p
  (in_plane); one end -> that end (at_vertex); opposite sides -> the exact intersection
  (interior). Nearest crossing with |x - p| <= s; ties (equal exact distance) to the lowest
  edge index, with the number of tied crossings and how many of them are another point.
  Otherwise NO_MATCH: no_free_boundary when the mesh has no free edge, else
  no_crossing_within_search with the count of crossings beyond s.

Robustness. The crate's stations come from its own quadrature, within about 1e-15 m of the
exact ones used here. Each expected status is checked here to be stable: the hit is recomputed
with p moved 1e-10 m along t (forwards at a piece start, backwards at a piece end, both ways
elsewhere), and the status must not change and the point must move less than 1e-8 m; the script
fails otherwise. A hit is marked robust=1 (then edge, crossing, ties, candidate and beyond counts
are compared exactly) only when every candidate crossing is interior with its parameter in
[1e-6, 1 - 1e-6], the nearest two crossing distances differ by more than 1e-9 m, and no
crossing or box distance lies within 1e-9 m of s; otherwise only status, point and distance
are compared (robust=0).

Pseudo-random jitter: splitmix64 seeded with 53, uniform u = (z >> 11) / 2^53, offsets
(u - 1/2) * amplitude added in exact rationals and rounded once to the nearest double.
Floats are written with Python's shortest round-trip repr.

File formats (LF, fields separated by single spaces, lines starting with # are comments):

  mesh files (the SCAN.POLY.QUAL fixture format):
    frame <32 hex digits>
    v <x> <y> <z>        vertices in index order, metres
    t <a> <b> <c>        triangles in index order

  cases.txt:
    case <name> mesh=<file> body=<file> face=<label> edges=<l,l,...> spacing=<d> search=<s>
         stations=<n> boundary_edges=<m>
    hit <name> <i> p=<x>,<y>,<z> t=<x>,<y>,<z> status=VALID point=<x>,<y>,<z> distance=<d>
        edge=<index> crossing=<interior|at_vertex|in_plane> tied=<n> distinct=<n>
        candidates=<n> beyond=<n> robust=<0|1>
    hit <name> <i> p=.. t=.. status=NO_MATCH reason=<code> candidates=<n> beyond=<n>
        robust=<0|1>

(each record on one line; <file> relative to the repository root).
Run:  python fixtures/scan/edge/meshbnd/make_meshbnd_fixtures.py [--check]
With --check nothing is written; the script exits non-zero if a file differs.
"""

import os
import sys
from decimal import Decimal, getcontext
from fractions import Fraction as Q

getcontext().prec = 60

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.normpath(os.path.join(HERE, "..", "..", "..", ".."))

FRAME = "5ca0ed9e0b0d0000000000000000053a"
SEED = 53
MASK64 = (1 << 64) - 1
PERTURB = Q(1, 10 ** 10)
MARGIN = Q(1, 10 ** 9)
LAMBDA_MARGIN = Q(1, 10 ** 6)
HALF_PI_F = 1.5707963267948966  # the double nearest pi/2, as in edge_cylinder_trim/body.txt


# ---------------------------------------------------------------- numbers

class SplitMix64:
    def __init__(self, seed):
        self.state = seed & MASK64

    def next(self):
        self.state = (self.state + 0x9E3779B97F4A7C15) & MASK64
        z = self.state
        z = ((z ^ (z >> 30)) * 0xBF58476D1CE4E5B9) & MASK64
        z = ((z ^ (z >> 27)) * 0x94D049BB133111EB) & MASK64
        return z ^ (z >> 31)

    def uniform(self):
        return Q(self.next() >> 11, 1 << 53)


def dec_pi():
    def atan_inv(n):
        n = Decimal(n)
        n2 = n * n
        power = Decimal(1) / n
        total = power
        k = 1
        while True:
            power = power / n2
            term = power / (2 * k + 1)
            if term < Decimal("1e-65"):
                return total
            if k % 2 == 1:
                total = total - term
            else:
                total = total + term
            k += 1

    return 16 * atan_inv(5) - 4 * atan_inv(239)


PI = dec_pi()


def dec_sin_cos(x):
    """Taylor series of sine and cosine of the Decimal x (|x| <= 2)."""
    s_term = x
    s_total = x
    c_term = Decimal(1)
    c_total = Decimal(1)
    k = 1
    while True:
        c_term = -c_term * x * x / ((2 * k - 1) * (2 * k))
        s_term = -s_term * x * x / ((2 * k) * (2 * k + 1))
        if abs(c_term) < Decimal("1e-65") and abs(s_term) < Decimal("1e-65"):
            return s_total, c_total
        c_total = c_total + c_term
        s_total = s_total + s_term
        k += 1


def qd(x):
    """Exact rational of a Decimal or float."""
    return Q(x)


def isqrt_q(x):
    """Square root of a non-negative rational as a Decimal (60 digits)."""
    return (Decimal(x.numerator) / Decimal(x.denominator)).sqrt()


def ffloat(x):
    """Nearest double to a rational."""
    return float(x)


def rep(x):
    r = repr(float(x))
    return r


def rep3(v):
    return ",".join(rep(ffloat(c)) for c in v)


def vsub(a, b):
    return [a[0] - b[0], a[1] - b[1], a[2] - b[2]]


def vdot(a, b):
    total = Q(0)
    for k in range(3):
        total = total + a[k] * b[k]
    return total


def vlerp(a, b, lam):
    return [a[k] + lam * (b[k] - a[k]) for k in range(3)]


def sign(x):
    if x > 0:
        return 1
    if x < 0:
        return -1
    return 0


# ---------------------------------------------------------------- meshes

def mesh_text(title, vertices, triangles):
    lines = [
        "# SCAN.EDGE.MESHBND fixture %s. CC-BY-4.0." % title,
        "# Written by fixtures/scan/edge/meshbnd/make_meshbnd_fixtures.py (independent of the crate).",
        "# Vertices `v x y z` (metres) and triangles `t a b c`, in index order.",
        "frame " + FRAME,
    ]
    for v in vertices:
        lines.append("v %s %s %s" % (rep(v[0]), rep(v[1]), rep(v[2])))
    for t in triangles:
        lines.append("t %d %d %d" % (t[0], t[1], t[2]))
    return "\n".join(lines) + "\n"


def plate_mesh(notch):
    """The trimmed, raised plate (notch=False) or the same with a notch."""
    rng = SplitMix64(SEED)
    nx, ny = 20, 10
    x0, x_right = Q(-1, 10), Q(995, 10000)
    if notch:
        x_wall = Q(945, 10000)
        dx = (x_wall - x0) / (nx - 1)
        xs = [x0 + i * dx for i in range(nx)] + [x_right]
    else:
        dx = (x_right - x0) / nx
        xs = [x0 + i * dx for i in range(nx + 1)]
    dy = Q(1, 100)
    ys = [Q(-5, 100) + j * dy for j in range(ny + 1)]
    z = float(Q(1, 10000))
    fixed_x_cols = {0, nx} | ({nx - 1} if notch else set())
    fixed_y_rows = {0, ny} | ({4, 6} if notch else set())
    pos = {}
    for j in range(ny + 1):
        for i in range(nx + 1):
            ux = rng.uniform()
            uy = rng.uniform()
            x = xs[i]
            y = ys[j]
            if i not in fixed_x_cols:
                x = x + (ux - Q(1, 2)) * (Q(6, 10) * dx)
            if j not in fixed_y_rows:
                y = y + (uy - Q(1, 2)) * (Q(6, 10) * dy)
            pos[(i, j)] = (ffloat(x), ffloat(y), z)
    quads = []
    for j in range(ny):
        for i in range(nx):
            diag = rng.next() & 1
            if notch and i == nx - 1 and j in (4, 5):
                continue
            quads.append((i, j, diag))
    return number_mesh(pos, quads)


def number_mesh(pos, quads):
    tris_g = []
    for (i, j, diag) in quads:
        a, b, c, d = (i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)
        if diag == 0:
            tris_g.append((a, b, c))
            tris_g.append((a, c, d))
        else:
            tris_g.append((a, b, d))
            tris_g.append((b, c, d))
    used = set()
    for t in tris_g:
        for g in t:
            used.add(g)
    keys = sorted(used, key=lambda g: (g[1], g[0]))
    index = {}
    vertices = []
    for g in keys:
        index[g] = len(vertices)
        vertices.append(pos[g])
    triangles = [tuple(index[g] for g in t) for t in tris_g]
    return vertices, triangles


def cylinder_mesh():
    rng = SplitMix64(SEED)
    nj = 24
    radius = Q(401, 10000)
    zs = [Q(-95, 10000), Q(-7, 1000), Q(-4, 1000), Q(-1, 1000)]
    step = PI / 2 / nj
    pos = {}
    for k in range(len(zs)):
        for j in range(nj + 1):
            u = rng.uniform()
            zf = ffloat(zs[k])
            if j == 0:
                pos[(j, k)] = (ffloat(radius), 0.0, zf)
                continue
            if j == nj:
                pos[(j, k)] = (0.0, ffloat(radius), zf)
                continue
            jitter = (Decimal(u.numerator) / Decimal(u.denominator) - Decimal("0.5")) * Decimal("0.5")
            theta = (Decimal(j) + jitter) * step
            s, c = dec_sin_cos(theta)
            pos[(j, k)] = (ffloat(radius * qd(c)), ffloat(radius * qd(s)), zf)
    quads = []
    for k in range(len(zs) - 1):
        for j in range(nj):
            quads.append((j, k, rng.next() & 1))
    return number_mesh(pos, quads)


# ---------------------------------------------------------------- stations

class LinePiece:
    def __init__(self, origin, direction, t1):
        self.origin = [qd(c) for c in origin]
        self.dir = [qd(c) for c in direction]
        self.t1 = qd(t1)
        self.length = self.t1  # unit direction

    def at(self, sigma):
        return [self.origin[k] + sigma * self.dir[k] for k in range(3)], list(self.dir)


class CirclePiece:
    def __init__(self, z, radius, t1):
        self.z = qd(z)
        self.r = qd(radius)
        self.length = self.r * qd(t1)

    def at(self, sigma):
        theta = Decimal(sigma.numerator) / Decimal(sigma.denominator) / (Decimal(self.r.numerator) / Decimal(self.r.denominator))
        s, c = dec_sin_cos(theta)
        p = [self.r * qd(c), self.r * qd(s), self.z]
        t = [-qd(s), qd(c), Q(0)]
        return p, t


def stations(pieces, spacing):
    d = qd(spacing)
    total = Q(0)
    cums = []
    for pc in pieces:
        cums.append(total)
        total = total + pc.length
    tol = Q(1, 10 ** 12) + Q(1, 10 ** 12) * total
    out = []
    i = 0
    while True:
        s = i * d
        if s > total + tol:
            break
        k = 0
        for m in range(len(pieces)):
            if cums[m] <= s + tol:
                k = m
        local = s - cums[k]
        if local < 0:
            local = Q(0)
        # Within tol of a piece end the crate's station may sit on either side of the exact
        # one but never beyond the end, so the stability check only moves inwards there.
        at_start = local <= tol
        at_end = pieces[k].length - local <= tol
        if local > pieces[k].length:
            local = pieces[k].length
        p, t = pieces[k].at(local)
        out.append((p, t, at_start, at_end))
        i += 1
    return out


# ---------------------------------------------------------------- the method

def free_edges(vertices, triangles):
    uses = {}
    for t in triangles:
        a, b, c = t
        if a == b or b == c or a == c:
            continue
        for (u, v) in ((a, b), (b, c), (c, a)):
            key = (u, v) if u < v else (v, u)
            uses[key] = uses.get(key, 0) + 1
    free = sorted(k for k, n in uses.items() if n == 1)
    vq = [[qd(c) for c in v] for v in vertices]
    return [(vq[lo], vq[hi]) for (lo, hi) in free]


def box_dist2(p, a, b):
    total = Q(0)
    for k in range(3):
        lo = a[k] if a[k] <= b[k] else b[k]
        hi = b[k] if a[k] <= b[k] else a[k]
        if p[k] < lo:
            g = lo - p[k]
        elif p[k] > hi:
            g = p[k] - hi
        else:
            g = Q(0)
        total = total + g * g
    return total


def nearest_on(p, a, b):
    ab = vsub(b, a)
    len2 = vdot(ab, ab)
    if len2 == 0:
        return a
    u = vdot(vsub(p, a), ab) / len2
    if u <= 0:
        return a
    if u >= 1:
        return b
    return vlerp(a, b, u)


def near(x, y):
    """|x - y| < MARGIN for two non-negative rationals given as squares."""
    lo = y - MARGIN
    hi = y + MARGIN
    return (lo <= 0 or lo * lo < x) and x < hi * hi


def evaluate(edges, p, t, s):
    """The expected hit (dict) at station (p, t) with search distance s."""
    s2 = s * s
    best = None
    tied = 0
    distinct = 0
    beyond = 0
    candidates = 0
    robust = True
    dists = []
    for idx, (a, b) in enumerate(edges):
        bd2 = box_dist2(p, a, b)
        if near(bd2, s):
            robust = False
        if bd2 > s2:
            continue
        candidates += 1
        da = vdot(t, vsub(a, p))
        db = vdot(t, vsub(b, p))
        sa, sb = sign(da), sign(db)
        if sa == 0 and sb == 0:
            x, kind = nearest_on(p, a, b), "in_plane"
            robust = False
        elif sa == 0:
            x, kind = a, "at_vertex"
            robust = False
        elif sb == 0:
            x, kind = b, "at_vertex"
            robust = False
        elif sa != sb:
            lam = da / (da - db)
            if lam < LAMBDA_MARGIN or lam > 1 - LAMBDA_MARGIN:
                robust = False
            x, kind = vlerp(a, b, lam), "interior"
        else:
            continue
        d2 = vdot(vsub(x, p), vsub(x, p))
        if near(d2, s):
            robust = False
        if d2 > s2:
            beyond += 1
            continue
        dists.append(d2)
        if best is None or d2 < best[0]:
            best = (d2, idx, x, kind)
            tied = 0
            distinct = 0
        elif d2 == best[0]:
            tied += 1
            if x != best[2]:
                distinct += 1
    if len(dists) >= 2:
        ds = sorted(dists)
        if ds[1] != ds[0] and near(ds[1], isqrt_q_q(ds[0])):
            robust = False
    if not edges:
        return {"status": "NO_MATCH", "reason": "no_free_boundary", "candidates": 0, "beyond": 0, "robust": robust}
    if best is None:
        return {"status": "NO_MATCH", "reason": "no_crossing_within_search", "candidates": candidates,
                "beyond": beyond, "robust": robust}
    return {"status": "VALID", "point": best[2], "d2": best[0], "edge": best[1], "crossing": best[3],
            "tied": tied, "distinct": distinct, "candidates": candidates, "beyond": beyond, "robust": robust}


def isqrt_q_q(x):
    return Q(isqrt_q(x))


def check_stable(edges, st, s, hit, name, i):
    p, t, at_start, at_end = st
    moves = []
    if not at_end:
        moves.append(PERTURB)
    if not at_start:
        moves.append(-PERTURB)
    for m in moves:
        q = [p[k] + m * t[k] for k in range(3)]
        other = evaluate(edges, q, t, s)
        if other["status"] != hit["status"]:
            raise SystemExit("unstable status at %s station %d" % (name, i))
        if hit["status"] == "VALID":
            dv = vsub(other["point"], hit["point"])
            if vdot(dv, dv) >= Q(1, 10 ** 16):
                raise SystemExit("unstable point at %s station %d" % (name, i))


def case_lines(name, mesh_rel, mesh, body_rel, face, edge_labels, pieces, spacing, search):
    vertices, triangles = mesh
    edges = free_edges(vertices, triangles)
    sts = stations(pieces, spacing)
    s = qd(search)
    lines = ["case %s mesh=%s body=%s face=%s edges=%s spacing=%s search=%s stations=%d boundary_edges=%d"
             % (name, mesh_rel, body_rel, face, ",".join(edge_labels), rep(spacing), rep(search), len(sts),
                len(edges))]
    for i, st in enumerate(sts):
        p, t = st[0], st[1]
        hit = evaluate(edges, p, t, s)
        check_stable(edges, st, s, hit, name, i)
        head = "hit %s %d p=%s t=%s status=%s" % (name, i, rep3(p), rep3(t), hit["status"])
        tail = "candidates=%d beyond=%d robust=%d" % (hit["candidates"], hit["beyond"], 1 if hit["robust"] else 0)
        if hit["status"] == "VALID":
            dist = ffloat(isqrt_q_q(hit["d2"]))
            lines.append("%s point=%s distance=%s edge=%d crossing=%s tied=%d distinct=%d %s"
                         % (head, rep3(hit["point"]), rep(dist), hit["edge"], hit["crossing"], hit["tied"],
                            hit["distinct"], tail))
        else:
            lines.append("%s reason=%s %s" % (head, hit["reason"], tail))
    return lines


def build():
    files = {}
    trimmed = plate_mesh(False)
    notch = plate_mesh(True)
    cyl = cylinder_mesh()
    trimmed_rel = "fixtures/scan/edge_plate_trimmed/mesh.txt"
    notch_rel = "fixtures/scan/edge_plate_notch/mesh.txt"
    cyl_rel = "fixtures/scan/edge/meshbnd/cylinder_mesh.txt"
    files[trimmed_rel] = mesh_text("edge_plate_trimmed (seed 53)", *trimmed)
    files[notch_rel] = mesh_text("edge_plate_notch (seed 53)", *notch)
    files[cyl_rel] = mesh_text("cylinder_mesh (seed 53)", *cyl)

    plate = "fixtures/scan/edge_plate/body.txt"
    cylb = "fixtures/scan/edge_cylinder_trim/body.txt"
    e2 = LinePiece((0.1, -0.05, 0.0), (0.0, 1.0, 0.0), 0.1)
    e3 = LinePiece((0.1, 0.05, 0.0), (-1.0, 0.0, 0.0), 0.2)
    bot = CirclePiece(-0.01, 0.04, HALF_PI_F)

    lines = ["# SCAN.EDGE.MESHBND expected hits; written by make_meshbnd_fixtures.py (do not edit)"]
    lines += case_lines("trimmed_xp", trimmed_rel, trimmed, plate, "top", ["e2"], [e2], 0.01, 0.003)
    lines += case_lines("trimmed_xp_fine", trimmed_rel, trimmed, plate, "top", ["e2"], [e2], 0.0023, 0.003)
    lines += case_lines("trimmed_xp_tight", trimmed_rel, trimmed, plate, "top", ["e2"], [e2], 0.01, 0.0005)
    lines += case_lines("trimmed_corner", trimmed_rel, trimmed, plate, "top", ["e2", "e3"], [e2, e3], 0.01, 0.003)
    lines += case_lines("notch_xp", notch_rel, notch, plate, "top", ["e2"], [e2], 0.0035, 0.003)
    lines += case_lines("cylinder_bot", cyl_rel, cyl, cylb, "side", ["bot"], [bot], 0.005, 0.003)
    lines += case_lines("cylinder_bot_fine", cyl_rel, cyl, cylb, "side", ["bot"], [bot], 0.0017, 0.003)
    files["fixtures/scan/edge/meshbnd/cases.txt"] = "\n".join(lines) + "\n"
    return files


def main():
    check = "--check" in sys.argv[1:]
    files = build()
    bad = 0
    for rel, text in sorted(files.items()):
        full = os.path.join(ROOT, *rel.split("/"))
        data = text.encode("utf-8")
        if check:
            try:
                with open(full, "rb") as fh:
                    have = fh.read()
            except OSError:
                have = None
            if have != data:
                print("DIFFERS: %s" % rel)
                bad += 1
        else:
            os.makedirs(os.path.dirname(full), exist_ok=True)
            with open(full, "wb") as fh:
                fh.write(data)
    if check:
        if bad:
            sys.exit(1)
        print("meshbnd fixtures: %d files up to date" % len(files))


if __name__ == "__main__":
    main()
