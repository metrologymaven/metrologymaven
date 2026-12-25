#!/usr/bin/env python3
"""Fixtures of spec node QUAL.THREAT.REVIEW: two registers, the reviews about them and a list of
maintainers.

The lists of the expected records are worked out here and not by the Rust code. `--check` compares
the files with what this script makes. Everything is synthetic. Standard library only.
"""

import hashlib
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
# Four of the ten areas, in the order of the register's page.
AREAS = ["mcp", "file_cad_import", "motion_approval", "signing_keys"]
ISSUE = "https://github.com/metrologymaven/metrologymaven/issues/7"


def threat(n, area, vector, residual="low", owner="team a", issue=None):
    node = f"SYN.N{n:02}"
    lines = [
        "[[threat]]",
        f'id = "TM-{n:03}"',
        f'area = "{area}"',
        f'boundary = "Outside {n} to inside {n}"',
        f'vector = "{vector}"',
        f'residual = "{residual}"',
        f'owner = "{owner}"',
        *([f'issue = "{issue}"'] if issue else []),
        "",
        "[[threat.controls]]",
        f'text = "Control {n}."',
        f'node = "{node}"',
        f'requirements = ["REQ-{node}-001"]',
    ]
    return "\n".join(lines) + "\n"


def register(threats):
    return 'schema = "qual-threat-register/1"\n\n' + "\n".join(threats)


KEPT = threat(1, "mcp", "Somebody does thing 1.")
BEFORE = register(
    [
        KEPT,
        threat(2, "mcp", "Somebody does thing 2."),
        threat(3, "file_cad_import", "Somebody does thing 3."),
        threat(5, "signing_keys", "Somebody does thing 5."),
    ]
)
# TM-002 moved to another area, TM-003 closed, TM-004 new. TM-005 has another owner and an issue, which
# is no change of the threat. The order in the file does not matter either.
AFTER = register(
    [
        threat(5, "signing_keys", "Somebody does thing 5.", owner="team b", issue=ISSUE),
        threat(4, "motion_approval", "Somebody does thing 4.", residual="medium"),
        threat(2, "motion_approval", "Somebody does thing 2."),
        KEPT,
    ]
)


def sha(content):
    return "sha256:" + hashlib.sha256(content.encode()).hexdigest()


def review(minor, register_, areas, added, changed, closed, previous=None, reviewer="", author="", notes=""):
    def names(items):
        return "[" + ", ".join(f'"{i}"' for i in items) + "]"

    lines = [
        'schema = "qual-threat-review/1"',
        f'minor = "{minor}"',
        f'reviewer = "{reviewer}"',
        f'pr_author = "{author}"',
        f'register_sha256 = "{sha(register_)}"',
        f"changed_areas = {names(a for a in AREAS if a in areas)}",
        f"added = {names(sorted(added))}",
        f"changed = {names(sorted(changed))}",
        f"closed = {names(sorted(closed))}",
        f'notes = "{notes}"',
    ]
    if previous:
        lines += ["", "[previous]", f'minor = "{previous[0]}"', f'register_sha256 = "{sha(previous[1])}"']
    return "\n".join(lines) + "\n"


def outputs():
    first = ("1.3", BEFORE, ["mcp", "file_cad_import", "signing_keys"], ["TM-001", "TM-002", "TM-003", "TM-005"], [], [])
    second = ("1.4", AFTER, ["mcp", "file_cad_import", "motion_approval"], ["TM-004"], ["TM-002"], ["TM-003"])
    before = ("1.3", BEFORE)
    done = {"reviewer": "bob", "author": "alice", "notes": "Synthetic review."}
    return {
        "ok/register-1.3.toml": BEFORE,
        "ok/register.toml": AFTER,
        "ok/maintainers.txt": "# Invented accounts.\nalice\nbob\n",
        "ok/expected-1.3.toml": review(*first),
        "ok/expected-1.4.toml": review(*second, before),
        "ok/reviews/1.3.toml": review(*first, **done),
        "ok/reviews/1.4.toml": review(*second, before, **done),
    }


def main():
    check = sys.argv[1:] == ["--check"]
    if sys.argv[1:] and not check:
        sys.exit(__doc__)
    out = outputs()
    there = {p.relative_to(HERE).as_posix() for p in HERE.rglob("*") if p.is_file()} - {"make_fixtures.py"}
    stale = sorted(there - set(out))
    for name, content in out.items():
        path = HERE / name
        if check:
            if not path.is_file() or path.read_bytes() != content.encode():
                stale.append(name)
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(content.encode())
    if stale:
        sys.exit("\n".join(f"threat/review: {name} is stale" for name in stale))
    print(f"threat/review: {len(out)} files up to date")


if __name__ == "__main__":
    main()
