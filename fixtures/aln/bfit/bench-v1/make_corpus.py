#!/usr/bin/env python3
"""Independent reference generator for ALN.BFIT.BENCH; writes manifest.json next to it.

Stdlib only. Shares no code with the Rust crate fid-align-solve: the generator below is
written from spec/aln/bfit/bench/NODE.md and the corpus definition in this docstring, and
it recomputes every corpus byte with Python floats (IEEE 754 binary64; +, -, *, / and
math.sqrt are correctly rounded, as in Rust, and nothing is fused). The one transcendental,
the natural logarithm of the polar Gaussian method, is a line-by-line port of the FreeBSD
e_log.c algorithm that fid-num vendors (KRN.NUM.FN), so no platform libm is used. The
Philox4x32-10 generator is checked against the three published Random123 known answers
before anything is computed. The corpus itself is never committed (it is about 60 MB); the
manifest holds its SHA-256 digests, which the Rust generator must reproduce bit for bit
(AC-1).

Corpus fid.aln.bfit.bench/v1 (seed 7 unless --seed is given; units metres):

  Random draws   Philox4x32-10 at (seed, stream, index), one u64 per index
                 (word1 << 32 | word0), uniform U = (u64 >> 11) * 2^-53, and
                 below(n) by rejection of u64 < (2^64 mod n), as KRN.NUM.RNG.
                 stream = 1000 + 8 * case + purpose, purpose 0 shape, 1 transform,
                 2 sampling, 3 noise; each stream starts at index 0.
                 lerp(lo, hi) = lo + (hi - lo) * U.
  Cases          12 = 3 families x 4, case = 4 * family + j:
                 family 0 prismatic, 1 freeform, 2 cylinder; id "<family>-<j>".
                 The timing case is case 12 (freeform shape, its own digest).
  coord(h, i, m) = (h * float(2i - m)) / float(m).
  Prismatic      Lx, Ly, Lz = lerp(0.04, 0.2) in that order; h = L * 0.5; m = 6.
                 Faces for axis a = 0, 1, 2, side - then +; b = (a+1) % 3,
                 c = (a+2) % 3; cells j (along c) outer, i (along b) inner; corners
                 v00 (i, j), v10 (i+1, j), v11 (i+1, j+1), v01 (i, j+1) with the
                 a-index 0 (side -) or m (side +); triangles (v00, v10, v11),
                 (v00, v11, v01) on side +, (v00, v11, v10), (v00, v01, v11) on side -.
                 Vertices are numbered by first appearance in the triangle list.
  Freeform       a, b = lerp(0.05, 0.15); A = lerp(0.01, 0.04); c0..c6 = lerp(-1, 1);
                 grid nx = ny = 32 cells (timing case: nx = 1000, ny = 500, so exactly
                 1,000,000 triangles). Vertex (i, j), index j * (nx+1) + i:
                 X = float(2i - nx) / float(nx), Y = float(2j - ny) / float(ny),
                 (a * X, b * Y, A * h) with h = c0*X*X + c1*X*Y + c2*Y*Y + c3*X*X*X
                 + c4*X*X*Y + c5*X*Y*Y + c6*Y*Y*Y, products and sums left to right.
                 Cells j outer, i inner; triangles (v00, v10, v11), (v00, v11, v01).
  Cylinder       D-profile shaft: r = lerp(0.015, 0.05), L = lerp(0.06, 0.2),
                 T = lerp(2, 3); 48 arc segments, 8 length segments. Arc point k in
                 0..=48: t = (T * float(2k - 48)) / 48, d = 1 + t*t,
                 (r * (1 - t*t)) / d, (r * (2*t)) / d (the rational circle; the chord
                 from k = 48 back to k = 0 is the flat). Ring l in 0..=8 at
                 z = coord(L * 0.5, l, 8); vertex (l, k) = l * 49 + k, then the
                 bottom and top cap centres (0, 0, -L/2), (0, 0, L/2). Side cells l
                 outer, k inner with k' = (k + 1) % 49: (v00, v10, v11), (v00, v11, v01)
                 for v00 (l, k), v10 (l, k'), v11 (l+1, k'), v01 (l+1, k); bottom fan
                 (cb, (0, k'), (0, k)), top fan (ct, (8, k), (8, k')).
  Transform      Integer quaternion W = 65536, (x, y, z) = below(2281) - 1140 each,
                 redrawn while x^2 + y^2 + z^2 > 1140^2 (at most 256 tries), so the
                 rotation angle is at most 2 atan(1140 / 65536) < 2 degrees.
                 R = (integer numerators) / n, n = W^2 + x^2 + y^2 + z^2, each entry
                 rounded once. Translation: extents e of the vertex bounding box,
                 diag = sqrt((ex*ex + ey*ey) + ez*ez); u_i = 2U - 1, redrawn while
                 (u0*u0 + u1*u1) + u2*u2 > 0.999 (at most 256 tries);
                 t_i = u_i * (0.01 * diag), so |t| < 1 % of the diagonal.
                 The pose (R, t) maps measured onto reference: p = R m + t.
                 measured m = R^T (p - t): q = p - t, m_i = (R0i q0 + R1i q1) + R2i q2.
  Sampling       Per triangle e1 = B - A, e2 = C - A, w = cross(e1, e2) as
                 (e1y e2z - e1z e2y, e1z e2x - e1x e2z, e1x e2y - e1y e2x),
                 area2 = sqrt((w0 w0 + w1 w1) + w2 w2) (a zero area is refused),
                 prefix sums left to right. 50,000 samples: target = U * total, the
                 first triangle whose prefix sum exceeds it (binary search; the last
                 triangle if none), then r1, r2 = U, s = sqrt(r1), point
                 (((1 - s) A + (s (1 - r2)) B) + (s r2) C) per coordinate.
  Noise          Unit normal w / area2 per coordinate. Pairs k: polar method, at most
                 256 tries: u = 2U - 1, v = 2U - 1, s = u*u + v*v, redrawn if s >= 1
                 or s == 0; f = sqrt((-2 ln s) / s); z = u f for sample 2k, v f for
                 2k + 1. Noisy point p + (z * 1e-5) n per coordinate (10 um along the
                 face normal), then transformed like the clean one.
  Timing         1,000,000 measured points: the centroids ((A + B) + C) / 3 of the
                 1,000,000 triangles, transformed; no noise.
  Bytes          Corpus: "fid.aln.bfit.bench/v1", u64 seed, u32 case count, then per
                 case: u8 family, u32 j, u32 vertex count, vertices, u32 triangle count,
                 triangles as 3 u32, R (9 f64, row-major), t (3 f64), u32 count and the
                 clean points, u32 count and the noisy points. Timing:
                 "fid.aln.bfit.bench.timing/v1", u64 seed, then the timing case block
                 (family 1, j 0, noisy count 0). Integers and f64 little-endian.
                 Each case digest is the SHA-256 of its block alone.

Run:  python fixtures/aln/bfit/bench-v1/make_corpus.py [--check] [--seed N]
With --check nothing is written; exits non-zero if manifest.json differs.
"""

import hashlib
import json
import math
import struct
import sys
from pathlib import Path

HERE = Path(__file__).parent
FORMAT = b"fid.aln.bfit.bench/v1"
TIMING_FORMAT = b"fid.aln.bfit.bench.timing/v1"
FAMILIES = ["prismatic", "freeform", "cylinder"]
PER_FAMILY = 4
N_CLOUD = 50000
SIGMA = 1e-5
MAX_TRIES = 256
TIMING_CASE = 12

# ------------------------------------------------------------------ Philox4x32-10

M0, M1 = 0xD2511F53, 0xCD9E8D57
W0, W1 = 0x9E3779B9, 0xBB67AE85
MASK = 0xFFFFFFFF
MASK64 = 0xFFFFFFFFFFFFFFFF


def philox(ctr, key):
    c0, c1, c2, c3 = ctr
    k0, k1 = key
    for r in range(10):
        if r:
            k0 = (k0 + W0) & MASK
            k1 = (k1 + W1) & MASK
        p0 = M0 * c0
        p1 = M1 * c2
        c0, c1, c2, c3 = (p1 >> 32) ^ c1 ^ k0, p1 & MASK, (p0 >> 32) ^ c3 ^ k1, p0 & MASK
    return c0, c1, c2, c3


PUBLISHED = [
    ((0, 0, 0, 0), (0, 0), (0x6627E8D5, 0xE169C58D, 0xBC57AC4C, 0x9B00DBD8)),
    ((MASK,) * 4, (MASK, MASK), (0x408F276D, 0x41C83B0E, 0xA20BC7C6, 0x6D5451FD)),
    ((0x243F6A88, 0x85A308D3, 0x13198A2E, 0x03707344), (0xA4093822, 0x299F31D0),
     (0xD16CFE09, 0x94FDCCEB, 0x5001E420, 0x24126EA1)),
]
for _ctr, _key, _want in PUBLISHED:
    assert philox(_ctr, _key) == _want, "Philox known answer"

TWO_M53 = 1.0 / 9007199254740992.0


class Cursor:
    def __init__(self, seed, stream):
        self.key = (seed & MASK, seed >> 32)
        self.s_lo = stream & MASK
        self.s_hi = stream >> 32
        self.index = 0

    def next_u64(self):
        i = self.index
        w = philox((i & MASK, i >> 32, self.s_lo, self.s_hi), self.key)
        self.index = (i + 1) & MASK64
        return (w[1] << 32) | w[0]

    def uniform(self):
        return float(self.next_u64() >> 11) * TWO_M53

    def below(self, n):
        threshold = ((1 << 64) - n) % n
        while True:
            x = self.next_u64()
            if x >= threshold:
                return x % n

    def lerp(self, lo, hi):
        return lo + (hi - lo) * self.uniform()


def cursor(seed, case, purpose):
    return Cursor(seed, 1000 + 8 * case + purpose)


# ------------------------------------------------------------------ ln (FreeBSD e_log.c)

LN2HI = struct.unpack("<d", struct.pack("<Q", 0x3FE62E42FEE00000))[0]
LN2LO = struct.unpack("<d", struct.pack("<Q", 0x3DEA39EF35793C76))[0]
LG = [struct.unpack("<d", struct.pack("<Q", h))[0] for h in (
    0x3FE5555555555593, 0x3FD999999997FA04, 0x3FD2492494229359, 0x3FCC71C51D8E78AF,
    0x3FC7466496CB03DE, 0x3FC39A09D078C69F, 0x3FC2F112DF3E5244)]


def bits(x):
    return struct.unpack("<Q", struct.pack("<d", x))[0]


def from_bits(u):
    return struct.unpack("<d", struct.pack("<Q", u))[0]


def ln(x):
    """ln for finite x > 0, as the vendored algorithm (no libm)."""
    assert x > 0.0 and x < float("inf")
    u = bits(x)
    hx = u >> 32
    k = 0
    if hx < 0x00100000:
        k -= 54
        u = bits(x * 18014398509481984.0)
        hx = u >> 32
    elif hx == 0x3FF00000 and (u & MASK) == 0:
        return 0.0
    hx = (hx + (0x3FF00000 - 0x3FE6A09E)) & MASK
    k += (hx >> 20) - 0x3FF
    hx = (hx & 0x000FFFFF) + 0x3FE6A09E
    xr = from_bits((hx << 32) | (u & MASK))
    f = xr - 1.0
    hfsq = 0.5 * f * f
    s = f / (2.0 + f)
    z = s * s
    w = z * z
    t1 = w * (LG[1] + w * (LG[3] + w * LG[5]))
    t2 = z * (LG[0] + w * (LG[2] + w * (LG[4] + w * LG[6])))
    r = t2 + t1
    dk = float(k)
    return (((s * (hfsq + r) + dk * LN2LO) - hfsq) + f) + dk * LN2HI


# Sanity of the port against exact values (not libm): ln(1) = 0, ln(2) = LN2HI + LN2LO
# rounded, ln of powers of two is k*LN2HI + k*LN2LO.
assert ln(1.0) == 0.0
assert ln(2.0) == LN2LO + LN2HI
assert ln(0.25) == (-2.0 * LN2LO) + (-2.0 * LN2HI)

# ------------------------------------------------------------------ meshes


def coord(h, i, m):
    return (h * float(2 * i - m)) / float(m)


def prismatic(cur):
    lens = [cur.lerp(0.04, 0.2) for _ in range(3)]
    half = [x * 0.5 for x in lens]
    m = 6
    index = {}
    verts = []
    tris = []

    def vid(key):
        got = index.get(key)
        if got is None:
            got = len(verts)
            index[key] = got
            verts.append(tuple(coord(half[ax], key[ax], m) for ax in range(3)))
        return got

    for a in range(3):
        b = (a + 1) % 3
        c = (a + 2) % 3
        for side in (0, 1):
            fixed = 0 if side == 0 else m
            for j in range(m):
                for i in range(m):
                    def key(ii, jj):
                        k = [0, 0, 0]
                        k[a] = fixed
                        k[b] = ii
                        k[c] = jj
                        return tuple(k)
                    k00, k10, k11, k01 = key(i, j), key(i + 1, j), key(i + 1, j + 1), key(i, j + 1)
                    if side == 1:
                        order = [(k00, k10, k11), (k00, k11, k01)]
                    else:
                        order = [(k00, k11, k10), (k00, k01, k11)]
                    for t in order:
                        tris.append(tuple(vid(kk) for kk in t))
    return verts, tris


def freeform(cur, nx, ny):
    a = cur.lerp(0.05, 0.15)
    b = cur.lerp(0.05, 0.15)
    amp = cur.lerp(0.01, 0.04)
    c = [cur.lerp(-1.0, 1.0) for _ in range(7)]
    verts = []
    for j in range(ny + 1):
        Y = float(2 * j - ny) / float(ny)
        for i in range(nx + 1):
            X = float(2 * i - nx) / float(nx)
            h = c[0] * X * X
            h = h + c[1] * X * Y
            h = h + c[2] * Y * Y
            h = h + c[3] * X * X * X
            h = h + c[4] * X * X * Y
            h = h + c[5] * X * Y * Y
            h = h + c[6] * Y * Y * Y
            verts.append((a * X, b * Y, amp * h))
    tris = []
    w = nx + 1
    for j in range(ny):
        for i in range(nx):
            v00 = j * w + i
            v10 = v00 + 1
            v01 = v00 + w
            v11 = v01 + 1
            tris.append((v00, v10, v11))
            tris.append((v00, v11, v01))
    return verts, tris


def cylinder(cur):
    r = cur.lerp(0.015, 0.05)
    length = cur.lerp(0.06, 0.2)
    tmax = cur.lerp(2.0, 3.0)
    n_arc = 48
    n_len = 8
    hl = length * 0.5
    prof = []
    for k in range(n_arc + 1):
        t = (tmax * float(2 * k - n_arc)) / float(n_arc)
        d = 1.0 + t * t
        prof.append(((r * (1.0 - t * t)) / d, (r * (2.0 * t)) / d))
    verts = []
    for l in range(n_len + 1):
        z = coord(hl, l, n_len)
        for (x, y) in prof:
            verts.append((x, y, z))
    np_ = n_arc + 1
    cb = len(verts)
    verts.append((0.0, 0.0, -hl))
    ct = len(verts)
    verts.append((0.0, 0.0, hl))
    tris = []
    for l in range(n_len):
        for k in range(np_):
            k2 = (k + 1) % np_
            v00 = l * np_ + k
            v10 = l * np_ + k2
            v11 = (l + 1) * np_ + k2
            v01 = (l + 1) * np_ + k
            tris.append((v00, v10, v11))
            tris.append((v00, v11, v01))
    for k in range(np_):
        k2 = (k + 1) % np_
        tris.append((cb, k2, k))
    top = n_len * np_
    for k in range(np_):
        k2 = (k + 1) % np_
        tris.append((ct, top + k, top + k2))
    return verts, tris


# ------------------------------------------------------------------ transform


def transform(cur, verts):
    W = 65536
    K = 1140
    for _ in range(MAX_TRIES):
        x = cur.below(2 * K + 1) - K
        y = cur.below(2 * K + 1) - K
        z = cur.below(2 * K + 1) - K
        if x * x + y * y + z * z <= K * K:
            break
    else:
        raise SystemExit("rotation draw exhausted")
    n = float(W * W + x * x + y * y + z * z)
    num = [
        [W * W + x * x - y * y - z * z, 2 * (x * y - W * z), 2 * (x * z + W * y)],
        [2 * (x * y + W * z), W * W - x * x + y * y - z * z, 2 * (y * z - W * x)],
        [2 * (x * z - W * y), 2 * (y * z + W * x), W * W - x * x - y * y + z * z],
    ]
    rot = [[float(e) / n for e in row] for row in num]
    lo = list(verts[0])
    hi = list(verts[0])
    for v in verts:
        for ax in range(3):
            if v[ax] < lo[ax]:
                lo[ax] = v[ax]
            if v[ax] > hi[ax]:
                hi[ax] = v[ax]
    e = [hi[ax] - lo[ax] for ax in range(3)]
    diag = math.sqrt((e[0] * e[0] + e[1] * e[1]) + e[2] * e[2])
    scale = 0.01 * diag
    for _ in range(MAX_TRIES):
        u = [2.0 * cur.uniform() - 1.0 for _ in range(3)]
        if (u[0] * u[0] + u[1] * u[1]) + u[2] * u[2] <= 0.999:
            break
    else:
        raise SystemExit("translation draw exhausted")
    t = [ui * scale for ui in u]
    return rot, t


def to_measured(rot, t, p):
    q0 = p[0] - t[0]
    q1 = p[1] - t[1]
    q2 = p[2] - t[2]
    return ((rot[0][0] * q0 + rot[1][0] * q1) + rot[2][0] * q2,
            (rot[0][1] * q0 + rot[1][1] * q1) + rot[2][1] * q2,
            (rot[0][2] * q0 + rot[1][2] * q1) + rot[2][2] * q2)


# ------------------------------------------------------------------ sampling and noise


def tri_geometry(verts, tris):
    """Per triangle (area2, unit normal); prefix sums of area2."""
    areas = []
    normals = []
    cum = []
    acc = 0.0
    for (ia, ib, ic) in tris:
        A, B, C = verts[ia], verts[ib], verts[ic]
        e1 = (B[0] - A[0], B[1] - A[1], B[2] - A[2])
        e2 = (C[0] - A[0], C[1] - A[1], C[2] - A[2])
        w = (e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0])
        a2 = math.sqrt((w[0] * w[0] + w[1] * w[1]) + w[2] * w[2])
        if not a2 > 0.0:
            raise SystemExit("zero-area triangle")
        areas.append(a2)
        normals.append((w[0] / a2, w[1] / a2, w[2] / a2))
        acc = acc + a2
        cum.append(acc)
    return areas, normals, cum


def sample(cur, verts, tris, cum, n):
    total = cum[-1]
    nt = len(tris)
    out = []
    for _ in range(n):
        target = cur.uniform() * total
        lo, hi = 0, nt
        while lo < hi:
            mid = (lo + hi) // 2
            if cum[mid] > target:
                hi = mid
            else:
                lo = mid + 1
        if lo == nt:
            lo = nt - 1
        r1 = cur.uniform()
        r2 = cur.uniform()
        s = math.sqrt(r1)
        wa = 1.0 - s
        wb = s * (1.0 - r2)
        wc = s * r2
        A, B, C = verts[tris[lo][0]], verts[tris[lo][1]], verts[tris[lo][2]]
        p = tuple((wa * A[ax] + wb * B[ax]) + wc * C[ax] for ax in range(3))
        out.append((p, lo))
    return out


def gaussians(cur, n):
    out = []
    for _ in range(n // 2):
        for _try in range(MAX_TRIES):
            u = 2.0 * cur.uniform() - 1.0
            v = 2.0 * cur.uniform() - 1.0
            s = u * u + v * v
            if s < 1.0 and s != 0.0:
                break
        else:
            raise SystemExit("polar draw exhausted")
        f = math.sqrt((-2.0 * ln(s)) / s)
        out.append(u * f)
        out.append(v * f)
    return out


# ------------------------------------------------------------------ bytes


def pts_bytes(points):
    return struct.pack("<I", len(points)) + b"".join(struct.pack("<3d", *p) for p in points)


def case_block(family, j, verts, tris, rot, t, clean, noisy):
    parts = [struct.pack("<BI", family, j), pts_bytes(verts), struct.pack("<I", len(tris))]
    parts.append(b"".join(struct.pack("<3I", *tr) for tr in tris))
    parts.append(struct.pack("<9d", *(rot[i][k] for i in range(3) for k in range(3))))
    parts.append(struct.pack("<3d", *t))
    parts.append(pts_bytes(clean))
    parts.append(pts_bytes(noisy))
    return b"".join(parts)


def sha(b):
    return "sha256:" + hashlib.sha256(b).hexdigest()


def corpus_case(seed, case):
    family = case // PER_FAMILY
    j = case % PER_FAMILY
    shape = cursor(seed, case, 0)
    if family == 0:
        verts, tris = prismatic(shape)
    elif family == 1:
        verts, tris = freeform(shape, 32, 32)
    else:
        verts, tris = cylinder(shape)
    rot, t = transform(cursor(seed, case, 1), verts)
    _areas, normals, cum = tri_geometry(verts, tris)
    samples = sample(cursor(seed, case, 2), verts, tris, cum, N_CLOUD)
    zs = gaussians(cursor(seed, case, 3), N_CLOUD)
    clean = []
    noisy = []
    for (p, ti), z in zip(samples, zs):
        clean.append(to_measured(rot, t, p))
        d = z * SIGMA
        nrm = normals[ti]
        q = (p[0] + d * nrm[0], p[1] + d * nrm[1], p[2] + d * nrm[2])
        noisy.append(to_measured(rot, t, q))
    block = case_block(family, j, verts, tris, rot, t, clean, noisy)
    meta = {
        "id": "%s-%d" % (FAMILIES[family], j),
        "family": FAMILIES[family],
        "vertices": len(verts),
        "triangles": len(tris),
        "digest": sha(block),
    }
    return block, meta


def timing_block(seed):
    verts, tris = freeform(cursor(seed, TIMING_CASE, 0), 1000, 500)
    rot, t = transform(cursor(seed, TIMING_CASE, 1), verts)
    pts = []
    third = 3.0
    for (ia, ib, ic) in tris:
        A, B, C = verts[ia], verts[ib], verts[ic]
        c = tuple(((A[ax] + B[ax]) + C[ax]) / third for ax in range(3))
        pts.append(to_measured(rot, t, c))
    block = case_block(1, 0, verts, tris, rot, t, pts, [])
    return block, len(verts), len(tris), len(pts)


def build(seed):
    header = FORMAT + struct.pack("<QI", seed, 3 * PER_FAMILY)
    h = hashlib.sha256(header)
    cases = []
    for case in range(3 * PER_FAMILY):
        block, meta = corpus_case(seed, case)
        h.update(block)
        cases.append(meta)
    tblock, tv, tt, tp = timing_block(seed)
    timing = {
        "digest": sha(TIMING_FORMAT + struct.pack("<Q", seed) + tblock),
        "vertices": tv,
        "triangles": tt,
        "points": tp,
    }
    return {
        "format": FORMAT.decode(),
        "seed": str(seed),
        "cloud_points": str(N_CLOUD),
        "noise_sigma_m": "1e-5",
        "corpus_digest": "sha256:" + h.hexdigest(),
        "cases": cases,
        "timing": timing,
        "licence": "CC-BY-4.0",
        "generator": "fixtures/aln/bfit/bench-v1/make_corpus.py",
    }


def parse_seed(text):
    """Canonical decimal u64 only, as the Rust parse_seed: ASCII digits, no sign, no leading
    zero, no whitespace, at most 2^64 - 1; anything else exits with invalid_seed."""
    ok = text != "" and all("0" <= ch <= "9" for ch in text) and (len(text) == 1 or text[0] != "0")
    if not ok or int(text) > MASK64:
        raise SystemExit("invalid_seed: %r" % text)
    return int(text)


for _bad in ("", "+7", "-1", " 7", "7\n", "07", "00", "0x7", "\u0667", "18446744073709551616"):
    try:
        parse_seed(_bad)
    except SystemExit:
        pass
    else:
        raise AssertionError("seed %r accepted" % _bad)
assert parse_seed("0") == 0 and parse_seed("7") == 7 and parse_seed("18446744073709551615") == MASK64


def main(argv):
    check = "--check" in argv
    seed = 7
    if "--seed" in argv:
        at = argv.index("--seed") + 1
        if at >= len(argv):
            raise SystemExit("invalid_seed: missing")
        seed = parse_seed(argv[at])
    out = json.dumps(build(seed), indent=2, sort_keys=True) + "\n"
    target = HERE / ("manifest.json" if seed == 7 else "manifest-seed-%d.json" % seed)
    if check:
        have = target.read_bytes().decode("utf-8") if target.exists() else None
        if have != out:
            print("%s differs from the generator output" % target, file=sys.stderr)
            return 1
        print("ok: %s" % target)
        return 0
    with open(target, "w", encoding="utf-8", newline="\n") as fh:
        fh.write(out)
    print("wrote %s" % target)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
