#!/usr/bin/env python3
"""Solves the exact alignment cases again, as an independent oracle (UNC.ORS.ALN.EXACT).

    python tools/rdl/align_oracle.py <draft directory> --out <file>

The draft is the directory that `ors-gen aln-exact draft` writes: records/ and inputs/. This script
reads only the inputs, and of a record its ID and the digest of its input, never a reference value.
It computes with decimal numbers of 130 digits and shares no code and no method with the generator:

- 3-2-1: the frame is built from the points with cross products, without any iteration.
- Point pairs: the rotation is the eigenvector of the largest eigenvalue of a 4 by 4 matrix.
- Held points: Newton steps for the nine numbers of the rotation matrix and the shift, with
  orthonormality as equations. It begins at the start in the input, not at the solution.

Every solution is then put into the points: held directions have to fit to 1e-50 m.

The result is an `oracle-result/v1` file. Standard library only. Licence: Apache-2.0.
"""

import argparse
import hashlib
import json
import re
import sys
from decimal import Decimal, localcontext
from pathlib import Path

ORACLE_ID = "ors-oracle.align-decimal"
PRECISION = 130
ID = re.compile(r"rdl:O/align\.[a-z0-9_]+\.exact/[a-z_]+/0001")
FIT = Decimal("1e-50")
SMALL = Decimal("1e-90")
ZERO, ONE = Decimal(0), Decimal(1)


class OracleError(Exception):
    """The draft cannot be solved."""


def oracle_version():
    return hashlib.sha256(Path(__file__).resolve().read_bytes()).hexdigest()[:32]


# ------------------------------------------------------------------ vectors and numbers

def dot(a, b):
    return sum((x * y for x, y in zip(a, b)), ZERO)


def cross(a, b):
    return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]


def sub(a, b):
    return [x - y for x, y in zip(a, b)]


def unit(a):
    n = dot(a, a).sqrt()
    if n == 0:
        raise OracleError("a direction has no length")
    return [x / n for x in a]


def move(rows, shift, p):
    return [dot(r, p) + s for r, s in zip(rows, shift)]


def arctan(x):
    """For x >= 0: halve the angle until the series is short."""
    halvings = 0
    while x > Decimal("0.01"):
        x = x / (1 + (1 + x * x).sqrt())
        halvings += 1
    term, total, n, square = x, x, 1, x * x
    while abs(term) > SMALL * SMALL.sqrt():
        n += 2
        term = -term * square
        total += term / n
    return total * 2 ** halvings


def sine_cosine(x):
    sine, cosine, term, n = ZERO, ZERO, ONE, 0
    while abs(term) > Decimal(10) ** -PRECISION:
        if n % 4 == 0:
            cosine += term
        elif n % 4 == 1:
            sine += term
        elif n % 4 == 2:
            cosine -= term
        else:
            sine -= term
        n += 1
        term = term * x / n
    return sine, cosine


def rotation_of(vector):
    """The matrix of a rotation vector."""
    angle = dot(vector, vector).sqrt()
    if angle == 0:
        return [[ONE if i == j else ZERO for j in range(3)] for i in range(3)]
    x, y, z = unit(vector)
    s, c = sine_cosine(angle)
    k = 1 - c
    return [[c + x * x * k, x * y * k - z * s, x * z * k + y * s],
            [y * x * k + z * s, c + y * y * k, y * z * k - x * s],
            [z * x * k - y * s, z * y * k + x * s, c + z * z * k]]


def vector_of(rows):
    """The rotation vector of a matrix, for angles below pi."""
    skew = [rows[2][1] - rows[1][2], rows[0][2] - rows[2][0], rows[1][0] - rows[0][1]]
    twice_sine = dot(skew, skew).sqrt()
    if twice_sine == 0:
        raise OracleError("the angle is 0 or pi")
    # tan(angle / 2) = sin / (1 + cos), and the trace is 1 + 2 cos.
    trace = rows[0][0] + rows[1][1] + rows[2][2]
    angle = 2 * arctan(twice_sine / (1 + trace))
    return [x * angle / twice_sine for x in skew]


def solve(a, b):
    """Solves a x = b by elimination with the largest pivot of the column."""
    n = len(b)
    m = [list(row) + [value] for row, value in zip(a, b)]
    for col in range(n):
        best = max(range(col, n), key=lambda r: abs(m[r][col]))
        if abs(m[best][col]) < Decimal("1e-40"):
            raise OracleError("the points leave a motion free")
        m[col], m[best] = m[best], m[col]
        for row in range(n):
            if row != col and m[row][col] != 0:
                k = m[row][col] / m[col][col]
                m[row] = [x - k * p for x, p in zip(m[row], m[col])]
    return [m[i][n] / m[i][i] for i in range(n)]


# ------------------------------------------------------------------ the three methods

def frame_321(points, doc):
    """The moved points have the plane of the primary points at Z = 0, and so on."""
    if (doc["primary_axis"], doc["secondary_axis"]) != ("+Z", "+X"):
        raise OracleError("only +Z and +X are known")
    of = {g: [p["measured"] for p in points if p["group"] == g] for g in ("primary", "secondary", "tertiary")}
    (a, b, c), (s0, s1), (t,) = of["primary"], of["secondary"], of["tertiary"]
    z = unit(cross(sub(b, a), sub(c, a)))
    along = sub(s1, s0)
    x = unit(sub(along, [dot(along, z) * k for k in z]))
    y = cross(z, x)
    return [x, y, z], [-dot(x, t), -dot(y, s0), -dot(z, a)]


def pairs(points):
    n = Decimal(len(points))
    mean = {k: [sum((p[k][i] for p in points), ZERO) / n for i in range(3)] for k in ("measured", "nominal")}
    s = [[sum(((p["measured"][i] - mean["measured"][i]) * (p["nominal"][j] - mean["nominal"][j]) for p in points), ZERO)
          for j in range(3)] for i in range(3)]
    # The unit quaternion q with the largest q K q.
    k = [[s[0][0] + s[1][1] + s[2][2], s[1][2] - s[2][1], s[2][0] - s[0][2], s[0][1] - s[1][0]],
         [ZERO, s[0][0] - s[1][1] - s[2][2], s[0][1] + s[1][0], s[2][0] + s[0][2]],
         [ZERO, ZERO, s[1][1] - s[0][0] - s[2][2], s[1][2] + s[2][1]],
         [ZERO, ZERO, ZERO, s[2][2] - s[0][0] - s[1][1]]]
    for i in range(4):
        for j in range(i):
            k[i][j] = k[j][i]
    # Shifted by a bound of its eigenvalues, the largest one is also the largest in size. A few
    # hundred products find the vector, then inverse iteration makes it exact.
    bound = max(sum(map(abs, row)) for row in k)
    q = [Decimal(1), Decimal("0.7"), Decimal("0.5"), Decimal("0.3")]
    for _ in range(400):
        q = unit([dot(row, q) + bound * x for row, x in zip(k, q)])
    for _ in range(12):
        value = dot(q, [dot(row, q) for row in k])
        off = value + bound * Decimal("1e-20")
        q = unit(solve([[k[i][j] - (off if i == j else 0) for j in range(4)] for i in range(4)], q))
    w, x, y, z = q
    rows = [[1 - 2 * (y * y + z * z), 2 * (x * y - w * z), 2 * (x * z + w * y)],
            [2 * (x * y + w * z), 1 - 2 * (x * x + z * z), 2 * (y * z - w * x)],
            [2 * (x * z - w * y), 2 * (y * z + w * x), 1 - 2 * (x * x + y * y)]]
    return rows, sub(mean["nominal"], [dot(r, mean["measured"]) for r in rows])


def held(points, start):
    """Six equations of the points and six of the matrix, for its nine numbers and the shift."""
    u = [x for row in rotation_of(start["rotation_vector"]) for x in row] + list(start["translation"])
    for _ in range(60):
        rows, shift = [u[0:3], u[3:6], u[6:9]], u[9:12]
        a, b = [], []
        for p in points:
            for d in p["held"]:
                a.append([d[i] * p["measured"][j] for i in range(3) for j in range(3)] + list(d))
                b.append(-dot(d, sub(move(rows, shift, p["measured"]), p["nominal"])))
        if len(b) != 6:
            raise OracleError(f"{len(b)} held directions, not 6")
        for i in range(3):
            for j in range(i, 3):
                line = [ZERO] * 12
                for c in range(3):
                    line[3 * i + c] += rows[j][c]
                    line[3 * j + c] += rows[i][c]
                a.append(line)
                b.append((ONE if i == j else ZERO) - dot(rows[i], rows[j]))
        step = solve(a, b)
        u = [x + s for x, s in zip(u, step)]
        if max(map(abs, step)) < SMALL:
            return [u[0:3], u[3:6], u[6:9]], u[9:12]
    raise OracleError("no solution near the start")


# ------------------------------------------------------------------ the draft

def solution(doc):
    if (doc["schema"], doc["transform"], doc["unit"]) != ("ors-align-input/v1", "measured_to_nominal", "m"):
        raise OracleError("not an input that is known")
    points = [dict(p, measured=[Decimal(x) for x in p["measured"]], nominal=[Decimal(x) for x in p["nominal"]],
                   held=[[Decimal(x) for x in d] for d in p["held"]]) for p in doc["points"]]
    if doc["command"] == "align.run_321@1":
        rows, shift = frame_321(points, doc)
    elif doc["command"] == "align.run_point_pairs@1":
        rows, shift = pairs(points)
    else:
        rows, shift = held(points, {k: [Decimal(x) for x in v] for k, v in doc["start"].items()})
    determinant = dot(rows[0], cross(rows[1], rows[2]))
    if abs(determinant - 1) > FIT:
        raise OracleError("not a rotation")
    return points, rows, shift


def outputs(doc):
    points, rows, shift = solution(doc)
    # Point pairs do not fit exactly, because their points are rounded.
    if doc["command"] != "align.run_point_pairs@1":
        for p in points:
            for d in p["held"]:
                if abs(dot(d, sub(move(rows, shift, p["measured"]), p["nominal"]))) > FIT:
                    raise OracleError("the solution does not fit")
    names = ("t_x", "t_y", "t_z", "r_x", "r_y", "r_z")
    with localcontext() as context:
        context.prec = 60
        return {name: format(+value, ".59e") for name, value in zip(names, shift + vector_of(rows))}


def cross_check(draft):
    draft = Path(draft)
    paths = sorted((draft / "records").glob("*.json"))
    if not paths:
        raise OracleError(f"{draft}: no records")
    entries = {}
    for path in paths:
        data = path.read_bytes()
        digest = hashlib.sha256(data).hexdigest()
        record = json.loads(data)
        if path.name != f"{digest}.json" or not ID.fullmatch(record["id"]) or len(record["inputs"]) != 1:
            raise OracleError(f"{path.name}: not a record of an exact alignment")
        named = record["inputs"][0]["digest"]
        blob = (draft / "inputs" / named.removeprefix("sha256:")).read_bytes()
        if "sha256:" + hashlib.sha256(blob).hexdigest() != named:
            raise OracleError(f"{record['id']}: not the input that the record names")
        try:
            with localcontext() as context:
                context.prec = PRECISION
                entries["sha256:" + digest] = outputs(json.loads(blob))
        except OracleError as e:
            raise OracleError(f"{record['id']}: {e}") from e
    doc = {"schema": "oracle-result/v1", "oracle_id": ORACLE_ID, "oracle_version": oracle_version(),
           "entries": entries}
    return (json.dumps(doc, sort_keys=True, separators=(",", ":")) + "\n").encode("ascii")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("draft")
    parser.add_argument("--out", required=True)
    args = parser.parse_args(argv)
    try:
        data = cross_check(args.draft)
        Path(args.out).write_bytes(data)
    except (OracleError, OSError, KeyError, ValueError) as e:
        print(f"align_oracle: {e}", file=sys.stderr)
        return 1
    print(f"{len(json.loads(data)['entries'])} cases solved again by {ORACLE_ID}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
