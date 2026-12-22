#!/usr/bin/env python3
"""Solves the best-fit alignment cases again, as an independent oracle (UNC.ORS.ALN.BEST).

    python tools/rdl/bestfit_oracle.py <draft directory> --out <file>

The draft is the directory that `ors-gen aln-best draft` writes: records/ and inputs/. This script
reads only the inputs, and of a record its ID and the digest of its input, never a reference value.
It computes with decimal numbers of 110 digits and uses another method than the generator:

- The unknowns are the nine numbers of the rotation matrix and the shift, and six multipliers that
  keep the matrix orthonormal. The generator turns by small rotation vectors.
- A residual that is linear in these twelve numbers is added once to a 12 by 12 matrix of sums, and
  the points are not needed again. That is every residual but the distance from a curved face and the
  offset of a cylinder axis. The generator goes through all points in each step.
- It begins at the start in the input, not at the solution.

At the end the sum of the residuals times their derivatives has to vanish for every small motion.

The result is an `oracle-result/v1` file. Standard library only. Licence: Apache-2.0.
"""

import argparse
import hashlib
import json
import re
import sys
from decimal import Decimal, localcontext
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

from align_oracle import ONE, ZERO, OracleError, cross, dot, move, rotation_of, solve, sub, unit, vector_of  # noqa: E402

ORACLE_ID = "ors-oracle.bestfit-decimal"
PRECISION = 110
ID = re.compile(r"rdl:O/align\.run_bestfit(_features)?\.best/[a-z_]+/0001")
NAMES = ("t_x", "t_y", "t_z", "r_x", "r_y", "r_z", "rms")
SMALL = Decimal("1e-70")
AXES = ([ONE, ZERO, ZERO], [ZERO, ONE, ZERO], [ZERO, ZERO, ONE])
ORIGIN = [ZERO, ZERO, ZERO]


def oracle_version():
    """Of this file and the one with the vectors and numbers."""
    code = Path(__file__).resolve().read_bytes() + (HERE / "align_oracle.py").read_bytes()
    return hashlib.sha256(code).hexdigest()[:32]


# ------------------------------------------------------------------ residuals
#
# u is the rotation matrix by rows and then the shift, 12 numbers. The moved point is R m + t.

def along(d, m, shift=ONE):
    """The derivative of d . (R m + shift t)."""
    return [d[i] * m[j] for i in range(3) for j in range(3)] + [d[i] * shift for i in range(3)]


def across(n):
    """Two directions across n. Any two give the same sum of squares."""
    e = unit(sub(AXES[min(range(3), key=lambda i: abs(n[i]))], [min(n, key=abs) * x for x in n]))
    return e, cross(n, e)


class Problem:
    """Linear residuals as sums, and functions u -> [(residual, derivative)] for the others."""

    def __init__(self):
        self.a = [[ZERO] * 12 for _ in range(12)]
        self.b = [ZERO] * 12
        self.c = ZERO
        self.count = 0
        self.curved = []

    def linear(self, row, target):
        """The residual row . u - target."""
        used = [(i, x) for i, x in enumerate(row) if x]
        for i, x in used:
            line = self.a[i]
            for j, y in used:
                if j >= i:
                    line[j] += x * y
            self.b[i] += x * target
        self.c += target * target
        self.count += 1

    def close(self):
        for i in range(12):
            for j in range(i):
                self.a[i][j] = self.a[j][i]

    def sums(self, u):
        """The derivative of half the sum of squares, an approximation of the second one, the sum."""
        au = [dot(row, u) for row in self.a]
        gradient = [x - b for x, b in zip(au, self.b)]
        squares = dot(u, au) - 2 * dot(u, self.b) + self.c
        second = [list(row) for row in self.a]
        count = self.count
        for residuals in self.curved:
            for r, row in residuals(u):
                squares += r * r
                count += 1
                for i in range(12):
                    gradient[i] += r * row[i]
                    for j in range(12):
                        second[i][j] += row[i] * row[j]
        return gradient, second, (squares / count).sqrt()


def parts(u):
    return [u[0:3], u[3:6], u[6:9]], u[9:12]


def numbers(texts):
    return [Decimal(x) for x in texts]


def distance(shape):
    """A function p -> (signed distance, direction in which it grows) for a curved face."""
    kind = shape["type"]
    if kind == "sphere":
        centre, radius = numbers(shape["centre"]), Decimal(shape["radius"])

        def sphere(p):
            v = sub(p, centre)
            length = dot(v, v).sqrt()
            return length - radius, [x / length for x in v]
        return sphere
    if kind == "cylinder":
        centre, radius, axis = numbers(shape["centre"]), Decimal(shape["radius"]), unit(numbers(shape["axis"]))

        def cylinder(p):
            # The part across the axis is the double cross product.
            v = cross(axis, cross(sub(p, centre), axis))
            length = dot(v, v).sqrt()
            return length - radius, [x / length for x in v]
        return cylinder
    if kind != "polynomial":
        raise OracleError(f"no shape {kind}")
    k = numbers(shape["coefficients"])
    powers = ((2, 0), (1, 1), (0, 2), (3, 0), (2, 1), (1, 2), (0, 3))

    def value(x, y, dx=0, dy=0):
        total = ZERO
        for c, (i, j) in zip(k, powers):
            factor = c
            for _ in range(dx):
                factor, i = factor * i, i - 1
            for _ in range(dy):
                factor, j = factor * j, j - 1
            if factor:
                total += factor * (x ** i if i else ONE) * (y ** j if j else ONE)
        return total

    def polynomial(p):
        # Unknown x, y, z and h: p = (x, y, z) + h (-zx, -zy, 1) with z on the surface.
        x, y, h = p[0], p[1], ZERO
        for _ in range(60):
            zx, zy = value(x, y, 1), value(x, y, 0, 1)
            f = [x - h * zx - p[0], y - h * zy - p[1], value(x, y) + h - p[2]]
            xx, xy, yy = value(x, y, 2), value(x, y, 1, 1), value(x, y, 0, 2)
            step = solve([[1 - h * xx, -h * xy, -zx], [-h * xy, 1 - h * yy, -zy], [zx, zy, ONE]], [-t for t in f])
            x, y, h = x + step[0], y + step[1], h + step[2]
            if max(map(abs, step)) < SMALL * SMALL.sqrt():
                n = [-value(x, y, 1), -value(x, y, 0, 1), ONE]
                length = dot(n, n).sqrt()
                return h * length, [t / length for t in n]
        raise OracleError("no nearest point")
    return polynomial


def on_face(problem, face):
    shape, points = face["shape"], [numbers(p) for p in face["points"]]
    if shape["type"] == "plane":
        n = unit(numbers(shape["normal"]))
        target = dot(n, numbers(shape["centre"]))
        for m in points:
            problem.linear(along(n, m), target)
        return
    far = distance(shape)

    def residuals(u):
        rows, shift = parts(u)
        for m in points:
            d, n = far(move(rows, shift, m))
            yield d, along(n, m)
    problem.curved.append(residuals)


def of_pair(problem, pair, start):
    kind, nominal, measured = pair["type"], pair["nominal"], pair["measured"]
    m, at = numbers(measured["position"]), numbers(nominal["position"])
    n = unit(numbers(nominal["direction"])) if "direction" in nominal else None
    if kind in ("point", "sphere", "circle"):
        for e in AXES:
            problem.linear(along(e, m), dot(e, at))
    elif kind in ("vector_point", "plane"):
        problem.linear(along(n, m), dot(n, at))
    elif kind != "cylinder":
        raise OracleError(f"no feature {kind}")
    if kind not in ("plane", "circle", "cylinder"):
        return
    length, d = Decimal(pair["length"]), unit(numbers(measured["direction"]))
    if dot(move(start, ORIGIN, d), n) <= 0:
        raise OracleError("a direction is the other way round")
    pair_across = across(n)
    for e in pair_across:
        problem.linear(along([length * x for x in e], d, ZERO), ZERO)
    if kind != "cylinder":
        return

    def offsets(u):
        # With the moved axis g = R d and v = R m + t - at: e . v - (g . v)(g . e).
        rows, shift = parts(u)
        g, v = move(rows, ORIGIN, d), sub(move(rows, shift, m), at)
        gv = dot(g, v)
        for e in pair_across:
            ge = dot(g, e)
            row = along([x - ge * y for x, y in zip(e, g)], m)
            turned = along([ge * x + gv * y for x, y in zip(v, e)], d, ZERO)
            yield dot(e, v) - gv * ge, sub(row, turned)
    problem.curved.append(offsets)


# ------------------------------------------------------------------ the fit

def problem_of(doc):
    known = {("ors-bestfit-input/v1", "align.run_bestfit@1"), ("ors-featurefit-input/v1", "align.run_bestfit_features@1")}
    if (doc["schema"], doc["command"]) not in known or (doc["transform"], doc["unit"]) != ("measured_to_nominal", "m"):
        raise OracleError("not an input that is known")
    problem = Problem()
    if "faces" in doc:
        for face in doc["faces"]:
            on_face(problem, face)
    else:
        start = rotation_of(numbers(doc["start"]["rotation_vector"]))
        for pair in doc["pairs"]:
            of_pair(problem, pair, start)
    problem.close()
    return problem


def motions(gradient, u):
    """The derivative along the six small motions: three turns about the origin and three shifts."""
    rows, shift = parts(u)
    out = []
    for w in AXES:
        # The columns of the matrix, and the shift, move by w x column.
        columns = [cross(w, [rows[i][j] for i in range(3)]) for j in range(3)] + [cross(w, shift)]
        change = [columns[j][i] for i in range(3) for j in range(3)] + columns[3]
        out.append(dot(gradient, change))
    return out + list(gradient[9:12])


PAIRS = [(i, j) for i in range(3) for j in range(i, 3)]


def fit(problem, start):
    u = [x for row in rotation_of(start["rotation_vector"]) for x in row] + list(start["translation"])
    k = [ZERO] * 6
    for _ in range(150):
        gradient, second, rms = problem.sums(u)
        rows = [u[0:3], u[3:6], u[6:9]]
        # The multipliers k belong to row i . row j = 1 or 0.
        matrix = [line + [ZERO] * 6 for line in second] + [[ZERO] * 18 for _ in range(6)]
        right = [-x for x in gradient] + [ZERO] * 6
        for c, (i, j) in enumerate(PAIRS):
            for a in range(3):
                for row, other in ((i, j), (j, i)):
                    matrix[3 * row + a][3 * other + a] += k[c]
                    matrix[3 * row + a][12 + c] += rows[other][a]
                    matrix[12 + c][3 * row + a] += rows[other][a]
                    right[3 * row + a] -= k[c] * rows[other][a]
            right[12 + c] = (ONE if i == j else ZERO) - dot(rows[i], rows[j])
        step = solve(matrix, right)
        u = [x + s for x, s in zip(u, step)]
        k = [x + s for x, s in zip(k, step[12:])]
        if max(map(abs, step[:12])) < SMALL:
            gradient, _, rms = problem.sums(u)
            if max(map(abs, motions(gradient, u))) > Decimal("1e-60"):
                raise OracleError("the sum of squares still changes")
            return parts(u) + (rms,)
    raise OracleError("no solution near the start")


def outputs(doc):
    problem = problem_of(doc)
    rows, shift, rms = fit(problem, {k: numbers(v) for k, v in doc["start"].items()})
    if abs(dot(rows[0], cross(rows[1], rows[2])) - 1) > Decimal("1e-60"):
        raise OracleError("not a rotation")
    return dict(zip(NAMES, shift + vector_of(rows) + [rms]))


def text(values):
    with localcontext() as context:
        context.prec = 60
        return {name: format(+value, ".59e") for name, value in values.items()}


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
            raise OracleError(f"{path.name}: not a record of a best fit")
        named = record["inputs"][0]["digest"]
        blob = (draft / "inputs" / named.removeprefix("sha256:")).read_bytes()
        if "sha256:" + hashlib.sha256(blob).hexdigest() != named:
            raise OracleError(f"{record['id']}: not the input that the record names")
        try:
            with localcontext() as context:
                context.prec = PRECISION
                entries["sha256:" + digest] = text(outputs(json.loads(blob)))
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
        print(f"bestfit_oracle: {e}", file=sys.stderr)
        return 1
    print(f"{len(json.loads(data)['entries'])} cases solved again by {ORACLE_ID}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
