"""Tests of tools/not_checked.py."""

import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import not_checked as nc  # noqa: E402

JUNIT = b"""<?xml version="1.0" encoding="UTF-8"?>
<testsuites name="ci" tests="5" failures="1" errors="0">
  <testsuite name="fid-a::net" tests="3" failures="1">
    <testcase name="six" classname="fid-a::net"><system-out>test six ... ok</system-out>
      <system-err>skipped: ::1 unavailable here (os error 97)</system-err></testcase>
    <testcase name="four" classname="fid-a::net"><system-out>3 rows skipped, 0 errors</system-out></testcase>
    <testcase name="bad" classname="fid-a::net"><failure type="test failure"/><system-err>skipped: x</system-err></testcase>
  </testsuite>
  <testsuite name="fid-b" tests="2" failures="0">
    <testcase name="gpu" classname="fid-b"><system-err>
NOT CHECKED, this host has no graphics adapter: the highlight</system-err></testcase>
    <testcase name="quiet" classname="fid-b"/>
  </testsuite>
</testsuites>"""
SIX = "linux,macos | fid-a::net | six | no IPv6\n"
GPU = "linux | fid-b | gpu | no adapter\n"


class NotChecked(unittest.TestCase):
    def test_what_passed_and_said_so_is_found(self):
        count, _, said = nc.read_junit(JUNIT)
        self.assertEqual(count, 4)
        self.assertEqual(set(said), {("fid-a::net", "six"), ("fid-b", "gpu")})

    def test_the_ways_to_say_it(self):
        for said in ("skipped: x", "[test] skipped: x", "doc_run: skipped, no python", "no adapter: skipping", "NOT CHECKED: x"):
            self.assertTrue(nc.SAID.search(said), said)
        for other in ("3 rows skipped, 0 errors", "skippedness", "2 skipped", "checked"):
            self.assertFalse(nc.SAID.search(other), other)

    def test_only_a_listed_one_is_accepted_and_only_on_its_system(self):
        text, ok = nc.report("linux", JUNIT, SIX + GPU)
        self.assertTrue(ok, text)
        self.assertIn("4 tests passed, 2 of them without checking something", text)
        for system, allowed in (("linux", SIX), ("macos", SIX + GPU), ("windows", SIX + GPU)):
            text, ok = nc.report(system, JUNIT, allowed)
            self.assertFalse(ok, text)
            self.assertIn("NOT CHECKED, this host has no graphics adapter: the highlight", text)

    def test_a_line_that_is_not_needed_is_named(self):
        text, ok = nc.report("linux", JUNIT, SIX + GPU + "linux | fid-b | quiet | why\nlinux | fid-z | gone | why\n")
        self.assertTrue(ok, text)
        self.assertIn("nothing to say", text)
        self.assertIn("`fid-b` `quiet`", text)
        # Not run this time, as in a pull request that changes other crates.
        self.assertNotIn("gone", text)

    def test_a_wrong_list_or_file_is_refused(self):
        for bad in ("linux | a | b\n", "linux | a | b | \n", "bsd | a | b | why\n", GPU + SIX, SIX + SIX):
            with self.assertRaises(nc.Bad, msg=bad):
                nc.read_allowed(bad, "linux")
        for bad in (b"", b"<testsuites/>", b"<a>"):
            with self.assertRaises(nc.Bad):
                nc.read_junit(bad)

    def test_the_program(self):
        with tempfile.TemporaryDirectory() as d:
            d = Path(d)
            (d / "j").write_bytes(JUNIT)
            (d / "a").write_text(SIX + GPU, encoding="utf-8")
            args = ["--junit", str(d / "j"), "--allowed", str(d / "a"), "--summary", str(d / "s")]
            self.assertEqual(nc.main(["--system", "linux", *args]), 0)
            self.assertIn("Not checked on linux", (d / "s").read_text(encoding="utf-8"))
            self.assertEqual(nc.main(["--system", "windows", *args]), 1)
            (d / "j").unlink()
            self.assertEqual(nc.main(["--system", "linux", *args]), 2)

    def test_the_list_of_the_repository(self):
        text = (nc.ROOT / "ci/not-checked.txt").read_text(encoding="utf-8")
        for system in nc.SYSTEMS:
            nc.read_allowed(text, system)


if __name__ == "__main__":
    unittest.main()
