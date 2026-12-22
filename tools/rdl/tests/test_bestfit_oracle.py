"""Tests of tools/rdl/bestfit_oracle.py on the suite in fixtures/ors/aln/best (UNC.ORS.ALN.BEST)."""

import copy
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

import bestfit_oracle as oracle  # noqa: E402
import make_best_mutants as mutants  # noqa: E402

BEST = ROOT / "fixtures" / "ors" / "aln" / "best"


class BestfitOracle(unittest.TestCase):
    def setUp(self):
        context = localcontext()
        ctx = context.__enter__()
        ctx.prec = oracle.PRECISION
        self.addCleanup(context.__exit__, None, None, None)

    def test_ac2_the_sum_of_squares_does_not_change_at_the_expected_transform(self):
        small = mutants.small()
        self.assertEqual(len(small), 8)
        for name, case, doc in small:
            self.assertLess(mutants.gradient(case, doc), Decimal("1e-20"), name)
            # A tenth of the tolerance away it does.
            moved = copy.deepcopy(case)
            output = moved["dataset"]["reference"]["outputs"][0]
            output["value_dec"] = str(Decimal(output["value_dec"]) + Decimal("1e-9"))
            self.assertGreater(mutants.gradient(moved, doc), Decimal("1e-11"), name)

    def test_ac2_and_ach3_what_was_recorded_with_the_large_inputs(self):
        rows = json.loads((BEST / "large.json").read_text())
        # The numbers are for the inputs that the cases name.
        self.assertEqual({n: r["input"] for n, r in rows.items()}, {n: "sha256:" + d for n, _, d in mutants.cases()})
        for name, row in rows.items():
            self.assertLess(Decimal(row["gradient"]), Decimal("1e-20"), name)
            self.assertEqual("points" in row, name in mutants.LARGE)
        for name in mutants.LARGE:
            self.assertGreaterEqual(rows[name]["points"], 100_000)
            self.assertLess(Decimal(rows[name]["moved_per_tolerance"]), Decimal("0.1"))

    def test_the_script_gives_the_expected_values(self):
        for name, case, doc in mutants.small():
            self.assertFalse(mutants.fails(case, oracle.outputs(doc)), name)

    def test_ach2_the_cases_find_faults(self):
        found = json.loads(mutants.build())["mutants"]
        self.assertEqual(len(found), 9)
        self.assertEqual([m["fault"] for m in found if not m["fails"]], [])
        # Only positions are points for every solver, so that case cannot tell surfaces from points.
        points = [m for m in found if "run_bestfit_features.points" in m["answers"]
                  and "run_bestfit_features.points" not in m["fails"]]
        self.assertEqual([m["fault"] for m in points], ["distance to points and not to surfaces"])

    def test_what_cannot_be_solved_is_an_error(self):
        docs = {name: doc for name, _, doc in mutants.small()}

        def refused(name, change, why):
            doc = copy.deepcopy(docs[name])
            change(doc)
            with self.assertRaisesRegex(oracle.OracleError, why):
                oracle.outputs(doc)

        refused("run_bestfit.block", lambda d: d.update(unit="mm"), "not an input")
        refused("run_bestfit.block", lambda d: d["faces"].pop(), "motion free")
        refused("run_bestfit.block", lambda d: d["faces"][0]["shape"].update(type="torus"), "no shape")
        refused("run_bestfit_features.holes", lambda d: d["pairs"][0].update(type="slot"), "no feature")

        def turned(d):
            d["pairs"][0]["measured"]["direction"] = [str(-Decimal(x)) for x in d["pairs"][0]["measured"]["direction"]]
        refused("run_bestfit_features.holes", turned, "other way round")

    def test_a_changed_input_is_found(self):
        with tempfile.TemporaryDirectory() as tmp:
            draft = Path(tmp)
            (draft / "records").mkdir()
            shutil.copytree(BEST / "suite" / "inputs", draft / "inputs")
            _, case, digest = next(c for c in mutants.cases() if c[0] == "run_bestfit_features.points")
            record = {**case["dataset"], "cross_check": []}
            data = json.dumps(record, sort_keys=True, separators=(",", ":")).encode()
            path = draft / "records" / f"{mutants.hashlib.sha256(data).hexdigest()}.json"
            path.write_bytes(data)
            entries = json.loads(oracle.cross_check(draft))["entries"]
            self.assertEqual(len(entries), 1)
            committed = json.loads((BEST / "oracle.json").read_text())
            self.assertEqual(list(entries.values())[0], committed["entries"]["sha256:" + path.stem])
            blob = draft / "inputs" / digest
            blob.write_bytes(blob.read_bytes() + b" ")
            with self.assertRaisesRegex(oracle.OracleError, "not the input"):
                oracle.cross_check(draft)


if __name__ == "__main__":
    unittest.main()
