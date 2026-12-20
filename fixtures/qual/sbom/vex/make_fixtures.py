#!/usr/bin/env python3
"""Fixtures of spec node QUAL.SBOM.VEX: statements about invented vulnerabilities, a findings file,
and what `qual vex` has to write for them.

- statements.toml: one statement of each status, and one about a component that is not in the
  findings any more;
- findings.json: four findings;
- expected-affected.json: for the vulnerability process;
- expected-vex.json: the OpenVEX document of the invented release v1.4.0.

The expected files are made here from the page and the OpenVEX 0.2.0 specification, with Python's
own JSON writer, and held to the rules of that specification's JSON schema (`valid`). No Rust code
is run. All texts are ASCII.

  python fixtures/qual/sbom/vex/make_fixtures.py           # write
  python fixtures/qual/sbom/vex/make_fixtures.py --check   # fail if stale
"""

import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = "https://github.com/metrologymaven/metrologymaven"
TAG, RELEASED = "v1.4.0", "2027-03-02T08:00:00Z"
STATEMENTS = [
    {
        "vuln_id": "TEST-0003",
        "purl": "pkg:cargo/example-zip@0.4.0",
        "status": "fixed",
        "author": "ada",
        "reviewer": "grace",
        "timestamp": "2027-02-10T12:00:00Z",
        "note": "Our copy of the component has the fix.",
    },
    {
        "vuln_id": "TEST-0002",
        "purl": "pkg:cargo/example-xml@2.0.1",
        "status": "affected",
        "action": "Do not open files from people you do not trust until 1.4.1 is out.",
        "author": "ada",
        "timestamp": "2027-02-26T10:00:00Z",
        "triage_ref": "TRIAGE-7",
    },
    {
        "vuln_id": "TEST-0001",
        "purl": "pkg:cargo/example-png@1.2.3",
        "status": "not_affected",
        "justification": "vulnerable_code_not_in_execute_path",
        "author": "ada",
        "reviewer": "grace",
        "timestamp": "2027-03-01T09:00:00Z",
    },
    {
        "vuln_id": "TEST-0001",
        "purl": "pkg:generic/example-lib@7",
        "status": "under_investigation",
        "author": "grace",
        "timestamp": "2027-03-02T07:00:00Z",
    },
    {
        "vuln_id": "TEST-0001",
        "purl": "pkg:cargo/example-png@1.2.2",
        "status": "not_affected",
        "justification": "component_not_present",
        "author": "ada",
        "reviewer": "grace",
        "timestamp": "2026-12-01T09:00:00Z",
    },
]
STALE = STATEMENTS[-1]


def key(statement):
    return statement["vuln_id"], statement["purl"]


def jcs(obj):
    return json.dumps(obj, sort_keys=True, separators=(",", ":")).encode("ascii")


def source():
    lines = ["# Invented statements for the tests of `qual vex`.", "", 'schema = "qual-vex/1"']
    for statement in STATEMENTS:
        lines += ["", "[[statement]]", *(f"{k} = {json.dumps(v)}" for k, v in statement.items())]
    return ("\n".join(lines) + "\n").encode("ascii")


def findings():
    severities = {"TEST-0001": "critical", "TEST-0002": "high", "TEST-0003": "low"}
    found = [
        {"vuln_id": s["vuln_id"], "purl": s["purl"], "severity": severities[s["vuln_id"]], "source_db": "invented"}
        for s in STATEMENTS
        if s is not STALE
    ]
    return jcs({"schema": "qual-findings/1", "findings": sorted(found, key=key)})


def affected():
    out = [
        {"vuln_id": s["vuln_id"], "purl": s["purl"], "affected_since": s["timestamp"], "triage_ref": s["triage_ref"]}
        for s in sorted(STATEMENTS, key=key)
        if s["status"] == "affected"
    ]
    return jcs({"schema": "qual-vex-affected/1", "affected": out})


def document():
    product = f"pkg:github/metrologymaven/metrologymaven@{TAG}"
    statements = []
    for s in sorted(STATEMENTS, key=key):
        if s is STALE:
            continue
        one = {
            "vulnerability": {"name": s["vuln_id"]},
            "products": [{"@id": product, "subcomponents": [{"@id": s["purl"]}]}],
            "status": s["status"],
            "timestamp": s["timestamp"],
        }
        for ours, theirs in [("justification", "justification"), ("action", "action_statement"), ("note", "status_notes")]:
            if ours in s:
                one[theirs] = s[ours]
        statements.append(one)
    doc = {
        "@context": "https://openvex.dev/ns/v0.2.0",
        "@id": f"{REPO}/releases/tag/{TAG}#openvex",
        "author": "Metrology Maven",
        "timestamp": RELEASED,
        "version": 1,
        "statements": statements,
    }
    valid(doc)
    return jcs(doc)


def valid(doc):
    """The rules of the OpenVEX 0.2.0 JSON schema that can apply to these documents."""
    assert set(doc) == {"@context", "@id", "author", "timestamp", "version", "statements"}
    assert doc["version"] >= 1 and doc["statements"]
    needs = {"not_affected": "justification", "affected": "action_statement", "fixed": None, "under_investigation": None}
    optional = {"justification", "action_statement", "status_notes"}
    for s in doc["statements"]:
        assert {"vulnerability", "products", "status", "timestamp"} <= set(s)
        assert set(s) - {"vulnerability", "products", "status", "timestamp"} <= optional
        assert needs[s["status"]] is None or s[needs[s["status"]]]


def main():
    check = "--check" in sys.argv[1:]
    files = {
        "statements.toml": source(),
        "findings.json": findings(),
        "expected-affected.json": affected(),
        "expected-vex.json": document(),
    }
    stale = []
    for name, data in files.items():
        path = HERE / name
        if not check:
            path.write_bytes(data)
        elif not path.is_file() or path.read_bytes() != data:
            stale.append(name)
    for name in stale:
        print(f"sbom/vex: {name} is stale")
    if not stale:
        print(f"sbom/vex: {len(files)} files up to date")
    return 1 if stale else 0


if __name__ == "__main__":
    sys.exit(main())
