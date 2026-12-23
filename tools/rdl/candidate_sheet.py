#!/usr/bin/env python3
"""Writes the selection and the table of data sets of a candidate release of reference data.

    python tools/rdl/candidate_sheet.py data/rdl/candidate-0.1.0 [--check]

Reads `<dir>/release` and writes `<dir>/selection.txt` (the IDs to freeze, one a line) and
`<dir>/DATASETS.md`. It uses only the standard library and shares no code with the crates. It checks
every file against its digest itself, and stops at a data set that a first release must not have: one
that is blind, was not made by this project's generator, has another licence than CC-BY-4.0, or has no
cross-check or one that does not agree. `--check` writes nothing and fails if a file would change.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import struct
import sys
from pathlib import Path

GENERATOR = "fid-rdl-gen"
LICENCE = "CC-BY-4.0"
ORACLE = "rdl-oracle.null-space-decimal"
SHAPES = {
    "fit.circle3.ls": "circle in space",
    "fit.cone.ls": "cone",
    "fit.cylinder.ls": "cylinder",
    "fit.line3.ls": "line in space",
    "fit.plane.ls": "plane",
    "fit.sphere.ls": "sphere",
}


class Refused(Exception):
    """The candidate is not in order."""


def sha256(data: bytes) -> str:
    return "sha256:" + hashlib.sha256(data).hexdigest()


def canonical(value: object) -> bytes:
    """RFC 8785 of values that hold only objects, arrays and ASCII strings."""
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()


def number(text: str) -> float:
    return struct.unpack(">d", bytes.fromhex(text.removeprefix("0x")))[0]


def difficulty(case: str) -> str:
    """The grid point in the case part of an ID, in words."""
    _, _, tag = case.partition("-")
    if not tag:
        return "ordinary"
    if tag.startswith("cov"):
        return f"points on {tag[3:]}° only"
    if tag.startswith("ha"):
        return f"half-angle {tag[2:]}°"
    if tag.startswith("ld"):
        return f"length / diameter {tag[2:].replace('p', '.')}"
    if tag.startswith("rel"):
        return f"noise {tag[3:].replace('em', 'e-')} of the size"
    if tag.startswith("out"):
        return f"{tag[3:]} outlier(s)"
    raise Refused(f"unknown case {case}")


def row(member: dict, release: Path) -> dict:
    ident, digest = member["id"], member["digest"]
    data = (release / "records" / f"{digest.removeprefix('sha256:')}.json").read_bytes()
    record = json.loads(data)
    if sha256(data) != digest or record["id"] != ident:
        raise Refused(f"{ident}: the record is not the one the release names")
    if record["tier"] != "G" or not ident.startswith("rdl:G/"):
        raise Refused(f"{ident}: not a generated data set")
    if record["generator"]["id"] != GENERATOR:
        raise Refused(f"{ident}: not made by {GENERATOR}")
    if record["licence"] != LICENCE:
        raise Refused(f"{ident}: licence {record['licence']}")
    checks = record["cross_check"]
    if [(c["oracle"], c["outcome"]) for c in checks] != [(ORACLE, "agree")]:
        raise Refused(f"{ident}: the cross-check is not done or does not agree")
    for item in record["inputs"]:
        points = (release / "inputs" / item["digest"].removeprefix("sha256:")).read_bytes()
        if sha256(points) != item["digest"]:
            raise Refused(f"{ident}: the points are not those of the record")
    # The solution itself. The outputs `_shift` say how far it is from the one the case was built on.
    outputs = [o for o in record["reference"]["outputs"] if not o["name"].endswith("_shift")]
    return {
        "aim": record["aim"],
        "case": ident.split("/")[2],
        "id": ident,
        "version": record["generator"]["version"],
        "oracle": checks[0]["version"],
        "seed": record["generator"]["seed"],
        "digits": record["reference"]["precision_digits"],
        "deviation": number(checks[0]["max_deviation_hex"]),
        "uncertainty": max(number(o["test_uncertainty_hex"]) for o in outputs),
    }


def table(directory: Path) -> tuple[str, str]:
    release = json.loads((directory / "release" / "release.json").read_bytes())
    covered = {k: release[k] for k in ("members", "name", "schema")}
    if sha256(canonical(covered)) != release["suite_digest"]:
        raise Refused("the suite digest is not that of the release")
    rows = [row(member, directory / "release") for member in release["members"]]
    for key in ("seed", "oracle", "digits"):
        if len({r[key] for r in rows}) != 1:
            raise Refused(f"the data sets differ in {key}")
    lines = [
        f"# Data sets of `{release['name']}`",
        "",
        "Written by `tools/rdl/candidate_sheet.py`. Do not edit. What to look at is in [REVIEW.md](REVIEW.md).",
        "",
        f"Suite digest of the candidate: `{release['suite_digest']}`",
        "",
        "What is the same for all of them:",
        "",
        f"- **Origin:** made by this project's program `{GENERATOR}` with the seed {rows[0]['seed']}. No outside data.",
        f"- **Licence:** {LICENCE}.",
        f"- **Reference values:** computed with {rows[0]['digits']} digits.",
        f"- **Cross-check:** done, agrees. Second program `{ORACLE}`, version `{rows[0]['oracle']}`.",
        "",
        "The difference is the largest one between the two programs, in m, rad or without a unit. The uncertainty",
        "is the largest one that a reference value of the case has, mostly from rounding the points to a file.",
        "",
        "| Shape | What is hard about it | ID | Generator version | Difference | Uncertainty |",
        "|---|---|---|---|---|---|",
    ]
    for r in rows:
        lines.append(
            f"| {SHAPES[r['aim']]} | {difficulty(r['case'])} | `{r['id']}` | `{r['version']}` "
            f"| {r['deviation']:.0e} | {r['uncertainty']:.0e} |"
        )
    counts = {aim: sum(r["aim"] == aim for r in rows) for aim in SHAPES}
    lines += ["", f"{len(rows)} data sets: " + ", ".join(f"{n} {SHAPES[a]}" for a, n in counts.items()) + "."]
    return "".join(f"{r['id']}\n" for r in rows), "\n".join(lines) + "\n"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("directory", type=Path)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args(argv)
    try:
        selection, sheet = table(args.directory)
    except (Refused, OSError, KeyError, ValueError) as error:
        print(f"candidate_sheet: {error}", file=sys.stderr)
        return 1
    changed = []
    for name, text in (("selection.txt", selection), ("DATASETS.md", sheet)):
        path = args.directory / name
        if not path.is_file() or path.read_bytes() != text.encode():
            changed.append(name)
            if not args.check:
                path.write_bytes(text.encode())
    if args.check and changed:
        print(f"candidate_sheet: not up to date: {', '.join(changed)}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
