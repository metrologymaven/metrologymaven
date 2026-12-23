"""Tests of tools/slow_tests.py."""

import sys
import time
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import slow_tests as st  # noqa: E402

OK = "running 1 test\ntest a ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out\n"


class SlowTests(unittest.TestCase):
    def test_only_one_test_that_ran_and_checked_counts(self):
        self.assertEqual(st.judge(0, OK), "")
        self.assertIn("exit code 101", st.judge(101, OK))
        self.assertIn("no end", st.judge(None, ""))
        for n in ("0", "2"):
            self.assertIn("not exactly one", st.judge(0, OK.replace("1 passed", f"{n} passed")))
        for said in ("skipped: no adapter", "NOT CHECKED, this host has no graphics adapter: x"):
            self.assertIn("checked nothing", st.judge(0, OK.replace("... ok", f"... {said}\nok")))

    def test_the_weekly_ones_and_their_commands(self):
        text = "# weekly | x\nnever | crates/a/tests/t.rs | n | why\nweekly | crates/a-b/tests/t.rs | one | 3 s\n" \
            "weekly | crates/c/src/x/y.rs | two | 3 s\n"
        self.assertEqual(st.weekly(text), [("crates/a-b/tests/t.rs", "one"), ("crates/c/src/x/y.rs", "two")])
        one, two = (" ".join(st.command(*t)) for t in st.weekly(text))
        self.assertIn("-p a-b --test t -- one --exact --include-ignored", one)
        self.assertIn("-p c --lib -- ::two --include-ignored", two)
        with self.assertRaises(ValueError):
            st.weekly("weekly | crates/c/tests/common/mod.rs | two | 3 s\n")

    def test_the_list_of_the_repository(self):
        tests = st.weekly((st.ROOT / "ci/ignored-tests.txt").read_text(encoding="utf-8"))
        self.assertGreater(len(tests), 20)
        for file, _ in tests:
            self.assertTrue((st.ROOT / file).is_file(), file)

    @unittest.skipIf(sys.platform == "win32", "the slow tests run on Linux")
    def test_what_does_not_end_is_stopped_with_its_children(self):
        start = time.monotonic()
        code, out = st.run(["sh", "-c", "echo begun; sleep 60 & wait"], 1)
        self.assertEqual((code, out), (None, "begun\n"))
        self.assertLess(time.monotonic() - start, 20)


if __name__ == "__main__":
    unittest.main()
