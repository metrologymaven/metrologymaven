#!/usr/bin/env python3
"""Oracle results of the small release candidate here (UNC.RDL.GEN.MAKE). CC-BY-4.0.

The candidate in release/ has one case of each null-space family and one cylinder at each of the five
arcs, all with seed 1. Its records and points come from the generator:

    cases="--seed 1 --cases 1 --family ls.line --family ls.plane --family ls.circle --family ls.sphere
        --family ls.cylinder --family ls.cone --family ls.cylinder.partial"
    cargo run -p fid-rdl-gen --bin fid-rdl-make -- draft $cases --out <draft>
    python tools/rdl/cross_check.py <draft> --out fixtures/rdl/gen/make/oracle.json
    cargo run -p fid-rdl-gen --bin fid-rdl-make -- candidate $cases
        --oracle fixtures/rdl/gen/make/oracle.json --name rdl-release-0.0.0-candidate.1
        --out fixtures/rdl/gen/make/release

The Rust test makes release/ again with oracle.json. This script makes oracle.json again: it takes the
cross-check out of the records in release/, which gives the records of the draft, and runs the oracle
on them. The version of the oracle is the digest of its code, so oracle.json changes with every change there.
So do the records, which have the version in them: then make release/ again too, with the last command.

Usage: make_fixtures.py [--check]
"""

import hashlib
import json
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[3]))

from tools.rdl import cross_check  # noqa: E402


def draft(into):
    """Writes the records of the draft, without the points: the oracle has its own."""
    (into / "records").mkdir()
    for path in sorted((HERE / "release" / "records").glob("*.json")):
        record = json.loads(path.read_bytes())
        record["cross_check"] = []
        data = json.dumps(record, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
        (into / "records" / (hashlib.sha256(data).hexdigest() + ".json")).write_bytes(data)


def main():
    with tempfile.TemporaryDirectory() as into:
        draft(Path(into))
        want = cross_check.cross_check(into)
    path = HERE / "oracle.json"
    if "--check" not in sys.argv[1:]:
        path.write_bytes(want)
    elif not path.exists() or path.read_bytes() != want:
        sys.exit("stale: oracle.json")
    print(f"ok: {len(json.loads(want)['entries'])} cases")


if __name__ == "__main__":
    main()
