#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Reads bracket_3stage.pdf without the code that wrote it.

Uses the Python standard library only. Checks: every entry of the cross-reference table points to its object,
the fonts are embedded and whole, the ID is the report's digest, the information dictionary holds the metadata
record and nothing else, the pages have the sizes and draw the texts and rules of the recorded layout
(bracket_3stage.layout.json) at their places and in their order, and the texts hold every value and every
decision of the report as often as the report does.

Usage: python check_pdf.py
"""

import collections
import json
import pathlib
import re
import struct

HERE = pathlib.Path(__file__).resolve().parent
FILE = (HERE / "bracket_3stage.pdf").read_bytes()
LAYOUT = json.loads((HERE.parent / "layout/bracket_3stage.layout.json").read_text(encoding="utf-8"))
# The record of the CSV export of the same report, which make_csv_fixtures.py builds.
META = HERE.parent / "sheet/bracket-meta.json"
REPORT = json.loads((HERE.parents[1] / "model/golden/bracket_3stage.resolved.json").read_text(encoding="utf-8"))


def objects():
    """The bodies of all objects by number, found through the cross-reference table."""
    start = int(re.search(rb"startxref\n(\d+)\n%%EOF\n$", FILE)[1])
    table = re.match(rb"xref\n0 (\d+)\n0000000000 65535 f \n((?:\d{10} 00000 n \n)*)trailer\n", FILE[start:])
    entries = [int(line[:10]) for line in table[2].splitlines()]
    assert len(entries) == int(table[1]) - 1
    found = {}
    for number, (at, end) in enumerate(zip(entries, entries[1:] + [start]), 1):
        head, tail = b"%d 0 obj\n" % number, b"\nendobj\n"
        assert FILE[at:end].startswith(head) and FILE[at:end].endswith(tail), number
        found[number] = FILE[at + len(head) : end - len(tail)]
    return found, FILE[start + table.end() :]


def stream(body):
    head, rest = body.split(b">>\nstream\n", 1)
    length = int(re.search(rb"/Length (\d+)", head)[1])
    assert rest[length:] == b"\nendstream"
    return rest[:length]


def ref(body, key):
    return int(re.search(rb"/%s \[?(\d+) 0 R" % key, body)[1])


def characters(cmap):
    """Glyph number to character, from the bfchar sections of a ToUnicode map."""
    pairs = re.findall(rb"^<([0-9A-F]{4})> <([0-9A-F]+)>$", cmap, re.M)
    return {glyph: bytes.fromhex(text.decode()).decode("utf-16-be") for glyph, text in pairs}


def font_is_whole(font):
    """Whether the tables of a TrueType font lie within it, one after the other, with those that a PDF needs."""
    kind, count = struct.unpack(">IH", font[:6])
    tables = {}
    for i in range(count):
        tag, _, offset, length = struct.unpack(">4sIII", font[12 + 16 * i : 28 + 16 * i])
        tables[tag] = font[offset : offset + length]
        assert len(tables[tag]) == length > 0, tag
    needed = {b"glyf", b"head", b"hhea", b"hmtx", b"loca", b"maxp"}
    return kind == 0x10000 and needed <= set(tables) and struct.unpack(">I", tables[b"head"][12:16])[0] == 0x5F0F3CF5


def shown(node):
    """The values with their units, and the decisions."""
    if isinstance(node, dict):
        if "display" in node:
            yield f"{node['display']} {node['unit']}"
        elif "rule" in node:
            yield node["text"]
        for child in node.values():
            yield from shown(child)
    elif isinstance(node, list):
        for child in node:
            yield from shown(child)


def points(um):
    return f"{um * 72 / 25400:.3f}"


def expected_content(page):
    """What the content stream of a page of the layout has to say, with texts in place of glyph numbers."""
    page_height = int(page["height"])
    for box in page["boxes"]:
        for item in box["items"]:
            if "runs" not in item:
                x, y, width, height = (int(item[key]) for key in ("x", "y", "width", "height"))
                yield " ".join(map(points, [x, page_height - y - height, width, height])) + " re f"
                continue
            x, y = int(item["x"]), points(page_height - int(item["y"]))
            for run in item["runs"]:
                yield f"{run['font']} {points(int(run['size']))} {points(x)} {y} {run['text']}"
                x += int(run["width"])


def content(stream_bytes, fonts):
    """What the content stream says, in the same form. Every byte of it has to belong to a text or a rule."""
    text = rb"BT\n/(F\d+) ([\d.]+) Tf\n([-\d.]+) ([-\d.]+) Td\n<([0-9A-F]+)> Tj\nET\n"
    at = 0
    while at < len(stream_bytes):
        if m := re.compile(text).match(stream_bytes, at):
            name, characters_of = fonts[m[1]]
            glyphs = [m[5][i : i + 4] for i in range(0, len(m[5]), 4)]
            place = " ".join(m[i].decode() for i in (2, 3, 4))
            yield f"{name} {place} {''.join(characters_of[g] for g in glyphs)}"
        else:
            m = re.compile(rb"([-\d. ]+ re f)\n").match(stream_bytes, at)
            yield m[1].decode()
        at = m.end()


def main():
    found, trailer = objects()
    digest = REPORT["digest"].removeprefix("sha256:")[:32].encode()
    assert b"/Root 1 0 R /Info 3 0 R /ID [<%s> <%s>] >>" % (digest, digest) in trailer
    assert b"/Type /Catalog" in found[1] and not re.search(rb"/(CreationDate|ModDate)|\(D:\d", FILE)
    info = re.fullmatch(rb"<< /ExportMeta \(([^()\\]*)\) /Producer \(Metrology Maven\) >>", found[3])
    record = json.loads(META.read_bytes())
    # Only an export of several files names them.
    del record["files"]
    record["renderer"] = {"id": "pdf", "version": "1.2.0"}
    assert info[1] == json.dumps(record, sort_keys=True, separators=(",", ":")).encode()

    pages = found[ref(found[1], b"Pages")]
    kids = [int(n) for n in re.findall(rb"(\d+) 0 R", re.search(rb"/Kids \[([^\]]*)\]", pages)[1])]
    assert b"/Count %d " % len(kids) in pages and len(kids) == len(LAYOUT["pages"])
    texts = collections.Counter()
    for number, laid in zip(kids, LAYOUT["pages"]):
        page = found[number]
        assert f"/MediaBox [0 0 {points(int(laid['width']))} {points(int(laid['height']))}]".encode() in page
        fonts = {}
        for name, font in re.findall(rb"/(F\d+) (\d+) 0 R", page):
            font = found[int(font)]
            assert b"/Encoding /Identity-H" in font
            descendant = found[ref(font, b"DescendantFonts")]
            descriptor = found[ref(descendant, b"FontDescriptor")]
            file = stream(found[ref(descriptor, b"FontFile2")])
            assert font_is_whole(file) and b"/Length1 %d " % len(file) in found[ref(descriptor, b"FontFile2")]
            full_name = re.search(rb"/BaseFont /[A-Z]{6}\+(\S+)", font)[1].decode()
            # The layout calls MavenReportSans-Bold "sans-bold".
            fonts[name] = (full_name.removeprefix("MavenReport").lower(), characters(stream(found[ref(font, b"ToUnicode")])))
        drawn = list(content(stream(found[ref(page, b"Contents")]), fonts))
        expected = list(expected_content(laid))
        assert drawn == expected, next(pair for pair in zip(drawn, expected) if pair[0] != pair[1])
        said = [re.sub(r" \[[a-z]+\]$", "", line.split(" ", 4)[4]) for line in drawn if not line.endswith(" f")]
        # A text of several words can go on on a second line of its cell.
        texts.update(said + [f"{line} {after}" for line, after in zip(said, said[1:])])
    expected = collections.Counter(shown(REPORT["pages"]))
    for text, count in expected.items():
        assert texts[text] == count, (text, count, texts[text])
    print(f"ok: {len(kids)} pages, {sum(expected.values())} values and decisions")


if __name__ == "__main__":
    main()
