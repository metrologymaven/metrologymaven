#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Expected CSV export of the bracket report (RPT.OUTPUT.SHEET.CSV AC-1), written from the node's text
without the Rust code: bracket-01.csv, bracket-02.csv and bracket-meta.json.

    python make_csv_fixtures.py [--check]
"""
import csv
import hashlib
import io
import json
import pathlib
import sys

HERE = pathlib.Path(__file__).parent
REPORT = HERE.parent.parent / "model" / "golden" / "bracket_3stage.resolved.json"


def noted(item, notes):
    """The text of a value, outcome or uncertainty; what else has to be shown with it goes to `notes`."""
    if item is None:
        return "", ""
    kind = item.get("kind")
    if kind in ("text", "missing", "uncertainty_not_evaluated", "uncertainty_class"):
        return item["text"], ""
    extra = []
    if kind == "uncertainty":
        extra, item = [item["class"]], item["value"]
    if "canonical" in item:
        unit = item["unit"]
        if item["markers"]:
            shown = f"{item['display']} {unit}".rstrip()
            text, unit = f"{shown} ({'; '.join(m['text'] for m in item['markers'])})", ""
        else:
            text = item["canonical"]
        extra = item["labels"] + extra
    else:
        text, unit = item["text"], ""
        extra = item["labels"] + ([item["rule"]] if item["rule"] else [])
    for note in extra:
        if note not in notes:
            notes.append(note)
    return text, unit


def columns_table(payload):
    rows = [["Column", "Kind", "ID"]]
    return rows + [[str(i + 1), c["kind"], c["id"]] for i, c in enumerate(payload["columns"])]


def stage_table(payload):
    titles = ["Characteristic ID", "Name", "Nominal", "Lower Limit", "Upper Limit", "Nominal Notes"]
    parts = ["measured", "deviation", "uncertainty", "decision"]
    for i in range(len(payload["stages"])):
        titles += [f"Stage {i + 1} {t}" for t in ("ID", "Measured", "Deviation", "Uncertainty", "Decision", "Notes")]
    rows, units = [], [set() for _ in titles]
    for row in payload["rows"]:
        notes = []
        cells = [(row["characteristic_id"], ""), (row["name"], ""), noted(row["nominal"], notes)]
        cells += [noted((row["limits"] or {}).get(side), notes) for side in ("lower", "upper")]
        cells.append(("; ".join(notes), ""))
        for cell in row["cells"]:
            cells.append((cell["stage_id"], ""))
            if "status" in cell:
                cells += [(cell["status"], "")] + [("", "")] * 4
                continue
            notes = []
            cells += [noted(cell[p], notes) for p in parts]
            cells.append(("; ".join(notes), ""))
        for seen, (_, unit) in zip(units, cells):
            seen.update({unit} - {""})
        rows.append([text for text, _ in cells])
    assert all(len(u) <= 1 for u in units), "a column with several units is not in this report"
    titles = [f"{t} [{next(iter(u))}]" if u else t for t, u in zip(titles, units)]
    keep = [i for i, t in enumerate(titles) if not t.endswith("Notes") or any(r[i] for r in rows)]
    return [[row[i] for i in keep] for row in [titles] + rows]


def as_csv(rows):
    for text in (text for row in rows for text in row):
        assert text[:1] not in "=+@\t\r\n" or not text, f"{text!r} needs an apostrophe"
        assert ";" not in text or not any(p.strip(' "')[:1] in "=+-@" and p.strip(' "') for p in text.split(";")[1:])
    out = io.StringIO(newline="")
    csv.writer(out, lineterminator="\r\n").writerows(rows)
    return out.getvalue().encode()


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()


def files():
    report = json.loads(REPORT.read_bytes())
    tables = [b["payload"] for p in report["pages"] for b in p["blocks"] if b["kind"] == "table"]
    out = {}
    for i, payload in enumerate(tables):
        rows = columns_table(payload) if payload["schema"] == "resolved_column_group@1" else stage_table(payload)
        out[f"bracket-{i + 1:02}.csv"] = as_csv(rows)
    of = report["provenance"]
    template = of["template"] and {"id": of["template"]["id"], "version": str(of["template"]["version"])}
    out["bracket-meta.json"] = canonical({
        "files": [
            {"bytes": str(len(data)), "name": name, "sha256": "sha256:" + hashlib.sha256(data).hexdigest()}
            for name, data in out.items()
        ],
        "formatters": sorted(of["formatters"], key=lambda f: (f["id"], f["version"])),
        "kernel_version": of["kernel_version"],
        "renderer": {"id": "csv", "version": "1.4.0"},
        "report_digest": report["digest"],
        "schema": "export_meta@1",
        "template": template,
    })
    return out


def main():
    stale = []
    for name, data in files().items():
        path = HERE / name
        if "--check" in sys.argv[1:]:
            if not path.exists() or path.read_bytes() != data:
                stale.append(name)
        else:
            path.write_bytes(data)
    if stale:
        sys.exit(f"stale: {', '.join(stale)}")


if __name__ == "__main__":
    main()
