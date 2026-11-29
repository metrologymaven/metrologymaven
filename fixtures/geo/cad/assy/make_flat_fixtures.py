#!/usr/bin/env python3
"""GEO.CAD.ASSY.FLAT fixtures and their expected plans (independent Python reference).

Writes three hand-written assembly trees and `flat_expected.json`:

- `three_level.json`: a root with two sub-assemblies, one of them placed twice (once with a
  uniform scale of 2), five body occurrences in all (AC-1, AC-4, AC-5);
- `mirrored.json`: one occurrence with a mirror placement, one with scale (1, 1, 2), one
  rigid occurrence, a mirrored sub-assembly holding a mirrored body (the composition is a
  proper rotation, so it is placed), and one body definition nothing places (AC-2);
- `cycle.json`: a sub-assembly that contains itself (AC-3).

Every placement is exact in binary (rotations by multiples of 90 degrees, translations and
scales that are powers of two or short binary fractions), so the composed placements are
exact.

Independent of fid-geo-cad. Each expected value is checked two ways:

1. Exactly, with `fractions.Fraction`: the composition `P1 P2 ... Pn` along the path and the
   classification from the spec's rules (REQ-GEO.CAD.ASSY.FLAT-002), decided on the exact
   Gram matrix `L^T L` and the exact determinant: unequal squared column norms are
   `NonUniformScale`, equal norms with a non-zero off-diagonal Gram entry `NotOrthonormal`, a
   negative determinant `Improper`, a unit scale rigid and any other scale a similarity.
2. In IEEE-754 doubles (Python floats, no fused multiply-add), with the evaluation order
   pinned in the leaf's module documentation (`dot3(a, b) = (a0 b0 + a1 b1) + a2 b2`, the
   fold from the first placement, `R = L / s` for a similarity), which gives the bit patterns
   (signs of zeros included) that fid-geo-cad must reproduce on every platform; each double
   must equal the exact value.

Instance IDs are UUIDv5 (stdlib `uuid.uuid5`) over the GEO.CAD.ASSY.MODEL path bytes (u32 LE
component count, then per imported label `0x01`, u16 LE length, UTF-8). A frame ID is the 16
bytes of its instance ID. Children are visited in ascending label order (bytewise; every
label here is imported).

The bodies are invented IDs (D-038: no third-party CAD data).

Usage: python make_flat_fixtures.py [--check]   (stdlib only; --check fails on drift)
"""

import json
import struct
import sys
import uuid
from fractions import Fraction
from pathlib import Path

HERE = Path(__file__).resolve().parent
LICENSE = "CC-BY-4.0"

NAMESPACE = uuid.uuid5(
    uuid.NAMESPACE_URL,
    "https://github.com/metrologymaven/metrologymaven/spec/geo/cad/assy/model#instance-entity-id-v1",
)

BODY_P = "a1000000000000000000000000000001"
BODY_Q = "a1000000000000000000000000000002"
BODY_R = "a1000000000000000000000000000003"

I3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
RZ90 = [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]
RZ180 = [[-1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0]]
RZ270 = [[0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]
RX90 = [[1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]]
RY180 = [[-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]]
MIRROR_X = [[-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]


def parts(rotation, translation, scale=(1.0, 1.0, 1.0)):
    return {"parts": {"rotation": rotation, "translation": list(translation), "scale": list(scale)}}


def matrix4(rotation, translation):
    rows = []
    for i in range(3):
        rows.append([rotation[i][0], rotation[i][1], rotation[i][2], translation[i]])
    rows.append([0.0, 0.0, 0.0, 1.0])
    return {"matrix4": rows}


def occ(label, target, placement):
    return {"label": label, "target": target, "placement": placement}


def three_level():
    # Nodes deliberately out of walk order; the root is node 2.
    nodes = [
        {"body": BODY_Q},
        {
            "assembly": [
                occ("#23", 0, parts(RZ270, (0.125, 0.125, 0.0))),
                occ("#22", 3, matrix4(I3, (0.0, 0.0, 0.03125))),
            ]
        },
        {
            "assembly": [
                occ("#21", 1, parts(RY180, (-0.25, 0.0, 0.5), (2.0, 2.0, 2.0))),
                occ("#10", 4, parts(RZ90, (0.5, 0.0, 0.0))),
                occ("#20", 1, matrix4(RX90, (0.0, 0.25, 0.125))),
            ]
        },
        {"body": BODY_P},
        {"assembly": [occ("#11", 3, matrix4(RZ180, (0.0625, 0.0, 0.0)))]},
    ]
    return {
        "description": "GEO.CAD.ASSY.FLAT AC-1/AC-4/AC-5: a root (node 2) with sub-assemblies A (node 4, "
        "placed once) and B (node 1, placed twice, once with uniform scale 2); five body occurrences",
        "license": LICENSE,
        "root": 2,
        "nodes": nodes,
    }


def mirrored():
    nodes = [
        {
            "assembly": [
                occ("m1", 1, parts(I3, (0.0, 0.0, 0.0), (1.0, 1.0, -1.0))),
                occ("m2", 1, parts(I3, (0.0, 0.0, 0.0), (1.0, 1.0, 2.0))),
                occ("m3", 1, matrix4(RZ90, (1.0, 2.0, 3.0))),
                occ("m4", 2, matrix4(MIRROR_X, (0.0, 0.0, 0.5))),
            ]
        },
        {"body": BODY_P},
        {"assembly": [occ("m5", 1, parts(I3, (0.25, 0.0, 0.0), (1.0, -1.0, 1.0)))]},
        {"body": BODY_R},
    ]
    return {
        "description": "GEO.CAD.ASSY.FLAT AC-2: a mirror placement (m1) and scale (1, 1, 2) (m2) are rejected; "
        "m3 is placed, and m4/m5 (a mirror inside a mirror, a proper rotation) is placed; node 3 is unreachable",
        "license": LICENSE,
        "root": 0,
        "nodes": nodes,
    }


def cycle():
    nodes = [
        {"assembly": [occ("c1", 1, matrix4(I3, (0.0, 0.0, 0.0)))]},
        {"assembly": [occ("c2", 1, matrix4(I3, (0.0, 0.0, 0.0))), occ("c3", 2, matrix4(I3, (0.0, 0.0, 0.0)))]},
        {"body": BODY_P},
    ]
    return {
        "description": "GEO.CAD.ASSY.FLAT AC-3: sub-assembly node 1 contains itself (occurrence c2)",
        "license": LICENSE,
        "root": 0,
        "nodes": nodes,
    }


# ------------------------------------------------------------------ placements


def affine(placement):
    """(L, t) as floats, the way fid-geo-cad builds a Placement."""
    if "matrix4" in placement:
        m = placement["matrix4"]
        assert m[3] == [0.0, 0.0, 0.0, 1.0]
        lin = [[m[i][0], m[i][1], m[i][2]] for i in range(3)]
        return lin, [m[0][3], m[1][3], m[2][3]]
    p = placement["parts"]
    r, s = p["rotation"], p["scale"]
    lin = [[r[i][0] * s[0], r[i][1] * s[1], r[i][2] * s[2]] for i in range(3)]
    return lin, list(p["translation"])


def dot3(a0, a1, a2, b0, b1, b2):
    return (a0 * b0 + a1 * b1) + a2 * b2


def compose_float(a, b):
    """a o b with the pinned products (mat_mul, mat_vec, then t = u + t_a)."""
    la, ta = a
    lb, tb = b
    lin = [[dot3(la[i][0], la[i][1], la[i][2], lb[0][j], lb[1][j], lb[2][j]) for j in range(3)] for i in range(3)]
    u = [dot3(la[i][0], la[i][1], la[i][2], tb[0], tb[1], tb[2]) for i in range(3)]
    return lin, [u[0] + ta[0], u[1] + ta[1], u[2] + ta[2]]


def to_exact(a):
    lin, t = a
    return [[Fraction(x) for x in row] for row in lin], [Fraction(x) for x in t]


def compose_exact(a, b):
    la, ta = a
    lb, tb = b
    lin = []
    for i in range(3):
        row = []
        for j in range(3):
            acc = Fraction(0)
            for k in range(3):
                acc += la[i][k] * lb[k][j]
            row.append(acc)
        lin.append(row)
    t = []
    for i in range(3):
        acc = ta[i]
        for k in range(3):
            acc += la[i][k] * tb[k]
        t.append(acc)
    return lin, t


def det_exact(m):
    return (
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    )


def exact_sqrt(q):
    """The exact square root of a Fraction that is a perfect square, else an error."""
    num, den = q.numerator, q.denominator
    rn, rd = isqrt(num), isqrt(den)
    assert rn * rn == num and rd * rd == den, f"scale squared {q} is not a perfect square"
    return Fraction(rn, rd)


def isqrt(n):
    x = n
    y = (x + 1) // 2
    while y < x:
        x = y
        y = (x + n // x) // 2
    return x


def classify_exact(lin):
    """('rigid', 1) | ('similarity', s) | ('reject', reason) from the exact linear part."""
    gram = [[Fraction(0)] * 3 for _ in range(3)]
    for i in range(3):
        for j in range(3):
            acc = Fraction(0)
            for k in range(3):
                acc += lin[k][i] * lin[k][j]
            gram[i][j] = acc
    c = [gram[0][0], gram[1][1], gram[2][2]]
    if c[0] == 0:
        return "reject", "ScaleOutOfRange"
    if not (c[0] == c[1] == c[2]):
        return "reject", "NonUniformScale"
    for i in range(3):
        for j in range(3):
            if i != j and gram[i][j] != 0:
                return "reject", "NotOrthonormal"
    if det_exact(lin) < 0:
        return "reject", "Improper"
    if c[0] == 1:
        return "rigid", Fraction(1)
    return "similarity", exact_sqrt(c[0])


def bits(x):
    return struct.pack(">d", x).hex()


def path_bytes(labels):
    out = struct.pack("<I", len(labels))
    for lab in labels:
        b = lab.encode("utf-8")
        out += b"\x01" + struct.pack("<H", len(b)) + b
    return out


# ------------------------------------------------------------------ the walk


def walk(tree):
    """The expected plan, or the expected error, of one fixture tree."""
    nodes = tree["nodes"]
    seen = [False] * len(nodes)
    seen[tree["root"]] = True
    out = {"instances": [], "rejected": []}
    count = [0]
    error = []

    def visit(node, acc_f, acc_x, labels, on_path):
        children = sorted(nodes[node]["assembly"], key=lambda o: o["label"].encode("utf-8"))
        for o in children:
            if error:
                return
            count[0] += 1
            local = affine(o["placement"])
            if acc_f is None:
                f, x = local, to_exact(local)
            else:
                f, x = compose_float(acc_f, local), compose_exact(acc_x, to_exact(local))
            here = labels + [o["label"]]
            target = o["target"]
            seen[target] = True
            if "body" in nodes[target]:
                place(nodes[target]["body"], f, x, here)
            elif target in on_path:
                error.append({"error": "AssemblyCycle", "instance_path": here})
                return
            else:
                visit(target, f, x, here, on_path + [target])

    def place(body, f, x, labels):
        lin_f, t_f = f
        lin_x, t_x = x
        for i in range(3):
            assert Fraction(t_f[i]) == t_x[i]
            for j in range(3):
                assert Fraction(lin_f[i][j]) == lin_x[i][j], "float composition must be exact here"
        kind, val = classify_exact(lin_x)
        if kind == "reject":
            out["rejected"].append({"instance_path": labels, "definition": body, "reason": val})
            return
        if kind == "rigid":
            rot, s = lin_f, 1.0
        else:
            s = float(val)
            assert Fraction(s) == val
            rot = [[lin_f[i][j] / s for j in range(3)] for i in range(3)]
            for i in range(3):
                for j in range(3):
                    assert Fraction(rot[i][j]) == lin_x[i][j] / val
        iid = uuid.uuid5(NAMESPACE, path_bytes(labels))
        out["instances"].append(
            {
                "instance_path": labels,
                "definition": body,
                "instance_id": str(iid),
                "frame_id": iid.bytes.hex(),
                "kind": kind,
                "rotation": [bits(rot[i][j]) for i in range(3) for j in range(3)],
                "translation": [bits(v) for v in t_f],
                "scale": bits(s),
            }
        )

    visit(tree["root"], None, None, [], [tree["root"]])
    if error:
        return error[0]
    out["occurrences"] = count[0]
    unreachable = 0
    for s in seen:
        if not s:
            unreachable += 1
    out["unreachable_nodes"] = unreachable
    return out


def dump(obj):
    return json.dumps(obj, indent=1, ensure_ascii=True, allow_nan=False) + "\n"


def no_dup_keys(pairs):
    d = {}
    for k, v in pairs:
        if k in d:
            raise ValueError(f"duplicate key {k!r}")
        d[k] = v
    return d


def build_all():
    files = {"three_level.json": three_level(), "mirrored.json": mirrored(), "cycle.json": cycle()}
    texts = {}
    expected = {
        "description": "GEO.CAD.ASSY.FLAT expected plans; generated by make_flat_fixtures.py (stdlib fractions, "
        "struct, uuid; independent of fid-geo-cad). Bit patterns are IEEE-754 big-endian hex.",
        "license": LICENSE,
        "namespace": str(NAMESPACE),
        "plans": {},
    }
    for name, tree in files.items():
        text = dump(tree)
        parsed = json.loads(text, object_pairs_hook=no_dup_keys)
        texts[name] = text
        expected["plans"][name] = walk(parsed)
    plans = expected["plans"]
    assert len(plans["three_level.json"]["instances"]) == 5 and not plans["three_level.json"]["rejected"]
    reasons = [r["reason"] for r in plans["mirrored.json"]["rejected"]]
    assert reasons == ["Improper", "NonUniformScale"], reasons
    assert len(plans["mirrored.json"]["instances"]) == 2
    assert plans["cycle.json"]["error"] == "AssemblyCycle"
    texts["flat_expected.json"] = dump(expected)
    return texts


def main():
    check_only = "--check" in sys.argv[1:]
    drift = []
    for rel, text in build_all().items():
        target = HERE / rel
        if check_only:
            if not target.exists() or target.read_text(encoding="utf-8") != text:
                drift.append(rel)
        else:
            target.write_text(text, encoding="utf-8", newline="\n")
    if drift:
        print("out of date: " + ", ".join(drift), file=sys.stderr)
        return 1
    print("ok" if check_only else "written")
    return 0


if __name__ == "__main__":
    sys.exit(main())
