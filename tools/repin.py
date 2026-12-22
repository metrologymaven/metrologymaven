#!/usr/bin/env python3
"""Renews digests that tests have pinned, from the output of a failed test run.

    cargo test --no-fail-fast -p <crate> ... > run.txt 2>&1
    python3 tools/repin.py run.txt          # shows what it would change
    python3 tools/repin.py run.txt --write

A pinned digest says that the result is the same as before, not that it is right. Use this only for a change of
the results that is wanted (such as D-098), after the tests against reference data pass again, and look at the
difference before committing it. A failure that is no difference of two digests is listed under HAND.
"""

import re
import sys

DIGEST = r"(?:sha256:)?\b[0-9a-f]{64}\b"


def main() -> int:
    args = [a for a in sys.argv[1:] if a != "--write"]
    if len(args) != 1:
        print(__doc__)
        return 2
    with open(args[0], encoding="utf-8", errors="replace") as f:
        run = f.read()
    for block in re.split(r"\nthread '", run)[1:]:
        head = re.match(r"([^']*)' \(\d+\) panicked at (\S+?):\d+:\d+:", block)
        if not head:
            continue
        test, path = head[1], head[2]
        sides = [re.search(rf"\n\s*{side}: (.*)", block) for side in ("left", "right")]
        found = [re.findall(DIGEST, s[1]) if s else [] for s in sides]
        if not found[0] or len(found[0]) != len(found[1]):
            print(f"HAND  {path}  {test}")
            continue
        with open(path, encoding="utf-8", newline="") as f:
            text = f.read()
        for pair in zip(*found):
            # The one in the source is the old one.
            old = [d for d in pair if d in text]
            if pair[0] == pair[1] or len(old) != 1:
                continue
            new = pair[0] if old[0] == pair[1] else pair[1]
            print(f"      {path}  {test}  {old[0][-8:]} -> {new[-8:]}")
            text = text.replace(old[0], new)
        if "--write" in sys.argv:
            with open(path, "w", encoding="utf-8", newline="") as f:
                f.write(text)
    return 0


if __name__ == "__main__":
    sys.exit(main())
