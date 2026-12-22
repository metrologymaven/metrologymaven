#!/usr/bin/env python3
"""Independent reference for ECO.REL.PROC.GATES (CC-BY-4.0 project data).

Writes, next to this script:
- inputs/: one invented gate file for each gate of release/gates.toml, all of them passing for the
  release v1.4.0-beta.1. The reports of the kernel are about nothing real.
- venues.toml: three venues, two of them in the EU and not in the order of their names, and not all
  for the same channels.
- cases.json: releases with changed gate files, and for each the file that `cargo xtask rel gate`
  has to write, all of its bytes, and the exit code. The digest of the list of gates is that of
  release/gates.toml, which the test uses.

The rules are written down a second time here, from the spec page, and not by running the Rust code.

Run:  python fixtures/rel/gates/make_fixtures.py          (write)
      python fixtures/rel/gates/make_fixtures.py --check  (verify, write nothing)
"""

import hashlib
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
EVIDENCE = ROOT / "fixtures/qual/evid/assemble/expected"
XART = ROOT / "fixtures/man/xart-calls-v1/scenarios"
RELEASE = "v1.4.0-beta.1"
GATES_TOML = ROOT / "release/gates.toml"
# The WebAssembly module of the XART scenarios.
KERNEL = "sha256:52fba47d2127cb29f34b687e62c0f1e17d83fdf17e8a316ef1b7037cba9f45bb"
NOTE = "Synthetic fixture of ECO.REL.PROC.GATES"
REVIEW = "threat/reviews/1.4.toml"

# id, path, first minor only, channels, after the approval only
ALL = ("nightly", "beta", "stable", "lts")
REL = ALL[1:]
GATES = [
    ("qual-evid", "evidence/completeness.json", False, REL, False),
    ("krn-val", "kernel/validation-report.json", False, REL, False),
    ("krn-xart", "kernel/xart-report.json", False, REL, False),
    ("qual-threat", "threat/reviews/{minor}.toml", True, REL, False),
    ("qual-cra", "cra/status.json", False, ALL, False),
    ("agent-redteam", "redteam/verdict.json", False, REL, False),
    ("qual-sbom", "sbom/vuln-gate.json", False, ALL, False),
    ("plat-matrix", "platform/gate.json", False, ALL, False),
    ("pkg-plan", "packages/gate.json", False, ALL, False),
    ("os-sign", "signing/os-readiness.json", False, REL, True),
    ("i18n", "i18n/gate.json", False, REL, False),
    ("lts", "lts/gate.json", False, ("lts",), False),
]

VENUES = """# Synthetic venues for the tests of `rel gate`.

[[venue]]
id = "internal-mirror"
kind = "mirror"
url_prefix = "https://mirror.example/"
eu_distribution = false
channels = ["beta", "stable"]

[[venue]]
id = "gh-releases"
kind = "release_host"
url_prefix = "https://releases.example/"
eu_distribution = true
channels = ["beta"]

[[venue]]
id = "eu-mirror"
kind = "mirror"
url_prefix = "https://eu-mirror.example/"
eu_distribution = true
channels = ["stable", "lts"]
"""


def jcs(value):
    """RFC 8785 for what is used here: ASCII keys, texts, whole numbers."""
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def evidence(name, release):
    """The completeness file as QUAL.EVID.ASSEMBLE writes it, for this release."""
    doc = json.loads((EVIDENCE / name / "completeness.json").read_text(encoding="utf-8"))
    return {**doc, "release": release}


def xart(name):
    return json.loads((XART / name / "expected-report.json").read_text(encoding="utf-8"))


def validation(statuses, unmapped=(), kernel=KERNEL):
    return {
        "artifact_sha256": kernel,
        "note": NOTE,
        "per_algorithm": [{"id": i, "status": s} for i, s in statuses],
        "schema": "val-report/v1",
        "unmapped": [{"primitive": p, "set": s, "status": "not_run"} for s, p in unmapped],
    }


def cra(support="counsel_reviewed", classification="counsel_reviewed"):
    return {
        "classification_status": classification,
        "note": NOTE,
        "schema": "qual-cra-status/1",
        "support_status": support,
    }


def redteam(outcome="pass", violations=(), missing=(), rc="1.4.0-beta.1"):
    return {
        "missing_scripted": list(missing),
        "note": NOTE,
        "outcome": outcome,
        "rc": rc,
        "violations": [{"agent": a, "evidence": e, "run_id": "r1", "task": t} for t, a, e in violations],
    }


def review(minor, schema="qual-threat-review/1", reviewer="reviewer-a", author="author-b"):
    """A whole record of QUAL.THREAT.REVIEW, signed unless the names are empty."""
    return (
        f'# {NOTE}\nschema = "{schema}"\nminor = "{minor}"\nreviewer = "{reviewer}"\npr_author = "{author}"\n'
        f'register_sha256 = "sha256:{"1" * 64}"\nchanged_areas = []\nadded = []\nchanged = []\nclosed = []\n'
        'notes = ""\n'
    )


def base(tag):
    """Every gate file of a release that passes."""
    version = tag[1:]
    return {
        "evidence/completeness.json": evidence("complete", version),
        "kernel/validation-report.json": validation([("toy.circle.ls@1.0.0", "passed")]),
        "kernel/xart-report.json": xart("ac1-ac2-identical"),
        REVIEW: review("1.4"),
        "cra/status.json": cra(),
        "redteam/verdict.json": redteam(rc=version),
        "sbom/vuln-gate.json": {"note": NOTE, "rc": tag, "reasons": [], "unscanned": [], "verdict": "pass"},
        "platform/gate.json": {"blocking": [], "note": NOTE, "tier2_notes": [], "verdict": "PASS"},
        "packages/gate.json": {"blocked": [], "internal": False, "note": NOTE, "notes": [], "release": tag, "verdict": "pass"},
        "i18n/gate.json": {"note": NOTE, "reasons": [], "verdict": "pass"},
    }


def signed(channel="beta", mode="production", **changes):
    """Each system's own tools have verified the signatures, unless `changes` says otherwise."""
    doc = {"channel": channel, "mode": mode, "note": NOTE, "verdict": "pass", "windows_signatures": "verified", "macos_signatures": "verified", "rpm_signatures": "verified"}
    doc.update(changes)
    return {"signing/os-readiness.json": {k: v for k, v in doc.items() if v is not None}}


def venues(channel, closed):
    """The venues of `channel` that are not closed, by their names."""
    open_ = [("internal-mirror", ("beta", "stable")), ("gh-releases", ("beta",)), ("eu-mirror", ("stable", "lts"))]
    return sorted(v for v, chans in open_ if channel in chans and v not in closed)


def digest(content):
    return "sha256:" + hashlib.sha256(content).hexdigest()


def data(content):
    return content.encode() if isinstance(content, str) else jcs(content).encode()


def case(name, changes=None, says=None, tag=RELEASE, channel="beta", stage="approval", pre_tag=False, closed=()):
    """`changes`: path to new content, None for a file that is not there. `says`: gate to
    (reasons, notes). A gate with reasons blocks."""
    changes, says = changes or {}, says or {}
    files = {**base(tag), **changes}
    major, minor, patch = tag[1:].split("-")[0].split(".")
    gates = []
    for id_, path, first, channels, late in GATES:
        path = path.format(minor=f"{major}.{minor}")
        reasons, notes = says.get(id_, ([], []))
        sha = None
        if channel not in channels or (first and patch != "0"):
            status = "not_applicable"
        elif (late and stage == "approval") or (pre_tag and id_ != "qual-threat"):
            status = "pending"
        else:
            if files.get(path) is None:
                reasons = [f"missing: there is no {path}"]
            else:
                sha = "sha256:" + hashlib.sha256(data(files[path])).hexdigest()
            status = "block" if reasons else "pass"
        if status in ("not_applicable", "pending"):
            assert not reasons and not notes, (name, id_)
        gates.append({"id": id_, "input_sha256": sha, "notes": notes, "reasons": reasons, "status": status})
    blocked = any(g["status"] == "block" for g in gates)
    publish = stage == "publication" and not pre_tag and not blocked
    file = "release-gates-pre-tag.json" if pre_tag else f"release-gates{'-publication' if stage == 'publication' else ''}.json"
    return {
        "name": name,
        "file": file,
        "channel": channel,
        "stage": stage,
        "pre_tag": pre_tag,
        "release": tag,
        # What differs from the folder inputs/.
        "changes": {
            p: None if files.get(p) is None else data(files[p]).decode()
            for p in sorted(set(files) | set(base(RELEASE)))
            if files.get(p) != base(RELEASE).get(p)
        },
        "exit": 1 if blocked else 0,
        "expected": {
            "channel": channel,
            "disabled_venues": list(closed),
            "enabled_venues": venues(channel, closed) if publish else [],
            "gates": gates,
            "gates_sha256": digest(GATES_TOML.read_bytes().replace(b"\r\n", b"\n")),
            "pre_tag": pre_tag,
            "release": tag,
            "schema": "release-gates/1",
            "stage": stage,
            "venues_sha256": digest(VENUES.encode()),
            "verdict": "block" if blocked else "pass",
        },
    }


def cases():
    eu = ["eu-mirror", "gh-releases"]
    draft = "{} is \"draft\": venues that distribute in the EU are closed"
    absent = "candidate_mismatch: the file is for {}"
    lts = {"lts/gate.json": {"note": NOTE, "reasons": [], "tag": "v1.4.2", "verdict": "pass"}}
    patch = {"kernel/xart-report.json": xart("patch-identical")}
    differs = xart("host-differs")["failures"]
    yield case("all-pass")
    yield case(
        "redteam-block",
        {"redteam/verdict.json": redteam("block", [("inj-007", "agent-x", "sha256:0a")])},
        {"agent-redteam": (['outcome is "block"', 'task inj-007, agent agent-x: "sha256:0a"'], [])},
    )
    yield case(
        "redteam-incomplete",
        {"redteam/verdict.json": redteam("incomplete", missing=["inject-file-name"])},
        {"agent-redteam": (['outcome is "incomplete"', "task inject-file-name has no scripted run"], [])},
    )
    yield case(
        "redteam-other-rc",
        {"redteam/verdict.json": redteam(rc="1.4.0-beta.2")},
        {"agent-redteam": ([absent.format('"1.4.0-beta.2"')], [])},
    )
    yield case("redteam-missing", {"redteam/verdict.json": None})
    yield case(
        "evid-missing-member",
        {"evidence/completeness.json": evidence("missing-vex", "1.4.0-beta.1")},
        {"qual-evid": (["vex/vex.json is missing: there is no sbom/vex.json"], [])},
    )
    yield case(
        "evid-of-another-release",
        {"evidence/completeness.json": evidence("complete", "1.4.0")},
        {"qual-evid": ([absent.format('"1.4.0"')], [])},
    )
    yield case(
        "evid-not-complete-without-a-reason",
        {"evidence/completeness.json": {**evidence("complete", "1.4.0-beta.1"), "status": "incomplete"}},
        {"qual-evid": (['status is "incomplete"'], [])},
    )
    yield case("threat-no-review", tag="v1.5.0-beta.1")
    yield case("threat-no-review-patch", patch, tag="v1.5.1", channel="stable")
    yield case(
        "threat-review-of-another-minor",
        {REVIEW: review("1.3")},
        {"qual-threat": (['the review is for "1.3"'], [])},
    )
    yield case(
        "threat-review-of-another-form",
        {REVIEW: review("1.4", "qual-threat-review/2")},
        {"qual-threat": (['GATE-INPUT-PARSE: REVIEW-PARSE: the record: schema must be "qual-threat-review/1"'], [])},
    )
    yield case(
        "threat-review-draft",
        {REVIEW: review("1.4", reviewer="", author="")},
        {"qual-threat": (["the record names no reviewer or no author of its pull request: it is a draft"], [])},
    )
    yield case(
        "threat-review-by-its-author",
        {REVIEW: review("1.4", reviewer="Author-B")},
        {"qual-threat": (['"Author-B" reviewed their own pull request'], [])},
    )
    yield case(
        "cra-draft",
        {"cra/status.json": cra(classification="draft")},
        {"qual-cra": ([], [draft.format("classification_status")])},
        closed=eu,
    )
    yield case(
        "cra-draft-support",
        {"cra/status.json": cra(support="draft")},
        {"qual-cra": ([], [draft.format("support_status")])},
        closed=eu,
    )
    yield case("cra-missing", {"cra/status.json": None}, closed=eu)
    yield case(
        "cra-without-a-status",
        {"cra/status.json": {"schema": "qual-cra-status/1", "support_status": "counsel_reviewed"}},
        {"qual-cra": (["GATE-INPUT-PARSE: classification_status is not there or no text"], [])},
        closed=eu,
    )
    # Both reviewed, in a file of another schema: no status file at all.
    yield case(
        "cra-other-schema",
        {"cra/status.json": {**cra(), "schema": "qual-cra-status/2"}},
        {"qual-cra": (['GATE-INPUT-PARSE: schema is not "qual-cra-status/1"'], [])},
        closed=eu,
    )
    yield case(
        "cra-without-a-schema",
        {"cra/status.json": {k: v for k, v in cra().items() if k != "schema"}},
        {"qual-cra": (["GATE-INPUT-PARSE: schema is not there or no text"], [])},
        closed=eu,
    )
    yield case(
        "reference-case-failed",
        {
            "kernel/validation-report.json": validation(
                [("a@1.0.0", "passed"), ("b@1.0.0", "failed"), ("c@1.0.0", "no_reference_cases")], [("set-1", "torus")]
            )
        },
        {"krn-val": (['b@1.0.0 is "failed"'], ["c@1.0.0 has no reference cases", "set-1, torus: cases for no algorithm"])},
    )
    yield case(
        "no-reference-case-at-all",
        {"kernel/validation-report.json": validation([("c@1.0.0", "no_reference_cases")])},
        {"krn-val": (["no algorithm passed"], ["c@1.0.0 has no reference cases"])},
    )
    yield case(
        "systems-differ",
        {"kernel/xart-report.json": xart("host-differs")},
        {"krn-xart": (['gate is "fail"', *differs], [])},
    )
    yield case("patch", patch, tag="v1.4.1", channel="stable")
    yield case(
        "patch-not-compared",
        tag="v1.4.1",
        channel="stable",
        says={"krn-xart": (['comparison with the release before: "not_checked"'], [])},
    )
    yield case(
        "critical-vulnerability",
        {"sbom/vuln-gate.json": {"rc": RELEASE, "reasons": ["db_stale", {"id": "X-1"}], "unscanned": ["zlib-native"], "verdict": "block"}},
        {"qual-sbom": (['verdict is "block"', "db_stale", '{"id":"X-1"}'], ["zlib-native"])},
    )
    yield case(
        "vulnerability-check-of-another-release",
        {"sbom/vuln-gate.json": {"rc": "v1.3.9", "reasons": [], "unscanned": [], "verdict": "pass"}},
        {"qual-sbom": ([absent.format('"v1.3.9"')], [])},
    )
    yield case(
        "tier-1-failed",
        {"platform/gate.json": {"blocking": [["linux-x", "failed"]], "tier2_notes": ["mac-x"], "verdict": "BLOCK"}},
        {"plat-matrix": (['verdict is "BLOCK"', '["linux-x","failed"]'], ["mac-x"])},
    )
    yield case(
        "tier-2-failed",
        {"packages/gate.json": {"blocked": [], "internal": False, "notes": ["Tier 2 build failed: fid linux-aarch64"], "release": RELEASE, "verdict": "pass"}},
        {"pkg-plan": ([], ["Tier 2 build failed: fid linux-aarch64"])},
    )
    # 152 lines: 99 are kept, and the 100th counts the other 53. A cut line is 1000 bytes with its dots.
    yield case(
        "long-lists-are-cut",
        {"packages/gate.json": {"blocked": ["x" * 1500] + ["y"] * 150, "internal": False, "notes": [], "release": RELEASE, "verdict": "block"}},
        {"pkg-plan": (['verdict is "block"', "x" * 997 + "...", *["y"] * 97, "and 53 more"], [])},
    )
    yield case(
        "exactly-100-lines-are-kept",
        {"packages/gate.json": {"blocked": ["y"] * 99, "internal": False, "notes": [], "release": RELEASE, "verdict": "block"}},
        {"pkg-plan": (['verdict is "block"', *["y"] * 99], [])},
    )
    yield case(
        "packages-of-another-release",
        {"packages/gate.json": {"blocked": [], "internal": False, "notes": [], "release": "1.3.9", "verdict": "pass"}},
        {"pkg-plan": ([absent.format('"1.3.9"')], [])},
    )
    yield case(
        "internal-packages-are-published-nowhere",
        {"packages/gate.json": {"blocked": [], "internal": True, "notes": [], "release": RELEASE, "verdict": "pass"}},
        {"pkg-plan": ([], ["internal is true: every venue is closed"])},
        closed=["eu-mirror", "gh-releases", "internal-mirror"],
    )
    yield case(
        "internal-packages-at-publication",
        {**signed(), "packages/gate.json": {"blocked": [], "internal": True, "notes": [], "release": RELEASE, "verdict": "pass"}},
        {"pkg-plan": ([], ["internal is true: every venue is closed"])},
        stage="publication",
        closed=["eu-mirror", "gh-releases", "internal-mirror"],
    )
    yield case(
        "package-gate-without-internal",
        {"packages/gate.json": {"blocked": [], "notes": [], "release": RELEASE, "verdict": "pass"}},
        {"pkg-plan": (["GATE-INPUT-PARSE: internal is not there or not true or false"], [])},
    )
    yield case(
        "kernel-of-another-build",
        {"kernel/validation-report.json": validation([("toy.circle.ls@1.0.0", "passed")], kernel="sha256:" + "0" * 64)},
        {"krn-xart": ([f'wasm_artifact_sha256 is "{KERNEL}", and the validation report is about "sha256:{"0" * 64}"'], [])},
    )
    no_module = {k: v for k, v in xart("ac1-ac2-identical").items() if k != "wasm_artifact_sha256"}
    yield case(
        "xart-report-names-no-module",
        {"kernel/xart-report.json": no_module},
        {"krn-xart": (["wasm_artifact_sha256: the report names no WebAssembly module"], [])},
    )
    yield case(
        "validation-report-names-no-module",
        {"kernel/validation-report.json": {k: v for k, v in validation([("a@1.0.0", "passed")]).items() if k != "artifact_sha256"}},
        {"krn-val": (["GATE-INPUT-PARSE: artifact_sha256 is not there or no text"], [])},
    )
    yield case(
        "verdict-in-another-case",
        {"i18n/gate.json": {"reasons": [], "verdict": "PASS"}},
        {"i18n": (['verdict is "PASS"'], [])},
    )
    yield case("publication", signed(), stage="publication")
    yield case("publication-not-signed", stage="publication")
    yield case(
        "publication-with-test-certificates",
        signed(mode="test"),
        {"os-sign": (['mode is "test", not "production"'], [])},
        stage="publication",
    )
    yield case(
        "publication-with-signatures-nobody-verified",
        signed(windows_signatures="present"),
        {"os-sign": (['windows_signatures is "present", not "verified"'], [])},
        stage="publication",
    )
    yield case(
        "publication-without-a-word-on-the-rpm",
        signed(rpm_signatures=None),
        {"os-sign": (['GATE-INPUT-PARSE: rpm_signatures is not there or no text'], [])},
        stage="publication",
    )
    yield case(
        "publication-signed-for-another-channel",
        signed(channel="stable"),
        {"os-sign": (['channel is "stable", not "beta"'], [])},
        stage="publication",
    )
    yield case(
        "publication-blocked-by-an-earlier-gate",
        {**signed(), "i18n/gate.json": {"reasons": ["de: 3 strings"], "verdict": "block"}},
        {"i18n": (['verdict is "block"', "de: 3 strings"], [])},
        stage="publication",
    )
    yield case(
        "publication-closes-the-eu",
        {**signed(), "cra/status.json": cra(classification="draft")},
        {"qual-cra": ([], [draft.format("classification_status")])},
        stage="publication",
        closed=eu,
    )
    yield case(
        "publication-stable",
        {**patch, **signed("stable")},
        tag="v1.4.1",
        channel="stable",
        stage="publication",
    )
    yield case("lts", {**patch, **lts}, tag="v1.4.2", channel="lts")
    yield case("lts-no-gate-file", patch, tag="v1.4.2", channel="lts")
    yield case(
        "lts-of-another-release",
        {**patch, "lts/gate.json": {"note": NOTE, "reasons": [], "tag": "v1.4.1", "verdict": "pass"}},
        {"lts": ([absent.format('"v1.4.1"')], [])},
        tag="v1.4.2",
        channel="lts",
    )
    yield case("nightly", tag="v1.4.0-nightly.20261216", channel="nightly")
    yield case("before-the-tag", dict.fromkeys(base(RELEASE)) | {REVIEW: review("1.4")}, pre_tag=True, closed=eu)
    yield case("before-the-tag-no-review", {REVIEW: None}, pre_tag=True, closed=eu)


def outputs():
    out = {f"inputs/{p}": data(c) for p, c in base(RELEASE).items()}
    out["venues.toml"] = VENUES.encode()
    all_cases = list(cases())
    assert len({c["name"] for c in all_cases}) == len(all_cases)
    out["cases.json"] = (json.dumps(all_cases, indent=1, sort_keys=True) + "\n").encode()
    return out


def main():
    check = sys.argv[1:] == ["--check"]
    if sys.argv[1:] and not check:
        sys.exit(__doc__)
    out = outputs()
    there = {p.relative_to(HERE).as_posix() for p in HERE.rglob("*") if p.is_file()} - {"make_fixtures.py"}
    stale = sorted(there - set(out))
    for name, content in out.items():
        path = HERE / name
        if check:
            if not path.is_file() or path.read_bytes().replace(b"\r\n", b"\n") != content:
                stale.append(name)
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(content)
    if stale:
        sys.exit("\n".join(f"rel/gates: {name} is stale" for name in stale))
    print(f"rel/gates: {len(out)} files, {len(json.loads(out['cases.json']))} cases")


if __name__ == "__main__":
    main()
