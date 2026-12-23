#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Reads bracket.xlsx, which the Rust exporter wrote, with the ZIP and XML readers of the standard library,
and compares it with the tables that make_csv_fixtures.py builds without the Rust code
(RPT.OUTPUT.SHEET.XLSX AC-2).

    python check_xlsx.py
    python check_xlsx.py --readers  # also compare with the golden PDF using openpyxl and pypdf
"""
import argparse
import json
import re
import zipfile
from xml.etree import ElementTree

import make_csv_fixtures as expected

MAIN = "{http://schemas.openxmlformats.org/spreadsheetml/2006/main}"
OFFICE = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
REL = f"{{{OFFICE}}}id"
SHEETS = "application/vnd.openxmlformats-officedocument.spreadsheetml"
SPACE = "{http://www.w3.org/XML/1998/namespace}space"


def tags(element):
    return [child.tag.removeprefix(MAIN) for child in element]


def structure(parts):
    """What a spreadsheet application wants of the parts before it reads a cell."""
    types = parts["[Content_Types].xml"]
    defaults = {e.get("Extension"): e.get("ContentType") for e in types if e.get("Extension")}
    assert defaults == {"rels": "application/vnd.openxmlformats-package.relationships+xml"}, defaults
    named = [(e.get("PartName"), e.get("ContentType")) for e in types if e.get("PartName")]
    kinds = {"workbook": "sheet.main", "styles": "styles"}
    expected_types = [
        (f"/{n}", f"{SHEETS}.{kinds.get(n[3:-4], 'worksheet')}+xml")
        for n in parts
        if n != "[Content_Types].xml" and not n.endswith(".rels")
    ]
    assert sorted(named) == sorted(expected_types), named
    root = [(e.get("Type"), e.get("Target")) for e in parts["_rels/.rels"]]
    assert root == [(f"{OFFICE}/officeDocument", "xl/workbook.xml")], root
    for e in parts["xl/_rels/workbook.xml.rels"]:
        assert e.get("Type") == f"{OFFICE}/{'styles' if e.get('Target') == 'styles.xml' else 'worksheet'}", e.attrib
    ids = [e.get("sheetId") for e in parts["xl/workbook.xml"].iter(f"{MAIN}sheet")]
    assert len(set(ids)) == len(ids) and tags(parts["xl/workbook.xml"]) == ["sheets"], ids
    styles = parts["xl/styles.xml"]
    order = ["numFmts", "fonts", "fills", "borders", "cellStyleXfs", "cellXfs", "cellStyles"]
    assert tags(styles) == order, tags(styles)
    for group in styles:
        assert int(group.get("count")) == len(group), group.tag
    for name, sheet in parts.items():
        if not name.startswith("xl/worksheets/"):
            continue
        assert tags(sheet)[-1:] == ["sheetData"] and tags(sheet)[:-1] in ([], ["cols"]), (name, tags(sheet))
        for r, row in enumerate(sheet.find(f"{MAIN}sheetData"), 1):
            assert row.get("r") == str(r), (name, r, row.attrib)
            assert all(re.fullmatch(f"[A-Z]+{r}", c.get("r")) for c in row), (name, r)
        for cell in sheet.iter(f"{MAIN}c"):
            text = cell.find(f"{MAIN}is/{MAIN}t")
            assert (cell.get("t") == "inlineStr") == (text is not None) == (cell.find(f"{MAIN}v") is None), cell.attrib
            assert text is None or text.get(SPACE) == "preserve", cell.attrib


def check_readers(meta, numeric_count):
    """AC-2 and AC-3. Compare each cell by characteristic, stage and statistic, including trailing zeros."""
    from openpyxl import load_workbook
    from pypdf import PdfReader

    book = load_workbook(expected.HERE / "bracket.xlsx", data_only=False)
    assert book.sheetnames == ["T01", "T02", "meta"]
    assert book["meta"]["A1"].value.encode() == expected.canonical(meta)
    assert not any(cell.data_type == "f" for sheet in book for row in sheet for cell in row)
    pdf = PdfReader(expected.HERE.parent / "pdf" / "bracket_3stage.pdf")
    text = "\n".join(page.extract_text() for page in pdf.pages)

    def digits(cell):
        assert cell.data_type == "n" and cell.value is not None, cell
        assert re.fullmatch(r"0(?:\.0+)?", cell.number_format), cell.number_format
        places = len(cell.number_format.partition(".")[2])
        shown = format(cell.value, f".{places}f")
        assert cell.parent.column_dimensions[cell.column_letter].width > len(shown), cell
        return shown

    # The column-group table has one numeric index for each stage ID.
    stages = re.findall(r"^(\d+) stage (\S+)$", text, re.M)
    assert stages == [(digits(n), ident.value) for n, _, ident in book["T01"].iter_rows(min_row=2)]
    compared = len(stages)
    sheet = book["T02"]
    headings = {cell.value: cell.column for cell in sheet[1]}
    pattern = r"^(C\d+) (.+) Measured (.+)\nDeviation (.+)\nUncertainty (.+)$"
    records = re.findall(pattern, text, re.M)
    assert len(records) == sheet.max_row - 1
    for row, (name, nominal, measured, deviation, uncertainty) in enumerate(records, 2):
        assert sheet.cell(row, headings["Name"]).value == name
        values = {"Nominal [mm]": nominal}
        for label, line in [("Measured", measured), ("Deviation", deviation), ("Uncertainty", uncertainty)]:
            labels = re.split(r" \[[a-z]+\] ?", line)
            assert len(labels) == len(stages) + 1 and not labels[-1], (name, label, line)
            for (index, _), value in zip(stages, labels):
                values[f"Stage {index} {label} [mm]"] = value
        for heading, value in values.items():
            cell = sheet.cell(row, headings[heading])
            assert digits(cell) + " mm" == value, (name, heading, cell.coordinate, value)
            compared += 1
    assert compared == numeric_count
    print(f"openpyxl and pypdf agree on all {compared} numeric cells across {len(pdf.pages)} pages")
    book.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--readers", action="store_true", help="cross-check with openpyxl and pypdf")
    args = parser.parse_args()
    with zipfile.ZipFile(expected.HERE / "bracket.xlsx") as book:
        assert book.testzip() is None and book.comment == b""
        for info in book.infolist():
            assert info.date_time == (1980, 1, 1, 0, 0, 0) and not info.extra and not info.comment, info
            assert info.compress_type == zipfile.ZIP_STORED, info
        parts = {name: ElementTree.fromstring(book.read(name)) for name in book.namelist()}
    structure(parts)
    targets = {e.get("Id"): e.get("Target") for e in parts["xl/_rels/workbook.xml.rels"]}
    assert len(set(targets.values())) == len(targets) and "styles.xml" in targets.values(), targets
    styles = parts["xl/styles.xml"]
    codes = {e.get("numFmtId"): e.get("formatCode") for e in styles.iter(f"{MAIN}numFmt")}
    formats = [codes.get(e.get("numFmtId")) for e in styles.find(f"{MAIN}cellXfs")]
    fonts = list(styles.find(f"{MAIN}fonts"))
    bold = [fonts[int(e.get("fontId"))].find(f"{MAIN}b") is not None for e in styles.find(f"{MAIN}cellXfs")]
    sheets = {e.get("name"): parts[f"xl/{targets[e.get(REL)]}"] for e in parts["xl/workbook.xml"].iter(f"{MAIN}sheet")}

    report = json.loads(expected.REPORT.read_bytes())
    tables = [b["payload"] for p in report["pages"] for b in p["blocks"] if b["kind"] == "table"]
    assert list(sheets) == [f"T{i + 1:02}" for i in range(len(tables))] + ["meta"], list(sheets)
    numbers = 0
    for payload, sheet in zip(tables, sheets.values()):
        columns = payload["schema"] == "resolved_column_group@1"
        rows = expected.columns_table(payload) if columns else expected.stage_table(payload)
        cells = {c.get("r"): c for c in sheet.iter(f"{MAIN}c")}
        widths = [float(c.get("width")) for c in sheet.iter(f"{MAIN}col")]
        assert len(widths) == len(rows[0])
        for r, row in enumerate(rows, 1):
            for i, text in enumerate(row):
                cell = cells.pop(chr(65 + i) + str(r) if i < 26 else "A" + chr(39 + i) + str(r), None)
                if cell is None:
                    assert text == "", (r, i, text)
                    continue
                number = r > 1 and re.fullmatch(r"-?\d+(\.\d+)?", text)
                code = formats[int(cell.get("s"))]
                assert bold[int(cell.get("s"))] == (r == 1), (r, i, text)
                if cell.get("t") == "inlineStr":
                    assert code is None and not number, (r, i, text)
                    assert "".join(cell.itertext()) == text, (r, i, text)
                else:
                    assert number and cell.find(f"{MAIN}v").text == text, (r, i, text)
                    assert code == re.sub(r"\d", "0", text.lstrip("-").replace(text.lstrip("-").split(".")[0], "0", 1))
                    assert len(text) < widths[i] <= 255
                    numbers += 1
        assert not cells, cells
    assert numbers > 100, numbers
    meta = json.loads(expected.files()["bracket-meta.json"])
    # Only an export of several files names them.
    del meta["files"]
    meta["renderer"] = {"id": "xlsx", "version": "1.2.0"}
    assert "".join(sheets["meta"].itertext()).encode() == expected.canonical(meta)
    if args.readers:
        check_readers(meta, numbers)


if __name__ == "__main__":
    main()
