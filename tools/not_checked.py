#!/usr/bin/env python3
"""Names the tests that passed without checking what they are there for.

Some tests return early where the machine lacks something: a graphics adapter, IPv6, a tool. They say so in their
output, which cargo and nextest hide when a test passes, and count as passed. This reads what nextest wrote
(`.config/nextest.toml`, profile `ci`) and lists them. One that is not in `ci/not-checked.txt` for this system is an
error. It sees only what a test says: one that returns without a word cannot be told from one that checked.

Usage:
    python3 tools/not_checked.py --system linux|macos|windows [--junit FILE] [--allowed FILE] [--summary FILE]

Exit 0: only known ones; 1: others; 2: the files cannot be read.
"""

from __future__ import annotations

import argparse
import re
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SYSTEMS = ("linux", "macos", "windows")
# What the tests say. New ones say "skipped: <why>" or use fid_render_oracle::gate::unchecked.
SAID = re.compile(
    r"^(\[\S+\] |\S+: )?skipp(ed|ing)\b|: skipp(ed|ing)$|check skipped|\bnot checked\b|nothing drawn|adapter unavailable|unavailable adapter",
    re.IGNORECASE,
)


class Bad(Exception):
    pass


def read_allowed(text: str, system: str) -> dict[tuple[str, str], str]:
    """The lines `<systems> | <test binary> | <test> | <why>` for one system."""
    allowed: dict[tuple[str, str], str] = {}
    before = ""
    for n, line in enumerate(text.splitlines(), 1):
        if not line or line.startswith("#"):
            continue
        parts = [p.strip() for p in line.split(" | ")]
        if len(parts) != 4 or not all(parts):
            raise Bad(f"line {n}: not `<systems> | <test binary> | <test> | <why>`")
        systems, binary, test, why = parts
        if not all(s in SYSTEMS for s in systems.split(",")):
            raise Bad(f"line {n}: {systems}: a system is one of {', '.join(SYSTEMS)}")
        key = f"{binary} | {test} | {systems}"
        if key <= before:
            raise Bad(f"line {n}: not sorted by test, or twice")
        before = key
        if system in systems.split(","):
            if (binary, test) in allowed:
                raise Bad(f"line {n}: {test} twice for {system}")
            allowed[(binary, test)] = why
    return allowed


def read_junit(data: bytes) -> tuple[int, set[tuple[str, str]], dict[tuple[str, str], str]]:
    """How many tests passed, which, and which of them said that they did not check something."""
    try:
        root = ET.fromstring(data)
    except ET.ParseError as e:
        raise Bad(f"not a JUnit file: {e}") from e
    passed: set[tuple[str, str]] = set()
    said: dict[tuple[str, str], str] = {}
    for suite in root.iter("testsuite"):
        for case in suite.iter("testcase"):
            if any(case.find(tag) is not None for tag in ("failure", "error", "skipped")):
                continue
            key = (suite.get("name", ""), case.get("name", ""))
            passed.add(key)
            for tag in ("system-err", "system-out"):
                for line in (case.findtext(tag) or "").splitlines():
                    if key not in said and SAID.search(line.strip()):
                        said[key] = line.strip()
    if not passed:
        raise Bad("no test passed")
    return len(passed), passed, said


def report(system: str, junit: bytes, allowed_text: str) -> tuple[str, bool]:
    """The text for people, and whether every one is known."""
    allowed = read_allowed(allowed_text, system)
    count, passed, said = read_junit(junit)
    new = sorted(k for k in said if k not in allowed)
    known = sorted(k for k in said if k in allowed)
    checked = sorted(k for k in allowed if k in passed and k not in said)
    out = [f"### Not checked on {system}", "", f"{count} tests passed, {len(said)} of them without checking something.", ""]
    for title, keys in (("Not in ci/not-checked.txt", new), ("Known", known)):
        if keys:
            out.append(f"{title}:")
            out += [f"- `{b}` `{t}`: {said[(b, t)][:300]}" for b, t in keys]
            out.append("")
    if checked:
        out.append("In ci/not-checked.txt, but this time they had nothing to say; take the line out if that stays so:")
        out += [f"- `{b}` `{t}`" for b, t in checked]
        out.append("")
    if new:
        out.append("Give the machine what the test needs. Only if it cannot have that, add a line with the reason.")
    return "\n".join(out).rstrip() + "\n", not new


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--system", required=True, choices=SYSTEMS)
    ap.add_argument("--junit", type=Path, default=ROOT / "target/nextest/ci/junit.xml")
    ap.add_argument("--allowed", type=Path, default=ROOT / "ci/not-checked.txt")
    ap.add_argument("--summary", type=Path, help="also written there, such as $GITHUB_STEP_SUMMARY")
    args = ap.parse_args(argv)
    try:
        text, ok = report(args.system, args.junit.read_bytes(), args.allowed.read_text(encoding="utf-8"))
    except (Bad, OSError) as e:
        print(f"not_checked: {e}", file=sys.stderr)
        return 2
    sys.stdout.buffer.write(text.encode("utf-8"))
    if args.summary:
        with args.summary.open("a", encoding="utf-8") as f:
            f.write(text)
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
