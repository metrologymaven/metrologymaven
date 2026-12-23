"""Independent reader and writer of transcribed-table@1 (spec/io/res/trans/table/NODE.md).

Stdlib only; written from the node and not from the Rust code. All data is made up.

- small.table.json: a table written by hand below, with each form of a column. The writer here must give the
  same bytes for its rows.
- expected.json: the rows of the small table as the reader here gives them, with their IDs; and for the table
  of 100 000 generated results (AC-2) its size and digest, and the digest of the lines
  "<id> <value> <source line>\n" that the reader here takes out of it. The Rust test makes the same results
  through the importer, so equal digests mean that both read the same from the same bytes.

Run from the repository root:  python fixtures/io/res/trans/table/make_fixtures.py [--check]
"""

import hashlib
import json
import sys
import uuid
from pathlib import Path

HERE = Path(__file__).resolve().parent
NAMESPACE = uuid.UUID("0b6f8c1e-3d2a-4f5b-9c7e-a1b2c3d4e5f6")
UEC0 = {
    "class": "UEC-0", "contributors": [], "provenance": {"proposal": "false", "rule_sets": []},
    "schema": "uncertainty_statement@1", "sources": [], "uec0_reason": "u_missing",
}
MEMBERS = [
    "as_reported.decision_rule", "as_reported.lower_limit", "as_reported.measured_at", "as_reported.nominal",
    "as_reported.outcome", "as_reported.status", "as_reported.time_unplaced", "as_reported.uncertainty",
    "as_reported.upper_limit", "characteristic", "evaluation_basis", "measurand", "outcome", "part", "reason",
    "rows_left_out.after", "rows_left_out.before", "side", "source_line", "source_occurrence", "source_row", "unit", "unit_given", "value",
]


def canonical(obj):
    return json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode("utf-8")


def sha(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def column(values):
    if len(set(values)) <= 1:
        return {"all": values[0] if values else None}
    if all(v is not None and v.isascii() and v.isdigit() and str(int(v)) == v for v in values):
        if all(int(v) == int(values[0]) + i for i, v in enumerate(values)) and int(values[-1]) < 2**64:
            return {"from": values[0]}
    texts = list(dict.fromkeys(values))
    index = {t: i for i, t in enumerate(texts)}
    short, plain = {"of": [index[v] for v in values], "texts": texts}, {"each": values}
    return short if len(canonical(short)) < len(canonical(plain)) else plain


def expand(col, rows):
    if "all" in col:
        return [col["all"]] * rows
    if "from" in col:
        return [str(int(col["from"]) + i) for i in range(rows)]
    if "of" in col:
        return [col["texts"][i] for i in col["of"]]
    return col["each"]


def read(table):
    columns = {m: expand(c, table["rows"]) for m, c in table["columns"].items()}
    rows = []
    for i in range(table["rows"]):
        row = {m: values[i] for m, values in columns.items()}
        name = {
            "kind": "transcribed_result", "file_sha256": table["file_sha256"],
            "characteristic": row["characteristic"], "part": row["part"],
        }
        if row["source_occurrence"] is not None:
            name["source_occurrence"] = row["source_occurrence"]
        row["id"] = str(uuid.uuid5(NAMESPACE, canonical(name).decode()))
        rows.append(row)
    return rows


def record(file):
    value = {
        "schema": "transcription-record@1",
        "id": str(uuid.uuid5(NAMESPACE, canonical({"kind": "transcription_record", "file_sha256": file}).decode())),
        "source_software": "VendorX", "source_version": "unknown", "file_sha256": file,
        "imported_at": "2026-11-17T10:00:00Z", "format": "csv",
    }
    return {"digest": sha(canonical(value)), "id": value["id"]}


def write(file, rows):
    return {
        "schema": "transcribed-table@1", "file_sha256": file, "record": record(file), "uncertainty": UEC0,
        "rows": len(rows), "columns": {m: column([r.get(m) for r in rows]) for m in MEMBERS},
    }


SMALL_FILE = sha(b"synthetic IO.RES.TRANS.TABLE source small")
SMALL = {
    "schema": "transcribed-table@1",
    "file_sha256": SMALL_FILE,
    "record": record(SMALL_FILE),
    "uncertainty": UEC0,
    "rows": 4,
    "columns": {
        "as_reported.decision_rule": {"all": None},
        "as_reported.lower_limit": {"all": "9.98"},
        "as_reported.measured_at": {"all": None},
        "as_reported.nominal": {"all": "10.0"},
        "as_reported.outcome": {"all": None},
        "as_reported.status": {"each": ["OK", "OK", "NOK", None]},
        "as_reported.time_unplaced": {"all": "false"},
        "as_reported.uncertainty": {"all": None},
        "as_reported.upper_limit": {"all": "10.020"},
        "characteristic": {"of": [0, 1, 0, 1], "texts": ["Diameter of the bore A", "Diameter of the bore B"]},
        "evaluation_basis": {"all": "RESULTS_ONLY"},
        "measurand": {"all": "diameter"},
        "outcome": {"each": ["CONFORMS", "CONFORMS", "NONCONFORMS", "NOT_DECIDABLE"]},
        "part": {"each": ["1", "1", "2", "2"]},
        "reason": {"each": [None, None, None, "no_source_status"]},
        "rows_left_out.after": {"all": None},
        "rows_left_out.before": {"all": None},
        "side": {"of": [0, 0, 1, 0], "texts": ["INSIDE", "ABOVE_UPPER"]},
        "source_line": {"from": "2"},
        "source_occurrence": {"all": None},
        "source_row": {"from": "0"},
        "unit": {"all": "mm"},
        "unit_given": {"all": "true"},
        "value": {"each": ["10.010", "10.01", "10.0201", "1.0e1"]},
    },
}


def generated():
    """100 000 results: 8 characteristics on 12 500 parts, values of six digits from a congruential series."""
    rows, x = [], 1
    for i in range(100_000):
        x = (x * 48271) % 2147483647
        rows.append({
            "characteristic": f"Characteristic {i % 8 + 1}", "part": f"P{i // 8 + 1:05}",
            "value": f"{x % 900000 + 100000}"[:2] + "." + f"{x % 900000 + 100000}"[2:],
            "unit": "mm", "source_line": str(i + 2), "source_row": str(i), "evaluation_basis": "RESULTS_ONLY",
            "outcome": "NOT_DECIDABLE", "reason": "no_source_status", "side": "UNDECIDABLE",
            "unit_given": "false", "as_reported.time_unplaced": "false",
        })
    return rows


def outputs():
    assert write(SMALL_FILE, read(SMALL)) == SMALL
    large = canonical(write(sha(b"synthetic IO.RES.TRANS.TABLE source large"), generated()))
    lines = "".join(f"{r['id']} {r['value']} {r['source_line']}\n" for r in read(json.loads(large)))
    expected = {
        "small": read(SMALL),
        "large": {"bytes": len(large), "sha256": sha(large), "lines_sha256": sha(lines.encode())},
    }
    return {
        "small.table.json": canonical(SMALL),
        "expected.json": (json.dumps(expected, indent=2) + "\n").encode(),
    }


def main():
    stale = []
    for name, data in outputs().items():
        path = HERE / name
        if "--check" not in sys.argv[1:]:
            path.write_bytes(data)
        elif not path.exists() or path.read_bytes() != data:
            stale.append(name)
    if stale:
        sys.exit("stale fixtures: " + ", ".join(stale))


if __name__ == "__main__":
    main()
