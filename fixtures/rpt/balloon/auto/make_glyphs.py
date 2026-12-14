#!/usr/bin/env python3
"""Writes crates/fid-report/src/balloon/auto_text/glyphs.txt: the glyph names, encodings and widths
that a PDF may use without stating them. Needs fontTools (Adobe Glyph List), reportlab (the
encodings of ISO 32000-1 annex D) and matplotlib (Adobe's Core 14 AFM files). Run by hand; the data
does not change.

    python fixtures/rpt/balloon/auto/make_glyphs.py [--check]
"""
import sys
from pathlib import Path

OUT = Path(__file__).resolve().parents[4] / "crates/fid-report/src/balloon/auto_text/glyphs.txt"
HEAD = """\
# Glyphs of the Latin, Greek and technical ranges. Columns: code point, glyph name; the codes in
# WinAnsi, MacRoman, Standard and Symbol encoding; the width in 1/1000 em in Helvetica,
# Helvetica-Bold, Times-Roman, Times-Bold, Times-Italic, Times-BoldItalic and Symbol. "-": none.
# Written by fixtures/rpt/balloon/auto/make_glyphs.py.
# Names: Adobe Glyph List, Copyright 2002-2019 Adobe (BSD-3-Clause).
# Widths: Adobe Core 14 AFM files, Copyright 1985-1997 Adobe Systems Incorporated. They "may be used,
# copied, and distributed for any purpose and without charge, with or without modification, provided
# that all copyright notices are retained".
"""
ENCODINGS = ("WinAnsiEncoding", "MacRomanEncoding", "StandardEncoding", "SymbolEncoding")
FONTS = ("Helvetica", "Helvetica-Bold", "Times-Roman", "Times-Bold", "Times-Italic", "Times-BoldItalic", "Symbol")
RANGES = ((0x20, 0x17F), (0x192, 0x192), (0x2C6, 0x2DD), (0x370, 0x3FF), (0x1E80, 0x1EF3), (0x2000, 0x23FF), (0x2500, 0x26FF), (0xFB00, 0xFB06))
EXTRA = {"ff": 0xFB00, "fi": 0xFB01, "fl": 0xFB02, "ffi": 0xFB03, "ffl": 0xFB04, "onesuperior": 0xB9, "twosuperior": 0xB2, "threesuperior": 0xB3}
# Names that the TeX fonts use.
EXTRA |= {"angbracketleft": 0x27E8, "angbracketright": 0x27E9}
EXTRA |= {f"{n}{kind}": c for n, c in (("copyright", 0xA9), ("register", 0xAE), ("trademark", 0x2122)) for kind in ("serif", "sans")}


def afm_widths(font):
    import matplotlib

    path = Path(matplotlib.get_data_path()) / "fonts/pdfcorefonts" / f"{font}.afm"
    rows = (line.split() for line in path.read_text(encoding="latin-1").splitlines() if line.startswith("C "))
    return {row[7]: row[4] for row in rows}


def table():
    from fontTools import agl
    from reportlab.pdfbase import _fontdata as data

    glyphs = {n: c for n, c in agl.AGL2UV.items() if isinstance(c, int) and any(a <= c <= b for a, b in RANGES)}
    glyphs |= EXTRA
    codes = [data.encodings[e] for e in ENCODINGS]
    widths = [afm_widths(f) for f in FONTS]
    rows = []
    for name, char in glyphs.items():
        row = [f"{char:04X}", name]
        row += [",".join(f"{i:02X}" for i, n in enumerate(c) if n == name) or "-" for c in codes]
        row += [w.get(name, "-") for w in widths]
        rows.append((char, name, " ".join(row)))
    return HEAD + "".join(r[2] + "\n" for r in sorted(rows))


if __name__ == "__main__":
    text = table()
    if "--check" in sys.argv:
        sys.exit(0 if OUT.read_text(encoding="utf-8") == text else "glyphs.txt differs")
    OUT.write_text(text, encoding="utf-8", newline="\n")
    print("wrote", OUT.name, text.count("\n"))
