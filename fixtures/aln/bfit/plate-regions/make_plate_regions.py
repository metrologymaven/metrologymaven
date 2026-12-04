#!/usr/bin/env python3
"""Independent reference for ALN.BFIT.LOCAL (CC-BY-4.0 project data).

Writes, next to this script:

- cloud.txt: the seeded (seed 4) 10,000-point plate cloud, 300 x 200 mm, gently bowed in z,
  one point per line as integer micrometres "x y z" (metres = micrometres / 1e6, one
  correctly rounded division in both languages). The points are the cells of a 100 x 100
  grid in an order shuffled by a SplitMix64 Fisher-Yates pass, so every region is a
  scattered index set;
- mesh.txt: the reference mesh, the same bowed plate as 4 x 2 quads (15 vertices,
  16 triangles; triangle IDs are their positions, stable by construction);
- regions.txt: the named regions R1 (1,000 points), R2 (2,000) and R3 (500) as sorted
  index lists; R1 and R2 share 100 points, R3 meets neither;
- cases.txt: scope cases with the expected resolved sets, digests or refusals.

Every expected value is computed here from the rules of spec/aln/bfit/local/NODE.md and the
canonical forms pinned in crates/fid-align/src/scope.rs, never by running the Rust code:

- the measured and reference digests are SHA-256 (hashlib) of the GEO.SEL.MODEL index-set
  preimage "FIDSEL" | 1 | domain | element digest | member count | ranges, bound to the
  GEO.TYPES.DIGEST layout-1 digest of the element, both re-implemented below;
- the selector digest is SHA-256 of the canonical selector list, here json.dumps with
  sorted keys and no spaces (all scalars are ASCII strings, so this is the RFC 8785 form),
  each side's distinct selectors sorted by their canonical bytes (a repeat is listed once);
- a query selector is named by the SHA-256 of its canonical GEO.SEL.QUERY.GRAMMAR form
  (sorted keys, each authored length with its "si" binary64 bits in hex, computed with
  Decimal and one rounding);
- query membership is decided with the box faces 0.5 mm from every grid line, so no point
  is near a face and the comparison cannot depend on rounding.

Stdlib only; no libm. Run:  python fixtures/aln/bfit/plate-regions/make_plate_regions.py [--check]
"""

import hashlib
import json
import struct
import sys
from decimal import Decimal
from pathlib import Path

HERE = Path(__file__).resolve().parent
MASK64 = (1 << 64) - 1
SEED = 4

COLS = 100  # x: 1.5 + 3 c mm
ROWS = 100  # y: 1 + 2 r mm
FRAME = bytes.fromhex("018f00000000700080000000000000f1")
CLOUD_ID = "018f0000-0000-7000-8000-000000000001"
MESH_ID = "018f0000-0000-7000-8000-000000000002"
REGION_IDS = {
    "R1": "018f0000-0000-7000-8000-000000000011",
    "R2": "018f0000-0000-7000-8000-000000000012",
    "R3": "018f0000-0000-7000-8000-000000000013",
}
SCHEMA = "fid.bestfit-scope/1"

# Query texts (schema v1), and the boxes they select, in millimetres.
QUERIES = {
    "mid": {"min": ["100", "50", "-10"], "max": ["160", "90", "10"]},
    "far": {"min": ["400", "400", "-10"], "max": ["500", "500", "10"]},
}

DOMAIN_CODE = {"points": 1, "triangles": 2, "faces": 3, "edges": 4}


# ------------------------------------------------------------------ data


def splitmix64(state):
    state = (state + 0x9E3779B97F4A7C15) & MASK64
    z = state
    z = ((z ^ (z >> 30)) * 0xBF58476D1CE4E5B9) & MASK64
    z = ((z ^ (z >> 27)) * 0x94D049BB133111EB) & MASK64
    return state, z ^ (z >> 31)


def bow_um(x_um):
    """The plate's bow in z: 400 um at the short edges, 0 at the centre line x = 150 mm."""
    d = x_um - 150000
    return (d * d * 400) // (150000 * 150000)


def make_cloud():
    """Returns (points in um by index, grid cell of each index)."""
    state = SEED
    cells = list(range(COLS * ROWS))
    i = len(cells) - 1
    while i > 0:
        state, r = splitmix64(state)
        j = r % (i + 1)
        cells[i], cells[j] = cells[j], cells[i]
        i -= 1
    points = []
    for g in cells:
        r, c = divmod(g, COLS)
        x = 1500 + 3000 * c
        y = 1000 + 2000 * r
        state, n = splitmix64(state)
        z = bow_um(x) + (n % 11) - 5
        points.append((x, y, z))
    return points, cells


def make_mesh():
    xs = [0, 75000, 150000, 225000, 300000]
    ys = [0, 100000, 200000]
    verts = []
    for y in ys:
        for x in xs:
            verts.append((x, y, bow_um(x)))
    tris = []
    for j in range(len(ys) - 1):
        for i in range(len(xs) - 1):
            a = j * len(xs) + i
            b = a + 1
            c = a + len(xs)
            d = c + 1
            tris.append((a, b, d))
            tris.append((a, d, c))
    return verts, tris


def regions(cells):
    def pick(c0, c1, r0, r1):
        out = []
        for k, g in enumerate(cells):
            r, c = divmod(g, COLS)
            if c0 <= c < c1 and r0 <= r < r1:
                out.append(k)
        return out

    return {"R1": pick(0, 20, 0, 50), "R2": pick(18, 38, 0, 100), "R3": pick(60, 85, 70, 90)}


# ------------------------------------------------------------------ digests


def f64le(v):
    b = struct.unpack("<Q", struct.pack("<d", v))[0]
    if b == 1 << 63:
        b = 0
    return struct.pack("<Q", b)


def u64(v):
    return struct.pack("<Q", v)


def element_digest(kind, verts_um, tris):
    """GEO.TYPES.DIGEST layout 1 with no attribute channels."""
    h = hashlib.sha256()
    h.update(b"FIDGEO" + bytes([1, kind]) + FRAME)
    h.update(u64(len(verts_um)))
    for axis in range(3):
        for p in verts_um:
            h.update(f64le(p[axis] / 1e6))
    h.update(u64(len(tris)))
    for t in tris:
        for v in t:
            h.update(u64(v))
    h.update(u64(0))
    return h.digest()


def ranges_of(sorted_unique):
    out = []
    for i in sorted_unique:
        if out and out[-1][1] == i:
            out[-1][1] = i + 1
        else:
            out.append([i, i + 1])
    return out


def set_digest(domain, members, target):
    rs = ranges_of(members)
    pre = b"FIDSEL" + bytes([1, DOMAIN_CODE[domain]]) + target + u64(len(members))
    for s, e in rs:
        pre += u64(s) + u64(e)
    return "sha256:" + hashlib.sha256(pre).hexdigest()


def si_hex(text_mm):
    v = float(Decimal(text_mm) / Decimal(1000))
    b = struct.unpack("<Q", struct.pack("<d", v))[0]
    if b == 1 << 63:
        b = 0
    return "0x%016x" % b


def query_json(name):
    q = QUERIES[name]
    def qty(t):
        return {"text": t, "unit": "mm"}
    return {"domain": "points", "v": 1, "where": {"in_box": {"min": [qty(t) for t in q["min"]], "max": [qty(t) for t in q["max"]]}}}


def query_canonical(name):
    q = QUERIES[name]
    def qty(t):
        return {"si": si_hex(t), "text": t, "unit": "mm"}
    obj = {"domain": "points", "v": 1, "where": {"in_box": {"min": [qty(t) for t in q["min"]], "max": [qty(t) for t in q["max"]]}}}
    return json.dumps(obj, sort_keys=True, separators=(",", ":"))


def query_members(name, points):
    q = QUERIES[name]
    lo = [Decimal(t) * 1000 for t in q["min"]]
    hi = [Decimal(t) * 1000 for t in q["max"]]
    out = []
    for k, p in enumerate(points):
        if all(lo[a] <= p[a] <= hi[a] for a in range(3)):
            out.append(k)
    return out


def canonical(selector):
    return json.dumps(selector, sort_keys=True, separators=(",", ":"))


def selector_obj(token):
    kind, arg = token.split(":", 1)
    if kind == "element":
        return {"id": REGION_IDS[arg], "kind": "element"}
    if kind == "query":
        d = "sha256:" + hashlib.sha256(query_canonical(arg).encode()).hexdigest()
        return {"kind": "query", "query": d}
    members = sorted(set(int(v) for v in arg.split(",")))
    rs = [[str(s), str(e)] for s, e in ranges_of(members)]
    return {"domain": kind, "kind": "indices", "ranges": rs}


def selector_digest(measured, reference):
    # A repeated selector (same canonical form) is listed once: a repeat leaves a union unchanged.
    m = sorted(set(canonical(selector_obj(t)) for t in measured))
    r = sorted(set(canonical(selector_obj(t)) for t in reference))
    text = '{"measured":[' + ",".join(m) + '],"reference":[' + ",".join(r) + '],"schema":"' + SCHEMA + '","scope":"local"}'
    return "sha256:" + hashlib.sha256(text.encode()).hexdigest()


# ------------------------------------------------------------------ cases


def resolve(tokens, points, regs, side_count):
    """The union of the members of the tokens (sorted unique)."""
    members = set()
    for t in tokens:
        kind, arg = t.split(":", 1)
        if kind == "element":
            members.update(regs[arg])
        elif kind == "query":
            members.update(query_members(arg, points))
        else:
            for v in arg.split(","):
                members.add(int(v))
    return sorted(members)


def cases(points, regs, cloud_digest, mesh_digest, n_tris):
    out = []

    def local(name, measured, reference):
        m = resolve(measured, points, regs, len(points))
        r = resolve(reference, points, regs, n_tris) if reference else None
        lines = ["case " + name, "scope local", "measured " + " ".join(measured), "reference " + " ".join(reference)]
        if not m:
            lines.append("error empty_local_scope measured")
        elif len(m) < 6:
            lines.append("error insufficient_points %d" % len(m))
        elif r is not None and not r:
            lines.append("error empty_local_scope reference")
        else:
            lines.append("count %d" % len(m))
            lines.append("measured_digest " + set_digest("points", m, cloud_digest))
            lines.append("selector_digest " + selector_digest(measured, reference))
            if r is None:
                lines.append("patches none")
                lines.append("reference_digest none")
            else:
                lines.append("patches " + ",".join(str(v) for v in r))
                lines.append("reference_digest " + set_digest("triangles", r, mesh_digest))
        out.append("\n".join(lines))

    # AC-1 and AC-6: union with overlap, in both orders.
    local("ac1_r1_r2", ["element:R1", "element:R2"], [])
    local("ac6_r2_r1", ["element:R2", "element:R1"], [])
    # AC-2: reference faces F3 and F7, given in both orders and as separate selectors.
    local("ac2_faces", ["element:R1", "element:R2"], ["triangles:3", "triangles:7"])
    local("ac2_faces_swapped", ["element:R2", "element:R1"], ["triangles:7", "triangles:3"])
    # AC-4: a selector that matches nothing; AC-5: five points.
    local("ac4_empty", ["query:far"], [])
    five = ",".join(str(v) for v in regs["R3"][:5])
    local("ac5_five", ["points:" + five], [])
    # Every selector kind together, in two orders; the explicit points overlap R3.
    extra = ",".join(str(v) for v in regs["R3"][495:] + regs["R1"][:3])
    local("mixed_a", ["element:R3", "query:mid", "points:" + extra], ["triangles:0,1,2"])
    local("mixed_b", ["points:" + extra, "query:mid", "element:R3"], ["triangles:2,1,0"])
    # Repeats, including a re-ordered index set, merge into one selector (REQ-002).
    local("dup_r1_f3", ["element:R1", "element:R2", "element:R1"], ["triangles:3", "triangles:7", "triangles:3"])
    local("dup_spellings", ["query:mid", "points:" + extra, "query:mid", "points:" + ",".join(reversed(extra.split(",")))], [])
    local("r3_only", ["element:R3"], [])
    local("query_mid", ["query:mid"], [])

    # AC-3: global.
    n = len(points)
    g = [
        "case ac3_global",
        "scope global",
        "count %d" % n,
        "measured_digest " + set_digest("points", list(range(n)), cloud_digest),
        "selector_digest sha256:"
        + hashlib.sha256(('{"schema":"' + SCHEMA + '","scope":"global"}').encode()).hexdigest(),
        "patches none",
        "reference_digest none",
    ]
    out.append("\n".join(g))
    return out


def outputs():
    points, cells = make_cloud()
    verts, tris = make_mesh()
    regs = regions(cells)
    assert [len(regs[k]) for k in ("R1", "R2", "R3")] == [1000, 2000, 500]
    assert len(set(regs["R1"]) & set(regs["R2"])) == 100
    assert not (set(regs["R3"]) & (set(regs["R1"]) | set(regs["R2"])))
    assert len(set(regs["R1"]) | set(regs["R2"])) == 2900
    assert len(query_members("mid", points)) == 400
    assert not query_members("far", points)
    # Self-check of the canonical query form against the GEO.SEL.QUERY.GRAMMAR rule for 10 mm.
    assert si_hex("10") == "0x3f847ae147ae147b" and si_hex("0") == "0x0000000000000000"

    cloud_digest = element_digest(2, points, [])
    mesh_digest = element_digest(3, verts, tris)

    head = "# Generated by make_plate_regions.py (seed %d); CC-BY-4.0 project data. Do not edit.\n" % SEED
    cloud = head + "# frame %s id %s digest sha256:%s\n" % (FRAME.hex(), CLOUD_ID, cloud_digest.hex())
    cloud += "".join("%d %d %d\n" % p for p in points)
    mesh = head + "# frame %s id %s digest sha256:%s\n" % (FRAME.hex(), MESH_ID, mesh_digest.hex())
    mesh += "".join("v %d %d %d\n" % p for p in verts)
    mesh += "".join("t %d %d %d\n" % t for t in tris)
    reg = head + "".join("%s %s %s\n" % (k, REGION_IDS[k], ",".join(str(v) for v in regs[k])) for k in ("R1", "R2", "R3"))
    qs = "".join("query %s %s\n" % (k, json.dumps(query_json(k), sort_keys=True, separators=(",", ":"))) for k in sorted(QUERIES))
    body = head + qs + "\n" + "\n\n".join(cases(points, regs, cloud_digest, mesh_digest, len(tris))) + "\n"
    return {"cloud.txt": cloud, "mesh.txt": mesh, "regions.txt": reg, "cases.txt": body}


def main():
    check = "--check" in sys.argv[1:]
    bad = 0
    for name, text in outputs().items():
        path = HERE / name
        if check:
            if not path.exists() or path.read_bytes() != text.encode("utf-8"):
                print("STALE", name)
                bad += 1
        else:
            path.write_bytes(text.encode("utf-8"))
            print("wrote", name)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
