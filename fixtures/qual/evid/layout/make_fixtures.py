#!/usr/bin/env python3
"""Fixtures of spec node QUAL.EVID.LAYOUT: the release-evidence statement.

Writes, next to this file:

- members.json: 11 invented members, one of each kind, not in order, one of them not published;
- statement.golden.json: the statement of these members;
- statement.golden.dsse.json: the same bytes in a DSSE envelope, signed with the published Ed25519
  test key of fixtures/dsse;
- cases.json: statements, each with the code of the error that the reader has to give (null for
  none) and whether schemas/qual/evidence-statement-1.schema.json accepts it.

The codes are written here from the rules of the spec node. No Rust code is run. All texts are ASCII
and no JSON number occurs, so sorted keys without spaces are the RFC 8785 form. When `jsonschema` is
installed, as in CI, every statement here is checked against the schema too.

  python fixtures/qual/evid/layout/make_fixtures.py           # write
  python fixtures/qual/evid/layout/make_fixtures.py --check   # fail if stale
"""

import copy
import hashlib
import importlib.util
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[3]
SCHEMA = ROOT / "schemas" / "qual" / "evidence-statement-1.schema.json"
PAYLOAD_TYPE = "application/vnd.fid.release-evidence+json"
COMMIT = hashlib.sha1(b"an invented commit").hexdigest()

spec = importlib.util.spec_from_file_location("dsse_ref", ROOT / "fixtures" / "dsse" / "make_fixtures.py")
dsse = importlib.util.module_from_spec(spec)
spec.loader.exec_module(dsse)


def member(kind, name, size, **extra):
    path = f"{kind}/{name}"
    digest = hashlib.sha256(path.encode("ascii")).hexdigest()
    return {"kind": kind, "path": path, "sha256": digest, "size": str(size), "published": True, **extra}


MEMBERS = [
    member("vex", "vex.json", 2210),
    member("sbom", "metrology-maven.cdx.json", 884213),
    member("kernel_manifest", "kernel-manifest.json", 51200),
    member("xart_report", "x86_64/report.json", 9120),
    member(
        "validation_report",
        "validation.json",
        120034,
        published=False,
        pass_status="pass",
        omission_reason='The terms of the "external" test do not allow passing on its reference values.',
    ),
    member("anomalies", "anomalies.json", 731),
    member("vuln_gate", "gate.json", 402, pass_status="pass"),
    member("ors_stats", "ors.json", 33012),
    member("replay_corpus", "corpus.json", 18222, pass_status="pass"),
    member("rdl_release", "release.json", 4096),
    member("change_impact", "impact.json", 5051),
]


def in_order(members):
    return sorted(members, key=lambda m: (m["kind"].encode(), m["path"].encode()))


def statement(members, release="1.4.0", channel="stable", commit=COMMIT):
    return {
        "schema": "qual-evidence-statement/1",
        "release": release,
        "channel": channel,
        "commit": commit,
        "members": members,
    }


def cases():
    """(name, code or None, whether the schema accepts it, statement)"""
    open_, closed = member("sbom", "a.json", 5), copy.deepcopy(MEMBERS[4])
    out = []

    def whole(name, code, schema, **change):
        s = statement([open_], **{k: v for k, v in change.items() if k in ("release", "channel", "commit")})
        out.append((name, code, schema, {**s, **{k: v for k, v in change.items() if k not in s or k == "members"}}))

    def one(name, code, schema, base=open_, drop=(), **change):
        m = {k: v for k, v in {**base, **change}.items() if k not in drop}
        out.append((name, code, schema, statement([m])))

    def path(name, code, schema, p, kind="sbom"):
        one(name, code, schema, kind=kind, path=p)

    S, P, R = "EVID-SCHEMA", "EVID-PATH", "EVID-RESTRICTED"
    whole("one member", None, True)
    whole("lts", None, True, channel="lts")
    whole("beta", None, True, release="1.4.0-beta.12", channel="beta")
    whole("nightly", None, True, release="0.0.0-nightly.20261231", channel="nightly")
    for release, channel in [
        ("v1.4.0", "stable"),
        ("1.4", "stable"),
        ("1.4.0.1", "stable"),
        ("1.04.0", "stable"),
        ("1.4.0-", "stable"),
        ("1.4.0-beta.1", "stable"),
        ("1.4.0-beta.1", "lts"),
        ("1.4.0", "beta"),
        ("1.4.0-beta.0", "beta"),
        ("1.4.0-beta.01", "beta"),
        ("1.4.0-rc.1", "beta"),
        ("1.4.0-beta.1", "nightly"),
        ("1.4.0-nightly.20261301", "nightly"),
        ("1.4.0-nightly.20261200", "nightly"),
        ("1.4.0-nightly.2026121", "nightly"),
        ("1.4.0-nightly.202612311", "nightly"),
        ("1.4.0-nightly.+2026121", "nightly"),
        ("1.4.0\n", "stable"),
        ("", "stable"),
    ]:
        whole(f"release {release!r} in {channel}", S, False, release=release, channel=channel)
    whole("unknown channel", S, False, channel="canary")
    whole("short commit", S, False, commit=COMMIT[:12])
    whole("commit in capitals", S, False, commit=COMMIT.upper())
    whole("unknown field", S, False, note="x")
    out.append(("other schema", S, False, {**statement([open_]), "schema": "qual-evidence-statement/2", "new": "x"}))
    out.append(("no commit", S, False, {k: v for k, v in statement([open_]).items() if k != "commit"}))
    out.append(("no members", S, False, statement([])))
    out.append(("members is no list", S, False, statement({})))
    out.append(("a member is a text", S, False, statement(["sbom/a.json"])))
    out.append(("the statement is a list", S, False, [statement([open_])]))

    one("largest size", None, True, size="9" * 15)
    for size in ["0", "", "05", "-5", "+5", "5.0", "5\n", "1" + "0" * 15, 5, None]:
        one(f"size {size!r}", S, False, size=size)
    digest = open_["sha256"]
    for what, value in [("short", digest[:63]), ("prefixed", "sha256:" + digest), ("in capitals", "A" * 64)]:
        one(f"digest {what}", S, False, sha256=value)
    one("no digest", S, False, drop=["sha256"])
    one("published is a text", S, False, published="true")
    one("published is missing", S, False, drop=["published"])
    one("unknown field of a member", S, False, url="https://example.org")
    for kind in ["SBOM", "provenance", "sbom ", ""]:
        one(f"kind {kind!r}", "EVID-KIND", False, kind=kind, path=f"{kind}/a.json")

    path("folders", None, True, "sbom/linux/x86_64/a.json")
    path("names near those of devices", None, True, "sbom/console/com/com10.json")
    path("longest path", None, True, "sbom/" + "a" * 115)
    path("path too long", P, False, "sbom/" + "a" * 116)
    for p in [
        "../x", "sbom/../x", "sbom/./x", "/sbom/a", "a.json", "sbom", "sbom/", "sbom//a", "sbom/a/", "sbom\\a",
        "sbom/a\\b", "sbom/A.json", "sbom/a b", "sbom/.a", "sbom/a.", "sbom/a./b", "sbom/a:b", "sbom/nul",
        "sbom/con.json", "sbom/x/lpt1.txt", "sbom/com0", "sbom/\u00e9", "sbom/a\n", "C:/a", "",
    ]:
        path(f"path {p!r}", P, False, p)
    path("folder of another kind", P, True, "vex/a.json")
    path("folder that only begins like the kind", P, False, "sbomx/a.json")

    one("not published", None, True, base=closed)
    one("not published and failed", None, True, base=closed, pass_status="fail")
    one("not published, no reason", R, False, base=closed, drop=["omission_reason"])
    one("not published, empty reason", R, False, base=closed, omission_reason="")
    one("not published, no status", R, False, base=closed, drop=["pass_status"])
    one("published with a reason", R, False, base=closed, published=True)
    one("published with a status", None, True, pass_status="fail")
    one("unknown status", S, False, base=closed, pass_status="skipped")
    one("status is null", S, False, base=closed, pass_status=None)
    one("longest reason", None, True, base=closed, omission_reason="x" * 500)
    one("reason too long", S, False, base=closed, omission_reason="x" * 501)
    one("reason of two lines", S, False, base=closed, omission_reason="a\nb")
    one("reason with a space before it", S, False, base=closed, omission_reason=" a")
    one("reason with hidden text order", S, True, base=closed, omission_reason="a\u202eb")

    twin = {**open_, "sha256": "0" * 64}
    later, below = member("sbom", "b.json", 5), member("sbom", "a.json/b", 5)
    out.append(("the same path twice", "EVID-DUP", True, statement([open_, twin])))
    out.append(("a file that is also a folder", P, True, statement([open_, below])))
    out.append(("members not in order", S, True, statement([later, open_])))
    return out


def build():
    golden = dsse.jcs(statement(in_order(MEMBERS)))
    seed = bytes.fromhex(dsse.RFC8032[0]["secret"])
    keyid = dsse.fingerprint(dsse.spki_ed25519(dsse.ed_public(seed)))
    signature = dsse.ed_sign(seed, dsse.pae(PAYLOAD_TYPE.encode("ascii"), golden))
    rows = [{"name": n, "code": c, "schema_accepts": a, "statement": s} for n, c, a, s in cases()]
    assert len({r["name"] for r in rows}) == len(rows)
    lines = ",\n".join(json.dumps(r, sort_keys=True) for r in rows)
    return {
        "members.json": (json.dumps(MEMBERS, indent=1) + "\n").encode("ascii"),
        "statement.golden.json": golden,
        "statement.golden.dsse.json": dsse.envelope(golden, PAYLOAD_TYPE, [(keyid, signature)]),
        "cases.json": f"[\n{lines}\n]\n".encode("ascii"),
    }


def check_schema():
    """The schema names the payload type, accepts the golden statement and sorts the cases."""
    schema = json.loads(SCHEMA.read_bytes())
    if schema["x-dsse-payload-type"] != PAYLOAD_TYPE:
        return ["the schema names another payload type"]
    try:
        import jsonschema
    except ImportError:
        print("evid/layout: jsonschema is not installed, the schema was not checked")
        return []
    jsonschema.Draft202012Validator.check_schema(schema)
    validator = jsonschema.Draft202012Validator(schema)
    rows = [("golden", True, statement(in_order(MEMBERS)))] + [(n, a, s) for n, _, a, s in cases()]
    return [f"{n}: the schema must {'accept' if a else 'refuse'} it" for n, a, s in rows if validator.is_valid(s) != a]


def main():
    check = "--check" in sys.argv[1:]
    bad = check_schema()
    files = build()
    for name, data in files.items():
        path = HERE / name
        if not check:
            path.write_bytes(data)
        elif not path.is_file() or path.read_bytes() != data:
            bad.append(f"{name} is stale")
    for line in bad:
        print(f"evid/layout: {line}")
    if not bad:
        print(f"evid/layout: {len(files)} files, {len(cases())} cases")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
