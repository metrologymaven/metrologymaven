#!/usr/bin/env python3
"""Fixtures of spec node QUAL.EVID.ASSEMBLE: the reports of an invented release v1.4.0, and what the
tool has to make of them.

- inputs/: small reports for each member of release/evidence-members.toml, two of them SBOMs. kernel-manifest.json is
  a copy of the manifest of the toy kernel (fixtures/man/gen-toy-v1) and is not written here;
- expected/complete/: statement.json and completeness.json for these inputs;
- expected/restricted/: the same with the list in restricted.toml, where the validation report may
  not be passed on;
- expected/missing-vex/ and expected/wrong-kernel/: completeness.json without sbom/vex.json, and
  with statistics about another kernel.

The expected files are made here from the rules of the spec nodes, with Python's own SHA-256 and JSON
writer. No Rust code is run. All texts are ASCII and no number occurs in them.

  python fixtures/qual/evid/assemble/make_fixtures.py           # write
  python fixtures/qual/evid/assemble/make_fixtures.py --check   # fail if stale
"""

import hashlib
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
MANIFEST = HERE / "inputs" / "kernel" / "kernel-manifest.json"
VERSION, COMMIT = "1.4.0", hashlib.sha1(b"an invented commit").hexdigest()
REASON = "The terms of an outside test do not allow passing this report on."


def jcs(obj):
    return json.dumps(obj, sort_keys=True, separators=(",", ":")).encode("ascii")


def sha(data):
    return hashlib.sha256(data).hexdigest()


def reports():
    """(kind, input, content)"""
    raw = MANIFEST.read_bytes()
    manifest = json.loads(raw)
    (wasm,) = [a["sha256"] for a in manifest["artifacts"] if a["role"] == "wasm"]
    suite, own = manifest["core"]["reference_suite_digest"], "sha256:" + sha(raw)
    note = {"note": "Invented for a test."}
    return [
        ("kernel_manifest", "kernel/kernel-manifest.json", raw),
        (
            "validation_report",
            "kernel/validation-report.json",
            jcs({**note, "artifact_sha256": wasm, "rdl_suite_digest": suite, "result": "ok"}),
        ),
        ("xart_report", "kernel/xart-report.json", jcs({**note, "gate": "pass", "wasm_artifact_sha256": wasm})),
        ("rdl_release", "kernel/rdl-release.json", jcs({**note, "suite_digest": suite})),
        ("ors_stats", "ors/statistics.json", jcs({**note, "kernel_manifest_digest": own})),
        ("replay_corpus", "replay/corpus-report.json", jcs({**note, "kernel_manifest_digest": own})),
        ("sbom", "sbom/metrology-maven-linux.spdx.json", jcs({**note, "file": "sbom of one download"})),
        ("sbom", "sbom/metrology-maven-windows.spdx.json", jcs({**note, "file": "sbom of another one"})),
        ("vex", "sbom/vex.json", jcs({**note, "file": "vex"})),
        ("vuln_gate", "sbom/vuln-gate.json", jcs({**note, "file": "vuln-gate"})),
        ("change_impact", "evidence/change-impact.json", jcs({**note, "file": "change-impact"})),
        ("anomalies", "evidence/anomalies.json", jcs({**note, "file": "anomalies"})),
    ]


def statement(restricted):
    members = []
    for kind, source, data in reports():
        path = f"{kind}/{source.rsplit('/', 1)[1]}"
        m = {"kind": kind, "path": path, "sha256": sha(data), "size": str(len(data)), "published": True}
        if kind == "xart_report":
            m["pass_status"] = "pass"
        if kind == "validation_report" and restricted:
            m.update(published=False, pass_status="pass", omission_reason=REASON)
        members.append(m)
    members.sort(key=lambda m: (m["kind"], m["path"]))
    head = {"schema": "qual-evidence-statement/1", "release": VERSION, "channel": "stable", "commit": COMMIT}
    return jcs({**head, "members": members})


def completeness(problems=(), restricted=()):
    return jcs(
        {
            "schema": "qual-evid-completeness/1",
            "release": VERSION,
            "status": "incomplete" if problems else "complete",
            "problems": [dict(zip(("kind", "path", "problem", "detail"), p)) for p in problems],
            "restricted": list(restricted),
        }
    )


def restricted_list():
    """The list of the release, with the validation report as one that stays out of the bundle."""
    source = (HERE.parents[3] / "release" / "evidence-members.toml").read_text(encoding="utf-8")
    head, rest = source.split('kind = "validation_report"', 1)
    body, tail = rest.split("\n[[member]]", 1)
    assert body.count('redistribution = "public"') == 1
    body = body.replace(
        'redistribution = "public"',
        f'redistribution = "restricted"\nomission_reason = "{REASON}"\n'
        'status = { field = "/result", pass = "ok", fail = "not ok" }',
    )
    return f'{head}kind = "validation_report"{body}\n[[member]]{tail}'.encode("utf-8")


def build():
    own = "sha256:" + sha(MANIFEST.read_bytes())
    other = "sha256:" + "0" * 64
    wrong = f'/kernel_manifest_digest: names "{other}", but kernel_manifest of the kernel manifest is {own}'
    files = {f"inputs/{source}": data for kind, source, data in reports() if kind != "kernel_manifest"}
    files.update(
        {
            "restricted.toml": restricted_list(),
            "expected/complete/statement.json": statement(False),
            "expected/complete/completeness.json": completeness(),
            "expected/restricted/statement.json": statement(True),
            "expected/restricted/completeness.json": completeness(
                restricted=["validation_report/validation-report.json"]
            ),
            "expected/missing-vex/completeness.json": completeness(
                [("vex", "vex/vex.json", "missing", "there is no sbom/vex.json")]
            ),
            "expected/wrong-kernel/completeness.json": completeness(
                [("ors_stats", "ors_stats/statistics.json", "mismatched", wrong)]
            ),
        }
    )
    return files


def main():
    check = "--check" in sys.argv[1:]
    stale = []
    for name, data in build().items():
        path = HERE / name
        if not check:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
        elif not path.is_file() or path.read_bytes() != data:
            stale.append(name)
    for name in stale:
        print(f"evid/assemble: {name} is stale")
    if not stale:
        print(f"evid/assemble: {len(build())} files up to date")
    return 1 if stale else 0


if __name__ == "__main__":
    sys.exit(main())
