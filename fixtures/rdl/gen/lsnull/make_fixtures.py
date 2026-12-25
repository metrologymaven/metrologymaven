#!/usr/bin/env python3
"""Independent stdlib-Python oracle for UNC.RDL.GEN.LSNULL (AC-2, AC-3).

Rebuilds, without any code or values from `fid-rdl-gen`, the 60 seed-1 null-space cases
(10 per family `ls.line`, `ls.plane`, `ls.circle`, `ls.sphere`, `ls.cylinder`, `ls.cone`,
default parameters) and writes `oracle_seed1.json`: for every case the record ID, the rounded
coordinates (16 significant digits, ties to even), the SHA-256 of the `rdl-points/v1` points
blob, and the reference outputs to 60 significant digits.

Method (differs from the generator on purpose where the mathematics allows):
- arithmetic: Python `decimal` at 130 digits (the generator uses a 256-bit binary float);
  pi by Machin's formula, sin/cos/atan by Taylor series; no `math`, no platform libm;
- random stream: Philox4x32-10 written here from its published definition (key = seed,
  counter = (index lo, index hi, stream lo, stream hi), draw = word1 << 32 | word0, uniform =
  (draw >> 11) / 2^53), stream = family ordinal 0..5, case k starts at index k << 32;
- construction Jacobian: central finite differences (step 1e-50) of the normal-coordinate
  residuals, instead of the generator's analytic Jacobian; projection onto the complement of
  its column space by the normal equations (Gaussian elimination), instead of Householder QR;
- reference: Gauss-Newton on the rounded points with finite-difference Jacobians and the
  parameterisation re-centred on the current estimate after every step (the generator keeps
  fixed local parameters about the chosen solution and uses analytic Jacobians), iterated
  until the step is below 1e-80 of the parameter scale (the finite-difference noise floor
  of the step is near 1e-87).

The chosen solutions, sampling rules and representation (anchor at the foot of the centroid,
radius of the cone there, direction sign of the chosen solution) follow the leaf's Design as
recorded in `crates/fid-rdl-gen/src/ls/mod.rs` documentation.

Usage: python fixtures/rdl/gen/lsnull/make_fixtures.py [--check]
Licence: CC-BY-4.0.
"""

import decimal
import hashlib
import json
import sys
from decimal import Decimal, localcontext
from pathlib import Path

HERE = Path(__file__).resolve().parent
OUT_FILE = HERE / "oracle_seed1.json"

PREC = 130
decimal.getcontext().prec = PREC
decimal.getcontext().rounding = decimal.ROUND_HALF_EVEN

SEED = 1
CASES = 10
OUT_DIGITS = 60
FD_STEP = Decimal("1e-50")
STEP_STOP = Decimal("1e-80")
# The derivatives are finite differences, so in some cases the steps end in a noise of about 1e-79.
STEP_NOISE = Decimal("1e-70")
MAX_GN = 80

FAMILIES = ["ls.line", "ls.plane", "ls.circle", "ls.sphere", "ls.cylinder", "ls.cone"]
AIMS = {
    "ls.line": "fit.line3.ls",
    "ls.plane": "fit.plane.ls",
    "ls.circle": "fit.circle3.ls",
    "ls.sphere": "fit.sphere.ls",
    "ls.cylinder": "fit.cylinder.ls",
    "ls.cone": "fit.cone.ls",
}
N_POINTS = {"ls.line": 10, "ls.plane": 16, "ls.circle": 16, "ls.sphere": 20, "ls.cylinder": 24, "ls.cone": 30}
RMS = Decimal(1e-6)  # exact binary64 value of the default 1e-6
EXTENT = Decimal(0.1)  # exact binary64 value of the default 0.1

ONE = Decimal(1)
ZERO = Decimal(0)


# ------------------------------------------------------------------ Philox4x32-10

M0, M1 = 0xD2511F53, 0xCD9E8D57
W0, W1 = 0x9E3779B9, 0xBB67AE85
MASK = 0xFFFFFFFF


def ended(size, last):
    """Whether Gauss-Newton has converged: the largest step by its scale, and the one before it."""
    return size <= STEP_STOP or (size <= STEP_NOISE and size >= last)


def philox(ctr, key):
    c0, c1, c2, c3 = ctr
    k0, k1 = key
    for rnd in range(10):
        if rnd > 0:
            k0 = (k0 + W0) & MASK
            k1 = (k1 + W1) & MASK
        p0 = M0 * c0
        p1 = M1 * c2
        hi0, lo0 = p0 >> 32, p0 & MASK
        hi1, lo1 = p1 >> 32, p1 & MASK
        c0, c1, c2, c3 = hi1 ^ c1 ^ k0, lo1, hi0 ^ c3 ^ k1, lo0
    return c0, c1, c2, c3


class Stream:
    def __init__(self, seed, stream, index):
        self.key = (seed & MASK, (seed >> 32) & MASK)
        self.stream = stream
        self.index = index

    def u64(self):
        i, s = self.index, self.stream
        w = philox((i & MASK, (i >> 32) & MASK, s & MASK, (s >> 32) & MASK), self.key)
        self.index += 1
        return (w[1] << 32) | w[0]

    def uniform(self):
        return Decimal(self.u64() >> 11) / Decimal(2**53)

    def sym(self):
        return 2 * self.uniform() - 1


# ------------------------------------------------------------------ Decimal functions


def atan_recip(n):
    n2 = n * n
    term = ONE / n
    total = term
    k = 1
    while True:
        term = term / n2
        add = term / (2 * k + 1)
        if abs(add) < Decimal(10) ** (-PREC - 5):
            break
        total = total - add if k % 2 == 1 else total + add
        k += 1
    return total


PI = 4 * (4 * atan_recip(Decimal(5)) - atan_recip(Decimal(239)))
TWO_PI = 2 * PI


def sin_cos(x):
    k = (x / TWO_PI).to_integral_value(rounding=decimal.ROUND_HALF_EVEN)
    r = x - k * TWO_PI
    r2 = r * r
    s_term, c_term = r, ONE
    s_sum, c_sum = r, ONE
    n = 1
    tiny = Decimal(10) ** (-PREC - 5)
    while abs(s_term) > tiny or abs(c_term) > tiny:
        s_term = -s_term * r2 / ((2 * n) * (2 * n + 1))
        c_term = -c_term * r2 / ((2 * n - 1) * (2 * n))
        s_sum += s_term
        c_sum += c_term
        n += 1
    return s_sum, c_sum


def atan(x):
    if x < 0:
        return -atan(-x)
    inv = x > 1
    if inv:
        x = ONE / x
    for _ in range(6):
        x = x / (1 + (1 + x * x).sqrt())
    x2 = x * x
    term = x
    total = x
    n = 1
    tiny = Decimal(10) ** (-PREC - 5)
    while abs(term) > tiny:
        term = -term * x2
        total += term / (2 * n + 1)
        n += 1
    total = total * 64
    return PI / 2 - total if inv else total


def atan2_pos(y, x):
    """atan2 for y >= 0, x > 0."""
    if y == 0:
        return ZERO
    return atan(y / x)


def v_add(a, b):
    return [a[0] + b[0], a[1] + b[1], a[2] + b[2]]


def v_sub(a, b):
    return [a[0] - b[0], a[1] - b[1], a[2] - b[2]]


def v_scale(a, s):
    return [a[0] * s, a[1] * s, a[2] * s]


def v_dot(a, b):
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]


def v_cross(a, b):
    return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]


def v_norm(a):
    return v_dot(a, a).sqrt()


def v_unit(a):
    n = v_norm(a)
    if n == 0:
        raise ValueError("zero vector")
    return [a[0] / n, a[1] / n, a[2] / n]


def frame(d):
    k = 0
    best = abs(d[0])
    for i in (1, 2):
        if abs(d[i]) < best:
            best = abs(d[i])
            k = i
    axis = [ZERO, ZERO, ZERO]
    axis[k] = ONE
    e1 = v_unit(v_sub(axis, v_scale(d, d[k])))
    return e1, v_cross(d, e1)


def solve(a, b):
    """Gaussian elimination with partial pivoting; a is k x k."""
    k = len(b)
    m = [row[:] + [b[i]] for i, row in enumerate(a)]
    for col in range(k):
        piv = col
        for r in range(col + 1, k):
            if abs(m[r][col]) > abs(m[piv][col]):
                piv = r
        if m[piv][col] == 0:
            raise ValueError("singular normal equations")
        m[col], m[piv] = m[piv], m[col]
        for r in range(col + 1, k):
            f = m[r][col] / m[col][col]
            for c in range(col, k + 1):
                m[r][c] -= f * m[col][c]
    x = [ZERO] * k
    for i in range(k - 1, -1, -1):
        s = m[i][k]
        for j in range(i + 1, k):
            s -= m[i][j] * x[j]
        x[i] = s / m[i][i]
    return x


def normal_eq(jac, vec):
    """(J^T J, J^T v)."""
    k = len(jac[0])
    jtj = [[ZERO] * k for _ in range(k)]
    jtv = [ZERO] * k
    for row, v in zip(jac, vec):
        for a in range(k):
            jtv[a] += row[a] * v
            for b in range(k):
                jtj[a][b] += row[a] * row[b]
    return jtj, jtv


def fmt_sig(x, digits):
    with localcontext() as ctx:
        ctx.prec = digits
        ctx.rounding = decimal.ROUND_HALF_EVEN
        r = +x
    if r == 0:
        return "0." + "0" * (digits - 1) + "e+00"
    tup = abs(r).as_tuple()
    ds = list(tup.digits) + [0] * digits
    ds = ds[:digits]
    e10 = tup.exponent + len(tup.digits) - 1
    sign = "-" if r < 0 else ""
    exp = f"e+{e10:02d}" if e10 >= 0 else f"e-{-e10:02d}"
    return f"{sign}{ds[0]}." + "".join(str(c) for c in ds[1:]) + exp


# ------------------------------------------------------------------ features
#
# A feature is a dict: c (point/centre), d (unit direction/normal), r (radius), a (cone
# half-angle). Local parameters are offsets about a base feature with frame (e1, e2):
#   line [a, b, s, t], plane [h, s, t], circle [a1, a2, a3, s, t, dr], sphere [ax, ay, az, dr],
#   cylinder [a, b, s, t, dr], cone [a, b, s, t, dr, da].

N_PAR = {"ls.line": 4, "ls.plane": 3, "ls.circle": 6, "ls.sphere": 4, "ls.cylinder": 5, "ls.cone": 6}


def moved(fam, base, q):
    e1, e2 = frame(base["d"]) if fam != "ls.sphere" else (None, None)
    f = dict(base)
    d = base["d"]
    if fam == "ls.sphere":
        f["c"] = v_add(base["c"], [q[0], q[1], q[2]])
        f["r"] = base["r"] + q[3]
        return f
    if fam == "ls.plane":
        f["c"] = v_add(base["c"], v_scale(d, q[0]))
        f["d"] = v_unit(v_add(d, v_add(v_scale(e1, q[1]), v_scale(e2, q[2]))))
        return f
    if fam == "ls.circle":
        f["c"] = v_add(base["c"], v_add(v_add(v_scale(e1, q[0]), v_scale(e2, q[1])), v_scale(d, q[2])))
        f["d"] = v_unit(v_add(d, v_add(v_scale(e1, q[3]), v_scale(e2, q[4]))))
        f["r"] = base["r"] + q[5]
        return f
    f["c"] = v_add(base["c"], v_add(v_scale(e1, q[0]), v_scale(e2, q[1])))
    f["d"] = v_unit(v_add(d, v_add(v_scale(e1, q[2]), v_scale(e2, q[3]))))
    if fam in ("ls.cylinder", "ls.cone"):
        f["r"] = base["r"] + q[4]
    if fam == "ls.cone":
        f["a"] = base["a"] + q[5]
        f["sc"] = sin_cos(f["a"])
    return f


def axis_parts(f, x):
    v = v_sub(x, f["c"])
    u = v_dot(v, f["d"])
    w = v_sub(v, v_scale(f["d"], u))
    return u, w


def components(fam, f, x, frame0):
    """Residual coordinates along the displacement directions (construction)."""
    if fam == "ls.line":
        _, w = axis_parts(f, x)
        return [v_dot(frame0[0], w), v_dot(frame0[1], w)]
    if fam == "ls.circle":
        v = v_sub(x, f["c"])
        h = v_dot(v, f["d"])
        w = v_sub(v, v_scale(f["d"], h))
        return [v_norm(w) - f["r"], h]
    return residual(fam, f, x)


def residual(fam, f, x):
    """Residual of one point whose squares sum to its squared orthogonal distance: the 3 global
    components of the perpendicular vector for the line, (radial deviation, height) for the
    circle, the signed distance for every surface."""
    if fam == "ls.line":
        return axis_parts(f, x)[1]
    if fam == "ls.plane":
        return [v_dot(v_sub(x, f["c"]), f["d"])]
    if fam == "ls.circle":
        v = v_sub(x, f["c"])
        h = v_dot(v, f["d"])
        w = v_sub(v, v_scale(f["d"], h))
        return [v_norm(w) - f["r"], h]
    if fam == "ls.sphere":
        return [v_norm(v_sub(x, f["c"])) - f["r"]]
    u, w = axis_parts(f, x)
    rho = v_norm(w)
    if fam == "ls.cylinder":
        return [rho - f["r"]]
    s, c = f["sc"]
    return [(rho - f["r"]) * c - u * s]


def fd_jacobian(fam, base, fun, k):
    """Rows of d fun / d q at q = 0 by central differences; fun(feature) -> list."""
    cols = []
    for i in range(k):
        qp = [ZERO] * k
        qm = [ZERO] * k
        qp[i] = FD_STEP
        qm[i] = -FD_STEP
        fp = fun(moved(fam, base, qp))
        fm = fun(moved(fam, base, qm))
        cols.append([(a - b) / (2 * FD_STEP) for a, b in zip(fp, fm)])
    return [[cols[i][r] for i in range(k)] for r in range(len(cols[0]))]


# ------------------------------------------------------------------ construction


def chosen_and_nominal(fam, st):
    n = N_POINTS[fam]
    ext = EXTENT
    c = [ext * st.sym(), ext * st.sym(), ext * st.sym()]
    d = [ZERO, ZERO, ONE]
    if fam != "ls.sphere":
        z = st.sym()
        phi = TWO_PI * st.uniform()
        s = (1 - z * z).sqrt()
        sn, cs = sin_cos(phi)
        d = v_unit([s * cs, s * sn, z])
    e1, e2 = frame(d)
    r = ZERO
    a = ZERO
    if fam in ("ls.circle", "ls.sphere", "ls.cylinder", "ls.cone"):
        r = ext * (1 + st.uniform()) / 2
    half = ZERO
    tan_a = ZERO
    sin_a, cos_a = ZERO, ONE
    if fam == "ls.cylinder":
        half = ext * (1 + st.uniform()) / 2
    if fam == "ls.cone":
        deg = 5 + 40 * st.uniform()
        a = PI * deg / 180
        sin_a, cos_a = sin_cos(a)
        tan_a = sin_a / cos_a
        half = 7 * r / (16 * tan_a)
    golden = (3 - Decimal(5).sqrt()) / 2
    pts, basis = [], []
    for j in range(n):
        spiral = TWO_PI * golden * j
        centred = Decimal(2 * j + 1) / n - 1
        if fam == "ls.line":
            t = ext * (Decimal(2 * j) / (n - 1) - 1)
            pts.append(v_add(c, v_scale(d, t)))
            basis.append([e1, e2])
        elif fam == "ls.plane":
            rho = ext * (Decimal(2 * j + 1) / (2 * n)).sqrt()
            sn, cs = sin_cos(spiral)
            pts.append(v_add(c, v_scale(v_add(v_scale(e1, cs), v_scale(e2, sn)), rho)))
            basis.append([d])
        elif fam == "ls.circle":
            sn, cs = sin_cos(TWO_PI * j / n)
            rh = v_add(v_scale(e1, cs), v_scale(e2, sn))
            pts.append(v_add(c, v_scale(rh, r)))
            basis.append([rh, d])
        elif fam == "ls.sphere":
            zz = -centred
            s = (1 - zz * zz).sqrt()
            sn, cs = sin_cos(spiral)
            nh = [s * cs, s * sn, zz]
            pts.append(v_add(c, v_scale(nh, r)))
            basis.append([nh])
        else:
            t = half * centred
            sn, cs = sin_cos(spiral)
            rh = v_add(v_scale(e1, cs), v_scale(e2, sn))
            if fam == "ls.cylinder":
                pts.append(v_add(v_add(c, v_scale(d, t)), v_scale(rh, r)))
                basis.append([rh])
            else:
                rho = r + t * tan_a
                pts.append(v_add(v_add(c, v_scale(d, t)), v_scale(rh, rho)))
                basis.append([v_sub(v_scale(rh, cos_a), v_scale(d, sin_a))])
    return {"c": c, "d": d, "r": r, "a": a, "sc": (sin_a, cos_a)}, (e1, e2), pts, basis


def round16(x):
    return fmt_sig(x, 16)


def build_case(fam, index):
    st = Stream(SEED, FAMILIES.index(fam), index << 32)
    chosen, frame0, nominal, basis = chosen_and_nominal(fam, st)
    n = len(nominal)
    k = N_PAR[fam]

    def comps(feat):
        out = []
        for x in nominal:
            out.extend(components(fam, feat, x, frame0))
        return out

    jac = fd_jacobian(fam, chosen, comps, k)
    z = []
    for dirs in basis:
        for _ in dirs:
            z.append(st.sym())
    jtj, jtz = normal_eq(jac, z)
    coef = solve(jtj, jtz)
    zp = []
    for row, zi in zip(jac, z):
        s = zi
        for a in range(k):
            s -= row[a] * coef[a]
        zp.append(s)
    ss = ZERO
    for v in zp:
        ss += v * v
    factor = RMS * (Decimal(n) / ss).sqrt()
    displaced = []
    pos = 0
    for x, dirs in zip(nominal, basis):
        p = x
        for dvec in dirs:
            p = v_add(p, v_scale(dvec, zp[pos] * factor))
            pos += 1
        displaced.append(p)
    decs = [[round16(v) for v in p] for p in displaced]
    pts = [[Decimal(s) for s in p] for p in decs]

    # Gauss-Newton on the rounded points, re-centred after every step.
    def dists(feat):
        out = []
        for x in pts:
            out.extend(residual(fam, feat, x))
        return out

    feat = dict(chosen)
    scales = param_scales(fam)
    converged, size = False, Decimal("Infinity")
    for _ in range(MAX_GN):
        res = dists(feat)
        jr = fd_jacobian(fam, feat, dists, k)
        jtj, jtr = normal_eq(jr, res)
        step = solve(jtj, [-v for v in jtr])
        feat = moved(fam, feat, step)
        size, last = max(abs(sv) / sc for sv, sc in zip(step, scales)), size
        if ended(size, last):
            converged = True
            break
    if not converged:
        raise RuntimeError(f"{fam} case {index}: Gauss-Newton did not converge")

    g = [ZERO, ZERO, ZERO]
    for p in pts:
        g = v_add(g, p)
    g = v_scale(g, ONE / n)
    ssq = ZERO
    for v in dists(feat):
        ssq += v * v
    rms_ref = (ssq / n).sqrt()
    outs = representation(fam, feat, chosen, g, rms_ref)
    blob = json.dumps({"format": "rdl-points/v1", "points": decs, "unit": "m"}, sort_keys=True, separators=(",", ":"))
    return {
        "family": fam,
        "id": f"rdl:G/{AIMS[fam]}/seed{SEED}/{index + 1:04d}",
        "index": index,
        "outputs": {name: fmt_sig(v, OUT_DIGITS) for name, v in outs},
        "points": decs,
        "points_digest": "sha256:" + hashlib.sha256(blob.encode("ascii")).hexdigest(),
    }


def param_scales(fam):
    e = EXTENT
    return {
        "ls.line": [e, e, ONE, ONE],
        "ls.plane": [e, ONE, ONE],
        "ls.circle": [e, e, e, ONE, ONE, e],
        "ls.sphere": [e, e, e, e],
        "ls.cylinder": [e, e, ONE, ONE, e],
        "ls.cone": [e, e, ONE, ONE, e, ONE],
    }[fam]


def representation(fam, fr, fc, g, rms_ref):
    """(name, value) pairs: references, then shifts from the chosen solution, then the angle."""
    prim = []

    def foot(f):
        t = v_dot(v_sub(g, f["c"]), f["d"])
        return v_add(f["c"], v_scale(f["d"], t)), t

    if fam in ("ls.line", "ls.cylinder", "ls.cone"):
        (pr, tr), (pc, tc) = foot(fr), foot(fc)
        prim += [(f"point_{a}", pr[i], pc[i]) for i, a in enumerate("xyz")]
        prim += [(f"dir_{a}", fr["d"][i], fc["d"][i]) for i, a in enumerate("xyz")]
        if fam == "ls.cylinder":
            prim.append(("radius", fr["r"], fc["r"]))
        if fam == "ls.cone":
            sr, cr = sin_cos(fr["a"])
            sc, cc = sin_cos(fc["a"])
            prim.append(("radius", fr["r"] + tr * sr / cr, fc["r"] + tc * sc / cc))
            prim.append(("half_angle", fr["a"], fc["a"]))
    elif fam == "ls.plane":
        pr = v_sub(g, v_scale(fr["d"], v_dot(v_sub(g, fr["c"]), fr["d"])))
        pc = v_sub(g, v_scale(fc["d"], v_dot(v_sub(g, fc["c"]), fc["d"])))
        prim += [(f"point_{a}", pr[i], pc[i]) for i, a in enumerate("xyz")]
        prim += [(f"normal_{a}", fr["d"][i], fc["d"][i]) for i, a in enumerate("xyz")]
    else:
        prim += [(f"centre_{a}", fr["c"][i], fc["c"][i]) for i, a in enumerate("xyz")]
        if fam == "ls.circle":
            prim += [(f"normal_{a}", fr["d"][i], fc["d"][i]) for i, a in enumerate("xyz")]
        prim.append(("radius", fr["r"], fc["r"]))
    prim.append(("rms", rms_ref, RMS))
    out = [(name, ref) for name, ref, _ in prim]
    out += [(name + "_shift", ref - cho) for name, ref, cho in prim]
    if fam != "ls.sphere":
        name = "normal_shift_angle" if fam in ("ls.plane", "ls.circle") else "dir_shift_angle"
        a, b = fr["d"], fc["d"]
        out.append((name, atan2_pos(v_norm(v_cross(a, b)), v_dot(a, b))))
    return out


def build():
    cases = []
    for fam in FAMILIES:
        for index in range(CASES):
            cases.append(build_case(fam, index))
    doc = {
        "cases": cases,
        "cases_per_family": CASES,
        "method": "stdlib decimal at 130 digits; finite-difference Gauss-Newton; see make_fixtures.py",
        "oracle_id": "fiducial-oracles.lsnull-decimal",
        "oracle_version": "1",
        "schema": "lsnull-oracle/v1",
        "seed": str(SEED),
    }
    return (json.dumps(doc, indent=1, sort_keys=True) + "\n").encode("ascii")


def main():
    want = build()
    if "--check" in sys.argv[1:]:
        if not OUT_FILE.is_file() or OUT_FILE.read_bytes() != want:
            print("FAIL: fixtures/rdl/gen/lsnull/oracle_seed1.json is stale")
            return 1
        print("fixtures/rdl/gen/lsnull: ok")
        return 0
    OUT_FILE.write_bytes(want)
    print(f"wrote {OUT_FILE.name}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
