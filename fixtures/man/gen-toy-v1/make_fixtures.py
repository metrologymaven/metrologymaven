#!/usr/bin/env python3
"""Generate the KRN.MAN.MANI.GEN fixture `fixtures/man/gen-toy-v1` (CC-BY-4.0 project data).

Independent reference for `fid-manifest-gen core` and `finish`. Nothing here runs or imports the
Rust code. Hashes come from `hashlib`, TOML from `tomllib`, canonical JSON from `json` (sorted
keys, no whitespace; every value is an ASCII string, where that equals RFC 8785). The
implementation digests come from the KRN.MAN.MANI.IMPL oracle in
`fixtures/man/make_implclosure_fixtures.py` (imported, also pure Python), the facade self-test
digests from the KRN.NUM.FN golden file `fixtures/num/fn-selftest-v1.txt` (written by its own
Python model), and the toy WASM artifacts are assembled byte by byte below.

The toy kernel:

    ws/**                     the KRN.MAN.MANI.IMPL toy workspace (same files), plus the
                              generated-constant file shim/src/manifest_core_digest.rs (the
                              committed `None` form); two algorithms are registered:
                              fit.plane.lsq@1.10.0 (kfit) and geo.point.dist@1.2.0 (kgeo)
    cards/*.toml              their spec cards
    toolchain-record.json     a KRN.MAN.REPRO toolchain-and-flags record for the toy build
                              (canonical; its `lockfile` is the toy Cargo.lock digest)
    wasm-runtime.toml         replay runtime settings (KRN.MAN.WASM canonical form)
    solver-limits.json        a toy solver-limits file, in the format of
                              crates/fid-solv/solver-limits.json (KRN.SOLV.CONIC.WRAP)
    rdl-release.json          a frozen RDL release of two toy data sets (UNC.RDL.FREEZE.SET)
    rdl-freeze.json           the event that froze it, from the candidate (UNC.RDL.FREEZE.CMD)
    rdl-candidate.json        the same data sets as rdl-release-0.1.0-candidate.1: refused
    rdl-rc.json               the same as rdl-release-0.1.0-rc.1: refused
    native-gate.toml          the committed native_gate policy (`measured-only`)
    manifest-gen.toml         the generator configuration naming every source above
    artifacts.toml            the artifact list for `finish` (the toy WASM module, run through
                              the pinned runner `fid-wasm-check run`)
    wasm-imports.allow        import allowlist for the toy modules (fd_write only)
    artifacts/toy-kernel.wasm a WASI command that writes the self-report answer for this core
    artifacts/other-core.wasm the same for a different core (native_gate = gating): AC-3

Expected outputs:

    expected-core.json            stage one: the manifest with no artifacts (canonical)
    expected-core-digest.txt      the core digest, one line
    expected-constant.rs          the generated constant for that digest
    expected-self-report.json     the self-report answer (canonical KernelResult envelope)
    expected-manifest.json        stage two: the full manifest (canonical)
    expected-manifest-digest.txt  its digest, one line

Digest rules (spec node KRN.MAN.MANI.GEN, as built):

    source_tree_digest        SHA-256 of canonical {"excluded":[<constant path>],
                              "files":[{"path":..,"sha256":..},..]} over every tracked file of
                              the workspace except the generated constant, sorted by path bytes
    lockfile_digest           SHA-256 of <workspace>/Cargo.lock
    toolchain_digest          SHA-256 of the canonical toolchain record (its `digest`)
    replay_runtime            version = wasmtime_version; config_digest = SHA-256 of the file
    card_digest               SHA-256 of the card's canonical JSON (KRN.MAN.CARD-005)
    impl_digest               KRN.MAN.MANI.IMPL
    facade_selftest_digest    SHA-256 of canonical {"functions":[{"inputs":..,"name":..,
                              "outputs":..},..],"inputs_per_fn":"10000"} in self-test order
    solver_limits_digest      SHA-256 of the canonical limits file
    reference_suite_digest    SHA-256 of the canonical {"members":[..],"name":..,"schema":..}
                              of the RDL release, its `suite_digest`
    reference_results_digest  SHA-256 of the canonical array of its members alone
    core digest               SHA-256 of the canonical core (KRN.MAN.MANI.SCHEMA)

Usage: python make_fixtures.py [--check]
"""

import hashlib
import json
import sys
import tomllib
from pathlib import Path

HERE = Path(__file__).parent
MAN = HERE.parent
sys.path.insert(0, str(MAN))
import make_implclosure_fixtures as impl  # noqa: E402  (pure Python oracle of KRN.MAN.MANI.IMPL)

NUM_SELFTEST = MAN.parent / "num" / "fn-selftest-v1.txt"
CONSTANT = "shim/src/manifest_core_digest.rs"
QUERY = "kernel.manifest.core_digest@1.0.0"
ALGORITHMS = [
    ("fit.plane.lsq@1.10.0", "kfit", "cards/fit-plane-lsq.toml"),
    ("geo.point.dist@1.2.0", "kgeo", "cards/geo-point-dist.toml"),
]


def canon(value):
    return impl.canon(value)


def sha(data):
    return impl.sha(data)


def constant(digest):
    value = "None" if digest is None else 'Some("%s")' % digest
    return (
        "// @generated by `fid-manifest-gen core` (spec node KRN.MAN.MANI.GEN). Do not edit.\n"
        "// The committed file holds `None`; a release build overwrites it with the stage-one\n"
        "// manifest core digest before the kernel artifacts are built.\n"
        "\n"
        "/// Manifest core digest this artifact was built from (`None` outside a release build).\n"
        "pub const MANIFEST_CORE_DIGEST: Option<&str> = %s;\n" % value
    ).encode("ascii")


CARDS = {
    "cards/fit-plane-lsq.toml": (
        '# Toy spec card (fixture). Cite designators and clause numbers only.\n'
        'id = "fit.plane.lsq@1.10.0"\n'
        'title = "Toy least-squares plane"\n'
        'method = "Orthogonal-distance least squares through the centroid; toy fixture card."\n'
        'applicability = "At least 3 non-collinear points; toy fixture only."\n'
        'references = [\n  "ISO 10360-6:2001, clause 5 (test method for the software)",\n]\n'
        'determinism = "D0"\n'
        'input_arity = "1"\n'
        'failure_modes = [\n  "Collinear points leave the normal undefined.",\n]\n'
        'validation = "Pending: toy fixture card, no validation."\n'
    ).encode("ascii"),
    "cards/geo-point-dist.toml": (
        '# Toy spec card (fixture). Cite designators and clause numbers only.\n'
        'id = "geo.point.dist@1.2.0"\n'
        'title = "Toy point distance"\n'
        'method = "Euclidean distance between two points; toy fixture card."\n'
        'applicability = "Two finite points; toy fixture only."\n'
        'references = [\n  "ISO 10360-1:2000, clause 3 (vocabulary)",\n]\n'
        'determinism = "D0"\n'
        'input_arity = "2"\n'
        'failure_modes = [\n  "Non-finite coordinates are refused.",\n]\n'
        'validation = "Pending: toy fixture card, no validation."\n'
    ).encode("ascii"),
}

RUNTIME = (
    b'clock = "trap"\nfuel = 4000000000\ngrow_failure = "trap"\nmax_memory_size = 1073741824\n'
    b'max_wasm_stack = 1048576\nnan_canonicalization = true\nrelaxed_simd = false\nschema = "1"\n'
    b'threads = false\nwasmtime_version = "49.0.6"\n'
)

ALLOW = (
    b"# Import allowlist of the toy kernel modules (fixture gen-toy-v1).\n"
    b"wasi_snapshot_preview1 fd_write -- writes the self-report answer to standard output (fd 1)\n"
)

NATIVE_GATE = b'# native_gate policy (KRN.MAN.MANI). Changed only by the steering group.\nnative_gate = "measured-only"\n'

CONFIG = (
    b"# fid-manifest-gen configuration for the toy kernel (fixture gen-toy-v1).\n"
    b"# Paths are relative to this file; `constant` is relative to `workspace`.\n"
    b'schema = "1"\n'
    b'name = "toy-kernel"\n'
    b'semver = "0.1.0"\n'
    b'numeric_profile = "knp-1"\n'
    b'workspace = "ws"\n'
    b'tracked = "tracked-files.txt"\n'
    b'metadata = "metadata.json"\n'
    b'constant = "shim/src/manifest_core_digest.rs"\n'
    b'toolchain_record = "toolchain-record.json"\n'
    b'replay_runtime = "wasm-runtime.toml"\n'
    b'solver_limits = "solver-limits.json"\n'
    b'rdl_release = "rdl-release.json"\n'
    b'rdl_freeze = "rdl-freeze.json"\n'
    b'native_gate_policy = "native-gate.toml"\n'
    b'allowlist = ["kfit", "kgeo", "knum", "kstat", "vext"]\n'
    b"\n"
    b"[[algorithm]]\n"
    b'id = "geo.point.dist@1.2.0"\n'
    b'crate = "kgeo"\n'
    b'card = "cards/geo-point-dist.toml"\n'
    b"\n"
    b"[[algorithm]]\n"
    b'id = "fit.plane.lsq@1.10.0"\n'
    b'crate = "kfit"\n'
    b'card = "cards/fit-plane-lsq.toml"\n'
)

ARTIFACTS = (
    b"# Artifacts for `fid-manifest-gen finish` (fixture gen-toy-v1). Paths are relative to the\n"
    b"# directory finish runs in. The command is derived from the kind: a wasm artifact runs as\n"
    b"# `fid-wasm-check run <runtime> <allow> <file>` (the pinned runner).\n"
    b'runtime = "wasm-runtime.toml"\n'
    b'allow = "wasm-imports.allow"\n'
    b"\n"
    b"[[artifact]]\n"
    b'role = "wasm"\n'
    b'target = "wasm32-wasip1"\n'
    b'file = "artifacts/toy-kernel.wasm"\n'
)

ARTIFACTS_OTHER = ARTIFACTS.replace(b"toy-kernel.wasm", b"other-core.wasm")


# ---------------------------------------------------------------------------------------------
# A minimal WASI command module: _start writes fixed bytes to fd 1 with fd_write and returns
# (exit 0). Memory: iovec {ptr 16, len n} at 0, nwritten at 8, the bytes at 16.


def uleb(n):
    out = bytearray()
    while True:
        b = n & 0x7F
        n >>= 7
        if n:
            out.append(b | 0x80)
        else:
            out.append(b)
            return bytes(out)


def vec(items):
    return uleb(len(items)) + b"".join(items)


def name(s):
    b = s.encode("ascii")
    return uleb(len(b)) + b


def section(sid, body):
    return bytes([sid]) + uleb(len(body)) + body


def wasm_writer(payload):
    i32 = 0x7F
    types = vec([bytes([0x60, 4, i32, i32, i32, i32, 1, i32]), bytes([0x60, 0, 0])])
    imports = vec([name("wasi_snapshot_preview1") + name("fd_write") + bytes([0x00, 0x00])])
    funcs = vec([bytes([0x01])])
    memory = vec([bytes([0x00, 0x01])])
    exports = vec([name("memory") + bytes([0x02, 0x00]), name("_start") + bytes([0x00, 0x01])])
    code = bytes([0x00,  # no locals
                  0x41, 0x01, 0x41, 0x00, 0x41, 0x01, 0x41, 0x08,  # fd 1, iovs 0, 1 iovec, nwritten 8
                  0x10, 0x00, 0x1A, 0x0B])  # call fd_write, drop errno, end
    codes = vec([uleb(len(code)) + code])
    image = len(payload).to_bytes(4, "little")
    image = (16).to_bytes(4, "little") + image + bytes(8) + payload
    data = vec([bytes([0x00, 0x41, 0x00, 0x0B]) + uleb(len(image)) + image])
    return (b"\x00asm\x01\x00\x00\x00" + section(1, types) + section(2, imports) + section(3, funcs)
            + section(5, memory) + section(7, exports) + section(10, codes) + section(11, data))


def self_report(core_digest):
    """The canonical KernelResult envelope of the self-report query (KRN.MAN.KCI field rules)."""
    output = core_digest.encode("ascii")
    return canon({
        "algorithm": QUERY,
        "input_digests": [],
        "output": output.hex(),
        "output_digest": sha(output),
        "params_digest": sha(b""),
    })


# ---------------------------------------------------------------------------------------------


def facade_selftest_digest():
    rows = []
    for line in NUM_SELFTEST.read_text(encoding="utf-8").splitlines():
        if not line or line.startswith("#"):
            continue
        f = line.split(" ")
        rows.append({"inputs": f[4], "name": f[0], "outputs": f[5]})
    assert [r["name"] for r in rows] == ["sqrt", "sin", "cos", "tan", "asin", "acos", "atan", "atan2",
                                         "exp", "ln", "hypot", "cbrt"]
    return sha(canon({"functions": rows, "inputs_per_fn": "10000"}))


def build():
    out = {}
    files = dict(impl.FILES)
    files[CONSTANT] = constant(None)
    for rel, data in files.items():
        out["ws/" + rel] = data
    tracked = sorted(files, key=lambda n: n.encode("utf-8"))
    out["tracked-files.txt"] = "".join(n + "\n" for n in tracked).encode("utf-8")
    meta = impl.metadata()
    out["metadata.json"] = meta
    out.update(CARDS)
    out["wasm-runtime.toml"] = RUNTIME
    out["wasm-imports.allow"] = ALLOW
    out["native-gate.toml"] = NATIVE_GATE
    out["manifest-gen.toml"] = CONFIG
    out["artifacts.toml"] = ARTIFACTS
    out["artifacts-other-core.toml"] = ARTIFACTS_OTHER

    lock_digest = sha(files["Cargo.lock"])
    record = canon({
        "artifact": {"bin": "toy-kernel", "package": "toy-kernel", "profile": "kernel-artifact",
                     "target": "wasm32-wasip1"},
        "lockfile": lock_digest,
        "profile": {"codegen-units": "int:1", "debug": "bool:false", "debug-assertions": "bool:false",
                    "incremental": "bool:false", "inherits": "str:release", "lto": "str:fat",
                    "opt-level": "int:3", "overflow-checks": "bool:false", "panic": "str:abort",
                    "strip": "str:symbols"},
        "remap": {"cargo_home": "/fid/cargo-home", "target_dir": "/fid/target", "vendor": "/fid/vendor",
                  "workspace": "/fid/src"},
        "rustflags": ["-C", "target-cpu=generic", "-C", "target-feature=-relaxed-simd,-simd128"],
        "schema": "fid-kernel-build/1",
        "target_features": ["bulk-memory", "multivalue", "mutable-globals", "nontrapping-fptoint",
                            "reference-types", "sign-ext"],
        "toolchain": {"channel": "1.89.0", "commit_hash": "29483883eed69d5fb4db01964cdf2af4d86e9cb2",
                      "llvm_version": "20.1.7"},
    })
    out["toolchain-record.json"] = record
    limits = canon({
        "constants": {"equilibrate_enable": True, "max_iter": 200, "tol_feas": "3ddb7cdfd9d7bdbb"},
        "name": "fid-solv.conic.limits",
        "version": 1,
    })
    out["solver-limits.json"] = limits
    members = [{"digest": sha(b"toy record " + i.encode("ascii")), "id": i}
               for i in ("rdl:G/fit.toy.ls/one/0001", "rdl:G/fit.toy.ls/two/0001")]
    release = {"members": members, "name": "rdl-release-0.1.0", "schema": "rdl-release/v1"}
    suite, results = sha(canon(release)), sha(canon(members))
    out["rdl-release.json"] = canon(dict(release, suite_digest=suite))
    for part in ("candidate", "rc"):
        early = dict(release, name=f"rdl-release-0.1.0-{part}.1")
        out[f"rdl-{part}.json"] = canon(dict(early, suite_digest=sha(canon(early))))
        if part == "candidate":
            source = {"name": early["name"], "suite_digest": sha(canon(early))}
            out["rdl-freeze.json"] = canon({"release": dict(release, suite_digest=suite), "schema": "rdl-freeze/v1",
                                            "source": source})

    # Source tree: every tracked file except the generated constant.
    source = canon({
        "excluded": [CONSTANT],
        "files": [{"path": p, "sha256": sha(files[p])} for p in tracked if p != CONSTANT],
    })
    inputs = json.dumps({
        "algorithms": [a for a, _, _ in ALGORITHMS],
        "registrations": [{"algorithm": a, "crate": c} for a, c, _ in ALGORITHMS],
        "allowlist": impl.ALLOWLIST,
    }).encode("utf-8")
    impl_table, closures = impl.oracle(meta, inputs, files)
    impl_by_id = {r["algorithm"]: r["impl_digest"] for r in impl_table}
    # Hand-labelled closures (the constant's directory shim/ is not a crate of any closure).
    assert closures == {"fit.plane.lsq@1.10.0": ["kfit", "kgeo", "knum"], "geo.point.dist@1.2.0": ["kgeo", "knum"]}
    algorithms = []
    for alg, _, card in sorted(ALGORITHMS, key=lambda a: impl.alg_key(a[0])):
        fields = tomllib.loads(CARDS[card].decode("ascii"))
        assert fields["id"] == alg
        algorithms.append({"card_digest": sha(canon(fields)), "id": alg, "impl_digest": impl_by_id[alg]})
    runtime = tomllib.loads(RUNTIME.decode("ascii"))

    def core(native_gate):
        return {
            "algorithms": algorithms,
            "facade_selftest_digest": facade_selftest_digest(),
            "lockfile_digest": lock_digest,
            "name": "toy-kernel",
            "native_gate": native_gate,
            "numeric_profile": "knp-1",
            "reference_results_digest": results,
            "reference_suite_digest": suite,
            "replay_runtime": {"config_digest": sha(RUNTIME), "version": runtime["wasmtime_version"]},
            "schema_version": "1",
            "semver": "0.1.0",
            "solver_limits_digest": sha(limits),
            "source_tree_digest": sha(source),
            "toolchain_digest": sha(record),
        }

    the_core = core(tomllib.loads(NATIVE_GATE.decode("ascii"))["native_gate"])
    core_digest = sha(canon(the_core))
    other_digest = sha(canon(core("gating")))
    assert other_digest != core_digest
    out["expected-core.json"] = canon({"artifacts": [], "core": the_core, "core_digest": core_digest})
    out["expected-core-digest.txt"] = (core_digest + "\n").encode("ascii")
    out["expected-constant.rs"] = constant(core_digest)
    answer = self_report(core_digest)
    out["expected-self-report.json"] = answer
    toy = wasm_writer(answer)
    out["artifacts/toy-kernel.wasm"] = toy
    out["artifacts/other-core.wasm"] = wasm_writer(self_report(other_digest))
    manifest = canon({
        "artifacts": [{"role": "wasm", "sha256": sha(toy), "target": "wasm32-wasip1"}],
        "core": the_core,
        "core_digest": core_digest,
    })
    out["expected-manifest.json"] = manifest
    out["expected-manifest-digest.txt"] = (sha(manifest) + "\n").encode("ascii")
    return out


def main():
    check = "--check" in sys.argv[1:]
    out = build()
    on_disk = set()
    for p in HERE.rglob("*"):
        if p.is_file() and p.name != "make_fixtures.py" and "__pycache__" not in p.parts:
            on_disk.add(p.relative_to(HERE).as_posix())
    stale = sorted(on_disk - set(out))
    bad = []
    for rel, data in sorted(out.items()):
        path = HERE / rel
        if check:
            if not path.is_file() or path.read_bytes() != data:
                bad.append(rel)
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
    if check:
        if bad or stale:
            for rel in bad:
                print("stale or missing: " + rel)
            for rel in stale:
                print("unexpected file: " + rel)
            sys.exit(1)
        print("gen-toy-v1: %d files up to date" % len(out))
    elif stale:
        for rel in stale:
            print("unexpected file (remove by hand): " + rel)
        sys.exit(1)


if __name__ == "__main__":
    main()
