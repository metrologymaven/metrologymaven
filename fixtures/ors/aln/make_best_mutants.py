#!/usr/bin/env python3
"""Faults on purpose for the best-fit cases, and what is checked with 110 digits (UNC.ORS.ALN.BEST).

    python fixtures/ors/aln/make_best_mutants.py [--check]
    python fixtures/ors/aln/make_best_mutants.py --draft <directory of `ors-gen aln-best draft`>

Writes best/mutants.json: per fault and command what a solver with that fault answers to each small case,
and which cases then fail. With --draft it writes best/large.json as well: the derivative of the sum of
squares at the expected transform for every case (AC-2), and how far the solution of the two large cases
moves if every coordinate is rounded otherwise (AC-H3). The inputs of the large cases are not in the
repository; without them --check leaves best/large.json alone. CC-BY-4.0. Standard library only.
"""

import hashlib
import json
import random
import struct
import sys
from decimal import Decimal, localcontext
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[2] / "tools" / "rdl"))

import align_oracle  # noqa: E402
import bestfit_oracle as oracle  # noqa: E402
from align_oracle import ONE, ZERO, dot, move, rotation_of, solve, sub, vector_of  # noqa: E402

SUITE = HERE / "best" / "suite"
LARGE = ("run_bestfit.large", "run_bestfit_features.large")
REROUND_SEED = 0x414C4E32


def number(text):
    return struct.unpack(">d", bytes.fromhex(text.removeprefix("0x")))[0]


def cases():
    """Per best-fit case its name, the case document, and the digest of its input."""
    out = []
    for path in sorted((SUITE / "cases").glob("run_bestfit*.json")):
        case = json.loads(path.read_bytes())
        out.append((path.stem, case, case["dataset"]["inputs"][0]["digest"].removeprefix("sha256:")))
    return out


def small():
    return [(name, case, json.loads((SUITE / "inputs" / d).read_bytes())) for name, case, d in cases() if name not in LARGE]


def fails(case, values):
    rows = zip(oracle.NAMES, case["expected"], case["acceptance_tolerance"])
    return any(abs(values[n] - Decimal(number(e["value_hex"]))) > Decimal(number(t["value_hex"])) for n, e, t in rows)


# ------------------------------------------------------------------ the faults

def start_of(doc):
    start = doc["start"]
    return rotation_of(oracle.numbers(start["rotation_vector"])), oracle.numbers(start["translation"])


def flat(rows, shift):
    return [x for row in rows for x in row] + list(shift)


def result(problem, rows, shift):
    """What a solver reports that ends in this pose: the true residuals there."""
    return dict(zip(oracle.NAMES, list(shift) + vector_of(rows) + [problem.sums(flat(rows, shift))[2]]))


def feet(doc):
    """Pairs of a measured point and the nominal point that is nearest to it at the start."""
    rows, shift = start_of(doc)
    out = []
    for face in doc.get("faces", []):
        shape = face["shape"]
        if shape["type"] == "plane":
            n, centre = align_oracle.unit(oracle.numbers(shape["normal"])), oracle.numbers(shape["centre"])
            far = lambda p, n=n, centre=centre: (dot(sub(p, centre), n), n)  # noqa: E731
        else:
            far = oracle.distance(shape)
        for m in map(oracle.numbers, face["points"]):
            p = move(rows, shift, m)
            d, n = far(p)
            out.append((m, [x - d * y for x, y in zip(p, n)]))
    for pair in doc.get("pairs", []):
        out.append((oracle.numbers(pair["measured"]["position"]), oracle.numbers(pair["nominal"]["position"])))
    return out


def mean(points):
    return [sum(p[i] for p in points) / len(points) for i in range(3)]


def one_step(doc):
    """The linearised problem at the start, solved once."""
    problem, (rows, shift) = oracle.problem_of(doc), start_of(doc)
    u = flat(rows, shift)
    gradient, second, _ = problem.sums(u)
    # The six small motions as vectors of the twelve numbers.
    motions = []
    for i in range(12):
        motions.append(oracle.motions([ONE if i == j else ZERO for j in range(12)], u))
    normal = [[sum(motions[a][i] * second[a][b] * motions[b][j] for a in range(12) for b in range(12))
               for j in range(6)] for i in range(6)]
    step = solve(normal, [-x for x in oracle.motions(gradient, u)])
    turn = rotation_of(step[:3])
    rows = [[sum(turn[i][k] * rows[k][j] for k in range(3)) for j in range(3)] for i in range(3)]
    return result(problem, rows, [x + y for x, y in zip(move(turn, oracle.ORIGIN, shift), step[3:])])


def fixed_points(doc):
    """Distances to fixed nominal points and not to the surfaces."""
    points = [{"measured": m, "nominal": n} for m, n in feet(doc)]
    return result(oracle.problem_of(doc), *align_oracle.pairs(points))


def centroids(doc):
    """The centroids are put on each other, and the part is not turned from the start."""
    rows, _ = start_of(doc)
    pairs = feet(doc)
    centre = move(rows, oracle.ORIGIN, mean([m for m, _ in pairs]))
    return result(oracle.problem_of(doc), rows, sub(mean([n for _, n in pairs]), centre))


def wrong_centre(doc):
    """The fit is right, and its rotation is then applied about the centroid of the points."""
    values = oracle.outputs(doc)
    rows, shift = rotation_of([values[n] for n in oracle.NAMES[3:6]]), [values[n] for n in oracle.NAMES[:3]]
    c = mean([m for m, _ in feet(doc)])
    shift = [t - r + x for t, r, x in zip(shift, move(rows, oracle.ORIGIN, c), c)]
    return {**values, **dict(zip(oracle.NAMES, shift))}


def one_less(doc):
    """The second feature is left out."""
    return oracle.outputs({**doc, "pairs": doc["pairs"][:1] + doc["pairs"][2:]})


BOTH = ("run_bestfit", "run_bestfit_features")
MUTANTS = {
    "one linearised step": (one_step, BOTH),
    "distance to points and not to surfaces": (fixed_points, BOTH),
    "centroids only": (centroids, BOTH),
    "rotation about the wrong centre": (wrong_centre, BOTH),
    "one feature left out": (one_less, BOTH[1:]),
}


def build():
    mutants = []
    with localcontext() as context:
        context.prec = oracle.PRECISION
        all_small = small()
        for fault, (mutant, aims) in MUTANTS.items():
            for aim in aims:
                answers = {n: mutant(doc) for n, _, doc in all_small if n.split(".")[0] == aim}
                failed = [n for n, case, _ in all_small if n in answers and fails(case, answers[n])]
                mutants.append({"aim": aim, "answers": {n: oracle.text(v) for n, v in answers.items()},
                                "fails": failed, "fault": fault})
    return json.dumps({"mutants": mutants}, indent=1, sort_keys=True) + "\n"


# ------------------------------------------------------------------ what needs the large inputs

def gradient(case, doc):
    """The largest derivative of half the sum of squares at the expected transform, in m^2."""
    values = [Decimal(o["value_dec"]) for o in case["dataset"]["reference"]["outputs"]]
    u = flat(rotation_of(values[3:6]), values[:3])
    return max(map(abs, oracle.motions(oracle.problem_of(doc).sums(u)[0], u)))


def rounded_otherwise(doc, rng):
    """Every measured coordinate is one unit of its 16th digit higher or lower."""
    def other(text):
        x = Decimal(text)
        return format(x + rng.choice((-1, 1)) * Decimal(1).scaleb(x.adjusted() - 15), "e") if x else text
    doc = json.loads(json.dumps(doc))
    for face in doc.get("faces", []):
        face["points"] = [[other(x) for x in p] for p in face["points"]]
    for pair in doc.get("pairs", []):
        pair["measured"] = {k: [other(x) for x in v] for k, v in pair["measured"].items()}
    return doc


def build_large(draft):
    out = {}
    with localcontext() as context:
        context.prec = oracle.PRECISION
        for name, case, digest in cases():
            blob = (Path(draft) / "inputs" / digest).read_bytes()
            assert hashlib.sha256(blob).hexdigest() == digest
            doc = json.loads(blob)
            row = {"input": "sha256:" + digest, "gradient": format(gradient(case, doc), ".2e")}
            if name in LARGE:
                moved = oracle.outputs(rounded_otherwise(doc, random.Random(REROUND_SEED)))
                wanted = [Decimal(o["value_dec"]) for o in case["dataset"]["reference"]["outputs"]]
                tolerance = [Decimal(number(t["value_hex"])) for t in case["acceptance_tolerance"]]
                shares = [abs(moved[n] - w) / t for n, w, t in zip(oracle.NAMES, wanted, tolerance)]
                row["points"] = sum(len(f["points"]) for f in doc.get("faces", [])) + len(doc.get("pairs", []))
                row["moved_per_tolerance"] = format(max(shares), ".2e")
            out[name] = row
    return json.dumps(out, indent=1, sort_keys=True) + "\n"


def main():
    args = sys.argv[1:]
    path, data = HERE / "best" / "mutants.json", build().encode()
    if args == ["--check"]:
        fresh = path.is_file() and path.read_bytes() == data
        print("ok" if fresh else f"stale: {path.name}")
        return int(not fresh)
    path.write_bytes(data)
    if len(args) == 2 and args[0] == "--draft":
        (HERE / "best" / "large.json").write_bytes(build_large(args[1]).encode())
    print("written")
    return 0


if __name__ == "__main__":
    sys.exit(main())
