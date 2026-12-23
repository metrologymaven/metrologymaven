#!/usr/bin/env python3
"""Runs the slow tests of ci/ignored-tests.txt, those marked `weekly`, one after the other in a release build.

One that hangs, fails, or needs what this machine lacks does not hide the others: each has its own time, and all that
went wrong stands at the end. A test that says it could not check anything (tools/not_checked.py) counts as failed.

Usage:
    python3 tools/slow_tests.py [--only TEXT] [--minutes N] [--summary FILE] [--list]
"""

from __future__ import annotations

import argparse
import os
import re
import signal
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from not_checked import SAID  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
FILE = re.compile(r"^crates/([^/]+)/(?:tests/([^/]+)\.rs|src/.+\.rs)$")


def weekly(text: str) -> list[tuple[str, str]]:
    """The file and the name of every weekly test."""
    out = []
    for line in text.splitlines():
        if line.startswith("weekly | "):
            _, file, test, _ = (p.strip() for p in line.split(" | "))
            if not FILE.match(file):
                raise ValueError(f"{file}: neither a file in tests/ nor one in src/")
            out.append((file, test))
    return out


def command(file: str, test: str) -> list[str]:
    crate, target = FILE.match(file).groups()
    where = ["--test", target] if target else ["--lib"]
    # In a file of tests the name is the whole name; in src the modules stand before it. Some are ignored only
    # without optimisation, so not --ignored.
    name = [test, "--exact"] if target else [f"::{test}"]
    return ["cargo", "test", "--release", "--locked", "-p", crate, *where, "--", *name, "--include-ignored", "--nocapture"]


def judge(code: int | None, output: str) -> str:
    """Empty when exactly one test ran, checked something and passed; else what is wrong."""
    if code is None:
        return "no end within its time"
    if code != 0:
        return f"failed, exit code {code}"
    said = next((l.strip() for l in output.splitlines() if SAID.search(re.sub(r"^test .* \.\.\. ", "", l).strip())), None)
    if said:
        return f"checked nothing: {said}"
    if not re.search(r"^test result: ok\. 1 passed; 0 failed;", output, re.MULTILINE):
        return "not exactly one test ran"
    return ""


def run(args: list[str], seconds: float) -> tuple[int | None, str]:
    p = subprocess.Popen(args, cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, start_new_session=True)
    try:
        out, _ = p.communicate(timeout=seconds)
        return p.returncode, out.decode("utf-8", "replace")
    except subprocess.TimeoutExpired:
        # cargo and what it started.
        os.killpg(p.pid, signal.SIGKILL)
        out, _ = p.communicate()
        return None, out.decode("utf-8", "replace")


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--only", default="", help="only those with this text in the file or the name")
    ap.add_argument("--minutes", type=float, default=30, help="for each test, without its build")
    ap.add_argument("--summary", type=Path, help="the table is also written there, such as $GITHUB_STEP_SUMMARY")
    ap.add_argument("--list", action="store_true", help="only name them")
    args = ap.parse_args(argv)
    tests = [t for t in weekly((ROOT / "ci/ignored-tests.txt").read_text(encoding="utf-8")) if args.only in " ".join(t)]
    if not tests:
        print("slow_tests: no test", file=sys.stderr)
        return 2
    wrong = 0

    def tell(line: str) -> None:
        # At once, so that it stands there also when the job runs out of time.
        if args.summary:
            with args.summary.open("a", encoding="utf-8") as f:
                f.write(line + "\n")

    if not args.list:
        tell("### Slow tests\n\n| Test | Seconds | Result |\n|---|---|---|")
    for file, test in tests:
        cmd = command(file, test)
        if args.list:
            print(" ".join(cmd))
            continue
        print(f"::group::{file} {test}", flush=True)
        code, output = run([*cmd[: cmd.index("--")], "--no-run"], 3600)
        took = 0.0
        if code == 0:
            start = time.monotonic()
            code, output = run(cmd, args.minutes * 60)
            took = time.monotonic() - start
            bad = judge(code, output)
        else:
            bad = "not built"
        print(output)
        print("::endgroup::")
        print(f"{file} {test}: {bad or 'passed'}, {took:.0f} s", flush=True)
        tell(f"| `{file}` `{test}` | {took:.0f} | {bad or 'passed'} |")
        wrong += bool(bad)
    if args.list:
        return 0
    text = f"{len(tests) - wrong} of {len(tests)} slow tests passed"
    print(text)
    tell(f"\n{text}")
    return 1 if wrong else 0


if __name__ == "__main__":
    sys.exit(main())
