#!/usr/bin/env python3
"""Independent stdlib-Python oracle for UNC.RDL.GEN.STRESS (AC-1, AC-2).

Rebuilds, without any code or values from `fid-rdl-gen`, the 51 seed-3 cases of the six
noise-level and outlier families (noise: 6 grid points, 2 cases each, base-family default point
counts; outliers: 5 grid points, 1 case each, 800 points) and writes `oracle_seed3.json`: for
every case the record ID, the family, the grid point, the rounded coordinates (16 significant
digits, ties to even), the SHA-256 of the `rdl-points/v1` points blob, the reference outputs to
60 significant digits, the case metadata the record must carry, and what the oracle measured on
its own displaced (unrounded) points at the chosen solution: the RMS of the orthogonal
distances over the radius (all points and inliers only) and, for every outlier, its distance
over the realised inlier RMS and its leverage.

The arithmetic and the null-space construction are those of the independent LSNULL oracle
(`fixtures/rdl/gen/lsnull/make_fixtures.py`, loaded as a module): Python `decimal` at 130
digits, Philox4x32-10 written from its published definition, finite-difference Jacobians, a
normal-equations projection and a re-centred Gauss-Newton. This script only adds the STRESS
residual design, written from the leaf's Design as recorded in `crates/fid-rdl-gen/src/stress.rs`:
- stream 96 + 8 * family ordinal + grid index, case k at index k << 32, LSNULL's draws and
  sampling (full feature);
- pre-projection RMS = rel_rms * r (r the drawn radius); the projected random vector is scaled
  to that RMS over the points;
- outlier families compute each point's leverage (here J_i (J^T J)^-1 J_i^T summed over the
  point's components, from the finite-difference Jacobian; the generator uses its QR), keep the
  points at most 17/16 of the mean leverage (all points if fewer than k), draw k of them after
  the residual draws (partial Fisher-Yates with rejection-sampled `below`, first k, sorted),
  and iterate: target = 1000/9 times the current inlier RMS, each outlier's residual set to the
  target keeping its direction ((target, 0) if zero), the vector projected onto the complement;
  stop when every outlier keeps >= 90 % of the target and is >= 100 times the new inlier RMS
  (at most 20 times).

Usage: python fixtures/rdl/gen/stress/make_fixtures.py [--check]
Licence: CC-BY-4.0.
"""

import hashlib
import importlib.util
import json
import sys
from decimal import Decimal
from pathlib import Path

HERE = Path(__file__).resolve().parent
OUT_FILE = HERE / "oracle_seed3.json"
LSNULL_ORACLE = HERE.parent / "lsnull" / "make_fixtures.py"

_spec = importlib.util.spec_from_file_location("lsnull_oracle", LSNULL_ORACLE)
L = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(L)

SEED = 3
OUT_DIGITS = 60
META_DIGITS = 7
ZERO = L.ZERO
ONE = L.ONE
FACTOR = 100
KEEP = 90
MAX_ITER = 20
OUTLIER_POINTS = 800
U64 = 2**64

NOISE = [("1e-7", 0), ("1e-6", 0), ("1e-5", 0), ("1e-4", 0), ("1e-3", 0), ("1e-2", 0)]
OUTLIER = [("1e-5", 1), ("1e-5", 2), ("1e-5", 3), ("1e-5", 4), ("1e-5", 5)]

# name, base family, ordinal, grid, cases per grid point
FAMILIES = [
    ("ls.circle.noise", "ls.circle", 0, NOISE, 2),
    ("ls.sphere.noise", "ls.sphere", 1, NOISE, 2),
    ("ls.cylinder.noise", "ls.cylinder", 2, NOISE, 2),
    ("ls.circle.outlier", "ls.circle", 3, OUTLIER, 1),
    ("ls.sphere.outlier", "ls.sphere", 4, OUTLIER, 1),
    ("ls.cylinder.outlier", "ls.cylinder", 5, OUTLIER, 1),
]


def below(st, n):
    """Uniform integer in [0, n): draws below 2^64 mod n are rejected (the next index is used)."""
    threshold = (U64 - n) % n
    while True:
        x = st.u64()
        if x >= threshold:
            return x % n


def draw_outliers(st, pool, k):
    idx = list(pool)
    for i in range(k):
        j = i + below(st, len(idx) - i)
        idx[i], idx[j] = idx[j], idx[i]
    return sorted(idx[:k])


def tag(rel, k):
    if k == 0:
        return "rel" + rel.replace("-", "m").replace(".", "p")
    return f"out{k}"


def project(jac, v):
    """v minus its least-squares fit by the columns of jac (normal equations)."""
    k = len(jac[0])
    jtj, jtv = L.normal_eq(jac, v)
    coef = L.solve(jtj, jtv)
    out = []
    for row, vi in zip(jac, v):
        s = vi
        for a in range(k):
            s -= row[a] * coef[a]
        out.append(s)
    return out


def leverages(jac):
    """Diagonal of J (J^T J)^-1 J^T."""
    k = len(jac[0])
    jtj, _ = L.normal_eq(jac, [ZERO] * len(jac))
    inv_cols = []
    for c in range(k):
        e = [ZERO] * k
        e[c] = ONE
        inv_cols.append(L.solve(jtj, e))
    out = []
    for row in jac:
        h = ZERO
        for a in range(k):
            for b in range(k):
                h += row[a] * inv_cols[b][a] * row[b]
        out.append(h)
    return out


def sq(ws):
    s = ZERO
    for w in ws:
        s += w * w
    return s


def build_case(gname, base, ordinal, g, rel, k, index):
    st = L.Stream(SEED, 96 + 8 * ordinal + g, index << 32)
    saved = L.N_POINTS[base]
    if k > 0:
        L.N_POINTS[base] = OUTLIER_POINTS
    try:
        chosen, frame0, nom, basis = L.chosen_and_nominal(base, st)
    finally:
        L.N_POINTS[base] = saved
    n = len(nom)
    npar = L.N_PAR[base]

    def comps(feat):
        out = []
        for x in nom:
            out.extend(L.components(base, feat, x, frame0))
        return out

    jac = L.fd_jacobian(base, chosen, comps, npar)
    z = []
    for dirs in basis:
        for _ in dirs:
            z.append(st.sym())
    zp = project(jac, z)
    radius = chosen["r"]
    pre_rms = Decimal(rel) * radius
    factor = pre_rms * (Decimal(n) / sq(zp)).sqrt()
    v = [x * factor for x in zp]
    starts = []
    at = 0
    for dirs in basis:
        starts.append(at)
        at += len(dirs)

    def pt(vec, j):
        return vec[starts[j]:starts[j] + len(basis[j])]

    outliers = []
    point_lev = []
    iterations = 0
    if k > 0:
        h = leverages(jac)
        for j in range(n):
            s = ZERO
            for x in pt(h, j):
                s += x
            point_lev.append(s)
        total = ZERO
        for x in point_lev:
            total += x
        pool = [j for j in range(n) if 16 * n * point_lev[j] <= 17 * total]
        if len(pool) < k:
            pool = list(range(n))
        outliers = draw_outliers(st, pool, k)
        n_in = n - k

        def inlier_sq(vec):
            s = ZERO
            for j in range(n):
                if j not in outliers:
                    s += sq(pt(vec, j))
            return s

        done = False
        for it in range(1, MAX_ITER + 1):
            target = (inlier_sq(v) / n_in).sqrt() * FACTOR * 100 / KEEP
            for j in outliers:
                lo, hi = starts[j], starts[j] + len(basis[j])
                w = v[lo:hi]
                nw = sq(w)
                if nw == 0:
                    w = [target] + [ZERO] * (len(w) - 1)
                else:
                    f = target / nw.sqrt()
                    w = [x * f for x in w]
                v[lo:hi] = w
            v = project(jac, v)
            in_sq = inlier_sq(v)
            ok = True
            for j in outliers:
                d2 = sq(pt(v, j))
                if 100 * 100 * d2 < KEEP * KEEP * target * target or n_in * d2 < FACTOR * FACTOR * in_sq:
                    ok = False
            if ok:
                iterations = it
                done = True
                break
        if not done:
            raise RuntimeError(f"{gname} k={k} case {index}: outlier_projection_failed")
    rms_chosen = (sq(v) / n).sqrt()

    displaced = []
    pos = 0
    for x, dirs in zip(nom, basis):
        p = x
        for dvec in dirs:
            p = L.v_add(p, L.v_scale(dvec, v[pos]))
            pos += 1
        displaced.append(p)

    # Measured on the displaced points at the chosen solution (not from the vector v).
    dist_sq = [sq(L.residual(base, chosen, p)) for p in displaced]
    all_sq = ZERO
    in_sq = ZERO
    for j, d2 in enumerate(dist_sq):
        all_sq += d2
        if j not in outliers:
            in_sq += d2
    inlier_rms = (in_sq / (n - len(outliers))).sqrt()
    measured_outliers = []
    meta_parts = []
    for j in outliers:
        measured_outliers.append(
            {
                "index": j,
                "inlier_ratio": L.fmt_sig(dist_sq[j].sqrt() / inlier_rms, 20),
                "leverage": L.fmt_sig(point_lev[j], 20),
            }
        )
        cs = L.components(base, chosen, displaced[j], frame0)
        meta_parts.append(f"{j}:" + "/".join(L.fmt_sig(c, META_DIGITS) for c in cs))
    metadata = f"rel_rms={rel} inlier_rel_rms={L.fmt_sig(inlier_rms / radius, META_DIGITS)}"
    if meta_parts:
        metadata += " constructed_outliers=" + ",".join(meta_parts)

    decs = [[L.round16(x) for x in p] for p in displaced]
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
        jr = L.fd_jacobian(base, feat, dists, npar)
        jtj, jtr = L.normal_eq(jr, res)
        step = L.solve(jtj, [-x for x in jtr])
        feat = L.moved(base, feat, step)
        small = True
        for sv, sc in zip(step, scales):
            if abs(sv) > L.STEP_STOP * sc:
                small = False
        if small:
            converged = True
            break
    if not converged:
        raise RuntimeError(f"{gname} {rel} k={k} case {index}: Gauss-Newton did not converge")

    gsum = [ZERO, ZERO, ZERO]
    for p in pts:
        gsum = L.v_add(gsum, p)
    g_c = L.v_scale(gsum, ONE / n)
    rms_ref = (sq(dists(feat)) / n).sqrt()
    outs = []
    for name, val in L.representation(base, feat, chosen, g_c, rms_ref):
        if name == "rms_shift":
            val = rms_ref - rms_chosen  # the chosen RMS is the constructed one, not LSNULL's 1 um
        outs.append((name, val))
    blob = json.dumps({"format": "rdl-points/v1", "points": decs, "unit": "m"}, sort_keys=True, separators=(",", ":"))
    return {
        "family": gname,
        "grid_index": g,
        "id": f"rdl:G/{L.AIMS[base]}/seed{SEED}-{tag(rel, k)}/{index + 1:04d}",
        "index": index,
        "measured": {
            "inlier_rms_rel": L.fmt_sig(inlier_rms / radius, 20),
            "outliers": measured_outliers,
            "rms_rel": L.fmt_sig((all_sq / n).sqrt() / radius, 20),
        },
        "metadata": metadata,
        "n_points": n,
        "outliers": k,
        "outputs": {name: L.fmt_sig(val, OUT_DIGITS) for name, val in outs},
        "points": decs,
        "points_digest": "sha256:" + hashlib.sha256(blob.encode("ascii")).hexdigest(),
        "pre_projection_rms_m": L.fmt_sig(pre_rms, META_DIGITS),
        "projection_iterations": iterations,
        "rel_rms": rel,
    }


def build():
    cases = []
    for gname, base, ordinal, grid, per_point in FAMILIES:
        for g, (rel, k) in enumerate(grid):
            for index in range(per_point):
                cases.append(build_case(gname, base, ordinal, g, rel, k, index))
    doc = {
        "cases": cases,
        "method": "stdlib decimal at 130 digits; finite-difference Gauss-Newton; see make_fixtures.py",
        "oracle_id": "fiducial-oracles.stress-decimal",
        "oracle_version": "1",
        "schema": "stress-oracle/v1",
        "seed": str(SEED),
    }
    return (json.dumps(doc, indent=1, sort_keys=True) + "\n").encode("ascii")


def main():
    want = build()
    if "--check" in sys.argv[1:]:
        if not OUT_FILE.is_file() or OUT_FILE.read_bytes() != want:
            print("FAIL: fixtures/rdl/gen/stress/oracle_seed3.json is stale")
            return 1
        print("fixtures/rdl/gen/stress: ok")
        return 0
    OUT_FILE.write_bytes(want)
    print(f"wrote {OUT_FILE.name}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
