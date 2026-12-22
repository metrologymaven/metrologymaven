"""Workbooks with what a spreadsheet does to typed numbers: dates, and texts beside numbers. CC-BY-4.0."""
import runpy
from pathlib import Path

here = Path(__file__).resolve().parent
mod = runpy.run_path(str(here.parent / "xlsx/make_fixtures.py"))
cell, NS = mod["cell"], mod["NS"]
HEAD = cell("A1", "Merkmal") + cell("B1", "Istwert [mm]") + cell("C1", "Datum")
# 0 General, 1 a day (built in), 2 a day (own), 3 a length with its unit, 4 a duration, 5 a red number, 6 a year.
FORMATS = {164: "dd\\.mm\\.yyyy", 165: '0.000 "mm"', 166: "[h]:mm", 167: "[Red]0.00;[$-407]0.00", 168: "e"}
STYLES = [0, 14, 164, 165, 166, 167, 168]


def write(name, rows):
    entries = mod["workbook"]({"Data": ([HEAD, *rows], [])})
    own = "".join(f'<numFmt numFmtId="{i}" formatCode="{code.replace(chr(34), "&quot;")}"/>' for i, code in FORMATS.items())
    xfs = "".join(f'<xf numFmtId="{i}"/>' for i in STYLES)
    entries["xl/styles.xml"] = (f'<styleSheet xmlns="{NS}"><numFmts count="{len(FORMATS)}">{own}</numFmts>'
                                f'<cellXfs count="{len(STYLES)}">{xfs}</cellXfs></styleSheet>')
    mod["write"](here / name, entries)


def styled(addr, value, style):
    return f'<c r="{addr}" s="{style}"><v>{value}</v></c>'


write("typed_right.xlsx", [
    cell("A2", "Bohrung") + styled("B2", "10.012", 3) + styled("C2", "46032", 1),
    cell("A3", "Nut") + styled("B3", "10.021", 5) + cell("C3", "2026-01-10"),
])
for name, style in (("typed_day.xlsx", 1), ("typed_own_day.xlsx", 2), ("typed_duration.xlsx", 4), ("typed_year.xlsx", 6)):
    write(name, [
        cell("A2", "Bohrung") + styled("B2", "10.012", 3),
        cell("A3", "Nut") + styled("B3", "46032", style),
    ])
write("typed_comma.xlsx", [
    cell("A2", "Bohrung") + styled("B2", "10.012", 0),
    cell("A3", "Nut") + cell("B3", "1,234"),
])
write("typed_true.xlsx", [
    cell("A2", "Bohrung") + styled("B2", "10.012", 0),
    cell("A3", "Nut") + '<c r="B3" t="b"><v>1</v></c>',
])
write("typed_name.xlsx", [
    cell("A2", "Bohrung") + styled("B2", "10.012", 0),
    styled("A3", "46032", 1) + styled("B3", "10.021", 0),
])
write("typed_marks.xlsx", [
    cell("A2", "Bohrung") + cell("B2", "10,5"),
    cell("A3", "Nut") + cell("B3", "1.234"),
])
mod["write"](here / "two_sheets.xlsx", mod["workbook"]({
    name: ([HEAD, cell("A2", "Bohrung") + styled("B2", value, 0)], []) for name, value in (("A", "10.01"), ("B", "99.0"))
}))
