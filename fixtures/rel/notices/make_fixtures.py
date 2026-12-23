#!/usr/bin/env python3
"""Fixtures of the licence notices in the packages (ECO.REL.PKG, CC-BY-4.0 project data), all synthetic.

A trimmed `cargo metadata` output with the programs fid, fid-verify and report, and the sources of the
crates they need: `numbers` (a licence and a vendored part with its own), `same` (the licence text of
`numbers` with other line ends, and a notice), `bare` (no text), `macros` and `builder` (only run during
the build). `manifest_path` is relative to metadata.json, which real output never is.

Usage: python fixtures/rel/notices/make_fixtures.py [--check]
"""

import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
REG = "registry+https://github.com/rust-lang/crates.io-index"
# As long as a short real licence; a shorter file only points to one.
TEXT = "Copyright (c) 2020 The numbers authors\n\n" + "Permission is granted for the purposes of this fixture.\n" * 9

# name -> (version, licence, repository, kind, normal and build dependencies); licence None: the project's
CRATES = {
    "fid": ("0.1.0", None, None, "bin", ["numbers", "same", "bare", "macros"], ["builder"]),
    "fid-verify": ("0.1.0", None, None, "bin", ["numbers"], []),
    "report": ("0.1.0", None, None, "bin", ["numbers"], []),
    "numbers": ("2.3.4", "MIT", "https://example.org/numbers", "lib", [], []),
    "same": ("1.0.0", "MIT", None, "lib", [], []),
    "bare": ("0.1.0", "MIT OR Apache-2.0", "https://example.org/bare", "lib", [], []),
    "macros": ("1.0.0", "MIT", None, "proc-macro", [], []),
    "builder": ("0.9.1", "MIT", None, "lib", [], []),
}
FILES = {
    "numbers/LICENSE": TEXT,
    "numbers/vendored/licenses/part.txt": "Part of numbers by someone else\n",
    "numbers/src/license.rs": "// code, not a text\n",
    "same/LICENSE.md": TEXT.replace("\n", "\r\n"),
    "same/NOTICE": "same uses nothing else\n",
    "bare/README.md": "No licence text here.\n",
}


def ident(name):
    version, licence = CRATES[name][:2]
    return f"{REG}#{name}@{version}" if licence else f"path+file:///ws/{name}#{version}"


def outputs():
    packages, nodes = [], []
    dep = lambda n, k: {"pkg": ident(n), "dep_kinds": [{"kind": k, "target": None}]}  # noqa: E731
    for name, (version, licence, link, kind, normal, build) in CRATES.items():
        packages.append({
            "id": ident(name), "name": name, "version": version, "source": REG if licence else None,
            "license": licence or "MIT OR Apache-2.0", "license_file": None, "repository": link,
            "manifest_path": f"crates/{name}/Cargo.toml", "targets": [{"kind": [kind], "name": name}],
        })
        nodes.append({"id": ident(name), "deps": [dep(n, None) for n in normal] + [dep(n, "build") for n in build]})
    members = [ident(n) for n, c in CRATES.items() if not c[1]]
    doc = {"packages": packages, "workspace_members": members, "resolve": {"nodes": nodes}}
    out = {"metadata.json": json.dumps(doc, sort_keys=True, separators=(",", ":")).encode()}
    out.update({f"crates/{p}": t.encode() for p, t in FILES.items()})
    return out


def main():
    bad = 0
    for name, data in outputs().items():
        path = HERE / name
        if "--check" in sys.argv[1:]:
            if not path.is_file() or path.read_bytes() != data:
                print(f"{name}: differs", file=sys.stderr)
                bad += 1
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
