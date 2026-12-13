"""D-062: in-house SHA-256 implementations live only in four reviewed files.

Every SHA-256 implementation needs the round constant K[0] = 0x428a2f98. This test lists every
tracked Rust, JavaScript and TypeScript source that holds it and fails if one appears outside the
allowlist, so a fifth copy cannot land without updating D-062 (and its differential test rule).
Run from the repository root:  python -m unittest discover -s tools/tests -v
"""

import re
import subprocess
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

ALLOWED = {
    "crates/fid-canon/src/sha256.rs",
    "crates/fid-kci/src/kci/sha256.rs",
    "crates/fid-render/src/scene/proj.rs",
    "crates/fid-solv/src/cert/ct/wire.rs",
}
K0 = re.compile(r"\b0x428a_?2f98\b", re.I)
SUFFIXES = (".rs", ".js", ".mjs", ".ts")


def files_with_k0() -> set[str]:
    """Tracked sources holding K[0], found with `git grep` (fast); exit 1 means no match."""
    res = subprocess.run(
        ["git", "grep", "-l", "-i", "-E", r"0x428a_?2f98", "--", *[f"*{s}" for s in SUFFIXES]],
        cwd=ROOT, capture_output=True, text=True,
    )
    if res.returncode not in (0, 1):
        raise RuntimeError(res.stderr)
    found = set()
    for rel in res.stdout.splitlines():
        # Confirm with the word-bounded pattern; git grep has no portable word boundary.
        if K0.search((ROOT / rel).read_text(encoding="utf-8", errors="replace")):
            found.add(rel)
    return found


class Sha256CopiesTest(unittest.TestCase):
    def test_round_constant_only_in_allowlisted_files(self):
        found = files_with_k0()
        unexpected = sorted(found - ALLOWED)
        self.assertEqual(unexpected, [], "SHA-256 round constant outside the D-062 allowlist")
        # The allowlist must not go stale either: every listed file still holds an implementation.
        self.assertEqual(sorted(ALLOWED - found), [], "D-062 allowlist names a file without SHA-256")

    def test_pattern_catches_both_spellings(self):
        self.assertTrue(K0.search("const K: [u32; 64] = [0x428a2f98, 0x71374491];"))
        self.assertTrue(K0.search("    0x428a_2f98,"))
        self.assertFalse(K0.search("2aa428a2f98d728b"))


if __name__ == "__main__":
    unittest.main()
