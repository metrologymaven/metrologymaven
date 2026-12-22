"""Tests of tools/rdl/align_oracle.py on the suite in fixtures/ors/aln/exact (UNC.ORS.ALN.EXACT)."""

import json
import shutil
import sys
import tempfile
import unittest
from decimal import Decimal, localcontext
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tools" / "rdl"))

sys.path.insert(0, str(ROOT / "fixtures" / "ors" / "aln"))

import align_oracle as oracle  # noqa: E402
import make_mutants as mutants  # noqa: E402
from make_mutants import LOCKED, MUTANTS, best_fit, decimals, fails, with_points  # noqa: E402

SUITE = ROOT / "fixtures" / "ors" / "aln" / "exact" / "suite"


CASES = mutants.CASES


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
            self.assertFalse(fails(case, {n: Decimal(v) for n, v in oracle.outputs(doc).items()}), name)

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
