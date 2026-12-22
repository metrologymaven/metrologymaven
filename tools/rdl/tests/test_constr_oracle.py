"""Tests of tools/rdl/constr_oracle.py on the suite in fixtures/ors/aln/constr (UNC.ORS.ALN.CONSTR)."""

import copy
import json
import sys
import unittest
from decimal import Decimal, localcontext
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tools" / "rdl"))
sys.path.insert(0, str(ROOT / "fixtures" / "ors" / "aln"))

import constr_oracle as oracle  # noqa: E402
import make_constr_mutants as mutants  # noqa: E402
from align_oracle import rotation_of  # noqa: E402


class ConstrOracle(unittest.TestCase):
    def setUp(self):
        context = localcontext()
        ctx = context.__enter__()
        ctx.prec = oracle.PRECISION
        self.addCleanup(context.__exit__, None, None, None)

    def test_ac2_only_the_locks_hold_the_part(self):
        cases = mutants.cases()
        self.assertEqual(len(cases), 5)
        for name, case, doc in cases:
            values = {o["name"]: Decimal(o["value_dec"]) for o in case["dataset"]["reference"]["outputs"]}
            rows = rotation_of([values[n] for n in ("r_x", "r_y", "r_z")])
            shift = [values[n] for n in ("t_x", "t_y", "t_z")]
            start, frame = oracle.rigid(doc["start"]), oracle.rigid(doc["lock_frame"])
            # The parameters in the case are those of its transform.
            for lock, value in oracle.parameters(rows, shift, start, frame).items():
                self.assertLess(abs(value - values["d_" + lock]), Decimal("1e-50"), f"{name} {lock}")
            for lock, pull in oracle.pulls(oracle.problem_of(doc)[0], rows, shift, start, frame).items():
                if lock in doc["locks"]:
                    self.assertGreater(abs(pull), Decimal("1e-6"), f"{name} {lock}")
                else:
                    self.assertLess(abs(pull), Decimal("1e-20"), f"{name} {lock}")

    def test_the_derivatives_are_those_of_the_sum(self):
        _, _, doc = next(c for c in mutants.cases() if c[0].endswith("weighted_regions"))
        start, frame = oracle.rigid(doc["start"]), oracle.rigid(doc["lock_frame"])
        problem, total = oracle.problem_of(doc)
        at = {"d_" + n: Decimal(v) for n, v in zip(oracle.LOCKS, ("1e-3", "-2e-3", "3e-3", "0.02", "-0.03", "0.04"))}

        def half_sum(values):
            rows, shift = mutants.posed(doc, values)
            return oracle.answer(problem, total, rows, shift, start, frame)["rms"] ** 2 * total / 2

        pulls = oracle.pulls(problem, *mutants.posed(doc, at), start, frame)
        step = Decimal("1e-20")
        for name in oracle.LOCKS:
            up, down = ({**at, "d_" + name: at["d_" + name] + s} for s in (step, -step))
            slope = (half_sum(up) - half_sum(down)) / (2 * step)
            self.assertLess(abs(slope - pulls[name]), Decimal("1e-30"), name)

    def test_ach2_the_cases_find_faults(self):
        found = json.loads(mutants.build())["mutants"]
        self.assertEqual(len(found), 6)
        self.assertEqual([m["fault"] for m in found if len(m["fails"]) != len(m["answers"])], [])

    def test_the_faults_are_more_than_a_changed_lock_value(self):
        # "Applied after the fit" has the locked parameters right, and the others are wrong.
        for name, case, doc in mutants.cases():
            if doc["locks"]:
                values = mutants.afterwards(doc)
                self.assertTrue(all(values["d_" + n] == 0 for n in doc["locks"]))
                self.assertTrue(mutants.fails(case, values), name)

    def test_what_cannot_be_solved_is_an_error(self):
        _, _, doc = next(c for c in mutants.cases() if c[0].endswith("one_rotation"))
        for change, why in [({"locks": ["tw"]}, "not an input"), ({"unit": "mm"}, "not an input"),
                            ({"faces": doc["faces"][:1]}, "motion free")]:
            with self.assertRaisesRegex(oracle.OracleError, why):
                oracle.outputs({**copy.deepcopy(doc), **change})
        negative = copy.deepcopy(doc)
        negative["faces"][0]["weight"] = "-1"
        with self.assertRaisesRegex(oracle.OracleError, "negative"):
            oracle.outputs(negative)


if __name__ == "__main__":
    unittest.main()
