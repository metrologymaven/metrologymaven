#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Reads bracket_3stage.pdf without the code that wrote it, and compares it with the resolved report.

Uses the Python standard library only. Checks: every entry of the cross-reference table points to its object,
the fonts are embedded, the ID is the report's digest, there is no date, and the texts (glyph numbers turned
into characters with each font's ToUnicode map) hold every value of the report as often as the report does.

Usage: python check_pdf.py
"""

import collections
import json
import pathlib
import re

HERE = pathlib.Path(__file__).resolve().parent
FILE = (HERE / "bracket_3stage.pdf").read_bytes()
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


def values(node):
    """The display texts with their units."""
    if isinstance(node, dict):
        if "display" in node:
            yield f"{node['display']} {node['unit']}"
        for child in node.values():
            yield from values(child)
    elif isinstance(node, list):
        for child in node:
            yield from values(child)


def main():
    found, trailer = objects()
    digest = REPORT["digest"].removeprefix("sha256:")[:32].encode()
    assert b"/ID [<%s> <%s>]" % (digest, digest) in trailer
    assert not re.search(rb"/(CreationDate|ModDate)|\(D:\d", FILE)
    assert b"/ExportMeta (" in found[ref(trailer, b"Info")]

    kids = re.search(rb"/Kids \[([^\]]*)\]", found[ref(found[1], b"Pages")])[1]
    pages = [int(n) for n in re.findall(rb"(\d+) 0 R", kids)]
    texts = collections.Counter()
    for number in pages:
        page = found[number]
        fonts = {}
        for name, font in re.findall(rb"/(F\d+) (\d+) 0 R", page):
            font = found[int(font)]
            descriptor = found[ref(found[ref(font, b"DescendantFonts")], b"FontDescriptor")]
            assert stream(found[ref(descriptor, b"FontFile2")])[:4] == b"\x00\x01\x00\x00"
            fonts[name] = characters(stream(found[ref(font, b"ToUnicode")]))
        content = stream(found[ref(page, b"Contents")])
        for name, glyphs in re.findall(rb"/(F\d+) [\d.]+ Tf\n[-\d.]+ [-\d.]+ Td\n<([0-9A-F]*)> Tj", content):
            shown = "".join(fonts[name][glyphs[i : i + 4]] for i in range(0, len(glyphs), 4))
            texts[shown.split(" [")[0]] += 1
    expected = collections.Counter(values(REPORT["pages"]))
    assert sum(expected.values()) == 500
    for text, count in expected.items():
        assert texts[text] == count, (text, count, texts[text])
    print(f"ok: {len(pages)} pages, {sum(expected.values())} values")


if __name__ == "__main__":
    main()
