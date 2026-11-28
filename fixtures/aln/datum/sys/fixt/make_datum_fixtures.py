#!/usr/bin/env python3
"""Independent reference for ALN.DATUM.SYS.FIXT (datum-system alignment fixtures). CC0-1.0.

Stdlib only, no third-party data. Nothing here comes from running the Rust crate: the case
table, the counter-based RNG (Philox4x32-10, KRN.NUM.RNG), the sampling rule, the transform
construction and the file layout are transcribed from the format document `README.md` next
to this script.

What it does:

1. Writes `truths.txt` (or, with --check, regenerates it and fails if the committed file
   differs): per case the corpus seed, the known transform (IEEE-754 bits), the expected
   free DoF (hand-labelled from GDT.DRF.BUILD's DoF rules, see CASES), the point count per
   datum feature, and for the noise-free cases the SHA-256 of every point file and of the
   case core. The Rust test `crates/fid-align-solve/tests/datum_fixt.rs` compares its
   generator against this file.
2. Checks the committed fixture files (both modes):
   * the noise-free point files and case files are byte-identical to the renderings here;
   * the noisy case's points match a recomputation within 1e-16 m (its Gaussian noise uses
     ln and cos; here those come from the platform libm, so its bytes are not pinned by this
     script, only compared within that bound; no libm-dependent value is ever written);
   * AC-2: every noise-free point lies on its transformed nominal surface within 1e-12 m,
     decided in exact rational arithmetic (fractions.Fraction) on the exact binary values;
   * AC-3: every file validates against the v1 layout (keys, types, versions, counts,
     digests, bounds: rotation at most 5 degrees, translation at most 10 mm, at least 200
     points per feature);
   * the corpus digest in `corpus.json` and in every case file equals the recomputation.

Floats are compared exactly as IEEE-754 bit patterns (16 lowercase hex digits), sums are
explicit left-to-right loops, and the only elementary functions used for written values are
IEEE operations and the correctly rounded square root, so `truths.txt` does not depend on the
platform.

Run:  python fixtures/aln/datum/sys/fixt/make_datum_fixtures.py [--check]
"""

import hashlib
import json
import math
import struct
import sys
from fractions import Fraction
from pathlib import Path

HERE = Path(__file__).resolve().parent
TRUTHS = HERE / "truths.txt"

FORMAT = "DatumAlignFixture"
INDEX_FORMAT = "DatumAlignFixtureCorpus"
VERSION = 1
GENERATOR = "aln.datum.sys.fixt@1.0.0"
CORPUS_SEED = 1
MIN_POINTS = 200
CORPUS_HEADER = b"DatumAlignFixture v1 corpus\n"
DOF_ORDER = ["tx", "ty", "tz", "rx", "ry", "rz"]

# ---------------------------------------------------------------- Philox4x32-10 (KRN.NUM.RNG)

MASK = 0xFFFFFFFF
M0, M1 = 0xD2511F53, 0xCD9E8D57
W0, W1 = 0x9E3779B9, 0xBB67AE85
TWO_M53 = 1.0 / 9007199254740992.0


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


def draw_u64(seed, stream, index):
    w = philox(
        (index & MASK, (index >> 32) & MASK, stream & MASK, (stream >> 32) & MASK),
        (seed & MASK, (seed >> 32) & MASK),
    )
    return (w[1] << 32) | w[0]


def uniform(seed, stream, index):
    return float(draw_u64(seed, stream, index) >> 11) * TWO_M53


class Cursor:
    def __init__(self, seed, stream):
        self.seed, self.stream, self.index = seed, stream, 0

    def next(self):
        u = uniform(self.seed, self.stream, self.index)
        self.index += 1
        return u


def stream_id(case_id, slot):
    return (case_id << 32) | slot


TRANSFORM_SLOT = 0
JITTER_SLOT = 1  # + feature index
NOISE_SLOT = 16  # + feature index

# ---------------------------------------------------------------- case table (README.md)

X, Y, Z = (1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0)
NX, NY, NZ = (-1.0, 0.0, 0.0), (0.0, -1.0, 0.0), (0.0, 0.0, -1.0)
O = (0.0, 0.0, 0.0)


def plane(label, origin, normal, eu, a, ev, b, na, nb, mask=None):
    return dict(label=label, kind="plane", origin=origin, normal=normal, eu=eu, a=a, ev=ev, b=b,
                na=na, nb=nb, mask=mask)


def cylinder(label, side, centre, axis, e1, e2, radius, h, nh, nk):
    return dict(label=label, kind="cylinder", side=side, centre=centre, axis=axis, e1=e1, e2=e2,
                radius=radius, h=h, nh=nh, nk=nk)


BLOCK = [
    plane("A", O, NZ, X, (0.01, 0.09), Y, (0.01, 0.07), 16, 16),
    plane("B", O, NY, X, (0.01, 0.09), Z, (0.005, 0.045), 16, 16),
    plane("C", O, NX, Y, (0.01, 0.07), Z, (0.005, 0.045), 16, 16),
]
PLATE_BORE = [
    plane("A", O, NZ, X, (0.005, 0.095), Y, (0.005, 0.095), 18, 18, ("exclude", (0.05, 0.05), 0.015)),
    cylinder("B", "internal", (0.05, 0.05, 0.0), Z, X, Y, 0.01, (0.001, 0.009), 8, 32),
]
SHAFT_FACE = [
    cylinder("A", "external", O, Z, X, Y, 0.01, (0.005, 0.045), 8, 32),
    plane("B", (0.0, 0.0, 0.05), Z, X, (-0.009, 0.009), Y, (-0.009, 0.009), 20, 20, ("include", (0.0, 0.0), 0.009)),
]

# Expected free DoF, hand-labelled from GDT.DRF.BUILD's rules (DRF axes: z is the primary's
# normal or axis): three mutually perpendicular planes constrain all six; a primary plane
# then a perpendicular axis leave the rotation about that axis (rz); a primary axis then a
# perpendicular end face leave the rotation about the axis (rz).
CASES = [
    # name, case_id (streams), geometry case_id, features, free, noise (sigma, seed) or None
    ("block_abc", 1, 1, BLOCK, [], None),
    ("plate_bore", 2, 2, PLATE_BORE, ["rz"], None),
    ("shaft_face", 3, 3, SHAFT_FACE, ["rz"], None),
    ("block_abc_noisy", 4, 1, BLOCK, [], (2e-6, 17)),
]
PRECEDENCE = ["primary", "secondary", "tertiary"]

# ---------------------------------------------------------------- generation


def hexf(x):
    return struct.pack(">d", x).hex()


def unhex(s):
    if len(s) != 16 or any(c not in "0123456789abcdef" for c in s):
        raise ValueError("bad hex float %r" % s)
    return struct.unpack(">d", bytes.fromhex(s))[0]


def transform(seed, case_id):
    cur = Cursor(seed, stream_id(case_id, TRANSFORM_SLOT))
    u = [cur.next() for _ in range(6)]
    x, y, z = (0.046 * (u[0] - 0.5), 0.046 * (u[1] - 0.5), 0.046 * (u[2] - 0.5))
    t = [0.0114 * (u[3] - 0.5), 0.0114 * (u[4] - 0.5), 0.0114 * (u[5] - 0.5)]
    ss = (x * x + y * y) + z * z
    w = math.sqrt(1.0 - ss)  # correctly rounded (IEEE 754), platform independent
    r = [
        1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - w * z), 2.0 * (x * z + w * y),
        2.0 * (x * y + w * z), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - w * x),
        2.0 * (x * z - w * y), 2.0 * (y * z + w * x), 1.0 - 2.0 * (x * x + y * y),
    ]
    return dict(q=[w, x, y, z], r=r, t=t)


def apply(tf, p):
    r, t = tf["r"], tf["t"]
    out = []
    for k in range(3):
        acc = r[3 * k] * p[0]
        acc = acc + r[3 * k + 1] * p[1]
        acc = acc + r[3 * k + 2] * p[2]
        out.append(acc + t[k])
    return out


def nominal_samples(seed, case_id, f_index, feat):
    """Nominal points and outward unit normals of one feature, in sampling order."""
    cur = Cursor(seed, stream_id(case_id, JITTER_SLOT + f_index))
    pts = []
    if feat["kind"] == "plane":
        a0, a1 = feat["a"]
        b0, b1 = feat["b"]
        na, nb = feat["na"], feat["nb"]
        da, db = (a1 - a0) / na, (b1 - b0) / nb
        for j in range(nb):
            for i in range(na):
                ac = a0 + (i + 0.5) * da
                bc = b0 + (j + 0.5) * db
                mask = feat["mask"]
                if mask is not None:
                    kind, (ca, cb), rho = mask
                    e2 = (ac - ca) * (ac - ca) + (bc - cb) * (bc - cb)
                    inside = e2 < rho * rho
                    if (kind == "exclude" and inside) or (kind == "include" and not inside):
                        continue
                ju, jv = cur.next(), cur.next()
                a = a0 + ((i + 0.5) + 0.8 * (ju - 0.5)) * da
                b = b0 + ((j + 0.5) + 0.8 * (jv - 0.5)) * db
                o, eu, ev = feat["origin"], feat["eu"], feat["ev"]
                p = [(o[k] + a * eu[k]) + b * ev[k] for k in range(3)]
                pts.append((p, list(feat["normal"])))
    else:
        h0, h1 = feat["h"]
        nh, nk = feat["nh"], feat["nk"]
        dh, ds = (h1 - h0) / nh, 8.0 / nk
        sign = 1.0 if feat["side"] == "external" else -1.0
        c, ax, e1, e2v, rad = feat["centre"], feat["axis"], feat["e1"], feat["e2"], feat["radius"]
        for j in range(nh):
            for k in range(nk):
                js, jh = cur.next(), cur.next()
                s = ((k + 0.5) + 0.8 * (js - 0.5)) * ds
                h = h0 + ((j + 0.5) + 0.8 * (jh - 0.5)) * dh
                # s is in (0, 8) by construction (k + 0.5 + 0.8 (js - 0.5) < nk), so this is
                # floor(s / 2): the side of the square [-1, 1]^2 the perimeter parameter is on.
                side = 0 if s < 2.0 else 1 if s < 4.0 else 2 if s < 6.0 else 3
                f = s - (2.0 * side + 1.0)
                q = [(1.0, f), (-f, 1.0), (-1.0, -f), (f, -1.0)][side]
                m = math.sqrt(q[0] * q[0] + q[1] * q[1])
                u0, u1 = q[0] / m, q[1] / m
                p = [((c[i] + (rad * u0) * e1[i]) + (rad * u1) * e2v[i]) + h * ax[i] for i in range(3)]
                n = [sign * (u0 * e1[i] + u1 * e2v[i]) for i in range(3)]
                pts.append((p, n))
    return pts


def gaussian(seed, stream, i):
    """Box-Muller from draws 2i and 2i+1; libm here, so used only for comparisons."""
    u1 = 1.0 - uniform(seed, stream, 2 * i)
    u2 = uniform(seed, stream, 2 * i + 1)
    r2 = 0.0 - 2.0 * math.log(u1)
    return math.sqrt(r2) * math.cos(math.tau * u2)


def measured_points(seed, case, f_index, feat):
    name, case_id, geo_id, _feats, _free, noise = case
    tf = transform(seed, geo_id)
    out = []
    for i, (p, n) in enumerate(nominal_samples(seed, geo_id, f_index, feat)):
        if noise is not None:
            sigma, nseed = noise
            d = sigma * gaussian(nseed, stream_id(case_id, NOISE_SLOT + f_index), i)
            p = [p[k] + d * n[k] for k in range(3)]
        out.append(apply(tf, p))
    return out


def points_file(case_name, label, pts):
    lines = ["# DatumAlignFixture v1 simulated points case=%s label=%s count=%d\n" % (case_name, label, len(pts))]
    for p in pts:
        lines.append("%s %s %s\n" % (hexf(p[0]), hexf(p[1]), hexf(p[2])))
    return "".join(lines).encode("ascii")


def sha(b):
    return "sha256:" + hashlib.sha256(b).hexdigest()


def nominal_json(i, feat):
    d = {"label": feat["label"], "precedence": PRECEDENCE[i], "feature_type": feat["kind"]}
    if feat["kind"] == "plane":
        d["point"] = [hexf(v) for v in feat["origin"]]
        d["normal"] = [hexf(v) for v in feat["normal"]]
    else:
        d["point"] = [hexf(v) for v in feat["centre"]]
        d["axis"] = [hexf(v) for v in feat["axis"]]
        d["radius_m"] = hexf(feat["radius"])
        d["side"] = feat["side"]
    return d


def case_core(seed, case, point_bytes):
    name, _cid, geo_id, feats, free, noise = case
    tf = transform(seed, geo_id)
    measured = []
    for feat, pb in zip(feats, point_bytes):
        count = pb.count(b"\n") - 1
        measured.append({"label": feat["label"], "file": "%s.%s.pts" % (name, feat["label"]), "count": count,
                         "digest": sha(pb), "source": "simulated"})
    if noise is None:
        nz = {"kind": "none", "sigma_m": hexf(0.0), "seed": 0}
    else:
        nz = {"kind": "gaussian_normal", "sigma_m": hexf(noise[0]), "seed": noise[1]}
    return {
        "format": FORMAT, "version": VERSION, "case": name, "generator": GENERATOR, "seed": seed,
        "data": "synthetic", "license": "CC0-1.0", "units": "m",
        "nominal_datums": [nominal_json(i, f) for i, f in enumerate(feats)],
        "measured": measured,
        "true_transform": {"maps": "nominal_to_measured", "rotation": [hexf(v) for v in tf["r"]],
                           "translation_m": [hexf(v) for v in tf["t"]],
                           "quaternion_wxyz": [hexf(v) for v in tf["q"]]},
        "expected_free_dof": list(free),
        "noise": nz,
    }


def canon(obj):
    return json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode("ascii")


def corpus_digest(cores):
    h = hashlib.sha256()
    h.update(CORPUS_HEADER)
    for name, core in cores:
        h.update(("%s %s\n" % (name, sha(canon(core)))).encode("ascii"))
    return "sha256:" + h.hexdigest()


# ---------------------------------------------------------------- checks of committed files


class Fail(Exception):
    pass


def need(cond, msg):
    if not cond:
        raise Fail(msg)


def strict_json(raw, what):
    need(not raw.startswith(b"\xef\xbb\xbf"), "%s: BOM" % what)
    need(raw.endswith(b"\n") and not raw.endswith(b"\n\n"), "%s: must end with exactly one LF" % what)
    body = raw[:-1]
    need(all(0x20 <= c < 0x7F for c in body), "%s: control or non-ASCII byte" % what)

    def hook(pairs):
        keys = [k for k, _ in pairs]
        need(len(keys) == len(set(keys)), "%s: duplicate key" % what)
        return dict(pairs)

    obj = json.loads(body.decode("ascii"), object_pairs_hook=hook)
    need(canon(obj) == body, "%s: not canonical" % what)
    return obj


def F(x):
    return Fraction(x)


def mat_inv3(m):
    a, b, c, d, e, f, g, h, i = m
    det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g)
    need(det > 0, "rotation determinant not positive")
    adj = [e * i - f * h, c * h - b * i, b * f - c * e,
           f * g - d * i, a * i - c * g, c * d - a * f,
           d * h - e * g, b * g - a * h, a * e - b * d]
    return [x / det for x in adj]


TOL = Fraction(1, 10 ** 12)


def ac2_exact(case, tf_json, pts_by_feat):
    """Every noise-free point within 1e-12 m of its transformed nominal surface (exact)."""
    rinv = mat_inv3([F(unhex(s)) for s in tf_json["rotation"]])
    t = [F(unhex(s)) for s in tf_json["translation_m"]]
    checked = 0
    for feat, pts in zip(case[3], pts_by_feat):
        for p in pts:
            d = [F(p[k]) - t[k] for k in range(3)]
            q = [rinv[3 * k] * d[0] + rinv[3 * k + 1] * d[1] + rinv[3 * k + 2] * d[2] for k in range(3)]
            if feat["kind"] == "plane":
                n, o = [F(v) for v in feat["normal"]], [F(v) for v in feat["origin"]]
                dist = n[0] * (q[0] - o[0]) + n[1] * (q[1] - o[1]) + n[2] * (q[2] - o[2])
                need(abs(dist) <= TOL, "%s %s: plane distance %r > 1e-12" % (case[0], feat["label"], float(dist)))
            else:
                a, c, r = [F(v) for v in feat["axis"]], [F(v) for v in feat["centre"]], F(feat["radius"])
                v = [q[k] - c[k] for k in range(3)]
                along = a[0] * v[0] + a[1] * v[1] + a[2] * v[2]
                rho2 = v[0] * v[0] + v[1] * v[1] + v[2] * v[2] - along * along
                need((r - TOL) ** 2 <= rho2 <= (r + TOL) ** 2, "%s %s: off the cylinder" % (case[0], feat["label"]))
            checked += 1
    return checked


def parse_points(raw, case_name, label):
    need(not raw.startswith(b"\xef\xbb\xbf"), "points: BOM")
    need(all(c == 0x0A or 0x20 <= c < 0x7F for c in raw), "points: control byte")
    lines = raw.decode("ascii").split("\n")
    need(lines[-1] == "", "points: no final LF")
    lines = lines[:-1]
    head = "# DatumAlignFixture v1 simulated points case=%s label=%s count=%d" % (case_name, label, len(lines) - 1)
    need(lines[0] == head, "points: header %r" % lines[0])
    out = []
    for ln in lines[1:]:
        parts = ln.split(" ")
        need(len(parts) == 3, "points: bad record")
        p = [unhex(s) for s in parts]
        need(all(math.isfinite(v) for v in p), "points: non-finite")
        out.append(p)
    return out


def check_committed(seed, cases_out):
    checks = 0
    index = strict_json((HERE / "corpus.json").read_bytes(), "corpus.json")
    need(set(index) == {"format", "version", "generator", "seed", "cases", "corpus_digest"}, "corpus.json keys")
    need(index["format"] == INDEX_FORMAT and index["version"] == VERSION, "corpus.json format/version")
    need(index["generator"] == GENERATOR and index["seed"] == seed, "corpus.json generator/seed")
    cores = []
    for case, rendered in zip(CASES, cases_out):
        name = case[0]
        raw = (HERE / ("%s.json" % name)).read_bytes()
        doc = strict_json(raw, name)
        need(doc.get("corpus_digest") == index["corpus_digest"], "%s: corpus digest differs from the index" % name)
        core = {k: v for k, v in doc.items() if k != "corpus_digest"}
        pbytes = [(HERE / m["file"]).read_bytes() for m in rendered["measured_files"]]
        pts = [parse_points(pb, name, f["label"]) for pb, f in zip(pbytes, case[3])]
        for pb, pl in zip(pbytes, pts):
            need(len(pl) >= MIN_POINTS, "%s: fewer than %d points" % (name, MIN_POINTS))
            checks += 1
        if case[5] is None:
            for pb, exp in zip(pbytes, rendered["point_bytes"]):
                need(pb == exp, "%s: point file differs from the reference rendering" % name)
                checks += 1
            checks += ac2_exact(case, core["true_transform"], pts)
        else:
            for pl, exp in zip(pts, rendered["points"]):
                need(len(pl) == len(exp), "%s: count" % name)
                for p, e in zip(pl, exp):
                    for k in range(3):
                        need(abs(p[k] - e[k]) <= 1e-16, "%s: noisy point beyond 1e-16 m of the recomputation" % name)
                    checks += 1
            noise_statistics(seed, case, pts)
            checks += 1
        expect = case_core(seed, case, pbytes)
        need(core == expect, "%s: case file differs from the reference rendering" % name)
        checks += 1
        cores.append((name, core))
        bounds(core)
        checks += 1
    need(index["cases"] == [{"case": n, "file": "%s.json" % n, "core_digest": sha(canon(c))} for n, c in cores],
         "corpus.json case list")
    need(corpus_digest(cores) == index["corpus_digest"], "corpus digest")
    return checks + 1


def noise_statistics(seed, case, pts):
    """Signed distances of the noisy points to the transformed nominal surfaces: mean and
    standard deviation consistent with sigma (n >= 600: 15 % is beyond 5 standard errors).
    Every cylinder in the case table has its axis along +z with e1 = +x, e2 = +y."""
    name, _cid, geo_id, feats, _free, (sigma, _seed) = case
    tf = transform(seed, geo_id)
    r, t = tf["r"], tf["t"]
    ds = []
    for feat, pl in zip(feats, pts):
        for p in pl:
            v = [p[k] - t[k] for k in range(3)]
            q = [r[k] * v[0] + r[3 + k] * v[1] + r[6 + k] * v[2] for k in range(3)]  # R^T v
            if feat["kind"] == "plane":
                n, o = feat["normal"], feat["origin"]
                ds.append(n[0] * (q[0] - o[0]) + n[1] * (q[1] - o[1]) + n[2] * (q[2] - o[2]))
            else:
                c = feat["centre"]
                rx, ry = q[0] - c[0], q[1] - c[1]
                ds.append(math.sqrt(rx * rx + ry * ry) - feat["radius"])
    acc = 0.0
    for d in ds:
        acc = acc + d
    mean = acc / len(ds)
    acc = 0.0
    for d in ds:
        acc = acc + (d - mean) * (d - mean)
    sd = math.sqrt(acc / (len(ds) - 1))
    need(abs(mean) < 0.5 * sigma, "%s: noise mean" % name)
    need(abs(sd - sigma) < 0.15 * sigma, "%s: noise standard deviation %r" % (name, sd))


def bounds(core):
    q = [F(unhex(s)) for s in core["true_transform"]["quaternion_wxyz"]]
    v2 = q[1] * q[1] + q[2] * q[2] + q[3] * q[3]
    # rotation angle 2 asin(|v|) <= 5 deg: |v| <= 0.04 and 0.04 / sqrt(1 - 0.0016) < 0.0436 <
    # 2.5 * 3.14 / 180 < 2.5 deg in rad, with asin(x) <= x / sqrt(1 - x^2).
    need(v2 <= Fraction(16, 10000), "rotation above the 5 degree bound")
    need(Fraction(4, 100) ** 2 < Fraction(436, 10000) ** 2 * (1 - Fraction(16, 10000)), "asin bound")
    need(Fraction(436, 10000) < Fraction(25, 10) * Fraction(314, 100) / 180, "pi bound")
    t = [F(unhex(s)) for s in core["true_transform"]["translation_m"]]
    need(t[0] * t[0] + t[1] * t[1] + t[2] * t[2] <= Fraction(1, 10000), "translation above 10 mm")
    free = core["expected_free_dof"]
    need(free == [d for d in DOF_ORDER if d in free], "free DoF not in canonical order")


# ---------------------------------------------------------------- truths.txt


def render(seed):
    out = []
    for case in CASES:
        name, _cid, geo_id, feats, free, noise = case
        pts = [measured_points(seed, case, i, f) for i, f in enumerate(feats)]
        rec = {"points": pts, "measured_files": [{"file": "%s.%s.pts" % (name, f["label"])} for f in feats]}
        if noise is None:
            rec["point_bytes"] = [points_file(name, f["label"], p) for f, p in zip(feats, pts)]
        out.append(rec)
    return out


def truths(seed, rendered):
    lines = ["# ALN.DATUM.SYS.FIXT reference truths, written by make_datum_fixtures.py (do not edit)",
             "corpus format=%s version=%d generator=%s seed=%d cases=%d" % (FORMAT, VERSION, GENERATOR, seed, len(CASES))]
    for case, rec in zip(CASES, rendered):
        name, case_id, geo_id, feats, free, noise = case
        tf = transform(seed, geo_id)
        nz = "none sigma=%s seed=0" % hexf(0.0) if noise is None else "gaussian_normal sigma=%s seed=%d" % (hexf(noise[0]), noise[1])
        lines.append("case %s streams=%d geometry=%d free=%s noise=%s" % (name, case_id, geo_id, ",".join(free) or "-", nz))
        lines.append("transform %s q=%s r=%s t=%s" % (name, ",".join(hexf(v) for v in tf["q"]),
                                                      ",".join(hexf(v) for v in tf["r"]), ",".join(hexf(v) for v in tf["t"])))
        for i, f in enumerate(feats):
            dig = sha(rec["point_bytes"][i]) if noise is None else "-"
            lines.append("datum %s %s %s count=%d points=%s" % (name, f["label"], f["kind"], len(rec["points"][i]), dig))
        if noise is None:
            lines.append("core %s %s" % (name, sha(canon(case_core(seed, case, rec["point_bytes"])))))
    return ("\n".join(lines) + "\n").encode("ascii")


def main():
    check = "--check" in sys.argv[1:]
    rendered = render(CORPUS_SEED)
    text = truths(CORPUS_SEED, rendered)
    if check:
        if not TRUTHS.exists() or TRUTHS.read_bytes() != text:
            print("truths.txt is stale; rerun make_datum_fixtures.py", file=sys.stderr)
            return 1
    else:
        TRUTHS.write_bytes(text)
    if (HERE / "corpus.json").exists():
        try:
            n = check_committed(CORPUS_SEED, rendered)
        except (Fail, ValueError, OSError, KeyError, TypeError) as e:
            print("fixture check failed: %s" % e, file=sys.stderr)
            return 1
        print("ALN.DATUM.SYS.FIXT: %d checks passed over %d cases" % (n, len(CASES)))
    elif check:
        print("corpus.json missing", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
