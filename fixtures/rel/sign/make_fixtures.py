#!/usr/bin/env python3
"""Fixtures of ECO.REL.SIGN.CUSTODY (CC-BY-4.0 project data) and an independent reference.

Writes a release that was approved (ok/, ok-approval.json), an LTS release (lts/, lts-approval.json), a
nightly build (nightly/), and the envelopes, OpenSSH signatures and records `rel sign` has to make of them. All signatures are computed here, with the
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
    return canon({**record, "run_id": "4711", "started_by": "b-person", "tag": tag}), digest


def gates(channel, tag):
    return canon(
        {"channel": channel, "disabled_venues": [], "gates": [], "pre_tag": False, "release": tag,
         "schema": "release-gates/1", "stage": "approval", "verdict": "pass"}
    )


def evidence(channel, version):
    return canon({"channel": channel, "commit": COMMIT, "members": [], "release": version, "schema": "qual-evidence-statement/1"})


def record(keyid, digest, tag, changed):
    rows = [{"name": n, "approved_sha256": sha(a), "sha256": sha(b)} for n, a, b in changed]
    return canon({"changed_by_signing": rows, "keyid": keyid, "presign_digest": digest, "run_id": "4711", "tag": tag})


def keyid(seed):
    return sha(bytes.fromhex("302a300506032b6570032100") + dsse.ed_public(seed))


def build():
    out = {}
    read = lambda name: (CHANNEL / name).read_bytes()  # noqa: E731
    artefacts = {p.name: p.read_bytes() for p in sorted((CHANNEL / "artefacts").iterdir())}
    # The systems sign the Windows files and the .rpm, so those had other bytes when they were approved.
    signed = [n for n in artefacts if "windows" in n or n.endswith(".rpm")]
    presign = {n: b"unsigned " + b if n in signed else b for n, b in artefacts.items()}
    presign["release-gates.json"] = gates("stable", "v1.4.0")
    out["ok-approval.json"], digest = approval(presign, "v1.4.0")
    summed = {n: b for n, b in artefacts.items() if not n.endswith(".spdx.json")}
    stable = {
        **sums(summed, "1.4.0"),
        "release-manifest.json": read("expected-manifest.json"),
        "evidence-statement.json": evidence("stable", "1.4.0"),
        "feeds/stable.json": read("expected-stable.json"),
    }
    out["expected-ok/signing-record.json"] = record(
        keyid(KEYS["release"]), digest, "v1.4.0", [(n, presign[n], artefacts[n]) for n in sorted(signed)]
    )

    # An LTS release whose feed keeps the line of an older one.
    feed = json.loads(read("expected-lts.json"))
    older = json.loads(json.dumps(feed["lines"][0]).replace("1.2.4", "1.0.9").replace('"1.2"', '"1.0"'))
    previous = canon({**feed, "lines": [older], "sequence": feed["sequence"] - 1})
    lts_presign = {"previous-feed.json": previous, "release-gates.json": gates("lts", "v1.2.4")}
    out["lts-approval.json"], lts_digest = approval(lts_presign, "v1.2.4")
    lts = {
        **sums({}, "1.2.4"),
        "release-manifest.json": read("manifest-lts.json"),
        "evidence-statement.json": evidence("lts", "1.2.4"),
        "feeds/lts.json": canon({**feed, "lines": [older, *feed["lines"]]}),
    }
    out["expected-lts/signing-record.json"] = record(keyid(KEYS["release"]), lts_digest, "v1.2.4", [])

    manifest = read("manifest-nightly.json")
    nightly = {
        **sums({}, json.loads(manifest)["version"]),
        "release-manifest.json": manifest,
        "feeds/nightly.json": read("expected-nightly.json"),
    }
    out |= {f"ok/presign/{n}": b for n, b in presign.items()}
    out |= {f"lts/presign/{n}": b for n, b in lts_presign.items()}
    kinds = {"sums-statement": "release-sums", "release-manifest": "release-manifest", "evidence-statement": "release-evidence"}
    for folder, key, files in (("ok", "release", stable), ("lts", "release", lts), ("nightly", "nightly", nightly)):
        seed = KEYS[key]
        for name, b in files.items():
            out[f"{folder}/statements/{name}"] = b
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
