#!/usr/bin/env python3
"""Solves the constrained best-fit cases again, as an independent oracle (UNC.ORS.ALN.CONSTR).

    python tools/rdl/constr_oracle.py <draft directory> --out <file>

The draft is the directory that `ors-gen aln-constr draft` writes: records/ and inputs/. This script
reads only the inputs, and of a record its ID and the digest of its input, never a reference value.

The method is that of bestfit_oracle.py: the unknowns are the rotation matrix and the shift, 12
numbers. In them every lock is a linear equation, because of the order of the turns: with the motion
P = Rz Ry Rx in the lock frame, ry = 0 where its element (3, 1) is 0, rx = 0 where (3, 2) is, and rz = 0
where (2, 1) is. So a lock is one more equation with a multiplier. The generator works with the six
parameters and leaves out the locked ones.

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

from align_oracle import ONE, ZERO, OracleError, arctan, cross, dot, move, rotation_of, solve, sub, unit, vector_of  # noqa: E402
from bestfit_oracle import AXES, ORIGIN, PAIRS, PRECISION, SMALL, Problem, along, distance, numbers, parts, text  # noqa: E402

ORACLE_ID = "ors-oracle.constrained-decimal"
ID = re.compile(r"rdl:O/align\.run_bestfit\.constrained/[a-z_]+/0001")
LOCKS = ("tx", "ty", "tz", "rx", "ry", "rz")
NAMES = ("t_x", "t_y", "t_z", "r_x", "r_y", "r_z") + tuple("d_" + n for n in LOCKS) + ("rms",)


def oracle_version():
    """Of this file and the two that it uses."""
    code = b"".join((HERE / n).read_bytes() for n in ("constr_oracle.py", "bestfit_oracle.py", "align_oracle.py"))
    return hashlib.sha256(code).hexdigest()[:32]


def transposed(rows):
    return [list(c) for c in zip(*rows)]


def product(a, b):
    return [[dot(row, column) for column in zip(*b)] for row in a]


def rigid(doc):
    return rotation_of(numbers(doc["rotation_vector"])), numbers(doc["translation"])


def motion_of(rows, shift, start, frame):
    """The motion P in the lock frame, from T = F P F^-1 S: the matrix and the shift."""
    (sr, st), (fr, ft) = start, frame
    back = transposed(fr)
    turn = product(rows, transposed(sr))
    # T S^-1 is x -> turn x + rest.
    rest = sub(shift, move(turn, ORIGIN, st))
    inner = product(product(back, turn), fr)
    return inner, move(back, ORIGIN, sub([a + b for a, b in zip(move(turn, ORIGIN, ft), rest)], ft))


def signed_arctan(x):
    return arctan(x) if x >= 0 else -arctan(-x)


def parameters(rows, shift, start, frame, locks=()):
    """The six parameters of the motion. For the angles, cos ry > 0."""
    p, t = motion_of(rows, shift, start, frame)
    ry = signed_arctan(-p[2][0] / (p[0][0] * p[0][0] + p[1][0] * p[1][0]).sqrt())
    values = dict(zip(LOCKS, t + [signed_arctan(p[2][1] / p[2][2]), ry, signed_arctan(p[1][0] / p[0][0])]))
    for name in locks:
        # The equation holds to the last digits; what is left is rounding.
        if abs(values[name]) > SMALL.sqrt() * SMALL.sqrt().sqrt():
            raise OracleError(f"{name} is not 0")
        values[name] = ZERO
    return values


def lock_equations(locks, start, frame):
    """Per lock 12 factors and a constant: factors . u + constant is the locked number."""
    out = []
    for name in locks:
        def value(u, name=name):
            p, t = motion_of(*parts(u), start, frame)
            where = {"rx": (2, 1), "ry": (2, 0), "rz": (1, 0)}
            return p[where[name][0]][where[name][1]] if name in where else t[LOCKS.index(name)]
        # The number is linear in u, so its factors are its values at the unit vectors.
        constant = value([ZERO] * 12)
        out.append(([value([ONE if i == j else ZERO for j in range(12)]) - constant for i in range(12)], constant))
    return out


def problem_of(doc, power=1):
    """The weighted residuals and the sum of the weights. `power` is for faults on purpose."""
    problem, total = Problem(), ZERO
    for face in doc["faces"]:
        weight = Decimal(face["weight"]) ** power if Decimal(face["weight"]) else ZERO
        if weight < 0:
            raise OracleError("a negative weight")
        if weight == 0:
            continue
        shape, points, root = face["shape"], [numbers(p) for p in face["points"]], weight.sqrt()
        total += weight * len(points)
        if shape["type"] == "plane":
            n = [root * x for x in unit(numbers(shape["normal"]))]
            target = dot(n, numbers(shape["centre"]))
            for m in points:
                problem.linear(along(n, m), target)
            continue
        far = distance(shape)

        def residuals(u, points=points, far=far, root=root):
            rows, shift = parts(u)
            for m in points:
                d, n = far(move(rows, shift, m))
                yield root * d, along([root * x for x in n], m)
        problem.curved.append(residuals)
    problem.close()
    return problem, total


def fit(problem, start, equations):
    """Newton steps for the 12 numbers and a multiplier for each equation."""
    rows, shift = start
    u, size = [x for row in rows for x in row] + list(shift), 18 + len(equations)
    k = [ZERO] * (size - 12)
    for _ in range(150):
        gradient, second, _ = problem.sums(u)
        rows = [u[0:3], u[3:6], u[6:9]]
        matrix = [line + [ZERO] * (size - 12) for line in second] + [[ZERO] * size for _ in range(size - 12)]
        right = [-x for x in gradient] + [ZERO] * (size - 12)
        for c, (i, j) in enumerate(PAIRS):
            for a in range(3):
                for row, other in ((i, j), (j, i)):
                    matrix[3 * row + a][3 * other + a] += k[c]
                    matrix[3 * row + a][12 + c] += rows[other][a]
                    matrix[12 + c][3 * row + a] += rows[other][a]
                    right[3 * row + a] -= k[c] * rows[other][a]
            right[12 + c] = (ONE if i == j else ZERO) - dot(rows[i], rows[j])
        for c, (factors, constant) in enumerate(equations, 18):
            for a in range(12):
                matrix[a][c] = matrix[c][a] = factors[a]
                right[a] -= k[c - 12] * factors[a]
            right[c] = -constant - dot(factors, u)
        step = solve(matrix, right)
        u = [x + s for x, s in zip(u, step)]
        k = [x + s for x, s in zip(k, step[12:])]
        if max(map(abs, step[:12])) < SMALL:
            return parts(u)
    raise OracleError("no solution near the start")


def pulls(problem, rows, shift, start, frame):
    """The derivative of half the sum of squares along each of the six parameters."""
    gradient = problem.sums([x for row in rows for x in row] + list(shift))[0]
    values = parameters(rows, shift, start, frame)
    turn = lambda name, angle: rotation_of([angle if n == name else ZERO for n in LOCKS[3:]])  # noqa: E731
    outer = {"rz": ORIGIN, "ry": ORIGIN, "rx": ORIGIN}
    outer["rz"] = AXES[2]
    rz = turn("rz", values["rz"])
    outer["ry"] = move(rz, ORIGIN, AXES[1])
    outer["rx"] = move(rz, ORIGIN, move(turn("ry", values["ry"]), ORIGIN, AXES[0]))
    fr, ft = frame
    centre = move(fr, ft, [values[n] for n in LOCKS[:3]])
    out = {}
    for i, name in enumerate(LOCKS[:3]):
        out[name] = dot(gradient[9:12], [fr[a][i] for a in range(3)])
    for name in LOCKS[3:]:
        w = move(fr, ORIGIN, outer[name])
        columns = [cross(w, [rows[a][j] for a in range(3)]) for j in range(3)] + [cross(w, sub(shift, centre))]
        out[name] = dot(gradient, [columns[j][a] for a in range(3) for j in range(3)] + columns[3])
    return out


def answer(problem, total, rows, shift, start, frame, locks=()):
    _, _, rms = problem.sums([x for row in rows for x in row] + list(shift))
    count = problem.count + sum(len(list(r([x for row in rows for x in row] + list(shift)))) for r in problem.curved)
    values = parameters(rows, shift, start, frame, locks)
    return dict(zip(NAMES, list(shift) + vector_of(rows) + [values[n] for n in LOCKS]
                    + [(rms * rms * count / total).sqrt()]))


def outputs(doc, locks=None, power=1):
    """The solution. Other `locks` or another `power` of the weights are faults on purpose."""
    known = ("ors-constrained-bestfit-input/v1", "align.run_bestfit@1", "measured_to_nominal", "m")
    if (doc["schema"], doc["command"], doc["transform"], doc["unit"]) != known or not set(doc["locks"]) <= set(LOCKS):
        raise OracleError("not an input that is known")
    locks = doc["locks"] if locks is None else locks
    start, frame = rigid(doc["start"]), rigid(doc["lock_frame"])
    problem, total = problem_of(doc, power)
    rows, shift = fit(problem, start, lock_equations(locks, start, frame))
    if abs(dot(rows[0], cross(rows[1], rows[2])) - 1) > Decimal("1e-60"):
        raise OracleError("not a rotation")
    for name, pull in pulls(problem, rows, shift, start, frame).items():
        if name not in locks and abs(pull) > Decimal("1e-60"):
            raise OracleError(f"the sum of squares still changes with {name}")
    return answer(problem, total, rows, shift, start, frame, locks)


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
            raise OracleError(f"{path.name}: not a record of a constrained best fit")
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
        print(f"constr_oracle: {e}", file=sys.stderr)
        return 1
    print(f"{len(json.loads(data)['entries'])} cases solved again by {ORACLE_ID}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
