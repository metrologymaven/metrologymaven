#!/usr/bin/env python3
"""Independent oracle for RPT.BALLOON.SHEET.CARRY (carry balloons forward).

Written from the rules of spec/rpt/balloon/sheet/carry/NODE.md with the Python standard
library only; nothing here is produced by running the Rust code. Invented data (D-038),
CC-BY-4.0. Writes:

  rev_b.pdf         the source revision: two blank sheets, A4 portrait and A3 landscape.
  rev_c.pdf         a later revision with the same two sheet sizes (AC-1).
  rev_c_narrow.pdf  a later revision whose second sheet is 10000 units (100 mm) narrower (AC-2).
  rev_c_short.pdf   a later revision with the first sheet only.
  rev_c_low.pdf     a later revision with two A3 sheets cut off at 119.99 mm and 120 mm, just
                    above and just at the anchor of balloon 6.
  scan_nodpi.tif    a later revision with two blank raster sheets, 40 x 30 pixels, that do not
                    state their size.
  carry_two_revs.json
      sheets        the sheet sizes of each file in 0.01 mm;
      balloons      the ten balloons of the source revision, in the order they are added;
                    each is named by its number. Sheets are named by index, 0 first;
      scenarios     target file, sheet map (null for the default), and the expected balloons
                    on the target and the ones left behind with the reason, both ascending by
                    number.

Rules (REQ-001, REQ-003):

  - the default map pairs sheets by index while both revisions have one;
  - a balloon whose sheet is not in the map is left behind: no_mapped_sheet;
  - else a balloon whose anchor or label is outside 0..=width x 0..=height of the target sheet
    is left behind: off_sheet;
  - else it is carried with its number, characteristic, anchor, label and zone.

Integers are decimal strings, the wire form of fid-report.
"""
import json
import struct
import sys
from decimal import Decimal
from pathlib import Path

HERE = Path(__file__).resolve().parent

A4 = (21000, 29700)
A3 = (42000, 29700)
A3_NARROW = (32000, 29700)

FILES = {
    "rev_b": [A4, A3],
    "rev_c": [A4, A3],
    "rev_c_narrow": [A4, A3_NARROW],
    "rev_c_short": [A4],
    "rev_c_low": [(42000, 11999), (42000, 12000)],
}

# number, sheet, characteristic, anchor, label, zone. Not in number order, one number skipped,
# and positions on, just inside and just outside the narrow sheet's edge at x = 32000.
BALLOONS = [
    (3, 0, "C1", (3000, 5000), (4500, 2500), "A1"),
    (1, 0, "C2", (0, 0), (21000, 29700), None),
    (2, 1, "C3", (5000, 5000), (6500, 2500), "B2"),
    (4, 1, "C4", (32000, 10000), (31000, 9000), None),
    (5, 1, "C5", (32001, 10000), (31000, 9000), None),
    (6, 1, "C6", (30000, 12000), (32001, 12000), "C7"),
    (7, 1, "C7", (42000, 29700), (41000, 28000), None),
    (12, 0, "C8", (15000, 20000), (16500, 18500), None),
    (9, 1, "C9", (100, 100), (2000, 2000), None),
    (8, 0, "C10", (21000, 100), (19000, 1500), "D1"),
]

# name, target file, sheet map as (source index, target index) pairs or None.
SCENARIOS = [
    ("same_size", "rev_c", None),
    ("narrower_sheet_2", "rev_c_narrow", None),
    ("one_sheet_target", "rev_c_short", None),
    ("swapped_sheets", "rev_c", [(0, 1), (1, 0)]),
    ("only_sheet_2", "rev_c", [(1, 1)]),
    ("both_to_sheet_2", "rev_c", [(0, 1), (1, 1)]),
    ("empty_map", "rev_c", []),
    ("lower_sheets", "rev_c_low", None),
    ("lower_sheets_swapped", "rev_c_low", [(0, 1), (1, 0)]),
]


def pdf(sizes) -> bytes:
    """A PDF of blank pages; MediaBox in points, 72 per 25.4 mm, six decimals."""
    def points(cmm):
        return f"{(Decimal(cmm) * 72 / 2540).quantize(Decimal('0.000001'))}"

    kids = " ".join(f"{3 + i} 0 R" for i in range(len(sizes)))
    objects = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        f"<< /Type /Pages /Kids [{kids}] /Count {len(sizes)} >>",
    ]
    objects += [f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {points(w)} {points(h)}] >>" for w, h in sizes]
    out = bytearray(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n")
    offsets = []
    for number, body in enumerate(objects, start=1):
        offsets.append(len(out))
        out += f"{number} 0 obj\n{body}\nendobj\n".encode("ascii")
    xref = len(out)
    out += f"xref\n0 {len(objects) + 1}\n0000000000 65535 f \n".encode("ascii")
    for offset in offsets:
        out += f"{offset:010d} 00000 n \n".encode("ascii")
    out += f"trailer\n<< /Size {len(objects) + 1} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode("ascii")
    return bytes(out)


def tiff(width, height, pages) -> bytes:
    """A little-endian bilevel TIFF of blank, uncompressed pages without resolution tags."""
    rows = b"\x00" * ((width + 7) // 8 * height)
    out = bytearray(b"II*\x00" + struct.pack("<I", 8))
    for page in range(pages):
        # Tag, type (3 = 16 bit, 4 = 32 bit), value; ascending by tag.
        tags = [(256, 4, width), (257, 4, height), (258, 3, 1), (259, 3, 1), (262, 3, 0)]
        data = len(out) + 2 + 12 * (len(tags) + 4) + 4
        tags += [(273, 4, data), (277, 3, 1), (278, 4, height), (279, 4, len(rows))]
        out += struct.pack("<H", len(tags))
        for tag, kind, value in tags:
            out += struct.pack("<HHII", tag, kind, 1, value)
        out += struct.pack("<I", data + len(rows) if page + 1 < pages else 0) + rows
    return bytes(out)


def inside(point, size) -> bool:
    return 0 <= point[0] <= size[0] and 0 <= point[1] <= size[1]


def row(number, sheet, char, anchor, label, zone):
    return {
        "anchor": [str(v) for v in anchor],
        "characteristic": char,
        "label": [str(v) for v in label],
        "number": str(number),
        "sheet": str(sheet),
        "zone": zone,
    }


def scenario(name, target, pairs):
    sizes = FILES[target]
    used = dict(zip(range(len(FILES["rev_b"])), range(len(sizes)))) if pairs is None else dict(pairs)
    carried, left = [], []
    for number, sheet, char, anchor, label, zone in sorted(BALLOONS):
        if sheet not in used:
            left.append({"number": str(number), "reason": "no_mapped_sheet"})
        elif not (inside(anchor, sizes[used[sheet]]) and inside(label, sizes[used[sheet]])):
            left.append({"number": str(number), "reason": "off_sheet"})
        else:
            carried.append(row(number, used[sheet], char, anchor, label, zone))
    return {
        "carried": carried,
        "name": name,
        "not_carried": left,
        "sheet_map": None if pairs is None else [[str(a), str(b)] for a, b in pairs],
        "target": target,
    }


def build() -> dict:
    scenarios = [scenario(*s) for s in SCENARIOS]

    # The acceptance criteria as the spec states them, checked against the rules above.
    ac1, ac2 = scenarios[0], scenarios[1]
    assert len(ac1["carried"]) == 10 and not ac1["not_carried"]
    assert [x["number"] for x in ac2["not_carried"]] == ["5", "6", "7"]
    assert {x["reason"] for x in ac2["not_carried"]} == {"off_sheet"} and len(ac2["carried"]) == 7

    doc = {
        "about": "Independent oracle for RPT.BALLOON.SHEET.CARRY, generated by make_fixtures.py from the spec "
        "rules with the Python standard library; never produced by the Rust code. Invented data (D-038), CC-BY-4.0.",
        "balloons": [row(*b) for b in BALLOONS],
        "scenarios": scenarios,
        "sheets": {name: [[str(w), str(h)] for w, h in sizes] for name, sizes in FILES.items()},
    }
    out = {f"{name}.pdf": pdf(sizes) for name, sizes in FILES.items()}
    out["scan_nodpi.tif"] = tiff(40, 30, 2)
    out["carry_two_revs.json"] = (json.dumps(doc, indent=1, sort_keys=True) + "\n").encode("utf-8")
    return out


def main() -> int:
    files = build()
    if "--check" in sys.argv[1:]:
        stale = [n for n, data in files.items() if not (HERE / n).exists() or (HERE / n).read_bytes() != data]
        if stale:
            print(f"stale: {', '.join(stale)}; run {Path(__file__).name}", file=sys.stderr)
            return 1
        print(f"carry_two_revs: {len(files)} files up to date")
        return 0
    for name, data in files.items():
        (HERE / name).write_bytes(data)
    print(f"wrote {len(files)} files")
    return 0


if __name__ == "__main__":
    sys.exit(main())
