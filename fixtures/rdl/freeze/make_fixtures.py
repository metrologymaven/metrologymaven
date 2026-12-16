#!/usr/bin/env python3
"""Reference generator for the UNC.RDL.FREEZE.SET fixtures (CC-BY-4.0 project data).

The data sets are the synthetic records of `fixtures/rdl/format/` without the blind one, and one
more whose input is a real list of points. Writes, next to this script:

- sel_v0.txt         five dataset IDs, one per line;
- sel_shuffled.txt   the same five in another order, with a repeat, an empty line and CR LF;
- release/           the release directory: release.json, records/<hex>.json, inputs/<hex>;
- digests.txt        `suite_digest` and `members_digest` of the release.

Expected values follow the rules pinned in spec/unc/rdl/freeze/set/NODE.md (Design) and are
computed here without the Rust code: suite_digest is SHA-256 over the RFC 8785 JSON of
{members, name, schema}, members_digest over that of the members alone.

Stdlib only. Run:  python fixtures/rdl/freeze/make_fixtures.py [--check]
"""

import importlib.util
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
NAME = "rdl-release-0.0.0-fixture.1"
SCHEMA = "rdl-release/v1"

_spec = importlib.util.spec_from_file_location("rdl_format_fixtures", HERE.parent / "format" / "make_fixtures.py")
fmt = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(fmt)

POINTS = fmt.canon(
    {
        "format": "rdl-points/v1",
        "points": [["0", "0", "0"], ["0.01", "0", "0"], ["0.02", "0", "0"]],
        "unit": "m",
    }
).encode("utf-8")

LINE = {
    "schema": fmt.SCHEMA,
    "id": "rdl:G/fit.line3.ls/points/0001",
    "tier": "G",
    "aim": "fit.line3.ls",
    "inputs": [{"digest": fmt.sha(POINTS), "unit": "m", "role": "points"}],
    "reference": {"outputs": [fmt.out("rms", "length", 0.0, 0.0, "0")], "precision_digits": 50},
    "generator": {"id": "rdl.gen.by_hand", "version": "0.1.0", "seed": "0"},
    "cross_check": [{"oracle": "oracle.by_hand", "outcome": "agree", "max_deviation_hex": fmt.hx(0.0)}],
    "provenance": {"source": "three points on a line, written by hand"},
    "licence": "CC-BY-4.0",
    "visibility": "public",
}

BLOBS = [
    "x circle points", "g line points", "g circle points", "g circle weights",
    "o sphere points", "o sphere probe tilt", "o sphere probe azimuth",
]


def hex_of(digest):
    return digest.removeprefix("sha256:")


def files():
    records = [r for r in fmt.VALID.values() if r["tier"] != "B"] + [LINE]
    inputs = {fmt.sha(POINTS): POINTS}
    for name in BLOBS:
        inputs[fmt.blob(name)] = f"synthetic rdl fixture blob: {name}\n".encode("utf-8")
    named = {i["digest"] for r in records for i in r["inputs"]}
    assert named == set(inputs), "an input is missing or not used"

    out = {}
    members = []
    for r in records:
        text = fmt.canon(r)
        digest = fmt.sha(text)
        members.append({"digest": digest, "id": r["id"]})
        out[f"release/records/{hex_of(digest)}.json"] = text.encode("utf-8")
    for digest, data in inputs.items():
        out[f"release/inputs/{hex_of(digest)}"] = data
    members.sort(key=lambda m: m["id"].encode("ascii"))
    suite = fmt.sha(fmt.canon({"members": members, "name": NAME, "schema": SCHEMA}))
    release = {"schema": SCHEMA, "name": NAME, "members": members, "suite_digest": suite}
    out["release/release.json"] = fmt.canon(release).encode("utf-8")

    ids = [m["id"] for m in members]
    assert len(ids) == 5
    out["sel_v0.txt"] = "".join(i + "\n" for i in ids).encode("ascii")
    shuffled = [ids[3], ids[0], "", ids[4], ids[3], ids[2], ids[1]]
    out["sel_shuffled.txt"] = "\r\n".join(shuffled).encode("ascii")
    out["digests.txt"] = f"suite_digest {suite}\nmembers_digest {fmt.sha(fmt.canon(members))}\n".encode("ascii")
    return out


def main():
    want = files()
    have = {
        p.relative_to(HERE).as_posix()
        for p in HERE.rglob("*")
        if p.is_file() and p.name != "make_fixtures.py" and "__pycache__" not in p.parts
    }
    if "--check" in sys.argv[1:]:
        bad = sorted(have ^ set(want)) + [n for n in sorted(have & set(want)) if (HERE / n).read_bytes() != want[n]]
        if bad:
            print("differs: " + ", ".join(bad))
            return 1
        print(f"ok: {len(want)} files")
        return 0
    for name in have - set(want):
        (HERE / name).unlink()
    for name, data in want.items():
        path = HERE / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
    print(f"wrote {len(want)} files")
    return 0


if __name__ == "__main__":
    sys.exit(main())
