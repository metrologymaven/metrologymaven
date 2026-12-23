"""Independent ECO.REL.PKG.PLAN AC-1 plan and successful build results (CC-BY-4.0).

The two platforms and three packages are hand-labelled for the basic fixture.
The products are ASCII strings and booleans, so sorted compact JSON is canonical.
Run with --check to compare bytes without writing anything.
"""

import argparse
import hashlib
import json
from pathlib import Path

HERE = Path(__file__).resolve().parent / "basic"
PLATFORMS = [
    ("ubuntu", "aarch64", "tier2", "aarch64-unknown-linux-gnu", "tar.gz"),
    ("windows", "x86_64", "tier1", "x86_64-pc-windows-msvc", "msi"),
]
PACKAGES = [("fid", "cli", "fid"), ("fid-verify", "verify", "fid-verify"), ("report", "app", "fid-app-report")]


def fixtures():
    artefacts = []
    for os, arch, tier, target, ext in PLATFORMS:
        for package, kind, binary in PACKAGES:
            key = {"os": os, "arch": arch, "package": package}
            name = f"metrologymaven-{package}-0.0.1-{os}-{arch}.{ext}"
            artefacts.append({
                **key,
                "kind": kind,
                "tier": tier,
                "target": target,
                "file_name": name,
                "contents": [binary],
                "assets": ["licences", "docs"],
            })
            beside = {"ubuntu": ["deb", "rpm"], "windows": [] if kind == "app" else ["zip"]}[os]
            files = {}
            for made in [name, *(name.removesuffix(ext) + other for other in beside)]:
                content = f"{made}: no package, only its bytes count\n".encode("ascii")
                yield f"packages/{made}", content
                files[made] = "sha256:" + hashlib.sha256(content).hexdigest()
            yield f"results/{os}-{arch}-{package}.json", {
                **key, "files": files, "status": "success", "version": "0.0.1"}
    yield "expected-plan.json", {"version": "0.0.1", "branding_placeholder": False, "artefacts": artefacts}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    for name, value in fixtures():
        path = HERE / name
        expected = value
        if not isinstance(value, bytes):
            expected = json.dumps(value, sort_keys=True, separators=(",", ":")).encode("ascii")
        if args.check:
            if not path.is_file() or path.read_bytes() != expected:
                raise SystemExit(f"package fixture mismatch in {name}")
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(expected)


if __name__ == "__main__":
    main()
