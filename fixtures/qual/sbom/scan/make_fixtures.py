#!/usr/bin/env python3
"""Fixtures of spec node QUAL.SBOM.SCAN (CC-BY-4.0 project data).

Writes, next to this script, one folder of inputs for each case, as `qual vuln-scan --inputs` reads
them, and in `expected/` what the tool has to write:

- clean/: two SBOMs, a copy of an advisory database with six invented advisories (`TEST-` IDs,
  invented package names), and our statements. Nothing critical is found.
- critical-open/: one component in the range of a CVSS 9.8 advisory, and our statement on it is
  `under_investigation`.
- critical-cleared/: the same, with a reviewed `not_affected` statement.
- critical-unreviewed/: the same, with a `not_affected` statement that nobody reviewed.
- expected/<case>.json: `sbom/vuln-gate.json` of `--mode release --rc v1.4.0-beta.1` (a release candidate is a beta) at 09:00 on the
  day of the copy; expected/<case>-findings.json: `sbom/findings.json`.
- expected/stale.json: clean/ 25 hours after the copy; expected/unavailable.json: clean/ without
  its database.

The matching is written a second time here, from the page and the OSV schema's pseudocode, and the
CVSS 3.1 formula from its specification. No Rust code is run. No real advisory is used.

  python fixtures/qual/sbom/scan/make_fixtures.py           # write
  python fixtures/qual/sbom/scan/make_fixtures.py --check   # fail if stale
"""

import hashlib
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = "https://github.com/metrologymaven/metrologymaven"
RC = "v1.4.0-beta.1"
SNAPSHOT = "2027-03-02T06:00:00Z"
NOW = "2027-03-02T09:00:00Z"
SOURCE = "invented OSV snapshot for the tests of qual vuln-scan"
CRITICAL = "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"

ADVISORIES = {
    # Critical by its score: below 1.2.4.
    "TEST-2027-0001": {
        "aliases": ["TEST-ALIAS-0001"],
        "affected": [
            {
                "package": {"ecosystem": "crates.io", "name": "example-png"},
                "ranges": [{"type": "SEMVER", "events": [{"introduced": "0"}, {"fixed": "1.2.4"}]}],
            }
        ],
        "severity": [{"type": "CVSS_V3", "score": CRITICAL}],
    },
    # High by the label of the database; written with `-`, the crate with `_`.
    "TEST-2027-0002": {
        "affected": [
            {
                "package": {"ecosystem": "crates.io", "name": "example-xml"},
                # crates.io versions are SemVer, so an ECOSYSTEM range is read as one.
                "ranges": [{"type": "ECOSYSTEM", "events": [{"introduced": "2.0.0"}, {"fixed": "2.0.2"}]}],
            }
        ],
        "database_specific": {"severity": "HIGH"},
    },
    # Low by its score, up to and with 0.4.0.
    "TEST-2027-0003": {
        "affected": [
            {
                "package": {"ecosystem": "crates.io", "name": "example-zip"},
                "ranges": [{"type": "SEMVER", "events": [{"introduced": "0.3.0"}, {"last_affected": "0.4.0"}]}],
            }
        ],
        "severity": [{"type": "CVSS_V3", "score": "CVSS:3.1/AV:L/AC:H/PR:H/UI:R/S:U/C:L/I:N/A:N"}],
        # A label worse than the score: the worse of the two counts.
        "database_specific": {"severity": "MODERATE"},
    },
    # Withdrawn: it does not count, though it names every version of example-png.
    "TEST-2027-0004": {
        "withdrawn": "2027-02-01T00:00:00Z",
        "affected": [
            {
                "package": {"ecosystem": "crates.io", "name": "example-png"},
                "ranges": [{"type": "SEMVER", "events": [{"introduced": "0"}]}],
            }
        ],
        "severity": [{"type": "CVSS_V3", "score": CRITICAL}],
    },
    # A range of commits cannot be compared with a version: the finding is unclear, with no band.
    "TEST-2027-0005": {
        "affected": [
            {
                "package": {"ecosystem": "crates.io", "name": "example-tar"},
                "ranges": [{"type": "GIT", "repo": "https://git.example/tar", "events": [{"introduced": "0"}]}],
            },
            # About the repository alone, without a package: no component can be it.
            {"ranges": [{"type": "GIT", "repo": "https://git.example/tar", "events": [{"introduced": "0"}]}]},
        ],
    },
    # Of another registry: no component of these SBOMs meets it.
    "TEST-2027-0006": {
        "affected": [
            {
                "package": {"ecosystem": "npm", "name": "left-pad"},
                "ranges": [{"type": "SEMVER", "events": [{"introduced": "0"}]}],
            }
        ],
        "severity": [{"type": "CVSS_V3", "score": CRITICAL}],
    },
}

OWN = f"pkg:cargo/fid-app@1.4.0?repository_url={REPO}"


def components(png):
    """The packages of the two SBOMs: (SPDX name, package URL or None)."""
    return {
        "app.spdx.json": [
            ("fid-app", OWN),
            ("example-png", f"pkg:cargo/example-png@{png}"),
            ("example_xml", "pkg:cargo/example_xml@2.0.1"),
            ("example-zip", "pkg:cargo/example-zip@0.4.0"),
            ("left-pad", "pkg:npm/left-pad@1.3.0"),
            ("zlib-native", None),
        ],
        "cli.spdx.json": [
            ("fid-cli", None),
            ("example-tar", "pkg:cargo/example-tar@1.0.0"),
            ("example-png", f"pkg:cargo/example-png@{png}"),
        ],
    }


STATEMENT_XML = {
    "vuln_id": "TEST-2027-0002",
    "purl": "pkg:cargo/example_xml@2.0.1",
    "status": "affected",
    "action": "Do not open XML files from people you do not trust until 1.4.1 is out.",
    "author": "ada",
    "timestamp": "2027-03-01T10:00:00Z",
    "triage_ref": "TRIAGE-9",
}
PNG = {"vuln_id": "TEST-2027-0001", "purl": "pkg:cargo/example-png@1.2.3"}
CASES = {
    "clean": ("1.2.4", [STATEMENT_XML]),
    "critical-open": (
        "1.2.3",
        [STATEMENT_XML, {**PNG, "status": "under_investigation", "author": "grace", "timestamp": "2027-03-02T07:00:00Z"}],
    ),
    "critical-cleared": (
        "1.2.3",
        [
            STATEMENT_XML,
            {
                **PNG,
                "status": "not_affected",
                "justification": "vulnerable_code_not_in_execute_path",
                "author": "ada",
                "reviewer": "grace",
                "timestamp": "2027-03-02T07:30:00Z",
            },
        ],
    ),
    "critical-unreviewed": (
        "1.2.3",
        [
            STATEMENT_XML,
            {
                **PNG,
                "status": "not_affected",
                "justification": "vulnerable_code_not_in_execute_path",
                "author": "ada",
                "timestamp": "2027-03-02T07:30:00Z",
            },
        ],
    ),
}


def jcs(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode("ascii")


def digest(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


# ------------------------------------------------------------------ inputs


def spdx(name, packages):
    described = f"SPDXRef-{packages[0][0]}"
    out = []
    for package, purl in packages:
        p = {"SPDXID": f"SPDXRef-{package}", "name": package, "downloadLocation": "NOASSERTION"}
        if purl:
            p["externalRefs"] = [
                {"referenceCategory": "PACKAGE-MANAGER", "referenceType": "purl", "referenceLocator": purl}
            ]
        out.append(p)
    doc = {
        "spdxVersion": "SPDX-2.3",
        "dataLicense": "CC0-1.0",
        "SPDXID": "SPDXRef-DOCUMENT",
        "name": name,
        "documentNamespace": f"https://spdx.example/invented/{name}",
        "creationInfo": {"created": SNAPSHOT, "creators": ["Tool: make_fixtures.py"]},
        "packages": out,
        "relationships": [
            {"spdxElementId": "SPDXRef-DOCUMENT", "relationshipType": "DESCRIBES", "relatedSpdxElement": described}
        ],
    }
    return (json.dumps(doc, indent=1, sort_keys=True) + "\n").encode("ascii")


def toml_statements(statements):
    lines = ["# Invented statements for the tests of `qual vuln-scan`.", "", 'schema = "qual-vex/1"']
    for s in statements:
        lines += ["", "[[statement]]", *(f"{k} = {json.dumps(v)}" for k, v in s.items())]
    return ("\n".join(lines) + "\n").encode("ascii")


def database():
    files = {f"{id_}.json": (json.dumps({"id": id_, "modified": SNAPSHOT, **adv}, indent=1, sort_keys=True) + "\n").encode("ascii")
             for id_, adv in ADVISORIES.items()}
    lines = "".join(f"{hashlib.sha256(files[n]).hexdigest()}  {n}\n" for n in sorted(files))
    meta = {"schema": "qual-advisory-db/1", "source": SOURCE, "snapshot_time": SNAPSHOT, "sha256": digest(lines.encode())}
    files["meta.json"] = (json.dumps(meta, indent=1, sort_keys=True) + "\n").encode("ascii")
    return files


def inputs(case):
    png, statements = CASES[case]
    files = {f"sbom/{n}": spdx(n.split(".")[0], p) for n, p in components(png).items()}
    files["vex/statements.toml"] = toml_statements(statements)
    files.update({f"db/{n}": b for n, b in database().items()})
    return files


# ------------------------------------------------------------------ the second reading


def semver(v):
    """(numbers, is a release, pre-release identifiers) for SemVer 2.0.0 precedence."""
    v = v.split("+")[0]
    core, _, pre = v.partition("-")
    numbers = tuple(int(x) for x in core.split("."))
    ids = tuple((0, int(x), "") if x.isdigit() else (1, 0, x) for x in pre.split(".")) if pre else ()
    return numbers, not pre, ids


FIRST = ((0, 0, 0), False, ((0, 0, ""),))


def included(events, v):
    """IncludedInRanges of the OSV schema for one SEMVER range."""
    order = {"fixed": 0, "introduced": 1, "last_affected": 2, "limit": 3}
    parsed = sorted(
        ((FIRST if val == "0" else semver(val)), order[kind])
        for e in events
        for kind, val in e.items()
        if not (kind == "limit" and val == "*")
    )
    limits = [at for at, kind in parsed if kind == 3]
    if limits and not any(v < at for at in limits):
        return False
    vulnerable = False
    for at, kind in parsed:
        if kind == 1 and v >= at:
            vulnerable = True
        elif kind == 0 and v >= at:
            vulnerable = False
        elif kind == 2 and v > at:
            vulnerable = False
    return vulnerable


def roundup(x):
    """Appendix A of CVSS 3.1, in tenths."""
    whole = round(x * 100000)
    return whole // 10000 if whole % 10000 == 0 else whole // 10000 + 1


def cvss31(vector):
    m = dict(part.split(":") for part in vector.split("/")[1:])
    changed = m["S"] == "C"
    av = {"N": 0.85, "A": 0.62, "L": 0.55, "P": 0.2}[m["AV"]]
    ac = {"L": 0.77, "H": 0.44}[m["AC"]]
    pr = ({"N": 0.85, "L": 0.68, "H": 0.5} if changed else {"N": 0.85, "L": 0.62, "H": 0.27})[m["PR"]]
    ui = {"N": 0.85, "R": 0.62}[m["UI"]]
    loss = {"H": 0.56, "L": 0.22, "N": 0.0}
    iss = 1 - (1 - loss[m["C"]]) * (1 - loss[m["I"]]) * (1 - loss[m["A"]])
    assert not changed, "the fixtures use unchanged scope only"
    impact = 6.42 * iss
    if impact <= 0:
        return 0
    return roundup(min(impact + 8.22 * av * ac * pr * ui, 10))


def band(tenths):
    return "none" if tenths == 0 else "low" if tenths < 40 else "medium" if tenths < 70 else "high" if tenths < 90 else "critical"


def severity(adv):
    scores = [cvss31(s["score"]) for s in adv.get("severity", [])]
    label = adv.get("database_specific", {}).get("severity", "").lower().replace("moderate", "medium") or None
    rank = ["none", "low", "medium", "high", "critical"]
    if scores:
        worse = max([band(max(scores))] + ([label] if label else []), key=rank.index)
        return worse, max(scores)
    return (label or "unknown"), None


def plain(name):
    return name.lower().replace("_", "-")


def findings(case):
    """(vuln_id, purl) to the finding, by the rules of the page."""
    png, statements = CASES[case]
    purls = sorted({p for pkgs in components(png).values() for _, p in pkgs if p})
    out = {}
    for purl in purls:
        if not purl.startswith("pkg:cargo/") or "repository_url=" in purl:
            continue
        name, version = purl[len("pkg:cargo/"):].split("@")
        for id_, adv in ADVISORIES.items():
            if "withdrawn" in adv:
                continue
            hit = None
            for a in adv["affected"]:
                if "package" not in a:
                    continue
                if a["package"]["ecosystem"] != "crates.io" or plain(a["package"]["name"]) != plain(name):
                    continue
                for r in a["ranges"]:
                    if r["type"] not in ("SEMVER", "ECOSYSTEM"):
                        hit = hit or "unclear"
                    elif included(r["events"], semver(version)):
                        hit = "yes"
            if hit:
                band_, score = severity(adv)
                f = {
                    "aliases": adv.get("aliases", []),
                    "purl": purl,
                    "severity": band_,
                    "source_db": SOURCE,
                    "unclear": hit == "unclear",
                    "vuln_id": id_,
                }
                if score is not None:
                    f["score"] = f"{score // 10}.{score % 10}"
                out[(id_, purl)] = f
    for s in statements:
        key = (s["vuln_id"], s["purl"])
        # The review rules of QUAL.SBOM.VEX. The fixtures stand before the time of the scan, so the
        # rule against a timestamp from the future does not come into play here.
        needs_review = s["status"] in ("not_affected", "fixed")
        reviewer = s.get("reviewer", "")
        reviewed = (
            (s["status"] != "not_affected" or "justification" in s)
            and (not needs_review or reviewer != "")
            and reviewer.lower() != s["author"].lower()
        )
        if key in out and reviewed:
            out[key]["vex_status"] = s["status"]
    return [out[k] for k in sorted(out)]


def unscanned(case):
    png, _ = CASES[case]
    names = set()
    for pkgs in components(png).values():
        for i, (name, purl) in enumerate(pkgs):
            if purl is None and i > 0:
                names.add(name)
            elif purl and not purl.startswith("pkg:cargo/"):
                names.add(purl)
    return sorted(names)


def gate(case, reasons_first=(), db=True, now=NOW):
    files = inputs(case)
    found = findings(case) if db else []
    reasons = list(reasons_first)
    if db:
        reasons += [
            f"critical_finding: {f['vuln_id']} in {f['purl']}"
            for f in found
            if f["severity"] == "critical" and f.get("vex_status") not in ("not_affected", "fixed")
        ]
    doc = {
        "checked_at": now,
        "findings": found,
        "rc": RC,
        "reasons": reasons,
        "sbom_sha256": [digest(files[n]) for n in sorted(files) if n.startswith("sbom/")],
        "schema": "qual-sbom-gate/1",
        "unscanned": unscanned(case) if db else [],
        "verdict": "block" if reasons else "pass",
        "vex_sha256": digest(files["vex/statements.toml"]),
    }
    if db:
        meta = json.loads(files["db/meta.json"])
        doc["db"] = {"sha256": meta["sha256"], "snapshot_time": SNAPSHOT, "source": SOURCE}
    if not db:
        doc["findings"] = []
    return jcs(doc)


def outputs():
    out = {}
    for case in CASES:
        out.update({f"{case}/{n}": b for n, b in inputs(case).items()})
        out[f"expected/{case}.json"] = gate(case)
        out[f"expected/{case}-findings.json"] = jcs({"findings": findings(case), "schema": "qual-findings/1"})
    out["expected/stale.json"] = gate("clean", ["db_stale"], now="2027-03-03T07:00:00Z")
    out["expected/unavailable.json"] = gate("clean", ["db_unavailable"], db=False)
    return out


def main():
    check = "--check" in sys.argv[1:]
    out = outputs()
    there = {p.relative_to(HERE).as_posix() for p in HERE.rglob("*") if p.is_file()} - {"make_fixtures.py"}
    stale = sorted(there - set(out))
    for name, data in out.items():
        path = HERE / name
        if check:
            if not path.is_file() or path.read_bytes() != data:
                stale.append(name)
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
    for name in stale:
        print(f"sbom/scan: {name} is stale")
    if not stale:
        print(f"sbom/scan: {len(out)} files {'up to date' if check else 'written'}")
    return 1 if stale else 0


if __name__ == "__main__":
    sys.exit(main())
