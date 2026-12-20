"""Project-authored OOXML workbooks. Fixture data CC-BY-4.0."""
import json
from pathlib import Path
from xml.sax.saxutils import escape
from zipfile import ZipFile, ZipInfo, ZIP_DEFLATED

HERE = Path(__file__).resolve().parent
NS = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
PKG = "http://schemas.openxmlformats.org/package/2006"
DOC = "application/vnd.openxmlformats-officedocument.spreadsheetml."


def write(path, entries, compress=False):
    path.parent.mkdir(parents=True, exist_ok=True)
    with ZipFile(path, "w") as z:
        for key, data in entries.items():
            info = ZipInfo(key)
            info.create_system = 0
            if compress:
                info.compress_type = ZIP_DEFLATED
            z.writestr(info, data)


def cell(addr, val, kind="s"):
    if kind == "s":
        return f'<c r="{addr}" t="inlineStr"><is><t>{escape(val)}</t></is></c>'
    if kind == "n":
        return f'<c r="{addr}"><v>{val}</v></c>'
    if kind == "blank":
        return f'<c r="{addr}" s="1"/>'
    return f'<c r="{addr}">{val}</c>'


def workbook(sheets, macro=False):
    book = rels = types = ""
    entries = {}
    for i, (name, (rows, merged)) in enumerate(sheets.items(), 1):
        part = f"worksheets/sheet{i}.xml"
        book += f'<sheet name="{name}" sheetId="{i}" r:id="sheet{i}"/>'
        rels += f'<Relationship Id="sheet{i}" Type="{REL}/worksheet" Target="{part}"/>'
        types += f'<Override PartName="/xl/{part}" ContentType="{DOC}worksheet+xml"/>'
        body = "".join(f'<row r="{r}">{cells}</row>' for r, cells in enumerate(rows, 1))
        merges = "".join(f'<mergeCell ref="{m}"/>' for m in merged)
        if merged:
            merges = f'<mergeCells count="{len(merged)}">{merges}</mergeCells>'
        entries[f"xl/{part}"] = (f'<worksheet xmlns="{NS}"><dimension ref="A1:H{len(rows)}"/>'
                                 f'<sheetData>{body}</sheetData>{merges}</worksheet>')
    kind = DOC + "sheet.main+xml"
    if macro:
        kind = "application/vnd.ms-excel.sheet.macroEnabled.main+xml"
        # Inert opaque bytes, no executable VBA.
        entries["xl/vbaProject.bin"] = b"opaque test bytes"
        types += '<Override PartName="/xl/vbaProject.bin" ContentType="application/vnd.ms-office.vbaProject"/>'
        rels += ('<Relationship Id="vba" Type="http://schemas.microsoft.com/office/2006/relationships/vbaProject" Target="vbaProject.bin"/>'
                 f'<Relationship Id="ext" Type="{REL}/hyperlink" Target="https://example.invalid" TargetMode="External"/>')
    entries["xl/styles.xml"] = (f'<styleSheet xmlns="{NS}"><numFmts count="1"><numFmt numFmtId="164" formatCode="0.000"/></numFmts>'
                                '<cellXfs count="2"><xf numFmtId="0"/><xf numFmtId="164" applyNumberFormat="1"/></cellXfs></styleSheet>')
    rels += f'<Relationship Id="styles" Type="{REL}/styles" Target="styles.xml"/>'
    entries["xl/workbook.xml"] = (f'<workbook xmlns="{NS}" xmlns:r="{REL}"><sheets>{book}</sheets>'
                                  '<definedNames><definedName name="test">A1</definedName></definedNames></workbook>')
    entries["xl/_rels/workbook.xml.rels"] = f'<Relationships xmlns="{PKG}/relationships">{rels}</Relationships>'
    entries["_rels/.rels"] = (f'<Relationships xmlns="{PKG}/relationships"><Relationship Id="doc" Type="{REL}/officeDocument" '
                              'Target="xl/workbook.xml"/></Relationships>')
    entries["[Content_Types].xml"] = (f'<Types xmlns="{PKG}/content-types"><Default Extension="xml" ContentType="application/xml"/>'
                                      '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                                      f'<Override PartName="/xl/workbook.xml" ContentType="{kind}"/>'
                                      f'<Override PartName="/xl/styles.xml" ContentType="{DOC}styles+xml"/>{types}</Types>')
    return entries


def generate():
    labels = [(f"A{i}", f"Label {i}") for i in range(1, 16)]
    layout = {}
    sheets = {}
    for name, merges in [("One", ["A1:B1", "A3:B3"]), ("Two", ["A1:B1", "A2:C2", "A4:B4"])]:
        sheets[name] = ([cell(a, v) for a, v in labels], merges)
        layout[name] = {"used": "A1:H15", "merged": merges, "labels": dict(labels)}
    write(HERE / "form_blank.xlsx", workbook(sheets))
    (HERE / "form_blank.layout.json").write_bytes(json.dumps(layout, sort_keys=True, separators=(",", ":")).encode())
    formulas = [cell("A1", "2", "n") + cell("B1", "<f>A1*2</f><v>4</v>", "f")
                + cell("C1", "<f>A1*2</f><v>7</v>", "f") + cell("D1", "<f>A1</f>", "f")]
    write(HERE / "formulas.xlsx", workbook({"Data": (formulas, [])}), True)
    write(HERE / "macro.xlsm", workbook({"Data": (formulas, [])}, True))
    write(HERE / "numbers.xlsx", workbook({"Data": ([cell("A1", "0.1", "n")], [])}))
    write(HERE / "zip_bomb.xlsx", {"bad.xml": "x"*200000}, True)
    write(HERE / "traversal.xlsx", {"../x.xml": "x"})
    write(HERE / "strict.xlsx", {"xl/workbook.xml": '<workbook xmlns="http://purl.oclc.org/ooxml/spreadsheetml/main"/>'})


if __name__ == "__main__":
    generate()
