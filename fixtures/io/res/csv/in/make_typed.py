"""Workbooks with what a spreadsheet does to typed numbers: dates, and texts beside numbers. CC-BY-4.0."""
import runpy
from pathlib import Path

here = Path(__file__).resolve().parent
mod = runpy.run_path(str(here.parent / "xlsx/make_fixtures.py"))
cell, NS = mod["cell"], mod["NS"]
HEAD = cell("A1", "Merkmal") + cell("B1", "Istwert [mm]") + cell("C1", "Datum")
# 0 General, 1 a day (built in), 2 a day (own), 3 a length with its unit, 4 a duration, 5 a red number, 6 a year,
# 7 a percentage, 8 a length in inch, 9 pieces, 10 a unit in brackets, 11 degrees, 12 a diameter in inch,
# 13 a thousandth, 14 a percent sign that is only a text.
FORMATS = {164: "dd\\.mm\\.yyyy", 165: '0.000 "mm"', 166: "[h]:mm", 167: "[Red]0.00;[$-407]0.00", 168: "e", 169: "0.0%", 170: '0.000" in"', 171: '0" pcs"', 172: "0.0 [$in]",
           173: '0.0"°"', 174: '"Ø "0.000" in"', 175: "0.000,", 176: '0.0" %"'}
STYLES = [0, 14, 164, 165, 166, 167, 168, 169, 170, 171, 172, 173, 174, 175, 176]


def write(name, rows, hide=(), head=HEAD):
    entries = mod["workbook"]({"Data": ([head, *rows], [])})
    own = "".join(f'<numFmt numFmtId="{i}" formatCode="{code.replace(chr(34), "&quot;")}"/>' for i, code in FORMATS.items())
    xfs = "".join(f'<xf numFmtId="{i}"/>' for i in STYLES)
    entries["xl/styles.xml"] = (f'<styleSheet xmlns="{NS}"><numFmts count="{len(FORMATS)}">{own}</numFmts>'
                                f'<cellXfs count="{len(STYLES)}">{xfs}</cellXfs></styleSheet>')
    for old, new in hide:
        (sheet,) = [n for n in entries if n.startswith("xl/worksheets/sheet")]
        assert old in entries[sheet], (old, entries[sheet])
        entries[sheet] = entries[sheet].replace(old, new, 1)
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
write("typed_binary.xlsx", [
    cell("A2", "Bohrung") + styled("B2", "9.949999999999999", 0),
    cell("A3", "Nut") + styled("B3", "0.30000000000000004", 0),
    cell("A4", "Steg") + styled("B4", "1.0000000000000001E-2", 0),
])
write("typed_hidden.xlsx", [
    cell("A2", "Bohrung") + styled("B2", "10.012", 3),
    cell("A3", "Nut") + styled("B3", "0.25", 7),
], [('<row r="3"', '<row r="3" hidden="1"'), ("<sheetData>", '<cols><col min="2" max="2" hidden="1"/></cols><sheetData>')])
write("typed_inch.xlsx", [cell("A2", "Bohrung") + styled("B2", "0.394", 8)])
write("typed_serial.xlsx", [
    cell("A2", "Bohrung") + styled("B2", "10.012", 0) + styled("C2", "1234567890123451", 0),
    cell("A3", "Nut") + styled("B3", "10.012", 0) + styled("C3", "1234567890123449", 0),
], head=cell("A1", "Merkmal") + cell("B1", "Istwert [mm]") + cell("C1", "Teil"))
write("typed_formats.xlsx", [
    cell("A2", "Bohrung") + styled("B2", "3", 9),
    cell("A3", "Nut") + styled("B3", "10021", 13),
])
for name, style in (("typed_bracket.xlsx", 10), ("typed_degrees.xlsx", 11), ("typed_sign.xlsx", 12)):
    write(name, [cell("A2", "Bohrung") + styled("B2", "0.394", style)])
write("typed_given.xlsx", [cell("A2", "Bohrung") + styled("B2", "0.394", 8)], head=cell("A1", "Merkmal") + cell("B1", "Istwert"))
write("typed_percent.xlsx", [cell("A2", "Porosity") + styled("B2", "0.005", 7) + cell("C2", "%")],
      head=cell("A1", "Merkmal") + cell("B1", "Istwert") + cell("C1", "Einheit"))
write("typed_percent_text.xlsx", [cell("A2", "Porosity") + styled("B2", "0.5", 14) + cell("C2", "%")],
      head=cell("A1", "Merkmal") + cell("B1", "Istwert") + cell("C1", "Einheit"))
LIMITS = cell("A1", "Merkmal") + cell("B1", "Istwert") + cell("C1", "USG") + cell("D1", "OSG")
for name, value, style, limit in (("typed_limits_percent.xlsx", "0.051", 7, 14), ("typed_limits_inch.xlsx", "5.1", 3, 10)):
    write(name, [cell("A2", "Porosity") + styled("B2", value, style) + styled("C2", "1", limit) + styled("D2", "10", limit)],
          head=LIMITS)
