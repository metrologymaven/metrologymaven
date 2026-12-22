"""Tests of tools/rdl/candidate_sheet.py, with the candidate in data/rdl/."""

import contextlib
import hashlib
import io
import json
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tools" / "rdl"))

import candidate_sheet as sheet  # noqa: E402

CANDIDATE = ROOT / "data" / "rdl" / "candidate-0.1.0"


def run(*args):
    err = io.StringIO()
    with contextlib.redirect_stderr(err):
        return sheet.main([str(a) for a in args]), err.getvalue()


class CandidateSheet(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.dir = Path(self.temp.name) / "c"
        shutil.copytree(CANDIDATE, self.dir)

    def test_the_files_in_the_repository_are_up_to_date(self):
        self.assertEqual(run(CANDIDATE, "--check"), (0, ""))
        selection = (CANDIDATE / "selection.txt").read_text().splitlines()
        self.assertEqual(len(selection), 64)
        self.assertEqual(selection, sorted(set(selection)))

    def test_check_finds_a_changed_file_and_writes_nothing(self):
        path = self.dir / "selection.txt"
        path.write_text(path.read_text().split("\n", 1)[1])
        before = path.read_bytes()
        code, err = run(self.dir, "--check")
        self.assertEqual((code, "selection.txt" in err), (1, True))
        self.assertEqual(path.read_bytes(), before)
        self.assertEqual(run(self.dir)[0], 0)
        self.assertEqual(path.read_bytes(), (CANDIDATE / "selection.txt").read_bytes())

    def replace_first_record(self, change):
        """Changes the first record and gives the release the digests that belong to it."""
        path = self.dir / "release" / "release.json"
        release = json.loads(path.read_bytes())
        member = release["members"][0]
        records = self.dir / "release" / "records"
        record = json.loads((records / f"{member['digest'][7:]}.json").read_bytes())
        change(record)
        data = json.dumps(record, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()
        member["digest"] = "sha256:" + hashlib.sha256(data).hexdigest()
        (records / f"{member['digest'][7:]}.json").write_bytes(data)
        covered = {k: release[k] for k in ("members", "name", "schema")}
        release["suite_digest"] = sheet.sha256(sheet.canonical(covered))
        path.write_bytes(sheet.canonical(release))

    def test_what_a_first_release_must_not_have(self):
        self.replace_first_record(lambda r: None)
        self.assertEqual(run(self.dir, "--check"), (0, ""))
        for change, why in (
            (lambda r: r.update(licence="LicenseRef-Unknown"), "licence"),
            (lambda r: r.update(tier="B"), "not a generated"),
            (lambda r: r["generator"].update(id="other"), "not made by"),
            (lambda r: r.update(cross_check=[]), "cross-check"),
            (lambda r: r["cross_check"][0].update(outcome="disagree"), "cross-check"),
            (lambda r: r["cross_check"][0].update(oracle="fid-rdl-gen"), "cross-check"),
        ):
            shutil.rmtree(self.dir)
            shutil.copytree(CANDIDATE, self.dir)
            self.replace_first_record(change)
            code, err = run(self.dir)
            self.assertEqual((code, why in err), (1, True), err)

    def test_a_changed_or_missing_file_is_refused(self):
        points = sorted((self.dir / "release" / "inputs").iterdir())[0]
        data = points.read_bytes()
        points.write_bytes(data + b"\n")
        self.assertIn("points", run(self.dir)[1])
        points.unlink()
        self.assertEqual(run(self.dir)[0], 1)
        points.write_bytes(data)
        record = sorted((self.dir / "release" / "records").iterdir())[0]
        record.write_bytes(record.read_bytes() + b"\n")
        self.assertIn("not the one the release names", run(self.dir)[1])


if __name__ == "__main__":
    unittest.main()
