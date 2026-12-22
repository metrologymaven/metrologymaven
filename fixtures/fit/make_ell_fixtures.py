#!/usr/bin/env python3
"""Independent reference for KRN.LSQ.PLAN2D.ELL (least-squares orthogonal-distance ellipse)
fixtures (CC-BY-4.0 project data).

Writes fixtures/fit/ell-v1/cases.txt. Nothing here runs the Rust code: stdlib only, every value
is computed in Decimal at 60 significant digits (sin and cos by Taylor series, pi by Machin's
formula, square roots by the decimal module), never with the platform libm, and every sum is an
explicit loop.

1. Each point set is generated from a planted ellipse and rounded once to binary64 (the input):
   points at stratified parameter angles phi over the arc, moved along the ellipse's outward
   normal by noise uniform in [-sqrt(3), sqrt(3)] micrometres (standard deviation exactly 1 um).
2. The reference fit is the least-squares orthogonal-distance ellipse of those *rounded* points
   (each binary64 value taken exactly), computed by Gauss-Newton in Decimal from the planted
   ellipse over (centre (2), a, b, theta) in an orthonormal basis of the plane (the result is
   basis-free and is written in 3D). Foot points by Eberly's method: the root t > -b^2 of
   F(t) = (a x / (t + a^2))^2 + (b y / (t + b^2))^2 - 1 (first quadrant, a >= b), by Newton from
   the lower end t0 = -b^2 + b y of its bracket (F is convex and decreasing there and F(t0) >= 0,
   so the iterates increase monotonically to the root), not the Rust module's angle Newton. Stops when the step norm is
   below 1e-35 (at most 60 iterations, else the script fails).
3. The propagated noise: sigma = 1e-6 m times the square roots of the diagonal of (J^T J)^-1 at
   the reference fit, with the centre taken along the fitted major and minor axes. The script
   checks AC-1's claim on its own fit: every one of the five parameters of every AC-1 case is
   within 3 sigma of the planted value, and the objective at the fit is not above that at the
   algebraic start (else it fails).
4. The algebraic start: Fitzgibbon, Pilu and Fisher's ellipse-specific direct least-squares fit
   (similarity invariant, so computed here on the points centred at their Decimal mean, without
   scaling): with the scatter blocks S1 (quadratic), S2, S3 (linear), M = S1 - S2 S3^-1 S2^T,
   the positive root lambda of the cubic det(M - lambda C1) (by bisection) and its null vector
   (cross product of two rows of M - lambda C1). Its centre, axes, major-axis direction and the
   orthogonal objective (sum of squared distances, Eberly feet) are written.

Cases (seeded random.Random on the case name; SI metres; 200 points):

- `r<ratio>-full`, `r<ratio>-half`: b/a in {0.2, 0.5, 0.8, 0.9, 0.98}, a in [5, 50] mm, centre
  about 0.01 m from the origin (0.3 m for the half arcs), orientation uniform in [0, pi), full
  arcs and half arcs (a random start angle, span pi), in the plane z = 0 (the default projection
  plane) with z spread over +-5 mm, which the projection removes.
- `tilt`: b/a 0.6 in a tilted plane through a point 0.3 m out, fitted with that projection plane.
- `far`: b/a 0.7, full arc, centre 1000 m from the origin.
- `exact`: b/a 0.6, full arc, no noise (the start is the planted ellipse to rounding).
- AC-2 `circle`: a circle (b/a = 1) of radius 10 mm with the noise above and `ratio_tol 1e-4`;
  hand-labelled `ill_conditioned axis_ratio`. The script checks that the start's 1 - b/a is at
  most half of 1e-4 (so a binary64 start is on the same side) and writes b/a.
- Hand-labelled error cases: `few-4` (4 points: too_few_points n=4 need=5), `line` (20 collinear
  points: collinear n=20 rank=1), `maxiter` (an AC-1-like half arc with `max_iter 1`:
  not_converged).

Output lines (hex = 16 lowercase hex digits of an IEEE-754 double):
  case <name> kind ellipse
  points <x y z per point>
  plane <p 3 hex> <n 3 hex>                 projection plane (optional: default z = 0)
  ratio_tol <hex> / max_iter <decimal>       parameter overrides (optional)
  truth_c <3 hex> truth_d <3 hex> truth_a <hex> truth_b <hex>   planted (d: major axis)
  ref_c <3> ref_d <3> ref_a ref_b ref_rms ref_sse                reference fit
  sigma_major sigma_minor sigma_a sigma_b sigma_angle            propagated noise (m, rad)
  start_c <3> start_d <3> start_a start_b start_sse start_ratio  algebraic start
  expect start | <error code fields>
  end
Directions are unit and sign-normalised (last component of at least 7/16 is positive).
"""

import random
import struct
import sys
from decimal import Decimal, getcontext
from fractions import Fraction
from pathlib import Path

OUT = Path(__file__).with_name("ell-v1") / "cases.txt"
getcontext().prec = 60
N = 200
UM = Decimal("1e-6")
SIGMA = Decimal("1e-6")
STEP_EPS = Decimal(10) ** -35
MAX_GN = 60
D0 = Decimal(0)
D1 = Decimal(1)


def dec(x):
    if isinstance(x, Decimal):
        return x
    x = Fraction(x)
    return Decimal(x.numerator) / Decimal(x.denominator)


def fl(x):
    return float(Fraction(x))


def hx(f):
    return "%016x" % struct.unpack("<Q", struct.pack("<d", f))[0]


def hxs(v):
    return " ".join(hx(fl(x)) for x in v)


def machin_pi():
    def atan_inv(k):
        x = D1 / k
        x2 = x * x
        term, total, n = x, x, 1
        while True:
            term = -term * x2
            n += 2
            t = term / n
            if abs(t) < Decimal(10) ** -65:
                return total
            total += t

    return 16 * atan_inv(5) - 4 * atan_inv(239)


PI = machin_pi()


def sin_cos(t):
    t = dec(t)
    two_pi = 2 * PI
    t = t - two_pi * (t / two_pi).to_integral_value()
    s, c = D0, D0
    term = D1
    k = 0
    while True:
        if k % 2 == 0:
            c += term if k % 4 == 0 else -term
        else:
            s += term if k % 4 == 1 else -term
        k += 1
        term = term * t / k
        if abs(term) < Decimal(10) ** -65:
            return s, c


def u01(rng):
    return Decimal(rng.getrandbits(52)) / Decimal(2**52)


def noise(rng):
    return (2 * u01(rng) - 1) * Decimal(3).sqrt() * UM


def dsum(xs):
    total = D0
    for x in xs:
        total += x
    return total


def dot(a, b):
    total = D0
    for x, y in zip(a, b):
        total += x * y
    return total


def norm(v):
    return dot(v, v).sqrt()


def unit(v):
    n = norm(v)
    return [x / n for x in v]


def cross(a, b):
    return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]


def basis(d):
    k = min(range(3), key=lambda j: abs(d[j]))
    ek = [Decimal(int(j == k)) for j in range(3)]
    e1 = unit(cross(d, ek))
    return e1, cross(d, e1)


def rand_dir(rng):
    while True:
        v = [2 * u01(rng) - 1 for _ in range(3)]
        n2 = dot(v, v)
        if Decimal("0.01") < n2 <= 1:
            return unit(v)


def offset(rng, dist):
    v = rand_dir(rng)
    return [x * dist * (Decimal("0.9") + Decimal("0.2") * u01(rng)) for x in v]


def rounded(p):
    return [dec(fl(x)) for x in p]


def sign_norm(n):
    k = next(k for k in (2, 1, 0) if abs(n[k]) >= 0.4375)
    return [-x for x in n] if n[k] < 0 else n


def solve(a, b):
    """Gaussian elimination with partial pivoting (Decimal)."""
    n = len(b)
    m = [row[:] + [b[i]] for i, row in enumerate(a)]
    for col in range(n):
        piv = max(range(col, n), key=lambda i: abs(m[i][col]))
        m[col], m[piv] = m[piv], m[col]
        if m[col][col] == 0:
            raise SystemExit("singular system")
        for i in range(col + 1, n):
            f = m[i][col] / m[col][col]
            for j in range(col, n + 1):
                m[i][j] -= f * m[col][j]
    x = [D0] * n
    for i in reversed(range(n)):
        acc = m[i][n]
        for j in range(i + 1, n):
            acc -= m[i][j] * x[j]
        x[i] = acc / m[i][i]
    return x


def inverse(a):
    n = len(a)
    cols = [solve(a, [Decimal(int(i == j)) for i in range(n)]) for j in range(n)]
    return [[cols[j][i] for j in range(n)] for i in range(n)]


def det3(m):
    return (
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    )


# ---------------------------------------------------------------------------------------------
# Foot points (Eberly) and the orthogonal-distance model


def foot_quadrant(a, b, x, y):
    """First quadrant (x, y >= 0), a >= b > 0: the foot (px, py)."""
    if y == 0:
        if x * a < a * a - b * b:
            px = a * a * x / (a * a - b * b)
            return px, b * (1 - (px / a) ** 2).sqrt()
        return a, D0
    if x == 0:
        return D0, b
    ax, by = a * x, b * y

    def big_f(t):
        return (ax / (t + a * a)) ** 2 + (by / (t + b * b)) ** 2 - 1

    def dfdt(t):
        return -2 * (ax * ax / (t + a * a) ** 3 + by * by / (t + b * b) ** 3)

    # Lower end of the bracket: F(t0) >= 0, so Newton on the convex, decreasing F increases
    # monotonically to the root (from the upper end it would overshoot).
    t = -b * b + by
    for _ in range(400):
        step = big_f(t) / dfdt(t)
        t -= step
        if abs(step) <= Decimal(10) ** -50 * (abs(t) + b * b):
            break
    else:
        raise SystemExit("foot point did not converge")
    return a * a * x / (t + a * a), b * b * y / (t + b * b)


def foot(a, b, x, y):
    """Foot, outward unit normal and signed distance in the ellipse frame (a >= b)."""
    sx = -1 if x < 0 else 1
    sy = -1 if y < 0 else 1
    px, py = foot_quadrant(a, b, abs(x), abs(y))
    px, py = sx * px, sy * py
    g = [px / (a * a), py / (b * b)]
    gn = norm(g)
    n = [g[0] / gn, g[1] / gn]
    return (px, py), n, (x - px) * n[0] + (y - py) * n[1]


def model(uv, g, jac=True):
    """Residuals and Jacobian rows of the parameters g = (uc, vc, a, b, (cos t, sin t))."""
    uc, vc, a, b, (ct, st) = g
    res, rows = [], []
    for u, v in uv:
        du, dv = u - uc, v - vc
        x, y = ct * du + st * dv, ct * dv - st * du
        (px, py), (nx, ny), d = foot(a, b, x, y)
        res.append(d)
        if jac:
            nwx, nwy = ct * nx - st * ny, st * nx + ct * ny
            rows.append([-nwx, -nwy, -nx * px / a, -ny * py / b, nx * py - ny * px])
    return res, rows


def normal_eq(rows, res=None):
    n = len(rows[0])
    jtj = [[dsum(r[i] * r[j] for r in rows) for j in range(n)] for i in range(n)]
    if res is None:
        return jtj
    jtr = [dsum(r[i] * e for r, e in zip(rows, res)) for i in range(n)]
    return jtj, jtr


def gauss_newton(uv, g):
    for _ in range(MAX_GN):
        res, rows = model(uv, g)
        jtj, jtr = normal_eq(rows, res)
        step = solve(jtj, [-x for x in jtr])
        uc, vc, a, b, (ct, st) = g
        sd, cd = sin_cos(step[4])
        g = (uc + step[0], vc + step[1], a + step[2], b + step[3], (ct * cd - st * sd, st * cd + ct * sd))
        if norm(step) < STEP_EPS:
            return g
    raise SystemExit("Gauss-Newton did not converge")


# ---------------------------------------------------------------------------------------------
# Algebraic start (Fitzgibbon, Pilu and Fisher)


def null_vector(m):
    best, bn = None, D0
    for i, j in ((0, 1), (0, 2), (1, 2)):
        c = cross(m[i], m[j])
        cn = norm(c)
        if cn > bn:
            best, bn = c, cn
    return [x / bn for x in best]


def conic_geometry(k):
    """(centre (u, v), a, b, major-axis direction (2D)) of A u^2 + B uv + C v^2 + D u + E v + F."""
    a, b, c, d, e, f = k
    if a + c < 0:
        a, b, c, d, e, f = -a, -b, -c, -d, -e, -f
    det = 4 * a * c - b * b
    if det <= 0:
        raise SystemExit("start is not an ellipse")
    u0 = (b * e - 2 * c * d) / det
    v0 = (b * d - 2 * a * e) / det
    fc = f + (d * u0 + e * v0) / 2
    root = (((a - c) / 2) ** 2 + (b / 2) ** 2).sqrt()
    lp, lm = (a + c) / 2 + root, (a + c) / 2 - root
    if fc >= 0 or lm <= 0:
        raise SystemExit("start is not a real ellipse")
    # Eigenvector of [[A, B/2], [B/2, C]] for lm (the major axis).
    cands = [[b / 2, lm - a], [lm - c, b / 2]]
    vec = max(cands, key=norm)
    if norm(vec) == 0:
        vec = [D1, D0]
    vec = unit(vec)
    return (u0, v0), (-fc / lm).sqrt(), (-fc / lp).sqrt(), vec


def algebraic_start(uv):
    n = len(uv)
    mu = dsum(u for u, _ in uv) / n
    mv = dsum(v for _, v in uv) / n
    rows = []
    for u, v in uv:
        x, y = u - mu, v - mv
        rows.append([x * x, x * y, y * y, x, y, D1])
    s = [[dsum(r[i] * r[j] for r in rows) for j in range(6)] for i in range(6)]
    s1 = [[s[i][j] for j in range(3)] for i in range(3)]
    s2 = [[s[i][j] for j in range(3, 6)] for i in range(3)]
    s3 = [[s[i][j] for j in range(3, 6)] for i in range(3, 6)]
    s3i = inverse(s3)
    t = [[-dsum(s3i[i][k] * s2[j][k] for k in range(3)) for j in range(3)] for i in range(3)]  # -S3^-1 S2^T
    m = [[s1[i][j] + dsum(s2[i][k] * t[k][j] for k in range(3)) for j in range(3)] for i in range(3)]
    c1 = [[D0, D0, Decimal(2)], [D0, -D1, D0], [Decimal(2), D0, D0]]

    def p(lam):
        return det3([[m[i][j] - lam * c1[i][j] for j in range(3)] for i in range(3)])

    if p(D0) <= 0:
        raise SystemExit("scatter not positive definite")
    hi = D1
    while p(hi) > 0:
        hi *= 2
    lo = D0
    for _ in range(400):
        mid = (lo + hi) / 2
        if p(mid) > 0:
            lo = mid
        else:
            hi = mid
        if hi - lo <= Decimal(10) ** -55 * hi:
            break
    lam = (lo + hi) / 2
    a1 = null_vector([[m[i][j] - lam * c1[i][j] for j in range(3)] for i in range(3)])
    if 4 * a1[0] * a1[2] - a1[1] * a1[1] <= 0:
        raise SystemExit("start eigenvector is not an ellipse")
    a2 = [dsum(t[i][k] * a1[k] for k in range(3)) for i in range(3)]
    (u0, v0), a, b, vec = conic_geometry(a1 + a2)
    return (u0 + mu, v0 + mv), a, b, vec


# ---------------------------------------------------------------------------------------------
# Cases


def plane_frame(p0, nrm):
    e1, e2 = basis(nrm)
    return p0, e1, e2


def to_plane(pts, frame):
    p0, e1, e2 = frame
    out = []
    for x in pts:
        dx = [x[k] - p0[k] for k in range(3)]
        out.append((dot(dx, e1), dot(dx, e2)))
    return out


def to_space(frame, uv, vec2):
    p0, e1, e2 = frame
    c = [p0[k] + uv[0] * e1[k] + uv[1] * e2[k] for k in range(3)]
    d = sign_norm(unit([vec2[0] * e1[k] + vec2[1] * e2[k] for k in range(3)]))
    return c, d


def sse_of(uv, g):
    res, _ = model(uv, g, jac=False)
    return dsum(r * r for r in res), res


def emit(out, name, pts, extra=(), body=(), expect="start"):
    out.append(f"case {name} kind ellipse")
    out.append("points " + " ".join(hxs(p) for p in pts))
    out.extend(extra)
    out.extend(body)
    out.append(f"expect {expect}")
    out.append("end")


def fit_case(out, name, ratio, span, dist, frame=None, tilt=False, exact=False, extra=(), ac1=True):
    rng = random.Random(f"ell-v1/{name}")
    a = Decimal("0.005") + Decimal("0.045") * u01(rng)
    b = a * dec(ratio)
    theta = PI * u01(rng)
    cen_off = offset(rng, dist)
    lines = list(extra)
    if tilt:
        # The fit's plane passes through the rounded point with the rounded normal; the oracle
        # uses an orthonormal basis of exactly that plane, and the points lie in it (up to their
        # rounding, which the projection removes).
        p0 = rounded(offset(rng, Decimal("0.3")))
        nrm = rounded(rand_dir(rng))
        lines.append("plane " + hxs(p0) + " " + hxs(nrm))
        frame = plane_frame(p0, unit(nrm))
        cen = [cen_off[0], cen_off[1]]
        spread = None
    else:
        frame = ([D0, D0, D0], [D1, D0, D0], [D0, D1, D0])
        cen = [cen_off[0], cen_off[1]]
        spread = lambda r: (2 * u01(r) - 1) * Decimal("0.005")  # noqa: E731
    gen_rng = None if exact else rng
    pts = ellipse_points_seeded(rng, gen_rng, a, b, theta, cen, frame, span, spread)
    uv = to_plane(pts, frame)
    st, ct = sin_cos(theta)
    g = gauss_newton(uv, (cen[0], cen[1], a, b, (ct, st)))
    uc, vc, fa, fb, (fct, fst) = g
    if fa < fb:
        raise SystemExit(f"{name}: reference axes swapped")
    sse, res = sse_of(uv, g)
    rms = (sse / len(res)).sqrt()
    _, rows = model(uv, g)
    cov = inverse(normal_eq(rows))
    dmaj, dmin = [fct, fst], [-fst, fct]
    var_c = [[cov[i][j] for j in range(2)] for i in range(2)]

    def along(w):
        return dsum(w[i] * var_c[i][j] * w[j] for i in range(2) for j in range(2)).sqrt() * SIGMA

    sig = [along(dmaj), along(dmin), cov[2][2].sqrt() * SIGMA, cov[3][3].sqrt() * SIGMA, cov[4][4].sqrt() * SIGMA]
    s_uv, s_a, s_b, s_vec = algebraic_start(uv)
    s_st, s_ct = s_vec[1], s_vec[0]
    s_sse, _ = sse_of(uv, (s_uv[0], s_uv[1], s_a, s_b, (s_ct, s_st)))
    if ac1 and not exact:
        # AC-1's claims on the reference fit (step 3 of the docstring).
        dc = [uc - cen[0], vc - cen[1]]
        dev = [abs(dot(dc, dmaj)), abs(dot(dc, dmin)), abs(fa - a), abs(fb - b)]
        # Angle between the fitted and planted major axes, as lines: |sin| of the angle.
        dev.append(abs(fct * st - fst * ct))
        for k in range(5):
            if dev[k] > 3 * sig[k]:
                raise SystemExit(f"{name}: parameter {k} is {dev[k] / sig[k]} sigma from the truth")
        if sse > s_sse:
            raise SystemExit(f"{name}: objective above the start's")
    tc, td = to_space(frame, cen, [ct, st])
    rc, rd = to_space(frame, (uc, vc), [fct, fst])
    sc, sd = to_space(frame, s_uv, s_vec)
    body = [
        "truth_c " + hxs(tc),
        "truth_d " + hxs(td),
        "truth_a " + hx(fl(a)),
        "truth_b " + hx(fl(b)),
        "ref_c " + hxs(rc),
        "ref_d " + hxs(rd),
        "ref_a " + hx(fl(fa)),
        "ref_b " + hx(fl(fb)),
        "ref_rms " + hx(fl(rms)),
        "ref_sse " + hx(fl(sse)),
        "sigma_major " + hx(fl(sig[0])),
        "sigma_minor " + hx(fl(sig[1])),
        "sigma_a " + hx(fl(sig[2])),
        "sigma_b " + hx(fl(sig[3])),
        "sigma_angle " + hx(fl(sig[4])),
        "start_c " + hxs(sc),
        "start_d " + hxs(sd),
        "start_a " + hx(fl(s_a)),
        "start_b " + hx(fl(s_b)),
        "start_sse " + hx(fl(s_sse)),
        "start_ratio " + hx(fl(s_b / s_a)),
    ]
    tag = ["ac1 yes" if ac1 and not exact else "ac1 no"]
    emit(out, name, pts, lines + tag, body)


def ellipse_points_seeded(rng, noise_rng, a, b, theta, cen, frame, span, spread):
    """As ellipse_points, with the noise drawn from noise_rng (None: no noise) and the angles
    and spread from rng."""
    p0, e1, e2 = frame
    nrm = cross(e1, e2)
    st, ct = sin_cos(theta)
    phase = 2 * PI * u01(rng)
    pts = []
    for i in range(N):
        sp, cp = sin_cos(phase + span * (i + u01(rng)) / N)
        lx, ly = a * cp, b * sp
        g = unit([b * cp, a * sp])
        e = noise(noise_rng) if noise_rng is not None else D0
        lx, ly = lx + e * g[0], ly + e * g[1]
        u = cen[0] + ct * lx - st * ly
        v = cen[1] + st * lx + ct * ly
        h = spread(rng) if spread else D0
        pts.append(rounded([p0[k] + u * e1[k] + v * e2[k] + h * nrm[k] for k in range(3)]))
    return pts


def circle_case(out):
    name = "circle"
    rng = random.Random(f"ell-v1/{name}")
    r = Decimal("0.01")
    frame = ([D0, D0, D0], [D1, D0, D0], [D0, D1, D0])
    cen = [Decimal("0.004"), Decimal("-0.003")]
    pts = ellipse_points_seeded(rng, rng, r, r, D0, cen, frame, 2 * PI, None)
    uv = to_plane(pts, frame)
    _, s_a, s_b, _ = algebraic_start(uv)
    ratio = s_b / s_a
    if 1 - ratio > Decimal("0.5e-4"):
        raise SystemExit(f"circle: start ratio {ratio} not within 0.5e-4 of 1")
    emit(
        out,
        name,
        pts,
        ["ratio_tol " + hx(1e-4), "ac1 no"],
        ["start_ratio " + hx(fl(ratio))],
        expect="ill_conditioned axis_ratio",
    )


def render():
    out = [
        "# KRN.LSQ.PLAN2D.ELL fixtures (CC-BY-4.0), generated by make_ell_fixtures.py; do not edit.",
    ]
    for ratio in ("0.2", "0.5", "0.8", "0.9", "0.98"):
        fit_case(out, f"r{ratio}-full", Decimal(ratio), 2 * PI, Decimal("0.01"))
        fit_case(out, f"r{ratio}-half", Decimal(ratio), PI, Decimal("0.3"))
    fit_case(out, "tilt", Decimal("0.6"), 2 * PI, Decimal("0.01"), tilt=True)
    fit_case(out, "far", Decimal("0.7"), 2 * PI, Decimal("1000"))
    fit_case(out, "exact", Decimal("0.6"), 2 * PI, Decimal("0.01"), exact=True)
    circle_case(out)
    rng = random.Random("ell-v1/few-4")
    few = [rounded([u01(rng) / 10, u01(rng) / 10, D0]) for _ in range(4)]
    emit(out, "few-4", few, ["ac1 no"], expect="too_few_points n=4 need=5")
    line = [[Decimal(i) / 64, Decimal(i) / 32, D0] for i in range(20)]
    emit(out, "line", line, ["ac1 no"], expect="collinear n=20 rank=1")
    rng = random.Random("ell-v1/maxiter")
    pts = ellipse_points_seeded(
        rng, rng, Decimal("0.02"), Decimal("0.01"), Decimal("0.4"), [D0, D0], (
            [D0, D0, D0], [D1, D0, D0], [D0, D1, D0]), PI, None
    )
    emit(out, "maxiter", pts, ["max_iter 1", "ac1 no"], expect="not_converged")
    return "\n".join(out) + "\n"


def main():
    text = render()
    if "--check" in sys.argv[1:]:
        if not (OUT.exists() and OUT.read_text(encoding="utf-8") == text):
            print(f"{OUT} is stale; rerun without --check", file=sys.stderr)
            return 1
        print(f"{OUT} is up to date")
        return 0
    OUT.parent.mkdir(exist_ok=True)
    OUT.write_text(text, encoding="utf-8", newline="\n")
    print(f"wrote {OUT}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
