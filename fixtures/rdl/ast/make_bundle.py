#!/usr/bin/env python3
"""Packs `mini_release/` into the one file the program carries, `crates/fid-rdl/builtin/selftest.json`:
`{<path>: <text>}`.

`mini_release/` was made by the generator and the independent cross-check, in this order:

    fid-rdl-make draft --seed 7 --cases 4 --family ls.plane --family ls.sphere --family ls.cylinder --out <draft>
    tools/rdl/cross_check.py <draft> --out oracle.json
    fid-rdl-make candidate --seed 7 --cases 4 --family ls.plane --family ls.sphere --family ls.cylinder
        --oracle oracle.json --name rdl-release-0.0.0-candidate.1 --out mini_release

It is a candidate and no frozen release: only a human maintainer freezes one. CC-BY-4.0.
"""

import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
OUT = HERE.parents[2] / "crates/fid-rdl/builtin/selftest.json"


def main():
    root = HERE / "mini_release"
    files = {p.relative_to(root).as_posix(): p.read_text("utf-8") for p in sorted(root.rglob("*")) if p.is_file()}
    data = json.dumps(files, sort_keys=True, indent=0, ensure_ascii=False) + "\n"
    if "--check" in sys.argv[1:]:
        if not OUT.exists() or OUT.read_text("utf-8") != data:
            sys.exit("stale: selftest.json")
    else:
        OUT.write_text(data, "utf-8")


if __name__ == "__main__":
    main()
