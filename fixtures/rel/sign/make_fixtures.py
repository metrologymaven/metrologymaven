#!/usr/bin/env python3
"""Fixtures of ECO.REL.SIGN.CUSTODY (CC-BY-4.0 project data) and an independent reference.

Writes a release that was approved (ok/, ok-approval.json) and whose .rpm was signed
afterwards, an LTS release (lts/, lts-approval.json), a nightly build (nightly/), and the statements,
envelopes, OpenSSH signatures and records `rel sign` has to make of them. All signatures are computed here, with the
Ed25519 and PAE code of fixtures/dsse/make_fixtures.py (Python only, checked against RFC 8032).

TEST KEYS, NEVER TRUST: release-NEVER-TRUST.pem and nightly-NEVER-TRUST.pem are the published seeds of
RFC 8032 section 7.1, TEST 1 and TEST 2. Everybody has them.

Usage: python fixtures/rel/sign/make_fixtures.py [--check]
"""

import base64
import hashlib
import importlib.util
import json
import struct
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
CHANNEL = HERE.parent / "channel"
SPEC = importlib.util.spec_from_file_location("dsse", HERE.parents[1] / "dsse" / "make_fixtures.py")
dsse = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(dsse)

COMMIT = "c" * 40
KEYS = {name: bytes.fromhex(row["secret"]) for name, row in zip(("release", "nightly"), dsse.RFC8032)}


def canon(v):
    # Keys, texts and whole numbers only, so sorted compact JSON is RFC 8785.
    return json.dumps(v, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()


def sha(b):
    return hashlib.sha256(b).hexdigest()


def pem(seed):
    der = bytes.fromhex("302e020100300506032b657004220420") + seed
    return b"-----BEGIN PRIVATE KEY-----\n" + base64.b64encode(der) + b"\n-----END PRIVATE KEY-----\n"


def envelope(kind, payload, seed):
    sig = dsse.ed_sign(seed, dsse.pae(kind.encode(), payload))
    signatures = [{"keyid": keyid(seed), "sig": base64.b64encode(sig).decode()}]
    return canon({"payload": base64.b64encode(payload).decode(), "payloadType": kind, "signatures": signatures})


def field(b):
    return struct.pack(">I", len(b)) + b


def ssh_public(seed):
    return field(b"ssh-ed25519") + field(dsse.ed_public(seed))


def ssh_signature(message, seed):
    """OpenSSH PROTOCOL.sshsig."""
    head = [b"fid-release", b"", b"sha512"]
    signed = b"SSHSIG" + b"".join(map(field, [*head, hashlib.sha512(message).digest()]))
    signature = field(b"ssh-ed25519") + field(dsse.ed_sign(seed, signed))
    blob = b"SSHSIG" + struct.pack(">I", 1) + b"".join(map(field, [ssh_public(seed), *head, signature]))
    text = base64.b64encode(blob).decode()
    lines = [text[i : i + 70] for i in range(0, len(text), 70)]
    return "\n".join(["-----BEGIN SSH SIGNATURE-----", *lines, "-----END SSH SIGNATURE-----", ""]).encode()


def sums(artefacts, version):
    rows = [{"name": n, "sha256": sha(b), "size": str(len(b))} for n, b in sorted(artefacts.items())]
    text = "".join(f"{r['sha256']}  {r['name']}\n" for r in rows).encode()
    return {"SHA256SUMS": text, "sums-statement.json": canon({"artefacts": rows, "release": version})}


def approval(presign, tag):
    digest = "sha256:" + sha(canon([{"name": n, "sha256": "sha256:" + sha(b)} for n, b in sorted(presign.items())]))
    record = {"approved_at": "2026-12-01T09:00:00Z", "approver": "a-person", "presign_digest": digest}
    return canon({**record, "run_id": "4711", "started_by": ["b-person", "c-person"], "tag": tag}), digest


def gates(channel, tag):
    return canon(
        {"channel": channel, "disabled_venues": [], "gates": [], "pre_tag": False, "release": tag,
         "schema": "release-gates/1", "stage": "approval", "verdict": "pass"}
    )


def member(kind, path, content):
    return {"kind": kind, "path": path, "published": True, "sha256": sha(content), "size": len(content)}


def evidence(channel, version, sboms):
    members = [member("notes", "evidence/notes.md", b"notes")]
    members += [member("sbom", f"evidence/{n}", b) for n, b in sorted(sboms.items())]
    return canon({"channel": channel, "commit": COMMIT, "members": members, "release": version, "schema": "qual-evidence-statement/1"})


def sbom(name, content, version="1.4.0"):
    packages = [
        {"SPDXID": "SPDXRef-artefact", "name": name, "checksums": [{"algorithm": "SHA256", "checksumValue": sha(content)}]},
        {"SPDXID": "SPDXRef-a", "name": "a-crate", "checksums": [{"algorithm": "SHA256", "checksumValue": "1" * 64}]},
    ]
    return canon({"name": name, "packages": packages, "spdxVersion": "SPDX-2.3", "version": version})


def keyid(seed):
    return sha(bytes.fromhex("302a300506032b6570032100") + dsse.ed_public(seed))


def record(digest, tag, changed):
    rows = [{"name": n, "approved_sha256": sha(a), "sha256": sha(b)} for n, a, b in changed]
    who = {"approver": "a-person", "keyid": keyid(KEYS["release"]), "presign_digest": digest, "run_id": "4711"}
    return canon({"changed_by_signing": rows, **who, "tag": tag})


def rpm(name, signature=b""):
    """The four parts of an .rpm: lead, signature header (268 RSA signature, 273 digest of the header), header,
    payload."""
    def header(tags):
        store = b"".join(value for _, _, _, value in tags)
        rows, at = b"", 0
        for tag, kind, count, value in tags:
            rows += struct.pack(">IIII", tag, kind, at, count)
            at += len(value)
        h = b"\x8e\xad\xe8\x01" + bytes(4) + struct.pack(">II", len(tags), len(store)) + rows + store
        return h + bytes(-len(h) % 8)
    main = header([(1000, 6, 1, b"header of it!\0")])
    digest = [(273, 6, 1, sha(main).encode() + b"\0")]
    signed = [(268, 7, len(signature), signature)] if signature else []
    return b"\xed\xab\xee\xdb" + bytes(92) + header(signed + digest) + main + name.encode()


def with_files(doc, files):
    """The document with the digests and sizes of these files."""
    return canon({**doc, "artefacts": [
        {**a, "sha256": sha(files[a["name"]]), "size": len(files[a["name"]])} for a in doc["artefacts"]
    ]})


def build():
    out = {}
    read = lambda name: json.loads((CHANNEL / name).read_bytes())  # noqa: E731
    signed_by_system = lambda n: "windows" in n or ".rpm" in n  # noqa: E731

    # What was built, and what the systems made of it. Every package of the manifest, and an SBOM of each.
    manifest = read("expected-manifest.json")
    rows = [a for a in manifest["artefacts"] if a["kind"] == "package"]
    row = next(a for a in manifest["artefacts"] if a["kind"] == "sbom")
    base = row["name"].removesuffix(".spdx.json")
    rows += [{**row, "name": f"{a['name']}.spdx.json", "url": row["url"].replace(base, a["name"])} for a in rows]
    manifest["artefacts"] = sorted(rows, key=lambda a: a["name"])
    packages = [a["name"] for a in rows if a["kind"] == "package"]
    # The .msi and .zip stay as they are here; rel/same has the tests of what a signature changes in them.
    before = {n: rpm(n) if ".rpm" in n else f"content of {n}\n".encode() for n in packages}
    after = {n: rpm(n, b"a signature") if ".rpm" in n else b for n, b in before.items()}
    before |= {f"{n}.spdx.json": sbom(n, before[n]) for n in packages}
    after |= {f"{n}.spdx.json": sbom(n, after[n]) for n in packages}
    changed = sorted(n for n in before if before[n] != after[n])
    assert len(changed) == 2
    system = sorted(n for n in before if signed_by_system(n))

    def drafts(files):
        feed = read("expected-stable.json")
        shown = {"name", "os", "arch", "sha256", "size", "url"}
        full = json.loads(with_files(manifest, files))
        latest = [{k: a[k] for k in shown} for a in full["artefacts"] if a["kind"] == "package"]
        feed["latest"]["artefacts"] = latest
        sboms = {n: b for n, b in files.items() if n.endswith(".spdx.json")}
        return {
            "release-manifest.json": canon(full),
            "evidence-statement.json": evidence("stable", "1.4.0", sboms),
            "feed.json": canon(feed),
        }

    def statements(drafts, files, version, channel):
        final = {n.replace("feed.json", f"feeds/{channel}.json"): b for n, b in drafts.items()}
        return {**final, **sums({n: b for n, b in files.items() if not n.endswith(".spdx.json")}, version)}

    ok = {**before, **drafts(before), "release-gates.json": gates("stable", "v1.4.0")}
    out["ok-approval.json"], digest = approval(ok, "v1.4.0")
    out |= {f"ok/presign/{n}": b for n, b in ok.items()}
    out |= {f"ok/signed/{n}": after[n] for n in system}
    found = [{"name": n, "sha256": sha(after[n]), "signature": "verified"} for n in system if not n.endswith(".spdx.json")]
    out["ok/os-readiness.json"] = canon({"channel": "stable", "files": found, "mode": "production", "verdict": "pass"})
    stable = statements(drafts(after), after, "1.4.0", "stable")
    stable["signing-record.json"] = record(digest, "v1.4.0", [(n, before[n], after[n]) for n in changed])

    # An LTS release without files, whose feed keeps the line of an older one.
    feed = read("expected-lts.json")
    older = json.loads(json.dumps(feed["lines"][0]).replace("1.2.4", "1.0.9").replace('"1.2"', '"1.0"'))
    previous = canon({**feed, "lines": [older], "sequence": feed["sequence"] - 1})
    lts_drafts = {
        "release-manifest.json": canon(read("manifest-lts.json")),
        "evidence-statement.json": evidence("lts", "1.2.4", {}),
        "feed.json": canon({**feed, "lines": [older, *feed["lines"]]}),
    }
    lts_presign = {
        **lts_drafts,
        "previous-feed.dsse.json": envelope("application/vnd.fid.channel-feed+json", previous, KEYS["release"]),
        "release-gates.json": gates("lts", "v1.2.4"),
    }
    out["lts-approval.json"], lts_digest = approval(lts_presign, "v1.2.4")
    out |= {f"lts/presign/{n}": b for n, b in lts_presign.items()}
    lts = {**statements(lts_drafts, {}, "1.2.4", "lts"), "signing-record.json": record(lts_digest, "v1.2.4", [])}

    nightly_drafts = {
        "release-manifest.json": canon(read("manifest-nightly.json")),
        "feed.json": canon(read("expected-nightly.json")),
    }
    out |= {f"nightly/presign/{n}": b for n, b in nightly_drafts.items()}
    version = read("manifest-nightly.json")["version"]
    nightly = statements(nightly_drafts, {}, version, "nightly")
    nightly["signing-record.json"] = canon({"changed_by_signing": [], "keyid": keyid(KEYS["nightly"]), "tag": f"v{version}"})

    kinds = {"sums-statement": "release-sums", "release-manifest": "release-manifest",
             "evidence-statement": "release-evidence", "signing-record": "signing-record"}
    for folder, key, files in (("ok", "release", stable), ("lts", "release", lts), ("nightly", "nightly", nightly)):
        seed = KEYS[key]
        for name, b in files.items():
            out[f"expected-{folder}/{name}"] = b
            if name == "SHA256SUMS":
                out[f"expected-{folder}/SHA256SUMS.sig"] = ssh_signature(b, seed)
                continue
            stem = name.removesuffix(".json")
            kind = f"application/vnd.fid.{kinds.get(stem, 'channel-feed')}+json"
            out[f"expected-{folder}/{stem}.dsse.json"] = envelope(kind, b, seed)
        out[f"{key}-NEVER-TRUST.pem"] = pem(seed)
        line = f'{key}@test.invalid namespaces="fid-release" ssh-ed25519 {base64.b64encode(ssh_public(seed)).decode()} TEST KEY, NEVER TRUST\n'
        out[f"{key}-allowed-signers"] = line.encode()
    return out


def main():
    for row in dsse.RFC8032:
        seed = bytes.fromhex(row["secret"])
        assert dsse.ed_public(seed).hex() == row["public"]
        assert dsse.ed_sign(seed, bytes.fromhex(row["message"])).hex() == row["signature"]
    want = build()
    if sys.argv[1:] == ["--check"]:
        have = {p.relative_to(HERE).as_posix() for p in HERE.rglob("*") if p.is_file() and "__pycache__" not in p.parts}
        bad = sorted(n for n, b in want.items() if n not in have or (HERE / n).read_bytes() != b)
        bad += sorted(have - set(want) - {"make_fixtures.py"})
        if bad:
            sys.exit("differ: " + ", ".join(bad))
        print(f"rel/sign: {len(want)} files match")
        return
    for name, b in want.items():
        (HERE / name).parent.mkdir(parents=True, exist_ok=True)
        (HERE / name).write_bytes(b)


if __name__ == "__main__":
    main()
