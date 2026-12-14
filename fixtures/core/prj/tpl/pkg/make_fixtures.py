#!/usr/bin/env python3
"""Generate CORE.PRJ.TPL.PKG template package fixtures (CC-BY-4.0).

Fixtures produced under fixtures/core/prj/tpl/pkg/:
- expected_id.txt: sha256:<64 hex> digest of good/template.json (placed outside good/)
- good/: valid schema v1 RFC 8785 template.json + 3 bare 64-hex blob files (AC-1)
- bad_blob/: copy of good/ with 1 byte flipped in the first blob file (AC-2, AC-3)
- missing_blob/: copy of good/ with the second blob file omitted (AC-2)
- extra_file/: copy of good/ with one unlisted file `unlisted.txt` (AC-2)

Run:   python3 fixtures/core/prj/tpl/pkg/make_fixtures.py
Check: python3 fixtures/core/prj/tpl/pkg/make_fixtures.py --check
"""

import hashlib
import json
import sys
import uuid
from pathlib import Path

HERE = Path(__file__).resolve().parent
NS = uuid.UUID("6ba7b810-9dad-11d1-80b4-00c04fd430c8")


def canonical_str(s: str) -> str:
    out = ['"']
    for ch in s:
        cp = ord(ch)
        if ch == '"':
            out.append('\\"')
        elif ch == "\\":
            out.append("\\\\")
        elif cp == 0x08:
            out.append("\\b")
        elif cp == 0x0C:
            out.append("\\f")
        elif cp == 0x0A:
            out.append("\\n")
        elif cp == 0x0D:
            out.append("\\r")
        elif cp == 0x09:
            out.append("\\t")
        elif cp < 0x20:
            out.append(f"\\u{cp:04x}")
        else:
            out.append(ch)
    out.append('"')
    return "".join(out)


def canonical_json(val) -> str:
    """RFC 8785 (JCS) canonical JSON encoder for the fixture data types."""
    if val is None:
        return "null"
    if isinstance(val, bool):
        return "true" if val else "false"
    if isinstance(val, int):
        return str(val)
    if isinstance(val, float):
        if val != val or val in (float("inf"), float("-inf")):
            raise ValueError("non-finite float in canonical JSON")
        if val == 0.0:
            return "0"
        return json.dumps(val)
    if isinstance(val, str):
        return canonical_str(val)
    if isinstance(val, list):
        return "[" + ",".join(canonical_json(item) for item in val) + "]"
    if isinstance(val, dict):
        items = sorted(val.items(), key=lambda kv: kv[0].encode("utf-16-be"))
        return "{" + ",".join(f"{canonical_str(k)}:{canonical_json(v)}" for k, v in items) + "}"
    raise TypeError(f"unsupported type for canonical JSON: {type(val)!r}")


def build_fixture_tree() -> dict[str, bytes]:
    root_group_id = str(uuid.uuid5(NS, "core.prj.tpl.pkg:group:root"))
    datum_group_id = str(uuid.uuid5(NS, "core.prj.tpl.pkg:group:datums"))
    plan_id = str(uuid.uuid5(NS, "core.prj.tpl.pkg:plan:nominal"))
    plane_el_id = str(uuid.uuid5(NS, "core.prj.tpl.pkg:element:datum_a_plane"))
    bore_el_id = str(uuid.uuid5(NS, "core.prj.tpl.pkg:element:main_bore_cyl"))

    raw_blobs = [
        b"fid-tpl-blob-v1\nkind=nominal.plane\nnormal=0,0,1\norigin=0,0,0\n",
        b"fid-tpl-blob-v1\nkind=nominal.cylinder\naxis=0,0,1\nradius_mm=12.5\nlength_mm=30.0\n",
        b"fid-tpl-blob-v1\nkind=strategy.profile\npoints=64\nfilter=gaussian\n",
    ]
    blobs_by_hex: dict[str, bytes] = {}
    for payload in raw_blobs:
        h = hashlib.sha256(payload).hexdigest()
        blobs_by_hex[h] = payload

    sorted_hexes = sorted(blobs_by_hex.keys())
    assert len(sorted_hexes) == 3

    source_digest = "sha256:" + hashlib.sha256(b"core.prj.tpl.pkg:fixture:source-project:v1").hexdigest()

    manifest = {
        "schema_version": 1,
        "label": "Bracket Datum-A Inspection Template",
        "created": "2026-12-14T00:00:00Z",
        "source_project_digest": source_digest,
        "plan": {
            "id": plan_id,
            "label": "Nominal Inspection Plan",
            "part_label": "Bracket 42",
            "revision_label": "Rev A",
        },
        "groups": [
            {
                "id": root_group_id,
                "name": "Root",
                "parent": None,
            },
            {
                "id": datum_group_id,
                "name": "Datums",
                "parent": root_group_id,
            },
        ],
        "elements": [
            {
                "id": plane_el_id,
                "type": "geo.plane",
                "name": "Datum A",
                "group": datum_group_id,
                "visible": True,
                "parameters": {
                    "nominal_blob": f"sha256:{sorted_hexes[0]}",
                    "strategy_blob": f"sha256:{sorted_hexes[2]}",
                },
            },
            {
                "id": bore_el_id,
                "type": "geo.cylinder",
                "name": "Main Bore",
                "group": root_group_id,
                "visible": True,
                "parameters": {
                    "nominal_blob": f"sha256:{sorted_hexes[1]}",
                    "strategy_blob": f"sha256:{sorted_hexes[2]}",
                },
            },
        ],
        "tags": {
            "project": ["incoming", "production"],
            plane_el_id: ["datum", "primary"],
        },
        "metadata": {
            "project": {
                "customer": "MetroCo",
                "drawing.number": "BRK-42-A",
            },
            plane_el_id: {
                "datum.letter": "A",
            },
        },
        "settings": {
            "report.decimal_places": 4,
            "units.length": "mm",
        },
        "blobs": [f"sha256:{h}" for h in sorted_hexes],
    }

    manifest_bytes = canonical_json(manifest).encode("utf-8")
    template_id = "sha256:" + hashlib.sha256(manifest_bytes).hexdigest()

    files: dict[str, bytes] = {
        "expected_id.txt": (template_id + "\n").encode("utf-8"),
    }

    # good/: canonical template.json + 3 bare 64-hex blobs.
    files["good/template.json"] = manifest_bytes
    for h in sorted_hexes:
        files[f"good/{h}"] = blobs_by_hex[h]

    # bad_blob/: copy of good/ with 1 byte flipped in sorted_hexes[0].
    bad_target = sorted_hexes[0]
    corrupted = bytearray(blobs_by_hex[bad_target])
    corrupted[0] ^= 0x01
    files["bad_blob/template.json"] = manifest_bytes
    for h in sorted_hexes:
        files[f"bad_blob/{h}"] = bytes(corrupted) if h == bad_target else blobs_by_hex[h]

    # missing_blob/: copy of good/ with sorted_hexes[1] omitted.
    missing_target = sorted_hexes[1]
    files["missing_blob/template.json"] = manifest_bytes
    for h in sorted_hexes:
        if h != missing_target:
            files[f"missing_blob/{h}"] = blobs_by_hex[h]

    # extra_file/: copy of good/ plus one unlisted file `unlisted.txt`.
    files["extra_file/template.json"] = manifest_bytes
    for h in sorted_hexes:
        files[f"extra_file/{h}"] = blobs_by_hex[h]
    files["extra_file/unlisted.txt"] = b"unlisted extra payload\n"

    return files


MANAGED_SUBDIRS = ("good", "bad_blob", "missing_blob", "extra_file")


def check_fixtures(expected: dict[str, bytes]) -> int:
    ok = True
    actual_rel: set[str] = set()
    if (HERE / "expected_id.txt").exists():
        actual_rel.add("expected_id.txt")
    for sub in MANAGED_SUBDIRS:
        sub_path = HERE / sub
        if not sub_path.is_dir():
            sys.stderr.write(f"missing fixture directory: {sub_path}\n")
            ok = False
            continue
        for p in sorted(sub_path.rglob("*")):
            if p.is_file():
                actual_rel.add(p.relative_to(HERE).as_posix())

    expected_rel = set(expected.keys())
    for extra in sorted(actual_rel - expected_rel):
        sys.stderr.write(f"unexpected fixture file: {HERE / extra}\n")
        ok = False
    for missing in sorted(expected_rel - actual_rel):
        sys.stderr.write(f"missing fixture file: {HERE / missing}\n")
        ok = False
    for rel in sorted(expected_rel & actual_rel):
        got = (HERE / rel).read_bytes()
        if got != expected[rel]:
            sys.stderr.write(f"fixture content mismatch: {HERE / rel}\n")
            ok = False
    return 0 if ok else 1


def write_fixtures(expected: dict[str, bytes]) -> int:
    for sub in MANAGED_SUBDIRS:
        sub_path = HERE / sub
        if sub_path.exists():
            for p in sorted(sub_path.rglob("*"), reverse=True):
                if p.is_file() or p.is_symlink():
                    p.unlink()
                elif p.is_dir():
                    p.rmdir()
        sub_path.mkdir(parents=True, exist_ok=True)
    for rel, data in sorted(expected.items()):
        target = HERE / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(data)
    return 0


def main() -> int:
    expected = build_fixture_tree()
    if "--check" in sys.argv[1:]:
        return check_fixtures(expected)
    return write_fixtures(expected)


if __name__ == "__main__":
    raise SystemExit(main())
