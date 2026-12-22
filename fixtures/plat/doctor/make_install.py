#!/usr/bin/env python3
"""Install trees for PLAT.DOCTOR.HOSTCHK.INSTALL (CC-BY-4.0 project data).

Writes fixtures/plat/doctor/{install-ok,install-modified,install-nomanifest}/: a small install with
bin/, licences/ and platform/, and (except the last) its install-manifest.json as canonical JSON,
hashed here with hashlib, not by the Rust code. `install-modified` differs from `install-ok` in one
byte of bin/fid. The matrix and profiles are the fixture ones the doctor tests use.

Usage: python fixtures/plat/doctor/make_install.py [--check]
"""

import hashlib
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
PLAT = HERE.parent

FILES = {
    "bin/fid": b"#!/bin/sh\necho stub program of the install fixtures\n",
    "licences/LICENSE.md": b"Stub licence text of the install fixtures.\n",
    "platform/hw-profiles.toml": (PLAT / "hw" / "profiles-valid.toml").read_bytes(),
    "platform/support-matrix.toml": (PLAT / "matrix" / "valid.toml").read_bytes(),
}


def manifest():
    files = [
        {"relpath": p, "sha256": "sha256:" + hashlib.sha256(b).hexdigest(), "size": len(b)}
        for p, b in sorted(FILES.items())
    ]
    doc = {"arch": "x86_64", "files": files, "kind": "per_user", "os": "ubuntu", "release": "1.4.0", "schema_version": 1}
    return json.dumps(doc, sort_keys=True, separators=(",", ":")).encode()


def outputs():
    out = {}
    for tree in ["install-ok", "install-modified", "install-nomanifest"]:
        for path, data in FILES.items():
            if tree == "install-modified" and path == "bin/fid":
                data = data.replace(b"stub", b"Stub")
            out[HERE / tree / path] = data
        if tree != "install-nomanifest":
            out[HERE / tree / "install-manifest.json"] = manifest()
    return out


def main():
    bad = 0
    for path, data in outputs().items():
        if "--check" in sys.argv[1:]:
            if not path.is_file() or path.read_bytes() != data:
                print(f"{path.relative_to(HERE)}: differs", file=sys.stderr)
                bad += 1
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
