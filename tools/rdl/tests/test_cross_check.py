"""Tests of the oracle run for generated reference data (UNC.RDL.GEN.MAKE, `tools/rdl/cross_check.py`)."""

from __future__ import annotations

import hashlib
import json
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
FIXTURE = ROOT / "fixtures" / "rdl" / "gen" / "make"
LINE = "rdl:G/fit.line3.ls/seed1/0001"

if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from tools.rdl import cross_check  # noqa: E402


def draft_record(rid: str) -> dict:
    """The record `rid` of the fixture as it was before its cross-check."""
    for path in (FIXTURE / "release" / "records").glob("*.json"):
        record = json.loads(path.read_bytes())
        if record["id"] == rid:
            record["cross_check"] = []
            return record
    raise AssertionError(rid)


class CrossCheck(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.draft = Path(tmp.name)
        (self.draft / "records").mkdir()

    def put(self, record: dict, name: str | None = None) -> str:
        data = json.dumps(record, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
        digest = hashlib.sha256(data).hexdigest()
        (self.draft / "records" / f"{name or digest}.json").write_bytes(data)
        return "sha256:" + digest

    def refused(self, reason: str):
        with self.assertRaisesRegex(cross_check.CrossCheckError, reason):
            cross_check.cross_check(self.draft)

    def test_the_oracle_answers_for_the_digest_of_the_record(self):
        digest = self.put(draft_record(LINE))
        found = json.loads(cross_check.cross_check(self.draft))
        wanted = json.loads((FIXTURE / "oracle.json").read_bytes())
        self.assertEqual(found["entries"], {digest: wanted["entries"][digest]})

    def test_the_reference_of_the_record_is_not_used(self):
        record = draft_record(LINE)
        before = self.put(record)
        wanted = json.loads(cross_check.cross_check(self.draft))["entries"][before]
        record["reference"] = None
        after = self.put(record)
        self.assertEqual(json.loads(cross_check.cross_check(self.draft))["entries"][after], wanted)

    def test_other_points_are_refused(self):
        record = draft_record(LINE)
        record["inputs"][0]["digest"] = "sha256:" + "0" * 64
        self.put(record)
        self.refused("the points of the oracle are different")

    def test_a_case_without_an_oracle_is_refused(self):
        record = draft_record(LINE)
        record["id"] = LINE.replace("seed1", "seed1-cov10")
        self.put(record)
        self.refused("no oracle for ls.line at cov10")

    def test_a_file_that_is_not_its_digest_is_refused(self):
        self.put(draft_record(LINE), name="0" * 64)
        self.refused("its name is not its digest")

    def test_an_empty_draft_is_refused(self):
        self.refused("no records")


if __name__ == "__main__":
    unittest.main()
