#!/usr/bin/env python3
"""Fixtures of QUAL.SBOM.COMPLETE (CC-BY-4.0 project data), all synthetic.

A release candidate with two artefacts: package plan, Cargo.lock, trimmed `cargo metadata` output,
native components and SPDX 2.3 documents, written here from one component table and not by
`rel sbom`. ok/ is complete; missing-crate/, missing-native/, no-purl/ and extra-sbom/ each have one
fault. ok/expected.json is the report of ok/.

Usage: python fixtures/qual/sbom/complete/make_fixtures.py [--check]
"""

import hashlib
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
REG = "registry+https://github.com/rust-lang/crates.io-index"
sha = lambda s: hashlib.sha256(s.encode()).hexdigest()  # noqa: E731

# name -> (version, from the registry, kind, normal and build dependencies)
CRATES = {
    "app": ("0.1.0", False, "bin", ["engine", "macros"], ["builder"]),
    "checker": ("0.1.0", False, "bin", ["engine"], []),
    "engine": ("0.1.0", False, "lib", ["numbers"], []),
    "numbers": ("2.3.4", True, "lib", [], []),
    "macros": ("1.0.0", True, "proc-macro", ["tokens"], []),
    "tokens": ("1.5.0", True, "lib", [], []),
    "builder": ("0.9.1", True, "lib", [], []),
}
ARTEFACTS = {
    "app-1.4.0-linux.tar.gz": ("app", ["app", "engine", "numbers", "macros", "tokens", "builder"], True),
    "checker-1.4.0-linux.tar.gz": ("checker", ["checker", "engine", "numbers"], False),
}
FONT = {"name": "Fixture Sans", "version": "1.0", "source": "https://example.org/fixture-sans.ttf", "license": "OFL-1.1", "sha256": sha("font")}


def canon(v):
    return json.dumps(v, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()


def ident(name):
    version, registry = CRATES[name][:2]
    return f"{REG}#{name}@{version}" if registry else f"path+file:///ws/{name}#{version}"


def metadata():
    packages, nodes = [], []
    for name, (version, registry, kind, normal, build) in CRATES.items():
        packages.append({
            "id": ident(name), "name": name, "version": version, "source": REG if registry else None,
            "license": "MIT", "targets": [{"kind": [kind], "name": name}],
        })
        dep = lambda n, k: {"pkg": ident(n), "dep_kinds": [{"kind": k, "target": None}]}  # noqa: E731
        nodes.append({"id": ident(name), "deps": [dep(n, None) for n in normal] + [dep(n, "build") for n in build]})
    members = [ident(n) for n, c in CRATES.items() if not c[1]]
    return canon({"packages": packages, "workspace_members": members, "resolve": {"nodes": nodes}})


def lock():
    out = "version = 4\n"
    for name, (version, registry, *_) in sorted(CRATES.items()):
        out += f'\n[[package]]\nname = "{name}"\nversion = "{version}"\n'
        if registry:
            out += f'source = "{REG}"\nchecksum = "{sha(name)}"\n'
    return out.encode()


def package(ref, name, version, licence, purl, checksum=None, download="NOASSERTION"):
    p = {"SPDXID": ref, "name": name, "versionInfo": version, "downloadLocation": download, "licenseDeclared": licence, "filesAnalyzed": False}
    if purl:
        p["externalRefs"] = [{"referenceCategory": "PACKAGE-MANAGER", "referenceType": "purl", "referenceLocator": purl}]
    if checksum:
        p["checksums"] = [{"algorithm": "SHA256", "checksumValue": checksum}]
    return p


def spdx(artefact, drop=(), no_purl=(), note=""):
    _, crates, font = ARTEFACTS[artefact]
    packages = [package("SPDXRef-Artefact", artefact, "1.4.0", "NOASSERTION", None, sha(artefact))]
    for name in crates:
        version, registry = CRATES[name][:2]
        purl = f"pkg:cargo/{name}@{version}" + ("" if registry else "?repository_url=https://example.org/ws")
        packages.append(package(f"SPDXRef-{name}", name, version, "MIT", None if name in no_purl else purl, sha(name) if registry else None, f"https://crates.io/api/v1/crates/{name}/{version}/download" if registry else "NOASSERTION"))
    if font:
        packages.append(package("SPDXRef-Font", FONT["name"], FONT["version"], FONT["license"], "pkg:generic/Fixture%20Sans@1.0", FONT["sha256"], FONT["source"]))
    packages = [p for p in packages if p["name"] not in drop]
    return canon({
        "spdxVersion": "SPDX-2.3", "SPDXID": "SPDXRef-DOCUMENT", "name": artefact + note, "packages": packages,
        "relationships": [{"spdxElementId": "SPDXRef-DOCUMENT", "relationshipType": "DESCRIBES", "relatedSpdxElement": "SPDXRef-Artefact"}],
    })


def outputs():
    out = {}
    app, checker = ARTEFACTS
    cases = {
        "ok": {},
        "missing-crate": {"drop": ["tokens"]},
        "missing-native": {"drop": ["Fixture Sans"]},
        "no-purl": {"no_purl": ["numbers"]},
        "extra-sbom": {},
    }
    for case, fault in cases.items():
        plan = [{"file_name": a, "package": p, "target": "x86_64-unknown-linux-gnu", "contents": [p], "sha256": sha(a)} for a, (p, _, _) in ARTEFACTS.items()]
        if case == "missing-crate":
            plan.reverse()  # the order of the plan means nothing
        out[f"{case}/package-plan.json"] = canon({"version": "1.4.0", "artefacts": plan})
        out[f"{case}/Cargo.lock"] = lock()
        fields = "".join(f'{k} = "{v}"\n' for k, v in FONT.items())
        out[f"{case}/native-components.toml"] = f'[[component]]\n{fields}artefacts = ["app"]\n'.encode()
        for a in ARTEFACTS:
            out[f"{case}/cargo-metadata/{a}.json"] = metadata()
        out[f"{case}/sbom/{app}.spdx.json"] = spdx(app, **fault)
        out[f"{case}/sbom/{checker}.spdx.json"] = spdx(checker)
    out[f"extra-sbom/sbom/{app}-again.spdx.json"] = spdx(app, note=" again")
    rows = [
        {"artefact": a, "components": len(ARTEFACTS[a][1]) + ARTEFACTS[a][2], "failures": [], "sbom_sha256": "sha256:" + hashlib.sha256(spdx(a)).hexdigest()}
        for a in sorted(ARTEFACTS)
    ]
    out["ok/expected.json"] = canon({"schema": "qual-sbom-completeness/1", "release": "1.4.0", "artefacts": rows, "unplanned_sboms": []})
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
