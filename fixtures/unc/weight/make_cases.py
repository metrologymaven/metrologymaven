#!/usr/bin/env python3
"""Independent reference for UNC.INST.WEIGHT, algorithm unc.inst.weights@1.0.0
(CC-BY-4.0 project data).

Writes
  fixtures/unc/weight/spd_cases.json   AC-1/AC-4/AC-5: 50 seeded SPD 3x3 covariances (seed
                                       0x57454947, condition numbers 1 to 1e8) with 50-digit
                                       exact inverses and the predicted output bits
  fixtures/unc/weight/indefinite.json  AC-2: invalid_covariance cases (hand-labelled codes)
  fixtures/unc/weight/rank2.json       AC-3: a rank-2 covariance under strict and pseudo
  fixtures/unc/weight/edge_cases.json  every other refusal, flag and path of the module rules

Two parts, neither of which runs the Rust code (stdlib only, no third-party data):

1. An oracle that knows nothing of the evaluation order: the exact inverse S^-1 = adj(S) /
   det(S) in rational arithmetic (`fractions`; every binary64 value is a dyadic rational),
   printed to 50 significant digits with `decimal`; the exact whitening factor checked through
   squared rational comparisons (no square root is taken), and again through identities that
   need none of the model's numerators: on the predicted bits, L^-T L^-1 matches S^-1 from an
   exact Gauss-Jordan elimination within (2B + B^2) sqrt(W_ii W_jj), and L^-1 S L^-T matches I
   within (2nB + nB^2) cond(S), B = WHITEN_REL_ERR; the exact residual ||W S - I||_max
   (REQ-001); and eigenvalues from the 400-bit fixed-point Jacobi oracle of
   fixtures/num/la/make_eig_fixtures.py (absolute error below 1e-40 ||S||_2), used for the
   reference condition number and to check the eigenvalue error the tie-break margin covers.
   The stated bounds W_REL_ERR and WHITEN_REL_ERR are checked against the exact references
   on every fixture case and by a seeded random search (--search N; 400 cases by default).
2. A bit-exact model of the rules pinned in crates/fid-kunc/src/inst/weight.rs. The
   eigendecomposition is the reviewed bit-exact Python model of fid-num's sym_eig in
   fixtures/num/la/make_eig_fixtures.py; everything else is written here: exact minors and
   cofactors, rounding to 53 bits (nearest, ties to even) with integer arithmetic, binary64
   products and quotients of mantissas (IEEE operations, no FMA), a correctly rounded square
   root computed with math.isqrt, and the final conversion with its subnormal rounding.

No value printed depends on the platform's libm: square roots of the model are integer
computations, powers of two are built from their bit patterns, and sums are explicit
left-to-right loops.

Run:  python fixtures/unc/weight/make_cases.py           (writes the fixtures)
      python fixtures/unc/weight/make_cases.py --check   (fails if a fixture is stale)
      python fixtures/unc/weight/make_cases.py --search N (random search of the bounds only)
"""

import decimal
import json
import math
import random
import struct
import sys
from decimal import Decimal
from fractions import Fraction
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.path.insert(0, str(ROOT / "fixtures" / "num" / "la"))

import make_eig_fixtures as eigm  # noqa: E402  (the reviewed fid-num sym_eig model and oracle)

ALGORITHM = "unc.inst.weights@1.0.0"
SEED = 0x57454947
MAX_N = 3
TOL_1E12 = 1e-12
RANK_TOL_MIN = 1e-12
W_REL_ERR = 3.3307e-16
WHITEN_REL_ERR = 6.6614e-16
MARGIN_FACTOR = 16.0
U = float.fromhex("0x1p-53")  # exact power of two
UF = Fraction(1, 2 ** 53)
MIN_NORMAL = float.fromhex("0x1p-1022")
OP = "unc.inst.weights"


class Fail(Exception):
    """A refusal of the model: (code, details dict)."""

    def __init__(self, code, **details):
        super().__init__(code)
        self.code = code
        self.details = details


def bits(x):
    return struct.unpack("<Q", struct.pack("<d", x))[0]


def hx(x):
    return format(bits(x), "016x")


def from_hex(h):
    return struct.unpack("<d", struct.pack("<Q", int(h, 16)))[0]


def pow2(k):
    assert -1022 <= k <= 1023
    return struct.unpack("<d", struct.pack("<Q", (k + 1023) << 52))[0]


# ---------------------------------------------------------------- exact helpers


def round53(fr):
    """Exact rational -> None (zero) or (neg, mant, exp): |fr| rounded to 53 bits, ties even."""
    if fr == 0:
        return None
    neg = fr < 0
    a = -fr if neg else fr
    p, q = a.numerator, a.denominator
    # 2^e0 <= a < 2^(e0+1)
    e0 = p.bit_length() - q.bit_length()
    if (p << max(0, -e0)) < (q << max(0, e0)):
        e0 -= 1
    e = e0 - 52
    if e >= 0:
        num, den = p, q << e
    else:
        num, den = p << -e, q
    mant, rem = divmod(num, den)
    if 2 * rem > den or (2 * rem == den and mant & 1):
        mant += 1
    if mant == 1 << 53:
        mant = 1 << 52
        e += 1
    assert (1 << 52) <= mant < (1 << 53)
    # Normalise to the Rust representation's value only (any (mant, exp) pair of equal value
    # gives the same Scaled below).
    return (neg, mant, e)


def crsqrt(x):
    """Correctly rounded square root of a positive finite binary64, by integer arithmetic."""
    assert x > 0.0
    fr = Fraction(x)
    p, q = fr.numerator, fr.denominator  # q is a power of two
    k = q.bit_length() - 1
    if k & 1:
        p <<= 1
        k += 1
    # sqrt(x) = sqrt(p) * 2^(-k/2); scale p by 4^s so that isqrt has at least 55 bits.
    s = max(0, (110 - p.bit_length()) // 2 + 1)
    big = p << (2 * s)
    r0 = math.isqrt(big)
    shift = r0.bit_length() - 53
    assert shift >= 1
    qv = r0 >> shift
    t = (2 * qv + 1) << (shift - 1)  # the midpoint, times 2^0
    if big > t * t or (big == t * t and qv & 1):
        qv += 1
    exp = shift - s - k // 2
    return float(Fraction(qv) * (Fraction(2) ** exp))


# ---------------------------------------------------------------- 2. the model


def scaled_nz(neg, mant, exp):
    bl = mant.bit_length()
    return (neg, float(mant) * pow2(1 - bl), exp + bl - 1)


def scaled(r):
    return None if r is None else scaled_nz(*r)


def s_mul(a, b):
    m, e = a[1] * b[1], a[2] + b[2]
    if m >= 2.0:
        m *= 0.5
        e += 1
    return (a[0] != b[0], m, e)


def s_div(a, b):
    m, e = a[1] / b[1], a[2] - b[2]
    if m < 1.0:
        m *= 2.0
        e -= 1
    return (a[0] != b[0], m, e)


def s_sqrt(a):
    m, e = a[1], a[2]
    if e & 1:
        m, e = m * 2.0, e - 1
    r = crsqrt(m)
    e //= 2
    if r >= 2.0:
        r *= 0.5
        e += 1
    return (False, r, e)


def to_f64(s, index):
    """(value, underflowed) or Fail numeric/infinite."""
    if s is None:
        return 0.0, False
    neg, m, e = s
    if e > 1023:
        raise Fail("numeric", kind="infinite", index=index)
    if e >= -1022:
        v, under = m * pow2(e), False
    elif e >= -2044:
        v, under = (m * pow2(e + 1022)) * pow2(-1022), True
    else:
        v, under = 0.0, True
    v = -v if neg else v
    return v + 0.0, under


def exact_minors(n, s):
    """Exact leading minors, upper cofactors and whitening numerators (Fractions)."""
    a = [[Fraction(s[i][j]) for j in range(3)] for i in range(3)]
    a00, a01, a02 = a[0]
    a11, a12, a22 = a[1][1], a[1][2], a[2][2]
    z = Fraction(0)
    one = Fraction(1)
    lead = [a00, z, z]
    white = [[one, z, z], [z, z, z], [z, z, z]]
    if n == 1:
        return lead, [[one, z, z], [z, z, z], [z, z, z]], white
    d2 = a00 * a11 - a01 * a01
    lead[1] = d2
    white[1] = [-a01, a00, z]
    if n == 2:
        return lead, [[a11, -a01, z], [z, a00, z], [z, z, z]], white
    c00 = a11 * a22 - a12 * a12
    c01 = a02 * a12 - a01 * a22
    c02 = a01 * a12 - a11 * a02
    c11 = a00 * a22 - a02 * a02
    c12 = a01 * a02 - a00 * a12
    d3 = a00 * a11 * a22 + 2 * a01 * a12 * a02 - a00 * a12 * a12 - a11 * a02 * a02 - a22 * a01 * a01
    lead[2] = d3
    white[2] = [c02, c12, d2]
    return lead, [[c00, c01, c02], [z, c11, c12], [z, z, d2]], white


def check_policy(policy):
    if policy[0] == "pseudo":
        rt = policy[1]
        if not math.isfinite(rt):
            raise Fail("invalid_policy", reason="not_finite")
        if rt < RANK_TOL_MIN:
            raise Fail("invalid_policy", reason="below_minimum")
        if rt >= 1.0:
            raise Fail("invalid_policy", reason="not_below_one")


def model(n, data, policy):
    """The pinned rules. Returns a dict (ok) or raises Fail."""
    if n == 0:
        raise Fail("dimension_mismatch", n=n, len=len(data))
    if n > MAX_N:
        raise Fail("dimension_unsupported", n=n)
    if len(data) != n * n:
        raise Fail("dimension_mismatch", n=n, len=len(data))
    check_policy(policy)
    for idx, x in enumerate(data):
        if not math.isfinite(x):
            raise Fail("invalid_covariance", reason="not_finite", index=idx)
    for i in range(n):
        for j in range(i + 1, n):
            if data[i * n + j] != data[j * n + i]:
                raise Fail("invalid_covariance", reason="not_symmetric", i=i, j=j)
    mx = 0.0
    for x in data:
        if abs(x) > mx:
            mx = abs(x)
    if mx != 0.0 and mx < MIN_NORMAL:
        raise Fail("unsupported_scale")
    s = [[0.0] * 3 for _ in range(3)]
    for i in range(n):
        for j in range(n):
            s[i][j] = data[i * n + j]

    eig = eigm.sym_eig(n, n, list(data), 0.0)
    lam = eig.values
    lam_min, lam_max = lam[0], lam[-1]
    norm = abs(lam_min) if abs(lam_min) > abs(lam_max) else abs(lam_max)
    margin = ((MARGIN_FACTOR * float(n)) * U) * norm

    lead, cof, white = exact_minors(n, s)
    pd = True
    for k in range(n):
        if not lead[k] > 0:
            pd = False
    det = lead[n - 1]
    det_sign = "greater" if det > 0 else ("less" if det < 0 else "equal")
    if not pd:
        limit = TOL_1E12 * norm
        if lam_min < -limit:
            raise Fail(
                "invalid_covariance",
                reason="negative_eigenvalue",
                lambda_min=lam_min + 0.0,
                limit=limit + 0.0,
                near_limit=abs(lam_min + limit) <= margin,
            )
    thr = TOL_1E12 * lam_max
    ill = not (lam_min > 0.0 and lam_min >= thr)
    near = norm > 0.0 and abs(lam_min - thr) <= margin
    if lam_min > 0.0:
        q = lam_max / lam_min
        cond = q if math.isfinite(q) else math.inf
    else:
        cond = math.inf
    base = {"cond": cond, "positive_definite": pd, "eig": eig}

    if pd and not ill:
        ls = [scaled(round53(lead[k])) if k < n else (False, 1.0, 0) for k in range(3)]
        dets = ls[n - 1]
        r = [s_sqrt(x) for x in ls]
        dens = [r[0], s_mul(r[1], r[0]), s_mul(r[2], r[1])]
        under = False
        w = [0.0] * (n * n)
        for i in range(n):
            for j in range(i, n):
                c = scaled(round53(cof[i][j]))
                v, u = to_f64(None if c is None else s_div(c, dets), i * n + j)
                under = under or u
                w[i * n + j] = v
                w[j * n + i] = v
        wh = [0.0] * (n * n)
        for k in range(n):
            for j in range(k + 1):
                c = scaled(round53(white[k][j]))
                v, u = to_f64(None if c is None else s_div(c, dens[k]), n * n + k * n + j)
                under = under or u
                wh[k * n + j] = v
        flags = []
        if near:
            flags.append("cond_near_limit")
        if under:
            flags.append("output_underflow")
        base.update(w=w, whitening=wh, rows=n, form="lower_triangular", rank=n, flags=flags)
        return base
    if policy[0] == "strict":
        raise Fail("ill_conditioned", positive_definite=pd, det_sign=det_sign, cond=cond, near_limit=near)

    rt = policy[1] * lam_max
    kept = []
    if lam_max > 0.0:
        for i, val in enumerate(lam):
            if val > rt:
                kept.append((i, val))
    v = eig.vectors
    under = False

    def chk(x, index):
        nonlocal under
        if not math.isfinite(x):
            raise Fail("numeric", kind="infinite", index=index)
        if x != 0.0 and abs(x) < MIN_NORMAL:
            under = True
        return x + 0.0

    w = [0.0] * (n * n)
    for r_ in range(n):
        for c_ in range(r_, n):
            acc = 0.0
            for i, val in kept:
                acc = acc + (v[r_ * n + i] * v[c_ * n + i]) / val
            x = chk(acc, r_ * n + c_)
            w[r_ * n + c_] = x
            w[c_ * n + r_] = x
    wh = [0.0] * (len(kept) * n)
    for row, (i, val) in enumerate(kept):
        sq = crsqrt(val)
        for k in range(n):
            wh[row * n + k] = chk(v[k * n + i] / sq, n * n + row * n + k)
    flags = []
    if near:
        flags.append("cond_near_limit")
    flags.append("pseudo_inverse")
    if len(kept) < n:
        flags.append("rank_deficient")
    if under:
        flags.append("output_underflow")
    base.update(w=w, whitening=wh, rows=len(kept), form="eigenbasis", rank=len(kept), flags=flags)
    return base


# ---------------------------------------------------------------- 1. the oracle


def exact_inverse(n, data):
    s = [[data[i * n + j] if (i < n and j < n) else 0.0 for j in range(3)] for i in range(3)]
    lead, cof, white = exact_minors(n, s)
    det = lead[n - 1]
    inv = [[None] * n for _ in range(n)]
    for i in range(n):
        for j in range(i, n):
            inv[i][j] = cof[i][j] / det
            inv[j][i] = inv[i][j]
    return inv, lead, white


def gj_inverse(n, data):
    """S^-1 by Gauss-Jordan elimination in exact rationals (independent of exact_minors)."""
    a = [[Fraction(data[i * n + j]) for j in range(n)] + [Fraction(int(i == j)) for j in range(n)] for i in range(n)]
    for col in range(n):
        piv = next(r for r in range(col, n) if a[r][col] != 0)
        a[col], a[piv] = a[piv], a[col]
        p = a[col][col]
        a[col] = [x / p for x in a[col]]
        for r in range(n):
            if r != col and a[r][col] != 0:
                f = a[r][col]
                a[r] = [x - f * y for x, y in zip(a[r], a[col])]
    return [[a[i][n + j] for j in range(n)] for i in range(n)]


def check_whitening_independent(n, data, white, cond_ref, tag):
    """The whitening factor checked through identities only, on its predicted bits.

    Needs none of the model's numerators: with every entry of L^-1 within B = WHITEN_REL_ERR
    relative of the exact factor,
      |(L^-T L^-1)_ij - (S^-1)_ij| <= (2B + B^2) sqrt(W_ii W_jj)   (Cauchy-Schwarz; S^-1 from
                                                                    Gauss-Jordan elimination)
      |(L^-1 S L^-T)_ij - delta_ij| <= (2nB + nB^2) cond(S)
    and L^-1 must be lower-triangular.
    """
    b = Fraction(WHITEN_REL_ERR)
    lm = [[Fraction(white[k * n + j]) for j in range(n)] for k in range(n)]
    for k in range(n):
        for j in range(k + 1, n):
            assert lm[k][j] == 0, (tag, "whitening not lower-triangular")
    inv = gj_inverse(n, data)
    c1 = (2 * b + b * b) ** 2
    for i in range(n):
        for j in range(n):
            acc = Fraction(0)
            for k in range(n):
                acc = acc + lm[k][i] * lm[k][j]
            diff = acc - inv[i][j]
            assert diff * diff <= c1 * inv[i][i] * inv[j][j], (tag, "L^-T L^-1 != W", i, j)
    sm = [[Fraction(data[i * n + j]) for j in range(n)] for i in range(n)]
    ls = [[Fraction(0)] * n for _ in range(n)]
    for i in range(n):
        for j in range(n):
            acc = Fraction(0)
            for k in range(n):
                acc = acc + lm[i][k] * sm[k][j]
            ls[i][j] = acc
    with decimal.localcontext(eigm.CTX):
        lim = (2 * n * b + n * b * b) * Fraction(cond_ref)
    for i in range(n):
        for j in range(n):
            acc = Fraction(0)
            for k in range(n):
                acc = acc + ls[i][k] * lm[j][k]
            assert abs(acc - (1 if i == j else 0)) <= lim, (tag, "L^-1 S L^-T != I", i, j)


def dec50(fr):
    with decimal.localcontext() as ctx:
        ctx.prec = 50
        ctx.rounding = decimal.ROUND_HALF_EVEN
        d = Decimal(fr.numerator) / Decimal(fr.denominator)
        return format(d, "e") if d != 0 else "0"


def oracle_eigs(n, data, eig):
    return eigm.oracle_eig(n, list(data), eig)


def check_bounds(n, data, out, tag):
    """The stated accuracy bounds against the exact references (full-rank results)."""
    inv, lead, white = exact_inverse(n, data)
    bw = Fraction(W_REL_ERR)
    bl = Fraction(WHITEN_REL_ERR)
    worst_w = Fraction(0)
    worst_l = Fraction(0)
    for i in range(n):
        for j in range(n):
            got = Fraction(out["w"][i * n + j])
            ref = inv[i][j]
            err = abs(got - ref)
            if ref == 0:
                assert got == 0, (tag, "w zero", i, j)
            else:
                assert err <= bw * abs(ref), (tag, "W_REL_ERR", i, j, float(err / abs(ref)))
                worst_w = max(worst_w, err / abs(ref))
    one = Fraction(1)
    for k in range(n):
        prod = lead[k] * (lead[k - 1] if k > 0 else one)  # D_k D_(k-1) > 0
        for j in range(n):
            got = Fraction(out["whitening"][k * n + j])
            if j > k:
                assert got == 0, (tag, "upper whitening")
                continue
            c = white[k][j]
            if c == 0:
                assert got == 0, (tag, "whitening zero", k, j)
                continue
            assert (got > 0) == (c > 0), (tag, "whitening sign", k, j)
            # |got - c/sqrt(P)| <= B |c|/sqrt(P)  <=>  got^2 P in [c^2 (1-B)^2, c^2 (1+B)^2]
            g2p = got * got * prod
            c2 = c * c
            assert c2 * (1 - bl) ** 2 <= g2p <= c2 * (1 + bl) ** 2, (tag, "WHITEN_REL_ERR", k, j)
            # relative error estimate for the report: |g2p/c2 - 1| / 2 (first order)
            worst_l = max(worst_l, abs(g2p / c2 - 1) / 2)
    return worst_w, worst_l


def check_residual(n, data, out, cond_ref, tag):
    """REQ-001: ||W S - I||_max <= 1e-12 cond(S), exactly (cond_ref a Decimal lower than 1e-40 off)."""
    worst = Fraction(0)
    for i in range(n):
        for j in range(n):
            acc = Fraction(0)
            for k in range(n):
                acc = acc + Fraction(out["w"][i * n + k]) * Fraction(data[k * n + j])
            r = abs(acc - (1 if i == j else 0))
            if r > worst:
                worst = r
    with decimal.localcontext(eigm.CTX):
        lim = Fraction(Decimal("1e-12") * cond_ref * (1 - Decimal("1e-30")))
    assert worst <= lim, (tag, "REQ-001 residual", float(worst))
    return worst


def check_eig_error(n, data, eig, ref, tag):
    """|lam_model - lam_oracle| <= 10 n u ||S||_2 (the error the margin of rule 4 covers)."""
    with decimal.localcontext(eigm.CTX):
        norm2 = max(abs(r) for r in ref)
        bound = 10 * n * Decimal(U) * norm2
        margin_cover = Decimal(MARGIN_FACTOR) * n * Decimal(U) * norm2
        assert bound <= margin_cover
        worst = Decimal(0)
        for lam, r in zip(eig.values, ref):
            err = abs(Decimal(lam) - r)
            assert err <= bound, (tag, "eigenvalue error", lam)
            if bound:
                worst = max(worst, err / bound)
        return worst


def check_constants():
    u = UF
    w_need = (1 + u) ** 2 / (1 - u) - 1
    l_need = (1 + u) ** 2 / (1 - u) ** 4 - 1
    assert Fraction(W_REL_ERR) >= w_need, "W_REL_ERR below (1+u)^2/(1-u) - 1"
    assert Fraction(WHITEN_REL_ERR) >= l_need, "WHITEN_REL_ERR below (1+u)^2/(1-u)^4 - 1"
    assert Fraction(W_REL_ERR) < w_need * Fraction(1001, 1000)
    assert Fraction(WHITEN_REL_ERR) < l_need * Fraction(1001, 1000)
    # 3 W_REL_ERR cond <= 1e-12 cond: REQ-001 has room.
    assert 3 * W_REL_ERR < 1e-12


# ---------------------------------------------------------------- inputs


def rational_rotation(rng):
    """An exactly orthogonal rational 3x3 matrix from an integer quaternion."""
    while True:
        a, b, c, d = (rng.randrange(-1000, 1001) for _ in range(4))
        nq = a * a + b * b + c * c + d * d
        if nq:
            break
    r = [
        [a * a + b * b - c * c - d * d, 2 * (b * c - a * d), 2 * (b * d + a * c)],
        [2 * (b * c + a * d), a * a - b * b + c * c - d * d, 2 * (c * d - a * b)],
        [2 * (b * d - a * c), 2 * (c * d + a * b), a * a - b * b - c * c + d * d],
    ]
    return [[Fraction(x, nq) for x in row] for row in r]


def compose(q, lam, scale):
    """Round(scale * Q diag(lam) Q^T) to binary64, upper triangle mirrored (exactly symmetric)."""
    out = [0.0] * 9
    for i in range(3):
        for j in range(i, 3):
            acc = Fraction(0)
            for k in range(3):
                acc = acc + q[i][k] * lam[k] * q[j][k]
            x = float(acc * scale)  # Fraction -> float is correctly rounded
            out[i * 3 + j] = x
            out[j * 3 + i] = x
    return out


def spd_inputs():
    rng = random.Random(SEED)
    cases = []
    for idx in range(50):
        q = rational_rotation(rng)
        if idx == 0:
            c = Fraction(1)
        elif idx == 49:
            c = Fraction(10 ** 8)
        else:
            e = rng.randrange(0, 8)
            c = Fraction(rng.randrange(1000, 10000) * 10 ** e, 1000)
            if c > 10 ** 8:
                c = Fraction(10 ** 8)
        lam3 = 1 / c
        f = Fraction(rng.randrange(0, 1001), 1000)
        lam2 = lam3 + (1 - lam3) * f
        scale = Fraction(rng.randrange(1, 1000), 10 ** 12)
        cases.append((f"spd-{idx:02d}", compose(q, [Fraction(1), lam2, lam3], scale), str(c)))
    return cases


# ---------------------------------------------------------------- serialisation


def enc_policy(policy):
    return "strict" if policy[0] == "strict" else "pseudo:" + hx(policy[1])


def enc_detail(k, v):
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, float):
        return hx(v)
    return str(v)


def run_case(name, n, data, policy):
    """Model result as JSON-ready dict (with the oracle checks of a full-rank result)."""
    try:
        out = model(n, data, policy)
    except Fail as e:
        err = {"code": e.code}
        for k, v in sorted(e.details.items()):
            err[k] = enc_detail(k, v)
        return {"err": err}, None
    ok = {
        "w": [hx(x) for x in out["w"]],
        "whitening": [hx(x) for x in out["whitening"]],
        "whitening_rows": str(out["rows"]),
        "form": out["form"],
        "rank": str(out["rank"]),
        "cond": hx(out["cond"]),
        "positive_definite": "true" if out["positive_definite"] else "false",
        "flags": out["flags"],
    }
    if out["form"] == "lower_triangular" and "output_underflow" not in out["flags"]:
        check_bounds(n, data, out, name)
        ref = oracle_eigs(n, data, out["eig"])
        with decimal.localcontext(eigm.CTX):
            cond_ref = ref[-1] / ref[0]
        check_whitening_independent(n, data, out["whitening"], cond_ref, name)
    return {"ok": ok}, out


def case_json(name, n, data, policy, expect_code=None):
    res, out = run_case(name, n, data, policy)
    if expect_code is not None:
        got = res["err"]["code"] if "err" in res else "ok"
        assert got == expect_code, (name, got, expect_code)
    return {"name": name, "n": str(n), "data": [hx(x) for x in data], "policy": enc_policy(policy), "expect": res}, out


def make_spd():
    out_cases = []
    for name, data, c in spd_inputs():
        case, out = case_json(name, 3, data, ("strict",), "ok")
        assert out["flags"] == [], (name, out["flags"])
        inv, _, _ = exact_inverse(3, data)
        ref = oracle_eigs(3, data, out["eig"])
        check_eig_error(3, data, out["eig"], ref, name)
        with decimal.localcontext(eigm.CTX):
            cond_ref = ref[-1] / ref[0]
        assert Decimal(1) - Decimal("1e-9") <= cond_ref <= Decimal("1.0000001e8"), (name, cond_ref)
        check_residual(3, data, out, cond_ref, name)
        case["w_ref"] = [dec50(inv[i][j]) for i in range(3) for j in range(3)]
        case["cond_ref"] = format(cond_ref, ".30e")
        case["cond_target"] = c
        out_cases.append(case)
    return {"algorithm": ALGORITHM, "seed": hex(SEED), "cases": out_cases}


S30 = float.fromhex("0x1p-30")


def make_indefinite():
    nan, inf = float("nan"), float("inf")
    cases = [
        ("pairwise-indefinite", 3, [S30, 2 * S30, 0.0, 2 * S30, S30, 0.0, 0.0, 0.0, S30]),
        ("below-threshold", 3, [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, -2e-12]),
        ("threshold-tie", 3, [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, -1.0000000000001e-12]),
        ("negative-1x1", 1, [-1e-10]),
        ("indefinite-2x2", 2, [1e-10, 2e-10, 2e-10, 1e-10]),
        ("not-symmetric", 3, [1.0, 0.5, 0.0, 0.5000000000000001, 1.0, 0.0, 0.0, 0.0, 1.0]),
        ("not-symmetric-02", 3, [1.0, 0.0, 0.25, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]),
        ("nan", 3, [1.0, 0.0, 0.0, 0.0, nan, 0.0, 0.0, 0.0, 1.0]),
        ("infinity", 2, [1.0, -inf, -inf, 1.0]),
    ]
    out = []
    for name, n, data in cases:
        for pol in (("strict",), ("pseudo", 1e-9)):
            c, _ = case_json(f"{name}/{pol[0]}", n, data, pol, "invalid_covariance")
            out.append(c)
    # Hand-labelled details.
    by = {c["name"]: c["expect"]["err"] for c in out}
    assert by["pairwise-indefinite/strict"]["reason"] == "negative_eigenvalue"
    assert by["pairwise-indefinite/strict"]["near_limit"] == "false"
    assert by["below-threshold/strict"]["lambda_min"] == hx(-2e-12)
    assert by["below-threshold/strict"]["limit"] == hx(1e-12)
    assert by["threshold-tie/strict"]["near_limit"] == "true"
    assert by["not-symmetric/strict"]["reason"] == "not_symmetric"
    assert (by["not-symmetric/strict"]["i"], by["not-symmetric/strict"]["j"]) == ("0", "1")
    assert (by["not-symmetric-02/strict"]["i"], by["not-symmetric-02/strict"]["j"]) == ("0", "2")
    assert (by["nan/strict"]["reason"], by["nan/strict"]["index"]) == ("not_finite", "4")
    assert by["infinity/strict"]["index"] == "1"
    return {"algorithm": ALGORITHM, "cases": out}


def rank2_input():
    """S = A A^T with dyadic A (3 x 2), exactly singular of rank 2: a point on a plane."""
    s = float.fromhex("0x1p-20")
    a = [[1.0 * s, 0.0], [0.5 * s, 1.0 * s], [0.25 * s, -0.5 * s]]
    data = [0.0] * 9
    for i in range(3):
        for j in range(3):
            acc = Fraction(0)
            for k in range(2):
                acc = acc + Fraction(a[i][k]) * Fraction(a[j][k])
            data[i * 3 + j] = float(acc)
            assert Fraction(data[i * 3 + j]) == acc
    return data


def make_rank2():
    data = rank2_input()
    lead, _, _ = exact_minors(3, [[data[i * 3 + j] for j in range(3)] for i in range(3)])
    assert lead[2] == 0 and lead[1] > 0
    strict, _ = case_json("rank2/strict", 3, data, ("strict",), "ill_conditioned")
    assert strict["expect"]["err"]["det_sign"] == "equal"
    assert strict["expect"]["err"]["positive_definite"] == "false"
    pseudo, out = case_json("rank2/pseudo", 3, data, ("pseudo", 1e-9), "ok")
    assert out["rank"] == 2 and "rank_deficient" in out["flags"], out["flags"]
    return {"algorithm": ALGORITHM, "cases": [strict, pseudo]}


def make_edge():
    p9 = ("pseudo", 1e-9)
    st = ("strict",)
    tiny = 1e-310
    rows = [
        # (name, n, data, policy, expected code)
        ("n0", 0, [], st, "dimension_mismatch"),
        ("n4", 4, [0.0] * 16, st, "dimension_unsupported"),
        ("short", 3, [1.0] * 8, st, "dimension_mismatch"),
        ("policy-nan", 1, [1.0], ("pseudo", float("nan")), "invalid_policy"),
        ("policy-inf", 1, [1.0], ("pseudo", float("inf")), "invalid_policy"),
        ("policy-small", 1, [1.0], ("pseudo", 1e-13), "invalid_policy"),
        ("policy-negative", 1, [1.0], ("pseudo", -0.5), "invalid_policy"),
        ("policy-one", 1, [1.0], ("pseudo", 1.0), "invalid_policy"),
        ("policy-min", 1, [4e-12], ("pseudo", RANK_TOL_MIN), "ok"),
        ("subnormal-scale", 1, [tiny], st, "unsupported_scale"),
        ("zero/strict", 3, [0.0] * 9, st, "ill_conditioned"),
        ("zero/pseudo", 3, [0.0] * 9, p9, "ok"),
        ("one-by-one", 1, [4e-12], st, "ok"),
        ("two-by-two", 2, [4e-10, 1e-10, 1e-10, 9e-10], st, "ok"),
        ("negative-zero", 2, [1e-10, -0.0, -0.0, 2e-10], st, "ok"),
        ("subnormal-offdiag", 3, [1.0, tiny, 0.0, tiny, 1.0, 0.0, 0.0, 0.0, 1.0], st, "ok"),
        ("overflow", 2, [float.fromhex("0x1p-1000"), 0.0, 0.0, float.fromhex("0x1p-1030")], st, "numeric"),
        ("underflow", 2, [float.fromhex("0x1p1023"), 0.0, 0.0, float.fromhex("0x1p1022")], st, "ok"),
        ("cond-tie-ok", 2, [1.0, 0.0, 0.0, 1e-12], st, "ok"),
        ("cond-tie-ill", 2, [1.0, 0.0, 0.0, 9.99e-13], st, "ill_conditioned"),
        ("ill/strict", 3, [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1e-14], st, "ill_conditioned"),
        ("ill/pseudo", 3, [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1e-14], p9, "ok"),
        ("tiny-negative/strict", 3, [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, -5e-13], st, "ill_conditioned"),
        ("tiny-negative/pseudo", 3, [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, -5e-13], p9, "ok"),
        ("spd/pseudo", 3, [4e-10, 1e-10, -2e-11, 1e-10, 9e-10, 3e-11, -2e-11, 3e-11, 2.5e-10], p9, "ok"),
        ("spd/strict", 3, [4e-10, 1e-10, -2e-11, 1e-10, 9e-10, 3e-11, -2e-11, 3e-11, 2.5e-10], st, "ok"),
    ]
    out = []
    by = {}
    for name, n, data, pol, code in rows:
        c, o = case_json(name, n, data, pol, code)
        out.append(c)
        by[name] = (c["expect"], o)
    # Hand-labelled details.
    e = by["zero/strict"][0]["err"]
    assert (e["positive_definite"], e["det_sign"], e["cond"], e["near_limit"]) == ("false", "equal", hx(math.inf), "false")
    o = by["zero/pseudo"][1]
    assert o["rank"] == 0 and o["w"] == [0.0] * 9 and o["flags"] == ["pseudo_inverse", "rank_deficient"]
    o = by["one-by-one"][1]
    assert o["w"] == [1.0 / 4e-12] or abs(o["w"][0] - 2.5e11) <= 2.5e11 * W_REL_ERR
    assert o["flags"] == []
    assert by["overflow"][0]["err"] == {"code": "numeric", "kind": "infinite", "index": "3"}
    assert by["underflow"][1]["flags"] == ["output_underflow"]
    assert by["underflow"][1]["w"][0] == float.fromhex("0x1p-1023") and by["underflow"][1]["w"][3] == MIN_NORMAL
    assert "output_underflow" in by["subnormal-offdiag"][1]["flags"]
    assert by["cond-tie-ok"][1]["flags"] == ["cond_near_limit"]
    e = by["cond-tie-ill"][0]["err"]
    assert (e["positive_definite"], e["det_sign"], e["near_limit"]) == ("true", "greater", "true")
    e = by["ill/strict"][0]["err"]
    assert (e["positive_definite"], e["det_sign"], e["near_limit"]) == ("true", "greater", "false")
    o = by["ill/pseudo"][1]
    assert o["rank"] == 2 and o["positive_definite"] and o["flags"] == ["pseudo_inverse", "rank_deficient"]
    e = by["tiny-negative/strict"][0]["err"]
    assert (e["positive_definite"], e["det_sign"], e["cond"]) == ("false", "less", hx(math.inf))
    assert by["tiny-negative/pseudo"][1]["rank"] == 2
    assert by["spd/pseudo"][0] == by["spd/strict"][0]
    assert by["policy-small"][0]["err"]["reason"] == "below_minimum"
    assert by["policy-negative"][0]["err"]["reason"] == "below_minimum"
    assert by["policy-one"][0]["err"]["reason"] == "not_below_one"
    assert by["policy-nan"][0]["err"]["reason"] == "not_finite"
    return {"algorithm": ALGORITHM, "cases": out}


# ---------------------------------------------------------------- random search


def random_search(count):
    """Seeded random search of W_REL_ERR, WHITEN_REL_ERR, REQ-001 and the eigenvalue error."""
    rng = random.Random(SEED ^ 0x5EA4C4)
    worst_w = Fraction(0)
    worst_l = Fraction(0)
    worst_e = Decimal(0)
    full = 0
    for t in range(count):
        n = 1 + t % 3
        q = rational_rotation(rng)
        spread = rng.randrange(0, 41)  # cond up to ~2^40 ~ 1e12
        lam = [Fraction(rng.randrange(1, 1 << 20), 1 << rng.randrange(0, spread + 1)) for _ in range(3)]
        scale = Fraction(2) ** rng.randrange(-900, 900)
        full3 = compose(q, lam, scale)
        if n == 3:
            data = full3
        else:
            data = [full3[i * 3 + j] for i in range(n) for j in range(n)]
        if rng.randrange(4) == 0:  # an exactly representable perturbation of one off-diagonal
            if n > 1:
                d = data[1] * (1.0 + pow2(-rng.randrange(1, 52)))
                data[1] = d
                data[n] = d
        try:
            out = model(n, data, ("strict",))
        except Fail:
            continue
        if "output_underflow" in out["flags"]:
            continue
        full += 1
        ww, wl = check_bounds(n, data, out, f"search-{t}")
        worst_w = max(worst_w, ww)
        worst_l = max(worst_l, wl)
        ref = oracle_eigs(n, data, out["eig"])
        worst_e = max(worst_e, check_eig_error(n, data, out["eig"], ref, f"search-{t}"))
        with decimal.localcontext(eigm.CTX):
            cond_ref = ref[-1] / ref[0]
        check_residual(n, data, out, cond_ref, f"search-{t}")
        check_whitening_independent(n, data, out["whitening"], cond_ref, f"search-{t}")
    return full, float(worst_w) / U, float(worst_l) / U, float(worst_e)


def self_test():
    check_constants()
    # The independent whitening check rejects a factor that is wrong by more than its bound.
    data = [4e-10, 1e-10, -2e-11, 1e-10, 9e-10, 3e-11, -2e-11, 3e-11, 2.5e-10]
    out = model(3, data, ("strict",))
    ref = oracle_eigs(3, data, out["eig"])
    with decimal.localcontext(eigm.CTX):
        cond_ref = ref[-1] / ref[0]
    check_whitening_independent(3, data, out["whitening"], cond_ref, "self")
    assert gj_inverse(3, data) == exact_inverse(3, data)[0]
    for k, scale in ((3, 1.0 + 1e-9), (4, -1.0), (8, 1.0 + 1e-12)):
        bad = list(out["whitening"])
        bad[k] = bad[k] * scale
        try:
            check_whitening_independent(3, data, bad, cond_ref, "self-bad")
        except AssertionError:
            continue
        raise AssertionError(("a wrong whitening factor passed", k))
    for x in (1.0, 2.0, 3.0, 1.5, 0.1, 1e-300, 5e-324, 1.7976931348623157e308, 3.999999999999999):
        r = crsqrt(x)
        fr = Fraction(r)
        # correctly rounded: x lies strictly between the squares of the midpoints
        lo = Fraction(struct.unpack("<d", struct.pack("<Q", bits(r) - 1))[0])
        hi = Fraction(struct.unpack("<d", struct.pack("<Q", bits(r) + 1))[0])
        xs = Fraction(x)
        assert ((lo + fr) / 2) ** 2 < xs < ((fr + hi) / 2) ** 2, x
    assert round53(Fraction((1 << 53) + 1)) == (False, 1 << 52, 1)
    assert round53(Fraction((1 << 53) + 3)) == (False, (1 << 52) + 2, 1)
    assert round53(Fraction(-1, 3)) == (True, 0x15555555555555, -54)


def main():
    args = sys.argv[1:]
    self_test()
    if "--search" in args:
        count = int(args[args.index("--search") + 1])
        full, ww, wl, we = random_search(count)
        print(f"{full} full-rank of {count}: worst W error {ww:.3f} u, whitening {wl:.3f} u, eigen {we:.3f} of 10nu")
        return
    full, ww, wl, we = random_search(400)
    assert full > 200, full
    files = {
        "spd_cases.json": make_spd,
        "indefinite.json": make_indefinite,
        "rank2.json": make_rank2,
        "edge_cases.json": make_edge,
    }
    check = "--check" in args
    stale = False
    for name, make in files.items():
        data = (json.dumps(make(), indent=1, sort_keys=True) + "\n").encode("utf-8")
        path = HERE / name
        if check:
            if not path.exists() or path.read_bytes() != data:
                print(f"stale: fixtures/unc/weight/{name}")
                stale = True
        else:
            path.write_bytes(data)
            print(f"wrote fixtures/unc/weight/{name} ({len(data)} bytes)")
    if stale:
        sys.exit(1)


if __name__ == "__main__":
    main()
