#!/usr/bin/env python3
"""Update bundles and key transitions of PLAT.DEPLOY.UPDATE.VERIFY and .KEYROT (CC-BY-4.0).

TEST KEYS, NEVER TRUST: every key here comes from the seed sha256("mm update test key <name>") and
signs fixtures only. Ed25519 is written out below (RFC 8032 section 5.1) and checked against the
RFC's first test vector, so the fixtures need no library and no Rust code.

Writes keys/ (public keys as PEM, transition statements) and the bundles ok/, ok-rotated/,
tampered-file/, unsigned/, signed-by-unknown/, wrong-type/ and extra-file/.

Usage: python fixtures/plat/deploy/update/make_fixtures.py [--check]
"""

import base64
import hashlib
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
P = 2**255 - 19
L = 2**252 + 27742317777372353535851937790883648493
DD = -121665 * pow(121666, P - 2, P) % P


def add(a, b):
    x1, y1, z1, t1 = a
    x2, y2, z2, t2 = b
    A, B = (y1 - x1) * (y2 - x2) % P, (y1 + x1) * (y2 + x2) % P
    C, D = 2 * t1 * t2 * DD % P, 2 * z1 * z2 % P
    E, F, G, H = B - A, D - C, D + C, B + A
    return E * F % P, G * H % P, F * G % P, E * H % P


def mul(k, pt):
    out = (0, 1, 1, 0)
    while k:
        if k & 1:
            out = add(out, pt)
        pt, k = add(pt, pt), k >> 1
    return out


def base_point():
    y = 4 * pow(5, P - 2, P) % P
    xx = (y * y - 1) * pow(DD * y * y + 1, P - 2, P) % P
    x = pow(xx, (P + 3) // 8, P)
    if (x * x - xx) % P:
        x = x * pow(2, (P - 1) // 4, P) % P
    x = P - x if x & 1 else x
    return x, y, 1, x * y % P


BASE = base_point()


def encode(pt):
    zi = pow(pt[2], P - 2, P)
    x, y = pt[0] * zi % P, pt[1] * zi % P
    return (y | (x & 1) << 255).to_bytes(32, "little")


def expand(seed):
    h = hashlib.sha512(seed).digest()
    a = int.from_bytes(h[:32], "little") & (1 << 254) - 8 | 1 << 254
    return a, h[32:]


def public(seed):
    return encode(mul(expand(seed)[0], BASE))


def sign(seed, msg):
    a, prefix = expand(seed)
    A = public(seed)
    h = lambda *p: int.from_bytes(hashlib.sha512(b"".join(p)).digest(), "little") % L  # noqa: E731
    r = h(prefix, msg)
    R = encode(mul(r, BASE))
    return R + ((r + h(R, A, msg) * a) % L).to_bytes(32, "little")


def self_check():
    seed = bytes.fromhex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60")
    assert public(seed).hex() == "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
    assert sign(seed, b"").hex().startswith("e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155")


def seed(name):
    return hashlib.sha256(f"mm update test key {name}".encode()).digest()


def spki(name):
    return bytes.fromhex("302a300506032b6570032100") + public(seed(name))


def keyid(name):
    return hashlib.sha256(spki(name)).hexdigest()


def pem(name):
    return f"-----BEGIN PUBLIC KEY-----\n{base64.b64encode(spki(name)).decode()}\n-----END PUBLIC KEY-----\n"


def canon(v):
    return json.dumps(v, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()


def envelope(payload, kind, signer):
    pae = b"DSSEv1 %d %s %d %s" % (len(kind), kind.encode(), len(payload), payload)
    return {
        "payload": base64.b64encode(payload).decode(),
        "payloadType": kind,
        "signatures": [{"keyid": keyid(signer), "sig": base64.b64encode(sign(seed(signer), pae)).decode()}],
    }


TRANSITION = "application/vnd.fid.key-transition+json"
UPDATE = "application/vnd.fid.update-bundle+json"


def transition(old, new, first, signer=None, cls="release"):
    payload = {
        "old_keyid": keyid(old), "new_keyid": keyid(new), "class": cls,
        "effective_from_version": first, "published_at": "2027-03-01T00:00:00Z",
    }
    return envelope(canon(payload), TRANSITION, signer or old)


FILES = {
    "app/fid.exe": b"stub program of the update fixtures\n",
    "app/licences/LICENSE.md": b"stub licence text\n",
    "app/platform/support-matrix.toml": b"schema_version = 1\n",
    "install-manifest.json": b"{}",
}


def manifest(**more):
    rows = [{"relpath": p, "sha256": "sha256:" + hashlib.sha256(d).hexdigest(), "size": len(d)} for p, d in sorted(FILES.items())]
    out = {
        "schema_version": 1, "version": "1.3.0", "channel": "stable", "os": "windows", "arch": "x86_64",
        "from_versions": ">=1.1.0, <1.3.0", "files": rows,
    }
    out.update(more)
    return canon(out)


def outputs():
    out = {f"keys/{n}.pem": pem(n).encode() for n in "ABCDN"}
    steps = {
        "a-to-b": transition("A", "B", "1.2.0"),
        "b-to-c": transition("B", "C", "1.3.0"),
        "a-to-d-signed-by-d": transition("A", "D", "1.2.0", signer="D"),
        "a-to-n-nightly": transition("A", "N", "1.2.0", cls="nightly"),
    }
    for name, e in steps.items():
        out[f"keys/{name}.dsse.json"] = canon(e)

    def bundle(name, env, files=FILES):
        for path, data in files.items():
            out[f"{name}/{path}"] = data
        out[f"{name}/update-manifest.dsse.json"] = canon(env)

    good = envelope(manifest(), UPDATE, "A")
    bundle("ok", good)
    rotated = manifest(key_transitions=[steps["a-to-b"], steps["b-to-c"]], new_keys=[pem("B"), pem("C")])
    bundle("ok-rotated", envelope(rotated, UPDATE, "C"))
    # Key C signs from 1.3.0 on, so it cannot sign 1.2.9.
    early = manifest(version="1.2.9", key_transitions=[steps["a-to-b"], steps["b-to-c"]], new_keys=[pem("B"), pem("C")])
    bundle("rotated-too-early", envelope(early, UPDATE, "C"))
    # B signs from 1.4.0 on, so what it says about C from 1.0.0 on counts from 1.4.0 on.
    late = [transition("A", "B", "1.4.0"), transition("B", "C", "1.0.0")]
    wide = manifest(key_transitions=late, new_keys=[pem("B"), pem("C")])
    bundle("rotated-passed-on", envelope(wide, UPDATE, "C"))
    # Two signatures: by a key that is not valid for 1.3.0 yet, and by the shipped one. Both orders of
    # the fingerprints occur.
    for new in "BCD":
        both = manifest(key_transitions=[transition("A", new, "1.4.0")], new_keys=[pem(new)])
        env = envelope(both, UPDATE, new)
        env["signatures"] += envelope(both, UPDATE, "A")["signatures"]
        bundle(f"two-signatures-{new.lower()}", env)
    bundle("tampered-file", good, dict(FILES, **{"app/fid.exe": FILES["app/fid.exe"].replace(b"stub", b"Stub")}))
    bundle("extra-file", good, dict(FILES, **{"app/extra.dll": b"x"}))
    bundle("signed-by-unknown", envelope(manifest(), UPDATE, "C"))
    bundle("wrong-type", envelope(manifest(), "application/vnd.in-toto+json", "A"))
    bundle("bad-path", envelope(manifest(files=[{"relpath": "../fid", "sha256": "sha256:" + "0" * 64, "size": 0}]), UPDATE, "A"))
    bundle("unsigned", good)
    del out["unsigned/update-manifest.dsse.json"]
    out["unsigned/update-manifest.json"] = manifest()
    return out


def main():
    self_check()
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
