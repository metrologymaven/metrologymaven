#!/usr/bin/env python3
"""Independent stdlib-Python oracle for UNC.RDL.GEN.GEOM (AC-1, AC-2).

Rebuilds, without any code or values from `fid-rdl-gen`, the 50 seed-2 cases of the five
partial-coverage and extreme-aspect families (2 cases per grid point, 5 grid points per family,
base-family default parameters) and writes `oracle_seed2.json`: for every case the record ID,
the family, the grid value, the rounded coordinates (16 significant digits, ties to even), the
SHA-256 of the `rdl-points/v1` points blob, the reference outputs to 60 significant digits, and
the realised sampling geometry measured on the oracle's own nominal points (arc and cap
angles between points, the aspect from the axial span and the mean radial distance, the cone
half-angle from the least-squares slope of radial distance against axial coordinate), so the
grid value is shown to be the one the points have.

The arithmetic and the null-space construction are those of the independent LSNULL oracle
(`fixtures/rdl/gen/lsnull/make_fixtures.py`, loaded as a module): Python `decimal` at 130
digits, Philox4x32-10 written from its published definition, finite-difference Jacobians, a
normal-equations projection and a re-centred Gauss-Newton. This script only adds the GEOM
sampling rules, written from the leaf's Design as recorded in `crates/fid-rdl-gen/src/geom.rs`:
- stream 16 + 16 * family ordinal + grid index, case k at index k << 32;
- arc of coverage theta: angle (theta / 2) (2j / (n - 1) - 1) from e1; the partial cylinder's
  axial position is the centred position of index (j p) mod n, p the smallest integer
  >= max(1, floor(0.382 n)) coprime to n;
- cap of apex angle theta: a cap axis drawn after the base draws (z = sym, phi = 2 pi u), point j
  at height 1 - (1 - cos(theta / 2)) (2j + 1) / (2n) with the golden-angle azimuth;
- aspect L/D: s = drawn radius; L/D >= 1 gives half-length s and radius s / (L/D), otherwise
  radius s and half-length s (L/D);
- cone: the grid half-angle replaces the drawn one (the draw is still taken).

Usage: python fixtures/rdl/gen/geom/make_fixtures.py [--check]
Licence: CC-BY-4.0.
"""

import hashlib
import importlib.util
import json
import sys
from decimal import Decimal
from pathlib import Path

HERE = Path(__file__).resolve().parent
OUT_FILE = HERE / "oracle_seed2.json"
LSNULL_ORACLE = HERE.parent / "lsnull" / "make_fixtures.py"

_spec = importlib.util.spec_from_file_location("lsnull_oracle", LSNULL_ORACLE)
L = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(L)

SEED = 2
CASES_PER_POINT = 2
OUT_DIGITS = 60
ZERO = L.ZERO
ONE = L.ONE

# name, base family, ordinal, metadata key, tag prefix, grid
FAMILIES = [
    ("ls.circle.partial", "ls.circle", 0, "coverage_deg", "cov", ["5", "10", "30", "90", "180"]),
    ("ls.sphere.cap", "ls.sphere", 1, "coverage_deg", "cov", ["5", "10", "30", "90", "180"]),
    ("ls.cylinder.partial", "ls.cylinder", 2, "coverage_deg", "cov", ["5", "10", "30", "90", "180"]),
    ("ls.cylinder.aspect", "ls.cylinder", 3, "aspect_ld", "ld", ["0.05", "0.2", "1", "5", "50"]),
    ("ls.cone.angle", "ls.cone", 4, "half_angle_deg", "ha", ["1", "5", "20", "45", "80"]),
]


def gcd(a, b):
    while b:
        a, b = b, a % b
    return a


def scatter_step(n):
    p = max(1, n * 382 // 1000)
    while p < n and gcd(p, n) != 1:
        p += 1
    return p


def draw_unit(st):
    z = st.sym()
    phi = L.TWO_PI * st.uniform()
    s = (1 - z * z).sqrt()
    sn, cs = L.sin_cos(phi)
    return L.v_unit([s * cs, s * sn, z])


def nominal(gname, base, value, st):
    """Chosen solution, construction frame, nominal points and displacement directions."""
    n = L.N_POINTS[base]
    ext = L.EXTENT
    v = Decimal(value)
    rad = L.PI * v / 180
    c = [ext * st.sym(), ext * st.sym(), ext * st.sym()]
    d = [ZERO, ZERO, ONE]
    if base != "ls.sphere":
        d = draw_unit(st)
    e1, e2 = L.frame(d)
    r = ext * (1 + st.uniform()) / 2
    a = ZERO
    half = ZERO
    sin_a, cos_a, tan_a = ZERO, ONE, ZERO
    if base == "ls.cylinder":
        half = ext * (1 + st.uniform()) / 2
        if gname == "ls.cylinder.aspect":
            s = r
            if v >= 1:
                half = s
                r = s / v
            else:
                half = s * v
    if base == "ls.cone":
        st.uniform()  # the base family's half-angle draw, replaced by the grid value
        a = rad
        sin_a, cos_a = L.sin_cos(a)
        tan_a = sin_a / cos_a
        half = 7 * r / (16 * tan_a)
    cap = None
    if gname == "ls.sphere.cap":
        axis = draw_unit(st)
        f1, f2 = L.frame(axis)
        _, ch = L.sin_cos(rad / 2)
        cap = (axis, f1, f2, 1 - ch)
    golden = (3 - Decimal(5).sqrt()) / 2
    step = scatter_step(n)
    pts, basis = [], []
    for j in range(n):
        spiral = L.TWO_PI * golden * j
        arc = (rad / 2) * (Decimal(2 * j) / (n - 1) - 1)
        if base == "ls.circle":
            sn, cs = L.sin_cos(arc)
            rh = L.v_add(L.v_scale(e1, cs), L.v_scale(e2, sn))
            pts.append(L.v_add(c, L.v_scale(rh, r)))
            basis.append([rh, d])
        elif base == "ls.sphere":
            axis, f1, f2, w = cap
            zz = 1 - w * (2 * j + 1) / (2 * n)
            s = (1 - zz * zz).sqrt()
            sn, cs = L.sin_cos(spiral)
            nh = L.v_add(L.v_add(L.v_scale(f1, s * cs), L.v_scale(f2, s * sn)), L.v_scale(axis, zz))
            pts.append(L.v_add(c, L.v_scale(nh, r)))
            basis.append([nh])
        else:
            if gname == "ls.cylinder.partial":
                m = (j * step) % n
                t = half * (Decimal(2 * m + 1) / n - 1)
                sn, cs = L.sin_cos(arc)
            else:
                t = half * (Decimal(2 * j + 1) / n - 1)
                sn, cs = L.sin_cos(spiral)
            rh = L.v_add(L.v_scale(e1, cs), L.v_scale(e2, sn))
            if base == "ls.cylinder":
                pts.append(L.v_add(L.v_add(c, L.v_scale(d, t)), L.v_scale(rh, r)))
                basis.append([rh])
            else:
                rho = r + t * tan_a
                pts.append(L.v_add(L.v_add(c, L.v_scale(d, t)), L.v_scale(rh, rho)))
                basis.append([L.v_sub(L.v_scale(rh, cos_a), L.v_scale(d, sin_a))])
    chosen = {"c": c, "d": d, "r": r, "a": a, "sc": (sin_a, cos_a)}
    return chosen, (e1, e2), pts, basis, cap


def angle(u, w):
    """Angle between u and w in [0, pi]: atan2(|u x w|, u . w) for any sign of u . w."""
    y = L.v_norm(L.v_cross(u, w))
    x = L.v_dot(u, w)
    if x > 0:
        return L.atan2_pos(y, x)
    if x < 0:
        return L.PI - L.atan2_pos(y, -x)
    return L.PI / 2


def realised(gname, chosen, pts, cap):
    """The sampling geometry of the oracle's own nominal points, in degrees or as L/D."""
    c, d = chosen["c"], chosen["d"]
    if gname == "ls.circle.partial":
        return angle(L.v_sub(pts[0], c), L.v_sub(pts[-1], c)) * 180 / L.PI
    if gname == "ls.sphere.cap":
        axis = cap[0]
        worst = ZERO
        for p in pts:
            t = angle(L.v_sub(p, c), axis)
            if t > worst:
                worst = t
        # Twice the largest polar angle: the apex angle the points span (below the grid value,
        # since the outermost ring sits at the centred position (2n - 1) / (2n) of the cap area).
        return 2 * worst * 180 / L.PI
    if gname == "ls.cylinder.partial":
        def radial(p):
            v = L.v_sub(p, c)
            return L.v_sub(v, L.v_scale(d, L.v_dot(v, d)))
        return angle(radial(pts[0]), radial(pts[-1])) * 180 / L.PI
    if gname == "ls.cylinder.aspect":
        lo = hi = L.v_dot(L.v_sub(pts[0], c), d)
        rsum = ZERO
        for p in pts:
            u = L.v_dot(L.v_sub(p, c), d)
            if u < lo:
                lo = u
            if u > hi:
                hi = u
            rsum += L.v_norm(axis_offset(p, c, d))
        n = len(pts)
        radius = rsum / n  # mean radial distance of the points from the axis
        # The centred axial positions span 2 half (1 - 1/n).
        return (hi - lo) / (1 - ONE / n) / (2 * radius)
    # Cone: the half-angle is atan of the least-squares slope of the radial distance rho against
    # the axial coordinate t over the points (rho = r + t tan(alpha) on the nominal cone).
    ts, rhos = [], []
    for p in pts:
        ts.append(L.v_dot(L.v_sub(p, c), d))
        rhos.append(L.v_norm(axis_offset(p, c, d)))
    n = len(pts)
    t_sum = ZERO
    rho_sum = ZERO
    for t, rho in zip(ts, rhos):
        t_sum += t
        rho_sum += rho
    t_mean = t_sum / n
    rho_mean = rho_sum / n
    sxy = ZERO
    sxx = ZERO
    for t, rho in zip(ts, rhos):
        sxy += (t - t_mean) * (rho - rho_mean)
        sxx += (t - t_mean) * (t - t_mean)
    return L.atan(sxy / sxx) * 180 / L.PI


def axis_offset(p, c, d):
    """Component of p - c perpendicular to the unit axis d."""
    v = L.v_sub(p, c)
    return L.v_sub(v, L.v_scale(d, L.v_dot(v, d)))


def build_case(gname, base, ordinal, key, prefix, g, value, index):
    st = L.Stream(SEED, 16 + 16 * ordinal + g, index << 32)
    chosen, frame0, nom, basis, cap = nominal(gname, base, value, st)
    n = len(nom)
    k = L.N_PAR[base]

    def comps(feat):
        out = []
        for x in nom:
            out.extend(L.components(base, feat, x, frame0))
        return out

    jac = L.fd_jacobian(base, chosen, comps, k)
    z = []
    for dirs in basis:
        for _ in dirs:
            z.append(st.sym())
    jtj, jtz = L.normal_eq(jac, z)
    coef = L.solve(jtj, jtz)
    zp = []
    for row, zi in zip(jac, z):
        s = zi
        for a in range(k):
            s -= row[a] * coef[a]
        zp.append(s)
    ss = ZERO
    for v in zp:
        ss += v * v
    factor = L.RMS * (Decimal(n) / ss).sqrt()
    displaced = []
    pos = 0
    for x, dirs in zip(nom, basis):
        p = x
        for dvec in dirs:
            p = L.v_add(p, L.v_scale(dvec, zp[pos] * factor))
            pos += 1
        displaced.append(p)
    decs = [[L.round16(v) for v in p] for p in displaced]
    pts = [[Decimal(s) for s in p] for p in decs]

    def dists(feat):
        out = []
        for x in pts:
            out.extend(L.residual(base, feat, x))
        return out

    feat = dict(chosen)
    scales = L.param_scales(base)
    converged = False
    for _ in range(L.MAX_GN):
        res = dists(feat)
        jr = L.fd_jacobian(base, feat, dists, k)
        jtj, jtr = L.normal_eq(jr, res)
        step = L.solve(jtj, [-v for v in jtr])
        feat = L.moved(base, feat, step)
        small = True
        for sv, sc in zip(step, scales):
            if abs(sv) > L.STEP_STOP * sc:
                small = False
        if small:
            converged = True
            break
    if not converged:
        raise RuntimeError(f"{gname} {value} case {index}: Gauss-Newton did not converge")

    gsum = [ZERO, ZERO, ZERO]
    for p in pts:
        gsum = L.v_add(gsum, p)
    g_c = L.v_scale(gsum, ONE / n)
    ssq = ZERO
    for v in dists(feat):
        ssq += v * v
    rms_ref = (ssq / n).sqrt()
    outs = L.representation(base, feat, chosen, g_c, rms_ref)
    blob = json.dumps({"format": "rdl-points/v1", "points": decs, "unit": "m"}, sort_keys=True, separators=(",", ":"))
    aim = L.AIMS[base]
    tag = prefix + value.replace(".", "p")
    return {
        "family": gname,
        "grid_value": value,
        "id": f"rdl:G/{aim}/seed{SEED}-{tag}/{index + 1:04d}",
        "index": index,
        "metadata": f"{key}={value}",
        "outputs": {name: L.fmt_sig(v, OUT_DIGITS) for name, v in outs},
        "points": decs,
        "points_digest": "sha256:" + hashlib.sha256(blob.encode("ascii")).hexdigest(),
        "realised": L.fmt_sig(realised(gname, chosen, nom, cap), 20),
    }


def build():
    cases = []
    for gname, base, ordinal, key, prefix, grid in FAMILIES:
        for g, value in enumerate(grid):
            for index in range(CASES_PER_POINT):
                cases.append(build_case(gname, base, ordinal, key, prefix, g, value, index))
    doc = {
        "cases": cases,
        "cases_per_point": CASES_PER_POINT,
        "method": "stdlib decimal at 130 digits; finite-difference Gauss-Newton; see make_fixtures.py",
        "oracle_id": "fiducial-oracles.geom-decimal",
        "oracle_version": "1",
        "schema": "geom-oracle/v1",
        "seed": str(SEED),
    }
    return (json.dumps(doc, indent=1, sort_keys=True) + "\n").encode("ascii")


def main():
    want = build()
    if "--check" in sys.argv[1:]:
        if not OUT_FILE.is_file() or OUT_FILE.read_bytes() != want:
            print("FAIL: fixtures/rdl/gen/geom/oracle_seed2.json is stale")
            return 1
        print("fixtures/rdl/gen/geom: ok")
        return 0
    OUT_FILE.write_bytes(want)
    print(f"wrote {OUT_FILE.name}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
