#!/usr/bin/env python3
"""Fixtures of ECO.REL.PROC.CHANNEL (CC-BY-4.0 project data) and an independent reference.

Writes tag histories and issue exports for `rel promote-check`, six dummy artefacts with their
package plan and release facts for `rel manifest`, and feeds for `rel feed`. The expected manifest
and feeds are computed here (hashlib, json, datetime), not by the Rust code, and checked against
schemas/release-manifest.v1.json and schemas/channel-feed.v1.json.

Needs: pip install jsonschema
Usage: python fixtures/rel/channel/make_fixtures.py [--check]
"""

import datetime
import hashlib
import json
import sys
from pathlib import Path

from jsonschema import Draft202012Validator

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
C = "c" * 40
D = "d" * 40
DATE = "2026-12-01T09:00:00Z"
HOST = "https://releases.example/download/"


def canon(v):
    # Keys, texts and whole numbers only, so sorted compact JSON is RFC 8785.
    return json.dumps(v, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()


def pretty(v):
    return (json.dumps(v, indent=2) + "\n").encode()


def tag(name, commit, channel, at):
    return {"tag": name, "commit": commit, "channel": channel, "published_at": at}


def issue(number, state="open", labels=("release-blocker",), milestone="1.4.0"):
    return {"number": number, "state": state, "labels": list(labels), "milestone": milestone}


def promote():
    stable = tag("v1.4.0", C, "stable", DATE)
    first = tag("v1.4.0-beta.1", D, "beta", "2026-11-10T09:00:00Z")
    beta = lambda at, commit=C: tag("v1.4.0-beta.2", commit, "beta", at)  # noqa: E731
    week = "2026-11-23T09:00:00Z"  # 8 days before DATE
    quiet = [issue(7, state="closed"), issue(8, labels=["bug"]), issue(9, milestone="1.5.0")]
    return {
        "promote-ok": ([first, beta(week), stable], []),
        "promote-quiet": ([first, beta(week), stable], quiet),
        "promote-early": ([beta("2026-11-25T08:59:59Z"), stable], []),
        "promote-blocker": ([beta(week), stable], [issue(41)]),
        "promote-unassigned": ([beta(week), stable], [issue(42, milestone=None)]),
        "promote-loose": ([beta(week), stable], [issue(43, milestone="1.4"), issue(44, milestone="1.4.0 GA"), issue(45, milestone="v1.4.0")]),
        "promote-commit": ([first, beta(week, D), stable], []),
        "promote-no-beta": ([tag("v1.3.0-beta.1", C, "beta", week), stable], []),
    }


ARTEFACTS = {
    "metrologymaven-fid-1.4.0-ubuntu-x86_64.deb": ("package", "ubuntu", "x86_64", "tier1"),
    "metrologymaven-fid-1.4.0-ubuntu-x86_64.rpm": ("package", "ubuntu", "x86_64", "tier1"),
    "metrologymaven-fid-1.4.0-ubuntu-x86_64.tar.gz": ("package", "ubuntu", "x86_64", "tier1"),
    "metrologymaven-fid-1.4.0-ubuntu-x86_64.tar.gz.spdx.json": ("sbom", None, None, None),
    "metrologymaven-fid-1.4.0-windows-x86_64.msi": ("package", "windows", "x86_64", "tier1"),
    "metrologymaven-fid-1.4.0-windows-x86_64.zip": ("package", "windows", "x86_64", "tier1"),
}
FACTS = {
    "version": "1.4.0",
    "channel": "stable",
    "commit": C,
    "date": DATE,
    "apps": [{"id": "report", "status": "beta"}],
    "notes_url": "https://metrologymaven.example/releases/1.4.0",
    "download_url": "https://metrologymaven.example/download",
    "advisories": ["MM-2026-0002", "MM-2026-0001"],
}
VENUES = """# Synthetic venues of the ECO.REL.PROC.CHANNEL tests.

[[venue]]
id = "mirror"
kind = "mirror"
url_prefix = "https://mirror.example/"
eu_distribution = false
channels = ["stable"]

[[venue]]
id = "releases"
kind = "release_host"
url_prefix = "https://releases.example/download/"
eu_distribution = true
channels = ["nightly", "beta", "stable", "lts"]

[[venue]]
id = "tests-only"
kind = "store"
url_prefix = "https://tests.example/"
eu_distribution = false
channels = ["nightly"]
"""
LTS = """# Synthetic LTS lines of the ECO.REL.PROC.CHANNEL tests.
[policy]
min_window_months = 24

[[line]]
line = "1.0"
branch = "lts/1.0"
start = "2024-01-01"
end = "2026-01-31"
status = "ended"

[[line]]
line = "1.1"
branch = "lts/1.1"
start = "2024-06-01"
end = "2026-11-30"
status = "supported"

[[line]]
line = "1.2"
branch = "lts/1.2"
start = "2026-06-30"
end = "2028-06-30"
status = "supported"
"""


def dummy(name):
    return f"dummy artefact {name}\n".encode()


def manifest(facts=FACTS, files=ARTEFACTS, venues=("mirror", "releases")):
    rows = []
    for name, (kind, os_, arch, tier) in files.items():
        data = dummy(name)
        rows.append(
            {
                "name": name, "kind": kind, "os": os_, "arch": arch, "tier": tier,
                "url": f"{HOST}v{facts['version']}/{name}",
                "size": len(data), "sha256": hashlib.sha256(data).hexdigest(),
                "signing_key": "nightly" if facts["channel"] == "nightly" else "release",
            }
        )
    all_venues = {
        "mirror": {"id": "mirror", "kind": "mirror", "url_prefix": "https://mirror.example/"},
        "releases": {"id": "releases", "kind": "release_host", "url_prefix": HOST},
    }
    out = dict(facts, schema_version=1, artefacts=sorted(rows, key=lambda r: r["name"].encode()))
    out["advisories"] = sorted(facts["advisories"])
    out["venues"] = [all_venues[v] for v in venues]
    return out


def latest(m):
    out = {k: m[k] for k in ["version", "date", "notes_url", "download_url", "advisories"]}
    keep = ["name", "os", "arch", "url", "size", "sha256"]
    out["artefacts"] = [{k: a[k] for k in keep} for a in m["artefacts"] if a["kind"] == "package"]
    return out


def feed(m, sequence, days=365, lines=None, published=None):
    published = published or m["date"]
    at = datetime.datetime.strptime(published, "%Y-%m-%dT%H:%M:%SZ")
    out = {
        "schema_version": 1, "channel": m["channel"], "sequence": sequence, "published_at": published,
        "signing_key": "nightly" if m["channel"] == "nightly" else "release",
        "expires_at": (at + datetime.timedelta(days=days)).strftime("%Y-%m-%dT%H:%M:%SZ"),
    }
    if lines is None:
        out["latest"] = latest(m)
    else:
        out["lines"] = [{"line": k, "latest": v} for k, v in lines]
    return out


def outputs():
    out = {}
    for name, (history, issues) in promote().items():
        out[f"{name}/history.json"] = pretty(history)
        out[f"{name}/issues.json"] = pretty(issues)
    for name in ARTEFACTS:
        out[f"artefacts/{name}"] = dummy(name)
    primary = [n for n in ARTEFACTS if n.endswith((".msi", "64.tar.gz"))]
    plan = {"version": "1.4.0", "artefacts": [
        {"file_name": n, "kind": "cli", "os": ARTEFACTS[n][1], "arch": ARTEFACTS[n][2], "tier": ARTEFACTS[n][3]} for n in primary]}
    out["package-plan.json"] = pretty(plan)
    out["release.json"] = pretty(FACTS)
    out["release-beta.json"] = pretty(dict(FACTS, channel="beta", version="1.4.0-beta.2"))
    out["venues.toml"] = VENUES.encode()
    out["lts-lines.toml"] = LTS.encode()
    m = manifest()
    out["expected-manifest.json"] = canon(m)
    old = manifest(dict(FACTS, version="1.3.0", date="2026-10-01T09:00:00Z"), {})
    out["previous-stable.json"] = canon(feed(old, 12))
    out["expected-stable.json"] = canon(feed(m, 13))
    # The same release a year on: a renewed feed has a new life of its own.
    out["expected-renewed.json"] = canon(feed(m, 14, published="2027-11-20T09:00:00Z"))
    night = manifest(dict(FACTS, channel="nightly", version="1.5.0-nightly.20261201"), {}, ["releases"])
    night["artefacts"] = []
    out["manifest-nightly.json"] = canon(night)
    out["expected-nightly.json"] = canon(feed(night, 1, days=14))
    newer = manifest(dict(FACTS, version="1.5.0"), {})
    out["previous-newer.json"] = canon(feed(newer, 12))
    lts = lambda v, date=DATE: manifest(dict(FACTS, channel="lts", version=v, date=date), {}, ["releases"])  # noqa: E731
    out["manifest-lts.json"] = canon(lts("1.2.4"))
    out["manifest-lts-ended.json"] = canon(lts("1.1.9"))
    before = "2026-11-01T09:00:00Z"
    lines = [("1.0", latest(lts("1.0.9", before))), ("1.1", latest(lts("1.1.8", before))), ("1.2", latest(lts("1.2.3", before)))]
    out["previous-lts.json"] = canon(feed(lts("1.2.3", before), 4, lines=lines))
    out["expected-lts.json"] = canon(feed(lts("1.2.4"), 5, lines=[("1.2", latest(lts("1.2.4")))]))
    return out


def main():
    files = outputs()
    schemas = {}
    for name in ["release-manifest.v1", "channel-feed.v1"]:
        schema = json.loads((ROOT / "schemas" / f"{name}.json").read_text(encoding="utf-8"))
        Draft202012Validator.check_schema(schema)
        schemas[name] = Draft202012Validator(schema)
    for name, data in files.items():
        if name.startswith(("expected", "previous", "manifest")):
            kind = "release-manifest.v1" if "manifest" in name else "channel-feed.v1"
            errors = list(schemas[kind].iter_errors(json.loads(data)))
            if errors:
                sys.exit(f"{name}: {errors[0].message[:300]}")
    # The two kinds are told apart, and a feed without an expiry is refused.
    stable = json.loads(files["expected-stable.json"])
    assert list(schemas["release-manifest.v1"].iter_errors(stable))
    stable.pop("expires_at")
    assert list(schemas["channel-feed.v1"].iter_errors(stable))
    bad = 0
    for name, data in files.items():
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
