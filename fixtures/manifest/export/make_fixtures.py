#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""ECO.APPS.MANIFEST.EXPORT reference. Run with Python 3.11+ and --check to verify."""

import argparse
import hashlib
import json
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent
SHARED = ROOT.parent


def canonical(value):
    # All keys are ASCII. Only small integers occur, so this is RFC 8785 here.
    return json.dumps(value, ensure_ascii=False, sort_keys=True,
                      allow_nan=False, separators=(",", ":")).encode("utf-8")


def digest(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def entry(app_id, raw, commands):
    if raw is None:
        return {"id": app_id, "manifest": False}
    manifest = tomllib.loads(raw.decode("utf-8"))
    assert manifest["id"] == app_id
    enabled = [
        {"id": f"{c['id']}@{c['major']}", "definition_digest": c["definition_digest"],
         "side_effect": c["side_effect"]}
        for c in commands if c["id"].split(".")[0] in manifest["namespaces"]
    ]
    return {
        "id": app_id,
        "manifest": True,
        "status": manifest["status"],
        "status_scope": manifest.get("status_scope"),
        "known_gaps": manifest["known_gaps"],
        "namespaces": sorted(manifest["namespaces"]),
        "commands": sorted(enabled, key=lambda c: c["id"]),
        "branding_placeholder": manifest["branding"]["internal"],
    }


def fixtures():
    # Reuse the schema fixtures. The registry sorts majors numerically, while
    # the export orders the full ID strings (e.g. @10 precedes @2).
    files = {name: (SHARED / name).read_bytes() for name in (
        "apps.toml", "layouts.json", "panels.json", "settings.json", "templates.json"
    )}
    registry = json.loads((SHARED / "registry-manifest.json").read_bytes())
    registry["commands"].extend(json.loads((SHARED / "registry-majors.json").read_bytes())["commands"])
    registry["commands"].sort(key=lambda c: (c["id"], c["major"]))
    files["registry-manifest.json"] = canonical(registry)

    manifests = {p.stem: p.read_bytes() for p in (ROOT / "manifests").glob("*.toml")}
    assert set(manifests) == {"inspect", "report"}
    apps = tomllib.loads(files["apps.toml"].decode("utf-8"))["app"]
    version = tomllib.loads((ROOT.parents[2] / "Cargo.toml").read_text("utf-8"))["workspace"]["package"]["version"]
    files["apps-status.json"] = canonical({
        "header": {
            "generator": "fid-app-manifest export-status",
            "version": version,
            "inputs": {
                "apps_toml": digest(files["apps.toml"]),
                "registry_manifest": digest(files["registry-manifest.json"]),
                "manifests": {name: digest(data) for name, data in manifests.items()},
            },
        },
        "apps": [entry(app, manifests.get(app), registry["commands"])
                 for app in sorted(a["id"] for a in apps)],
    })
    return files


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="fail on drift without writing")
    args = parser.parse_args()
    for name, data in fixtures().items():
        path = ROOT / name
        if args.check:
            if not path.is_file() or path.read_bytes() != data:
                raise SystemExit(f"stale fixture: {name}")
        else:
            path.write_bytes(data)


if __name__ == "__main__":
    main()
