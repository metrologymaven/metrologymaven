#!/usr/bin/env python3
"""Cross-checks a draft of generated reference data with the independent Python oracles.

    python tools/rdl/cross_check.py <draft directory> --out <file> [--jobs <n>]

The draft is the directory that `fid-rdl-make draft` writes: records/ and inputs/. For every record
this script makes the case again from its family, seed and number, with the oracles of
fixtures/rdl/gen/{lsnull,geom,stress}/make_fixtures.py. These share no code with the generator: they
compute with decimal numbers of 130 digits and have their own random numbers, derivatives and solver.
Of the record it reads the ID, the family and the digest of the points, never a reference value. The
points have to come out the same to the last digit, otherwise the two did not solve the same problem
and the script fails.

The result is an `oracle-result/v1` file with the oracle's own reference values by digest of the
record. `fid-rdl-make candidate` compares them. Standard library only. Licence: Apache-2.0.
"""

import argparse
import hashlib
import importlib.util
import json
import re
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

GEN = Path(__file__).resolve().parents[2] / "fixtures" / "rdl" / "gen"
ORACLE_ID = "rdl-oracle.null-space-decimal"
# The code of the oracle. Its version is the digest of it, so results of other code are not taken.
ORACLE_CODE = [Path(__file__).resolve()] + [GEN / name / "make_fixtures.py" for name in ("lsnull", "geom", "stress")]
ID = re.compile(r"rdl:G/(?P<aim>[a-z0-9_.]+)/seed(?P<seed>[0-9]+)(?:-(?P<tag>[a-z0-9_-]+))?/(?P<number>[0-9]{4})")
# <version of the tool>+<family>.v<version of the family>.p<bits>.d<digits>
VERSION = re.compile(r"[^+]+\+(?P<family>ls\.[a-z.]+)\.v1\.p[0-9]+\.d[0-9]+")


class CrossCheckError(Exception):
    """The draft cannot be cross-checked."""


def oracle_version():
    digests = "".join(hashlib.sha256(path.read_bytes()).hexdigest() for path in ORACLE_CODE)
    return hashlib.sha256(digests.encode("ascii")).hexdigest()[:32]


def load(name):
    spec = importlib.util.spec_from_file_location(f"rdl_oracle_{name}", GEN / name / "make_fixtures.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def build(family, seed, tag, index):
    """The oracle's case `index` (from 0) of a family at the grid point `tag`."""
    for name in ("lsnull", "geom", "stress"):
        oracle = load(name)
        oracle.SEED = seed
        if name == "lsnull":
            if family in oracle.FAMILIES and tag is None:
                return oracle.build_case(family, index)
        elif name == "geom":
            for fam, base, ordinal, key, prefix, grid in oracle.FAMILIES:
                for g, value in enumerate(grid):
                    if fam == family and prefix + value.replace(".", "p") == tag:
                        return oracle.build_case(fam, base, ordinal, key, prefix, g, value, index)
        else:
            for fam, base, ordinal, grid, _ in oracle.FAMILIES:
                for g, (rel, k) in enumerate(grid):
                    if fam == family and oracle.tag(rel, k) == tag:
                        return oracle.build_case(fam, base, ordinal, g, rel, k, index)
    raise CrossCheckError(f"no oracle for {family} at {tag}")


def what_to_build(path):
    """Digest, ID, digest of the points and arguments of `build` for a record file."""
    data = path.read_bytes()
    digest = hashlib.sha256(data).hexdigest()
    if path.name != f"{digest}.json":
        raise CrossCheckError(f"{path.name}: its name is not its digest")
    try:
        record = json.loads(data)
        found, version = ID.fullmatch(record["id"]), VERSION.fullmatch(record["generator"]["version"])
        one_input = len(record["inputs"]) == 1
    except (KeyError, TypeError, ValueError):
        found = version = one_input = None
    if not found or not version or not one_input:
        raise CrossCheckError(f"{path.name}: not a record of the null-space families")
    args = (version["family"], int(found["seed"]), found["tag"], int(found["number"]) - 1)
    return "sha256:" + digest, record["id"], record["inputs"][0]["digest"], args


def check(path):
    digest, rid, points, args = what_to_build(path)
    try:
        case = build(*args)
    except RuntimeError as e:
        raise CrossCheckError(f"{rid}: {e}") from e
    if case["id"] != rid:
        raise CrossCheckError(f"{rid}: the oracle made {case['id']}")
    if case["points_digest"] != points:
        raise CrossCheckError(f"{rid}: the points of the oracle are different")
    return digest, case["outputs"]


def cross_check(draft, jobs=1):
    paths = sorted((Path(draft) / "records").glob("*.json"))
    if not paths:
        raise CrossCheckError(f"{draft}: no records")
    if jobs == 1:
        entries = dict(map(check, paths))
    else:
        with ProcessPoolExecutor(jobs) as pool:
            entries = dict(pool.map(check, paths))
    doc = {"schema": "oracle-result/v1", "oracle_id": ORACLE_ID, "oracle_version": oracle_version(),
           "entries": entries}
    return (json.dumps(doc, sort_keys=True, separators=(",", ":")) + "\n").encode("ascii")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("draft")
    parser.add_argument("--out", required=True)
    parser.add_argument("--jobs", type=int, default=1)
    args = parser.parse_args(argv)
    try:
        data = cross_check(args.draft, max(args.jobs, 1))
        Path(args.out).write_bytes(data)
    except (CrossCheckError, OSError) as e:
        print(f"cross_check: {e}", file=sys.stderr)
        return 1
    print(f"{len(json.loads(data)['entries'])} records made again by {ORACLE_ID}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
