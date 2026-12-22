"""Tests of tools/rdl/align_oracle.py on the suite in fixtures/ors/aln/exact (UNC.ORS.ALN.EXACT)."""

import json
import shutil
import struct
import sys
import tempfile
import unittest
from decimal import Decimal, localcontext
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tools" / "rdl"))

import align_oracle as oracle  # noqa: E402

SUITE = ROOT / "fixtures" / "ors" / "aln" / "exact" / "suite"
NAMES = ("t_x", "t_y", "t_z", "r_x", "r_y", "r_z")


def number(text):
    return struct.unpack(">d", bytes.fromhex(text.removeprefix("0x")))[0]


def load():
    """Per case: its name, the input and the case document."""
    out = []
    for path in sorted((SUITE / "cases").glob("*.json")):
        case = json.loads(path.read_bytes())
        digest = case["dataset"]["inputs"][0]["digest"].removeprefix("sha256:")
        out.append((path.stem, json.loads((SUITE / "inputs" / digest).read_bytes()), case))
    return out


CASES = load()


def fails(case, values):
    """Whether six values are outside the tolerance of the case."""
    pairs = zip(NAMES, case["expected"], case["acceptance_tolerance"])
    return any(abs(float(values[n]) - number(e["value_hex"])) > number(t["value_hex"]) for n, e, t in pairs)


def decimals(points):
    return [{**p, **{k: [Decimal(x) for x in p[k]] for k in ("measured", "nominal")},
             "held": [[Decimal(x) for x in d] for d in p["held"]]} for p in points]


def best_fit(doc):
    """What a solver does that takes every point as held in all directions."""
    rows, shift = oracle.pairs(decimals(doc["points"]))
    return dict(zip(NAMES, shift + oracle.vector_of(rows)))


def result(rows, shift, vector=None):
    return dict(zip(NAMES, list(shift) + list(vector if vector is not None else oracle.vector_of(rows))))


def with_points(doc, change):
    doc = json.loads(json.dumps(doc))
    change(doc["points"])
    return doc


def solved(doc):
    _, rows, shift = oracle.solution(doc)
    return rows, shift


def sign_flip(doc):
    rows, shift = solved(doc)
    return result(rows, shift, [-x for x in oracle.vector_of(rows)])


def transposed(doc):
    rows, shift = solved(doc)
    return result([list(c) for c in zip(*rows)], shift)


def degrees(doc):
    rows, shift = solved(doc)
    return result(rows, shift, [x * 180 / Decimal("3.14159265358979323846") for x in oracle.vector_of(rows)])


def datum_order(doc):
    """Primary and secondary are taken the wrong way round: the frame is built from the line first."""
    points = decimals(doc["points"])
    of = {g: [p["measured"] for p in points if p["group"] == g] for g in ("primary", "secondary", "tertiary")}
    a, b, c = of["primary"]
    z = oracle.unit(oracle.cross(oracle.sub(b, a), oracle.sub(c, a)))
    x = oracle.unit(oracle.sub(of["secondary"][1], of["secondary"][0]))
    y = oracle.unit(oracle.cross(z, x))
    z = oracle.cross(x, y)
    s = of["secondary"][0]
    if doc["command"] == "align.run_321@1":
        return result([x, y, z], [-oracle.dot(x, of["tertiary"][0]), -oracle.dot(y, s), -oracle.dot(z, a)])
    # Held points: the groups change their directions.
    swapped = {"primary": "secondary", "secondary": "primary"}

    def change(ps):
        held = {p["group"]: p["held"] for p in ps}
        for p in ps:
            p["held"] = held[swapped.get(p["group"], p["group"])]
    return result(*solved(with_points(doc, change)))


def swapped_points(doc):
    def change(ps):
        ps[0]["measured"], ps[1]["measured"] = ps[1]["measured"], ps[0]["measured"]
    return result(*solved(with_points(doc, change)))


ALL = ("run_321", "run_321_iterative", "run_rps", "run_rps_vector", "run_point_pairs")
LOCKED = ("run_321", "run_321_iterative", "run_rps", "run_rps_vector")
MUTANTS = {
    "rotation vector with the other sign": (sign_flip, ALL),
    "matrix transposed": (transposed, ALL),
    "degrees for radians": (degrees, ALL),
    "wrong datum order": (datum_order, ("run_321", "run_321_iterative")),
    "two points swapped": (swapped_points, ("run_rps", "run_rps_vector", "run_point_pairs")),
    "locks ignored": (best_fit, LOCKED),
}


class AlignOracle(unittest.TestCase):
    def setUp(self):
        context = localcontext()
        ctx = context.__enter__()
        ctx.prec = oracle.PRECISION
        self.addCleanup(context.__exit__, None, None, None)

    def test_ac3_the_expected_transform_moves_the_points_to_the_nominal_ones(self):
        self.assertEqual(len(CASES), 19)
        offset = 0
        for name, doc, case in CASES:
            values = [Decimal(o["value_dec"]) for o in case["dataset"]["reference"]["outputs"]]
            rows, shift = oracle.rotation_of(values[3:]), values[:3]
            free = "unlocked_offset" in case.get("tags", [])
            for p in decimals(doc["points"]):
                miss = oracle.sub(oracle.move(rows, shift, p["measured"]), p["nominal"])
                if free:
                    # Only along the directions in which the point is held.
                    for d in p["held"]:
                        self.assertLess(abs(oracle.dot(d, miss)), Decimal("1e-12"), name)
                    offset += max(map(abs, miss)) > Decimal("1e-5")
                else:
                    self.assertLess(oracle.dot(miss, miss).sqrt(), Decimal("1e-12"), name)
        # All points of the four cases but the first one of run_rps, which is held in every direction.
        self.assertEqual(offset, 6 + 6 + 2 + 6)

    def test_the_script_gives_the_expected_values(self):
        for name, doc, case in CASES:
            self.assertFalse(fails(case, oracle.outputs(doc)), name)

    def test_ach2_the_cases_find_faults(self):
        missed, total = [], 0
        for fault, (mutant, aims) in MUTANTS.items():
            for aim in aims:
                total += 1
                found = False
                for name, doc, case in CASES:
                    if name.split(".")[0] != aim:
                        continue
                    try:
                        found |= fails(case, mutant(doc))
                    except oracle.OracleError:
                        found = True
                if not found:
                    missed.append((fault, aim))
        self.assertEqual((missed, total), ([], 24))

    def test_only_a_free_direction_finds_a_solver_that_ignores_locks(self):
        for name, doc, case in CASES:
            aim, pose = name.split(".")
            if aim in LOCKED:
                self.assertEqual(fails(case, best_fit(doc)), pose == "unlocked_offset", name)

    def test_what_cannot_be_solved_is_an_error(self):
        name, doc, _ = next(c for c in CASES if c[0] == "run_rps.generic")
        for change in (
            lambda ps: ps[2].__setitem__("held", []),
            lambda ps: ps.pop(),
            lambda ps: ps[2].__setitem__("held", ps[0]["held"][:1] * 2),
        ):
            with self.assertRaises(oracle.OracleError):
                oracle.outputs(with_points(doc, change))
        with self.assertRaises(oracle.OracleError):
            oracle.outputs({**doc, "unit": "mm"})

    def test_a_draft_that_was_changed_is_refused(self):
        with tempfile.TemporaryDirectory() as temp:
            draft = Path(temp) / "draft"
            (draft / "records").mkdir(parents=True)
            shutil.copytree(SUITE / "inputs", draft / "inputs")
            with self.assertRaises(oracle.OracleError):
                oracle.cross_check(draft)
            record = json.dumps(CASES[0][2]["dataset"], sort_keys=True, separators=(",", ":")).encode()
            digest = oracle.hashlib.sha256(record).hexdigest()
            path = draft / "records" / f"{digest}.json"
            path.write_bytes(record)
            self.assertEqual(len(json.loads(oracle.cross_check(draft))["entries"]), 1)
            blob = draft / "inputs" / CASES[0][2]["dataset"]["inputs"][0]["digest"].removeprefix("sha256:")
            blob.write_bytes(blob.read_bytes() + b"\n")
            with self.assertRaises(oracle.OracleError):
                oracle.cross_check(draft)


if __name__ == "__main__":
    unittest.main()
