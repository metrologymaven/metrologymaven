#!/usr/bin/env python3
"""Independent reference for UNC.INST.PORT.OPT (stdlib only; CC-BY-4.0 data).

Writes fixtures/unc/inst/port/opt_cases.json for `fid_kunc::inst::opt::opt_cov`
(algorithm unc.inst.opt_cov@1.0.0). Written from spec/unc/inst/port/opt/NODE.md and the
module documentation of `fid_kunc::inst::opt`, never from the Rust code, and it never runs
the Rust code.

INVENTED DATA (D-038, D-045). Every parameter set here is drawn from a seeded generator or
chosen by hand for tests. None describes a real scanner and none was measured.

Two independent parts:

1. The 50-digit reference (AC-1, AC-2): the exact decimal value of every input double, and
   in `decimal` at 100 digits r = ||p - o||, cos(theta) = -(b . n) / (||b|| ||n||),
   sigma_b = (c0 + c1 r + c2 r^2) / cos(theta)^inc_power (the power as exp(inc_power *
   ln(cos)) with decimal's own correctly rounded exp and ln, no libm), sigma_l = lat_c0 +
   lat_c1 r, b_hat = b / ||b|| and Sigma = sigma_l^2 I + (sigma_b^2 - sigma_l^2) b_hat
   b_hat^T exactly as the spec's Scope writes it. The exact incidence label compares
   cos(theta) with cos(inc_max) from the 90-digit Taylor oracle of
   fixtures/num/make_fn_fixtures.py (`d_trig`), and theta itself comes from its `d_atan`.
   This part knows nothing about the order of the Rust arithmetic.
2. The predicted bits: a model of the documented evaluation order (module doc of
   `fid_kunc::inst::opt`) in CPython floats (IEEE-754 binary64, round to nearest even, no
   FMA). The exact sums of module rule 9 are fractions.Fraction sums converted with
   float(), which rounds correctly; the square root is math.sqrt verified to be the
   correctly rounded one with exact Fraction arithmetic; atan2, ln and exp are the
   bit-exact Python models of the fid-num vendored libm in fixtures/num/make_fn_fixtures.py
   (`m_atan2`, `m_log`, `m_exp`; checked against fid-num by the KRN.NUM.FN golden digests).
   So no platform libm decides a printed bit. A match in CI on x86-64, ARM64 and wasm32
   shows every target computes exactly the documented algorithm.

Labels, each decided exactly (every double is an exact rational):
  - parameter refusals (rules 1, 2): beam_c1 < 0 is accepted only when beam_c2 > 0 and
    beam_c1^2 <= 4 beam_c0 beam_c2 (Fraction); `disc_cases` puts beam_c1 on and around the
    double root, labelled by that comparison;
  - the incidence (rule 7): refused when x <= 0 or theta > inc_max in the bit model; the
    exact label is cos(theta) < cos(inc_max). The script asserts that wherever the two
    differ, the bit model reports near_limit (|theta - inc_max| <= 2^-52 + 2^-51 theta,
    and neither exact case of rule 7), so a refusal or acceptance on the wrong side of the
    exact limit is never silent;
  - flags: incidence_near_limit as above on an accepted point; incidence_outside_validated
    theta > 1.0; beam_slope_negative beam_c1 < 0; singular sigma_b == 0 or sigma_l == 0;
    anisotropy_extreme 10^6 min(sigma_b, sigma_l) < max(sigma_b, sigma_l) (Fraction, against
    the decimal 10^-6, not the double nearest it); zero_covariance every entry 0;
    scale_below_validated 0 < sigma_b < 2^-480, 0 < sigma_l < 2^-480 or 0 < r < 2^-1022.

The script asserts, for every accepted case without a flag, that the predicted covariance
is within 64 * 2^-53 relative Frobenius norm of the reference (the bound stated in the
module doc, below the 1e-14 of AC-1), that sigma_b is within 25 * 2^-53 and cos(theta)
within 6 * 2^-53 relative, and that theta is within 2^-53 (1.75 + 2 theta) of the exact
angle (the first-order budgets of the module doc, unit roundoff 2^-53 per rounding), so a
fixture that breaks a stated bound cannot be written. For the AC-2 cases (theta = 0
exactly) it asserts cos = 1, factor = 1 and sigma_b equal to the correctly rounded
polynomial at the computed r, and within 1 ulp of the exact polynomial at the exact r.

Doubles are written as 16 lowercase hex digits of their IEEE-754 bits (no prefix).

Usage: make_opt_cases.py [--check]   (--check compares with the file on disk, writes nothing)
"""

import importlib.util
import json
import math
import struct
import sys
from decimal import Decimal, localcontext
from fractions import Fraction
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent.parent.parent
OUT = HERE / "opt_cases.json"


def _load(name, rel):
    spec = importlib.util.spec_from_file_location(name, ROOT / rel)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


FN = _load("make_fn_fixtures", "fixtures/num/make_fn_fixtures.py")

ALGORITHM = "unc.inst.opt_cov@1.0.0"
SEED = 0x4F5054
N_SEEDED = 150
U = 2.0 ** -53
TOL_ABS = 2.0 ** -52
TOL_REL = 2.0 ** -51
THETA_VALIDATED = 1.0
SIGMA_MIN = 2.0 ** -480
NORM_MIN = 2.0 ** -1022
FRAC_PI_2 = math.pi / 2.0  # the double nearest pi/2 (exact constant, not a libm value)
REL_BOUND = Decimal(64) * Decimal(2) ** -53
SIGMA_B_BOUND = Decimal(25) * Decimal(2) ** -53
COS_BOUND = Decimal(6) * Decimal(2) ** -53
MASK64 = (1 << 64) - 1
NAMES = ("beam_c0", "beam_c1", "beam_c2", "inc_power", "inc_max", "lat_c0", "lat_c1")


def bits(x):
    return struct.unpack("<Q", struct.pack("<d", x))[0]


def from_bits(b):
    return struct.unpack("<d", struct.pack("<Q", b))[0]


def hx(x):
    return "%016x" % bits(x)


def next_up(x):
    """The next double above a finite x >= 0."""
    return from_bits(bits(x) + 1) if x != 0.0 else 5e-324


def next_down(x):
    """The next double below a finite x > 0."""
    return from_bits(bits(x) - 1)


def nudge(x, k):
    """|x| moved by k doubles away from zero (k > 0) or toward it, sign kept (x != 0)."""
    s = -1.0 if x < 0 else 1.0
    a = abs(x)
    for _ in range(abs(k)):
        a = next_up(a) if k > 0 else next_down(a)
    return s * a


def ulp(x):
    x = abs(x)
    return next_up(x) - x


# ------------------------------------------------------------------ seeded generator


class SplitMix64:
    def __init__(self, seed):
        self.s = seed & MASK64

    def next(self):
        self.s = (self.s + 0x9E3779B97F4A7C15) & MASK64
        z = self.s
        z = ((z ^ (z >> 30)) * 0xBF58476D1CE4E5B9) & MASK64
        z = ((z ^ (z >> 27)) * 0x94D049BB133111EB) & MASK64
        return z ^ (z >> 31)

    def unit(self):
        """A double in [0, 1): the top 53 bits over 2^53 (exact)."""
        return (self.next() >> 11) * (2.0 ** -53)

    def uniform(self, lo, hi):
        return lo + (hi - lo) * self.unit()


# ------------------------------------------------------------------ the documented order


def sqrt_rn(x):
    """The correctly rounded square root of a finite double x >= 0, checked exactly."""
    assert x >= 0.0 and math.isfinite(x)
    if x == 0.0:
        return x
    X = Fraction(x)
    y = math.sqrt(x)
    for _ in range(4):
        lo = (Fraction(next_down(y)) + Fraction(y)) / 2
        hi = (Fraction(y) + Fraction(next_up(y))) / 2
        assert X != lo * lo and X != hi * hi  # no square root of a double is a tie
        if X < lo * lo:
            y = next_down(y)
        elif X > hi * hi:
            y = next_up(y)
        else:
            return y
    raise AssertionError("sqrt_rn did not settle")


def rn(terms):
    """Module rule 9: the exact sum of the products in `terms`, rounded once (+0 for 0)."""
    s = Fraction(0)
    for t in terms:
        prod = Fraction(1)
        for f in t:
            prod *= Fraction(f)
        s += prod
    if s == 0:
        return 0.0
    return float(s)  # Fraction -> float rounds correctly (int / int true division)


def trunc_half(k):
    """k / 2 rounded toward zero (Rust integer division)."""
    return -((-k) // 2) if k < 0 else k // 2


def scaled(x):
    """Module rule 10: (v, n, a, b), or None for an all-zero vector."""
    m = 0.0
    for c in x:
        if abs(c) > m:
            m = abs(c)
    if m == 0.0:
        return None
    e = math.frexp(m)[1] - 1  # m in [2^e, 2^(e+1)), subnormals included
    a = trunc_half(-e)
    b = -e - a
    v = [(c * math.ldexp(1.0, a)) * math.ldexp(1.0, b) for c in x]
    n = sqrt_rn(rn([(v[0], v[0]), (v[1], v[1]), (v[2], v[2])]))
    return v, n, a, b


def norm(x):
    s = scaled(x)
    if s is None:
        return 0.0
    _, n, a, b = s
    return (n * math.ldexp(1.0, -a)) * math.ldexp(1.0, -b)


def near_limit(theta, inc_max):
    return abs(theta - inc_max) <= TOL_ABS + TOL_REL * theta


def below_validated(z):
    return z != 0.0 and z < SIGMA_MIN


def model(q, p, o, b, n):
    """Bit model of `opt_cov` (module doc of fid_kunc::inst::opt, rules 5 to 10).

    `q` holds the seven parameters by name; the inputs are assumed to pass rules 1 to 4.
    Returns ("refused", theta, near) or ("ok", dict).
    """
    d = [p[i] - o[i] for i in range(3)]
    r = norm(d)
    vb, nb, _, _ = scaled(b)
    vn, nn, _, _ = scaled(n)
    x = rn([(-vb[0], vn[0]), (-vb[1], vn[1]), (-vb[2], vn[2])])
    k = [
        rn([(vb[1], vn[2]), (-vb[2], vn[1])]),
        rn([(vb[2], vn[0]), (-vb[0], vn[2])]),
        rn([(vb[0], vn[1]), (-vb[1], vn[0])]),
    ]
    y = norm(k)
    theta = FN.m_atan2(y, x) + 0.0
    k_zero = k[0] == 0.0 and k[1] == 0.0 and k[2] == 0.0
    near = x > 0.0 and not k_zero and near_limit(theta, q["inc_max"])
    if x <= 0.0 or theta > q["inc_max"]:
        return ("refused", theta, near, x)
    if k_zero:
        c = 1.0
    else:
        c = x / (nb * nn)
        if c > 1.0:
            c = 1.0
    assert c != 0.0
    num = rn([(q["beam_c0"],), (q["beam_c1"], r), (q["beam_c2"], r, r)])
    assert num >= 0.0
    sl = rn([(q["lat_c0"],), (q["lat_c1"], r)]) + 0.0
    pw = q["inc_power"] + 0.0
    if pw == 0.0 or c == 1.0:
        f = 1.0
    elif pw == 1.0:
        f = c
    elif pw == 2.0:
        f = c * c
    else:
        f = FN.m_exp(pw * FN.m_log(c))
    assert f != 0.0
    sb = num / f + 0.0
    s2 = sl * sl
    delta = (sb - sl) * (sb + sl)
    bh = [vb[i] / nb for i in range(3)]
    s = [[0.0] * 3 for _ in range(3)]
    for i in range(3):
        for l in range(i, 3):
            t = delta * (bh[i] * bh[l])
            v = (s2 + t) if i == l else t
            v = v + 0.0
            s[i][l] = v
            s[l][i] = v
    big = 0.0
    for row in s:
        for v in row:
            if abs(v) > big:
                big = abs(v)
    fl = []
    if near:
        fl.append("incidence_near_limit")
    if theta > THETA_VALIDATED:
        fl.append("incidence_outside_validated")
    if q["beam_c1"] < 0.0:
        fl.append("beam_slope_negative")
    if sb == 0.0 or sl == 0.0:
        fl.append("singular")
    lo, hi = (sb, sl) if sb < sl else (sl, sb)
    if 10 ** 6 * Fraction(lo) < Fraction(hi):
        fl.append("anisotropy_extreme")
    if big == 0.0:
        fl.append("zero_covariance")
    if below_validated(sb) or below_validated(sl) or (r != 0.0 and r < NORM_MIN):
        fl.append("scale_below_validated")
    return (
        "ok",
        {
            "range": r,
            "incidence": theta,
            "cos": c,
            "factor": f,
            "sigma_beam": sb,
            "sigma_lat": sl,
            "beam": [v + 0.0 for v in bh],
            "cov": s,
            "flags": fl,
            "numerator": num,
        },
    )


# ------------------------------------------------------------------ the 100-digit reference


def dsum(vals):
    s = Decimal(0)
    for v in vals:
        s += v
    return s


def reference(q, p, o, b, n):
    """Exact-input reference: (cov, sigma_b, cos, theta, r) in Decimal at 100 digits."""
    with localcontext() as ctx:
        ctx.prec = 100
        D = Decimal
        dd = [D(p[i]) - D(o[i]) for i in range(3)]
        r = dsum(c * c for c in dd).sqrt()
        db = [D(c) for c in b]
        dn = [D(c) for c in n]
        nb = dsum(c * c for c in db).sqrt()
        nn = dsum(c * c for c in dn).sqrt()
        dot = dsum(db[i] * dn[i] for i in range(3))
        cr = [
            db[1] * dn[2] - db[2] * dn[1],
            db[2] * dn[0] - db[0] * dn[2],
            db[0] * dn[1] - db[1] * dn[0],
        ]
        cross = dsum(c * c for c in cr).sqrt()
        c = -dot / (nb * nn)
        s = cross / (nb * nn)
        theta = None
        if c > 0:
            theta = FN.d_atan(s / c)
        num = D(q["beam_c0"]) + D(q["beam_c1"]) * r + D(q["beam_c2"]) * r * r
        pw = D(q["inc_power"])
        if c > 0:
            fac = D(1) if pw == 0 else (pw * c.ln()).exp()
            sb = num / fac
        else:
            sb = None
        sl = D(q["lat_c0"]) + D(q["lat_c1"]) * r
        cov = None
        if sb is not None:
            bh = [v / nb for v in db]
            delta = sb * sb - sl * sl
            cov = [[(sl * sl if i == l else D(0)) + delta * bh[i] * bh[l] for l in range(3)] for i in range(3)]
        return cov, sb, c, theta, r, num


def exact_refused(q, c):
    """theta > inc_max exactly: cos(theta) < cos(inc_max) (cos is decreasing on [0, pi])."""
    with localcontext() as ctx:
        ctx.prec = 100
        cm = FN.d_trig(q["inc_max"], "cos")
        return c < cm


def rel_frobenius(pred, ref):
    with localcontext() as ctx:
        ctx.prec = 60
        num = dsum((Decimal(pred[i][l]) - ref[i][l]) ** 2 for i in range(3) for l in range(3))
        den = dsum(ref[i][l] ** 2 for i in range(3) for l in range(3))
        if den == 0:
            return None
        return (num / den).sqrt()


def rel(a, ref):
    """|a - ref| / |ref|, and 0 when both are zero."""
    if ref == 0:
        assert a == 0.0
        return Decimal(0)
    with localcontext() as ctx:
        ctx.prec = 60
        return abs(Decimal(a) - ref) / abs(ref)


def dec50(v):
    with localcontext() as ctx:
        ctx.prec = 50
        v = +v
        if v == 0:
            return "0"
        return format(v, ".49e")


# ------------------------------------------------------------------ cases


def params(c0, c1, c2, pw, im, l0, l1):
    return dict(zip(NAMES, (c0, c1, c2, pw, im, l0, l1)))


def accepted(name, q, p, o, b, n, expect_flags=None):
    """An accepted case: bits, flags, reference; bounds asserted when no flag is set."""
    m = model(q, p, o, b, n)
    assert m[0] == "ok", (name, m)
    out = m[1]
    cov_ref, sb_ref, c_ref, th_ref, _, _ = reference(q, p, o, b, n)
    assert not exact_refused(q, c_ref) or "incidence_near_limit" in out["flags"], name
    fl = out["flags"]
    if expect_flags is not None:
        assert fl == expect_flags, (name, fl, expect_flags)
    if not fl:
        err = rel_frobenius(out["cov"], cov_ref)
        assert err is not None and err <= REL_BOUND, (name, err)
        assert rel(out["sigma_beam"], sb_ref) <= SIGMA_B_BOUND, (name, rel(out["sigma_beam"], sb_ref))
        assert rel(out["cos"], c_ref) <= COS_BOUND, (name, rel(out["cos"], c_ref))
        th = out["incidence"]
        with localcontext() as ctx:
            ctx.prec = 60
            dth = abs(Decimal(th) - th_ref)
            assert dth <= Decimal(U) * (Decimal("1.75") + 2 * Decimal(th)), (name, dth)
    c = {
        "name": name,
        "params": {k: hx(v) for k, v in q.items()},
        "p": [hx(v) for v in p],
        "origin": [hx(v) for v in o],
        "b": [hx(v) for v in b],
        "n": [hx(v) for v in n],
        "range": hx(out["range"]),
        "incidence": hx(out["incidence"]),
        "cos_incidence": hx(out["cos"]),
        "incidence_factor": hx(out["factor"]),
        "sigma_beam": hx(out["sigma_beam"]),
        "sigma_lat": hx(out["sigma_lat"]),
        "beam": [hx(v) for v in out["beam"]],
        "flags": fl,
        "cov_bits": [hx(out["cov"][i][l]) for i in range(3) for l in range(3)],
        "cov_ref": [dec50(cov_ref[i][l]) for i in range(3) for l in range(3)],
    }
    return c


def unit(v):
    """A float approximation of v / ||v|| (used only to build inputs)."""
    s = math.sqrt(v[0] * v[0] + v[1] * v[1] + v[2] * v[2])
    return [c / s for c in v]


def cross_f(a, b):
    return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]


def normal_at(bhat, theta, w):
    """A normal at incidence about theta from -bhat, turned toward the unit w (w not along b).

    Built in floats with the bit-exact fid-num cos/sin models (no platform libm); the exact
    incidence is whatever these doubles give, and the labels use only that.
    """
    perp = unit(cross_f(cross_f(bhat, w), bhat))
    ct, st = FN.m_cos(theta), FN.m_sin(theta)
    return [-bhat[i] * ct + perp[i] * st for i in range(3)]


def seeded():
    g = SplitMix64(SEED)
    out = []
    for k in range(N_SEEDED):
        mode = k % 5
        pw = [0.0, 1.0, 2.0][mode] if mode < 3 else g.uniform(0.0, 2.0)
        inc_max = g.uniform(0.6, 1.5)
        q = params(
            g.uniform(1e-4, 2e-3),
            g.uniform(0.0, 5e-4),
            0.0 if k % 7 == 0 else g.uniform(0.0, 5e-5),
            pw,
            inc_max,
            g.uniform(5e-5, 1e-3),
            0.0 if k % 11 == 0 else g.uniform(0.0, 2e-4),
        )
        o = [g.uniform(-2.0, 2.0) for _ in range(3)]
        while True:
            w = [g.uniform(-1.0, 1.0) for _ in range(3)]
            if max(abs(c) for c in w) >= 0.1:
                break
        rng = g.uniform(0.5, 80.0)
        wu = unit(w)
        p = [o[i] + rng * wu[i] for i in range(3)]
        bhat = unit([p[i] - o[i] for i in range(3)])
        scale = 1.0 if k % 3 == 0 else g.uniform(0.25, 4.0)
        b = [c * scale for c in bhat]
        # Inside the validated domain (theta <= 1.0), whatever inc_max is.
        theta = g.uniform(0.0, 0.97) * (inc_max if inc_max < THETA_VALIDATED else THETA_VALIDATED)
        while True:
            t = [g.uniform(-1.0, 1.0) for _ in range(3)]
            cr = cross_f(bhat, t)
            if math.sqrt(cr[0] * cr[0] + cr[1] * cr[1] + cr[2] * cr[2]) >= 0.2:
                break
        n = normal_at(bhat, theta, t)
        if k % 4 == 1:
            s = g.uniform(0.1, 10.0)
            n = [c * s for c in n]
        out.append(accepted("seeded-%03d" % k, q, p, o, b, n, expect_flags=[]))
    return out


P0 = [0.4, -1.1, 3.7]
O0 = [0.1, 0.2, -0.3]
B0 = [0.3, -1.3, 4.0]  # p - o, as written
N0 = [-0.2, 0.9, -0.6]


def base(**kw):
    q = params(5e-4, 1e-4, 2e-6, 1.0, 1.3, 2e-4, 3e-5)
    q.update(kw)
    return q


def theta_zero():
    """AC-2: b exactly antiparallel to n (theta = 0 exactly), so sigma_b is the polynomial."""
    cases = [
        # (name, params, p, o, b, n, exact range)
        ("axis-z", base(), [0.0, 0.0, 5.0], [0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, -1.0], True),
        ("3-4-12", base(inc_power=2.0), [3.0, 4.0, 12.0], [0.0, 0.0, 0.0], [3.0, 4.0, 12.0], [-3.0, -4.0, -12.0], True),
        ("3-4-12-half", base(inc_power=0.5), [1.5, 2.0, 6.0], [0.0, 0.0, 0.0], [0.75, 1.0, 3.0], [-6.0, -8.0, -24.0], True),
        ("offset-origin", base(inc_power=1.7), [4.0, 6.0, 13.0], [1.0, 2.0, 1.0], [3.0, 4.0, 12.0], [-0.375, -0.5, -1.5], True),
        ("general-b", base(inc_power=1.3), P0, O0, B0, [-c for c in B0], False),
        ("general-b-scaled", base(inc_power=2.0), P0, O0, B0, [-c * 2.0 ** 40 for c in B0], False),
        ("general-c2", base(beam_c2=7e-5, inc_power=0.9), [12.0, -30.0, 41.0], O0, [11.9, -30.2, 41.3], [-11.9, 30.2, -41.3], False),
        ("zero-range", base(inc_power=2.0), O0, O0, [0.0, 1.0, 0.0], [0.0, -2.0, 0.0], True),
    ]
    out = []
    for name, q, p, o, b, n, exact_r in cases:
        c = accepted("theta0-" + name, q, p, o, b, n)
        _, m = model(q, p, o, b, n)
        assert m["incidence"] == 0.0 and bits(m["incidence"]) == 0, name
        assert m["cos"] == 1.0 and m["factor"] == 1.0, name
        sb = m["sigma_beam"]
        r = m["range"]
        assert sb == rn([(q["beam_c0"],), (q["beam_c1"], r), (q["beam_c2"], r, r)]), name
        _, _, _, _, r_ref, num_ref = reference(q, p, o, b, n)
        if exact_r:
            assert Decimal(r) == r_ref, name
        # Within 1 ulp of the exact polynomial at the exact r for the exact-range cases, and
        # at the computed r always (it is the correctly rounded value there).
        poly_at_r = Fraction(q["beam_c0"]) + Fraction(q["beam_c1"]) * Fraction(r) + Fraction(q["beam_c2"]) * Fraction(r) ** 2
        assert abs(Fraction(sb) - poly_at_r) <= Fraction(ulp(sb)) / 2, name
        if exact_r:
            assert abs(Decimal(sb) - num_ref) <= Decimal(ulp(sb)), name
        c["exact_range"] = "yes" if exact_r else "no"
        with localcontext() as ctx:
            ctx.prec = 100
            c["poly_at_range"] = dec50(Decimal(poly_at_r.numerator) / Decimal(poly_at_r.denominator))
        out.append(c)
    return out


def edges():
    out = []
    a = accepted
    out.append(a("power-zero", base(inc_power=0.0), P0, O0, B0, N0, []))
    out.append(a("power-one", base(inc_power=1.0), P0, O0, B0, N0, []))
    out.append(a("power-two", base(inc_power=2.0), P0, O0, B0, N0, []))
    out.append(a("power-half", base(inc_power=0.5), P0, O0, B0, N0, []))
    out.append(a("power-negative-zero", base(inc_power=-0.0), P0, O0, B0, N0, []))
    out.append(a("power-near-two", base(inc_power=next_down(2.0)), P0, O0, B0, N0, []))
    out.append(a("c2-zero", base(beam_c2=0.0), P0, O0, B0, N0, []))
    # Flagged singular: the rounded covariance can be slightly indefinite (module doc).
    out.append(a("lat-zero", base(lat_c0=0.0, lat_c1=0.0), P0, O0, B0, N0, ["singular", "anisotropy_extreme"]))
    out.append(a("beam-zero", base(beam_c0=0.0, beam_c1=0.0, beam_c2=0.0), P0, O0, B0, N0, ["singular", "anisotropy_extreme"]))
    out.append(a("sigma-equal", base(beam_c0=2e-4, beam_c1=3e-5, beam_c2=0.0, inc_power=0.0), P0, O0, B0, N0, []))
    out.append(a("beam-dominant", base(lat_c0=1e-9, lat_c1=0.0), P0, O0, B0, N0, ["anisotropy_extreme"]))
    # sigma_b / sigma_l is about 3.9e-6 here (not flagged) and 3.9e-7 below (flagged).
    out.append(a("lat-dominant", base(beam_c0=1e-9, beam_c1=0.0, beam_c2=0.0), P0, O0, B0, N0, []))
    out.append(a("lat-dominant-extreme", base(beam_c0=1e-10, beam_c1=0.0, beam_c2=0.0), P0, O0, B0, N0, ["anisotropy_extreme"]))
    # The exact anisotropy threshold: sigma_b = 2^-10 (inc_power 0), sigma_l = 2^-10 times the
    # double nearest 1e-6, which lies below 10^-6 (flagged), or the next double (not flagged).
    an = dict(beam_c0=2.0 ** -10, beam_c1=0.0, beam_c2=0.0, inc_power=0.0, lat_c1=0.0)
    assert Fraction(1e-6) < Fraction(1, 10 ** 6) < Fraction(next_up(1e-6))
    out.append(a("anisotropy-double-1e-6", base(lat_c0=1e-6 * 2.0 ** -10, **an), P0, O0, B0, N0, ["anisotropy_extreme"]))
    out.append(a("anisotropy-above-1e-6", base(lat_c0=next_up(1e-6) * 2.0 ** -10, **an), P0, O0, B0, N0, []))
    out.append(a("b-scaled-up", base(), P0, O0, [c * 2.0 ** 900 for c in B0], N0, []))
    out.append(a("b-scaled-down", base(), P0, O0, [c * 2.0 ** -1000 for c in B0], N0, []))
    out.append(a("n-huge", base(), P0, O0, B0, [c * 1e300 for c in N0], []))
    out.append(a("n-subnormal", base(), P0, O0, B0, [-5e-324, 1e-310, -4e-310], []))
    out.append(a("b-mixed-scale", base(), P0, O0, [1.0, 1e-200, 5e-324], [-1.0, 0.3, 0.1], []))
    out.append(a("b-not-along-ray", base(), P0, O0, [0.0, 0.0, 1.0], [0.2, 0.1, -0.9], []))
    out.append(a("huge-coordinates", base(beam_c1=0.0, beam_c2=0.0, lat_c1=0.0), [1e300, -1e300, 2e300], [-1e300, 1e300, 0.0], [1.0, -1.0, 1.0], [-1.0, 0.5, -0.8], []))
    out.append(a("near-normal", base(), P0, O0, B0, [-c + 1e-9 for c in B0], []))
    out.append(a("theta-0.98", base(inc_max=1.5), P0, O0, [0.0, 0.0, 1.0], [FN.m_sin(0.98), 0.0, -FN.m_cos(0.98)], []))
    out.append(a("theta-1.45", base(inc_max=1.5), P0, O0, [0.0, 0.0, 1.0], [FN.m_sin(1.45), 0.0, -FN.m_cos(1.45)], ["incidence_outside_validated"]))
    # Ties of the exact rounding (rule 9) at r = 1 exactly, with inc_power 0 so sigma_b is the
    # rounded polynomial: 2^-10 + 2^-63 is halfway and rounds to even (down), 2^-10 + 3 * 2^-63
    # rounds up.
    one = [1.0, 0.0, 0.0]
    zero = [0.0, 0.0, 0.0]
    c = a("poly-tie-down", base(beam_c0=2.0 ** -10, beam_c1=2.0 ** -63, beam_c2=0.0, inc_power=0.0), one, zero, B0, N0, [])
    assert c["sigma_beam"] == hx(2.0 ** -10)
    out.append(c)
    c = a("poly-tie-up", base(beam_c0=2.0 ** -10, beam_c1=3 * 2.0 ** -63, beam_c2=0.0, inc_power=0.0), one, zero, B0, N0, [])
    assert c["sigma_beam"] == hx(2.0 ** -10 + 2.0 ** -61)
    out.append(c)
    # Flagged.
    # Subnormal sigmas with ties: 3 + 1/2 and 5 + 3/2 units of 2^-1074 round to 4 and 6
    # (their squares underflow, so the covariance is zero).
    tq = params(5 * 5e-324, 3 * 5e-324, 0.0, 0.0, 1.3, 3 * 5e-324, 5e-324)
    c = a("subnormal-ties", tq, [0.5, 0.0, 0.0], zero, B0, N0, ["zero_covariance", "scale_below_validated"])
    assert c["sigma_lat"] == hx(4 * 5e-324) and c["sigma_beam"] == hx(6 * 5e-324), c
    out.append(c)
    out.append(a("c1-negative", base(beam_c0=1e-3, beam_c1=-1e-4, beam_c2=1e-5), P0, O0, B0, N0, ["beam_slope_negative"]))
    # Double root at r = 4 (exact): the numerator is exactly 0.
    dr = params(2.0 ** -10, -(2.0 ** -11), 2.0 ** -14, 1.0, 1.3, 2e-4, 3e-5)
    c = a("c1-double-root", dr, [4.0, 0.0, 0.0], [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [-0.8, 0.6, 0.0], ["beam_slope_negative", "singular", "anisotropy_extreme"])
    assert c["sigma_beam"] == hx(0.0)
    out.append(c)
    out.append(a("zero-sigmas", params(0.0, 0.0, 0.0, 1.0, 1.3, 0.0, 0.0), P0, O0, B0, N0, ["singular", "zero_covariance"]))
    out.append(a("negative-zero-sigmas", params(-0.0, -0.0, -0.0, 1.0, 1.3, -0.0, -0.0), P0, O0, B0, N0, ["singular", "zero_covariance"]))
    out.append(a("tiny-beam", base(beam_c0=1e-160, beam_c1=0.0, beam_c2=0.0), P0, O0, B0, N0, ["anisotropy_extreme", "scale_below_validated"]))
    out.append(a("tiny-lat", base(lat_c0=1e-160, lat_c1=0.0), P0, O0, B0, N0, ["anisotropy_extreme", "scale_below_validated"]))
    out.append(a("sigma-min", base(beam_c0=SIGMA_MIN, beam_c1=0.0, beam_c2=0.0, lat_c0=SIGMA_MIN, lat_c1=0.0, inc_power=0.0), P0, O0, B0, N0, []))
    out.append(a("range-subnormal", base(), [5e-324, 0.0, 0.0], [0.0, 0.0, 0.0], B0, N0, ["scale_below_validated"]))
    out.append(a("theta-1.52", base(inc_max=1.55), P0, O0, [0.0, 0.0, 1.0], [FN.m_sin(1.52), 0.0, -FN.m_cos(1.52)], ["incidence_outside_validated"]))
    out.append(a("inc-max-limit", base(inc_max=FRAC_PI_2), P0, O0, [0.0, 0.0, 1.0], [1.0, 0.0, -1e-3], ["incidence_outside_validated"]))
    out.append(a("theta-zero-inc-max-zero", base(inc_max=0.0), P0, O0, [0.0, 0.0, 1.0], [0.0, 0.0, -1.0], []))
    out.append(a("tiny-x-at-limit", base(inc_max=FRAC_PI_2, beam_c1=0.0, beam_c2=0.0, inc_power=0.0), P0, O0, [0.0, 0.0, 1.0], [1.0, 0.0, -1e-17], ["incidence_near_limit", "incidence_outside_validated"]))
    return out


def refused(name, q, p, o, b, n):
    m = model(q, p, o, b, n)
    assert m[0] == "refused", name
    _, theta, near, x = m
    _, _, c_ref, _, _, _ = reference(q, p, o, b, n)
    assert exact_refused(q, c_ref) or near, name
    return {
        "name": name,
        "params": {k: hx(v) for k, v in q.items()},
        "p": [hx(v) for v in p],
        "origin": [hx(v) for v in o],
        "b": [hx(v) for v in b],
        "n": [hx(v) for v in n],
        "expect": "refused",
        "incidence": hx(theta),
        "near_limit": "yes" if near else "no",
    }


def incidence_cases():
    """Points on and around theta = inc_max, plus the exact refusals of rule 7.

    Each is labelled by the bit model; the script asserts the exact label agrees unless the
    model reports near_limit. AC-3 (inc_max 1.2, theta 1.25) is the first refused case.
    """
    out = []
    b = [0.0, 0.0, 1.0]
    out.append(refused("ac3", base(inc_max=1.2), P0, O0, b, [FN.m_sin(1.25), 0.0, -FN.m_cos(1.25)]))
    out.append(refused("perpendicular", base(inc_max=FRAC_PI_2), P0, O0, b, [1.0, 0.0, 0.0]))
    out.append(refused("back-facing", base(), P0, O0, b, [0.3, 0.1, 0.9]))
    out.append(refused("along-beam", base(), P0, O0, b, [0.0, 0.0, 2.0]))
    out.append(refused("inc-max-zero", base(inc_max=0.0), P0, O0, b, [1e-8, 0.0, -1.0]))
    g = SplitMix64(SEED ^ 0x1AC)
    offsets = [0.0, 1e-16, -1e-16, 4e-16, -4e-16, 1e-15, -1e-15, 1e-12, -1e-12, 1e-9, -1e-9, 1e-6, -1e-6]
    limits = [0.3, 1.0, 1.2, 1.5, FRAC_PI_2]
    count = 0
    seen = {"accepted": 0, "refused": 0, "near": 0, "flip": 0}
    for im in limits:
        for off in offsets:
            q = base(inc_max=im)
            theta = im + off
            if theta >= FRAC_PI_2:
                theta = next_down(FRAC_PI_2) if off <= 0 else FRAC_PI_2
            while True:
                bb = [g.uniform(-1.0, 1.0) for _ in range(3)]
                t = [g.uniform(-1.0, 1.0) for _ in range(3)]
                if max(abs(c) for c in bb) < 0.1:
                    continue
                bh = unit(bb)
                cr = cross_f(bh, t)
                if math.sqrt(cr[0] * cr[0] + cr[1] * cr[1] + cr[2] * cr[2]) >= 0.2:
                    break
            n = normal_at(bh, theta, t)
            name = "around-%d" % count
            count += 1
            m = model(q, P0, O0, bb, n)
            _, _, c_ref, _, _, _ = reference(q, P0, O0, bb, n)
            ex = exact_refused(q, c_ref)
            if m[0] == "refused":
                out.append(refused(name, q, P0, O0, bb, n))
                seen["refused"] += 1
                near = m[2]
            else:
                c = accepted(name, q, P0, O0, bb, n)
                c["expect"] = "accepted"
                out.append(c)
                seen["accepted"] += 1
                near = "incidence_near_limit" in m[1]["flags"]
            if near:
                seen["near"] += 1
            if ex != (m[0] == "refused"):
                assert near, name
                seen["flip"] += 1
    for k in ("accepted", "refused", "near"):
        assert seen[k] > 0, seen
    return out


def disc_cases():
    """beam_c1 < 0 on and around the double root beam_c1 = -2 sqrt(beam_c0 beam_c2)."""
    g = SplitMix64(SEED ^ 0xD15C)
    out = []
    for k in range(60):
        c0 = g.uniform(1e-5, 2e-3)
        c2 = g.uniform(1e-7, 5e-5) if k % 10 else 2.0 ** -20
        root = sqrt_rn(float(4 * Fraction(c0) * Fraction(c2)))
        c1 = -nudge(root, (g.next() % 7) - 3)
        ok = Fraction(c1) * Fraction(c1) <= 4 * Fraction(c0) * Fraction(c2)
        out.append({"beam_c0": hx(c0), "beam_c1": hx(c1), "beam_c2": hx(c2), "expect": "accepted" if ok else "refused"})
    # Exact double roots (dyadic), accepted.
    for e0, e2 in [(-10, -14), (-20, -6), (-8, -30)]:
        c0, c2 = 2.0 ** e0, 2.0 ** e2
        c1 = -2.0 * math.ldexp(1.0, (e0 + e2) // 2)
        assert Fraction(c1) ** 2 == 4 * Fraction(c0) * Fraction(c2)
        out.append({"beam_c0": hx(c0), "beam_c1": hx(c1), "beam_c2": hx(c2), "expect": "accepted"})
        out.append({"beam_c0": hx(c0), "beam_c1": hx(nudge(c1, 1)), "beam_c2": hx(c2), "expect": "refused"})
    labels = [c["expect"] for c in out]
    assert "accepted" in labels and "refused" in labels
    return out


def build():
    doc = {
        "algorithm": ALGORITHM,
        "cases": seeded(),
        "disc_cases": disc_cases(),
        "edges": edges(),
        "generator": "fixtures/unc/inst/port/make_opt_cases.py",
        "incidence_cases": incidence_cases(),
        "licence": "CC-BY-4.0; invented test data (D-038, D-045): no parameter set describes a real scanner",
        "seed": "0x4f5054",
        "theta_zero": theta_zero(),
    }
    text = json.dumps(doc, indent=1, sort_keys=True) + "\n"
    return text.encode("ascii")


def main():
    check = "--check" in sys.argv[1:]
    data = build()
    if check:
        if not OUT.exists() or OUT.read_bytes() != data:
            print(f"stale: {OUT}")
            sys.exit(1)
        print(f"ok: {OUT}")
    else:
        OUT.write_bytes(data)
        print(f"wrote {OUT}")


if __name__ == "__main__":
    main()
