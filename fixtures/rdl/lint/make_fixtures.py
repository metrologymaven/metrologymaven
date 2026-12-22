"""The records, the expected denylist and the canary crates of UNC.RDL.LINT.

Standard library only. The records are invented (CC-BY-4.0). The decimals come from the exact value
of each double (`decimal`, half to even), not from a float formatter.

    python3 fixtures/rdl/lint/make_fixtures.py [--check]
"""

import hashlib
import json
import struct
import sys
from decimal import ROUND_HALF_EVEN, Context, Decimal
from pathlib import Path

HERE = Path(__file__).parent

STALE = []


def put(path, data):
    """Writes a file, or with `--check` compares it."""
    if "--check" not in sys.argv[1:]:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data.encode())
    elif not path.exists() or path.read_bytes() != data.encode():
        STALE.append(str(path.relative_to(HERE)))


def bits(v):
    return "0x" + struct.pack(">d", v).hex()


def record(rid, tier, aim, blob, outputs):
    r = {
        "schema": "rdl-dataset/v1",
        "id": rid,
        "tier": tier,
        "aim": aim,
        "inputs": [{"digest": "sha256:" + hashlib.sha256(blob).hexdigest(), "unit": "m", "role": "points"}],
        "reference": {
            "outputs": [
                {"name": n, "kind": "length", "value_hex": bits(v), "test_uncertainty_hex": bits(1e-15)}
                for n, v in outputs
            ],
            "precision_digits": 30,
        },
        "cross_check": [],
        "provenance": {"source": "synthetic", "method": "invented for the lint"},
        "licence": "LicenseRef-Synthetic-Blind" if tier == "B" else "CC-BY-4.0",
        "visibility": "blind" if tier == "B" else "public",
    }
    if tier == "G":
        r["generator"] = {"id": "fid-rdl-gen", "version": "1.0.0", "seed": "1"}
    return r


PLANTED = 0.123456789012
# A value whose 8 digits are a tie: 2^-12 = 2.44140625e-4 is exact.
RECORDS = {
    "g_circle.json": record("rdl:G/fit.circle2.ls/seed1/0001", "G", "fit.circle2.ls", b"circle", [
        ("radius", PLANTED), ("centre_x", -3.0517578125e-05), ("centre_y", 0.0), ("form", 2.0**-12)]),
    "o_sphere.json": record("rdl:O/fit.sphere.ls/case/0001", "O", "fit.sphere.ls", b"sphere", [
        ("radius", 1.0), ("centre_x", -0.5), ("centre_y", 1e-3), ("centre_z", 1234.5678901234567)]),
    "b_plane.json": record("rdl:B/fit.plane.mz/sealed/0007", "B", "fit.plane.mz", b"plane", [
        ("flatness", 7.6543210987e-06)]),
}


def decimals(v):
    out = set()
    for n in range(8, 18):
        d = Context(prec=n, rounding=ROUND_HALF_EVEN).create_decimal(Decimal(v))
        digits = "".join(map(str, d.as_tuple().digits)).ljust(n, "0")
        exponent = d.adjusted()
        out.add(("-" if v < 0 else "") + f"{digits[0]}.{digits[1:]}e{exponent}")
    return sorted(out)


common = {0.0, 0.5, 1.0, 2.0} | {float(f"1e{k}") for k in range(-12, 13)}
open_records = [r for r in RECORDS.values() if r["tier"] != "B"]
found = [struct.unpack(">d", bytes.fromhex(o["value_hex"][2:]))[0] for r in open_records for o in r["reference"]["outputs"]]
body = {
    "version": 1,
    "ids": sorted(r["id"] for r in RECORDS.values()),
    "files": sorted(i["digest"][7:] for r in open_records for i in r["inputs"]),
    "values": [{"decimal": decimals(v), "hex": bits(v)} for v in sorted((v for v in set(found) if abs(v) not in common), key=bits)],
    "excluded": sorted(format(v, "g") for v in set(found) if abs(v) in common),
}


def canonical(v):
    return json.dumps(v, sort_keys=True, separators=(",", ":")).encode()


body["digest"] = "sha256:" + hashlib.sha256(canonical(body)).hexdigest()

for name, r in RECORDS.items():
    put(HERE / "records" / name, json.dumps(r, indent=2) + "\n")
put(HERE / "expected_denylist.json", canonical(body).decode() + "\n")

# Two workspaces for the whole lint, alike but for the planted value.
PLANT = {"canary_crate": f"/// A planted reference value, for the lint to find.\npub const R: f64 = {PLANTED!r};\n",
         "clean_crate": "/// The same crate without the planted value.\npub const R: f64 = 1.0;\n"}
for folder, source in PLANT.items():
    name = "rdl-lint-" + folder.replace("_", "-")
    files = {
        "Cargo.toml": f'''[package]
name = "{name}"
version = "0.0.1"
edition = "2021"
license = "MIT OR Apache-2.0"
publish = false

[workspace]

[profile.release]
codegen-units = 1

[profile.kernel]
inherits = "release"
''',
        "Cargo.lock": f'version = 4\n\n[[package]]\nname = "{name}"\nversion = "0.0.1"\n',
        "rust-toolchain.toml": '[toolchain]\nchannel = "1.89.0"\ncomponents = ["rustfmt", "clippy"]\n',
        "kernel-allowlist.toml": "# No third-party crate.\n",
        "spdx-allowlist.toml": 'licences = ["MIT", "Apache-2.0"]\nexceptions = []\n',
        "knp1-lint.toml": f'''[graph]
workspace = "."
roots = ["{name}"]
allowlist = "kernel-allowlist.toml"
spdx_allowlist = "spdx-allowlist.toml"

[flags]
profiles = ["kernel", "release"]

[data]
denylist = "../expected_denylist.json"
''',
        "src/lib.rs": source,
    }
    for path, text in files.items():
        put(HERE / folder / path, text)

if STALE:
    sys.exit("stale: " + ", ".join(STALE))
