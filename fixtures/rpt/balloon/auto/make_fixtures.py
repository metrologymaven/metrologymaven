#!/usr/bin/env python3
"""Deterministic fixture generator for RPT.BALLOON.AUTO.TEXT (CC-BY-4.0).

Generates:
- vector_bracket.pdf        (AC-1: A3 landscape vector PDF with 12 dimensions and 3 GD&T frames + ToUnicode CMap)
- vector_bracket.truth.json (AC-1: ground-truth integer 0.01 mm SheetRect bounds for all 15 callouts)
- vector_bracket_b.pdf      (RPT.BALLOON.SHEET.CARRY: the same with 60.30 +-0.02 in place of 60.00 +-0.05)
- vector_bracket_c.pdf      (RPT.BALLOON.SHEET.CARRY: the same with 18.55 +-0.05 in place of 18.50 +-0.05)
- scanned_only.pdf          (AC-2: A4 PDF containing a raster Image XObject and zero vector text runs)
- two_sheets.pdf            (RPT.BALLOON.AUTO.PROPOSE: two sheets, and a text beyond the edge)
- empty_sheet.pdf           (RPT.BALLOON.AUTO.PROPOSE: a sheet without anything on it)
- cut_off.pdf               (RPT.BALLOON.AUTO.PROPOSE: a frame whose last datum is beyond the edge of the sheet)
- split_callouts.pdf        (RPT.BALLOON.AUTO.PROPOSE: a frame and a dimension in which each part is a text of its own)
- drawn_frames.pdf          (RPT.BALLOON.AUTO.PARSE: one frame on each sheet, drawn in many ways, whole or not)
- drawn_frames.json         (its sheets: the name of each, and whether the text alone says all that is drawn)
- ocr_candidates_5.json     (RPT.BALLOON.AUTO.PROPOSE: texts read from scanned_only.pdf)

Usage:
  python3 fixtures/rpt/balloon/auto/make_fixtures.py          # write fixtures
  python3 fixtures/rpt/balloon/auto/make_fixtures.py --check  # verify byte-for-byte
"""

import json
import math
import pathlib
import sys
import zlib

HERE = pathlib.Path(__file__).resolve().parent

# Exact A3 landscape dimensions in PDF points: 420 x 297 mm
PT_PER_MM = 72.0 / 25.4
A3_W_MM = 420.0
A3_H_MM = 297.0
A3_W_PT = A3_W_MM * PT_PER_MM  # 1190.551181...
A3_H_PT = A3_H_MM * PT_PER_MM  # 841.889764...


def build_pdf(objects: list[bytes]) -> bytes:
    """Builds a minimal deterministic PDF 1.7 with exact xref offsets."""
    out = bytearray(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n")
    offsets = [0]
    for idx, body in enumerate(objects, start=1):
        offsets.append(len(out))
        out.extend(f"{idx} 0 obj\n".encode("ascii"))
        out.extend(body)
        out.extend(b"\nendobj\n")
    xref_pos = len(out)
    out.extend(f"xref\n0 {len(objects) + 1}\n".encode("ascii"))
    out.extend(b"0000000000 65535 f \n")
    for off in offsets[1:]:
        out.extend(f"{off:010d} 00000 n \n".encode("ascii"))
    out.extend(
        f"trailer\n<< /Size {len(objects) + 1} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n".encode("ascii")
    )
    return bytes(out)


def pdf_stream_obj(dict_entries: str, payload: bytes, compress: bool = True) -> bytes:
    if compress:
        comp = zlib.compress(payload, level=6)
        hdr = f"<< {dict_entries} /Filter /FlateDecode /Length {len(comp)} >>\nstream\n".encode("ascii")
        return hdr + comp + b"\nendstream"
    hdr = f"<< {dict_entries} /Length {len(payload)} >>\nstream\n".encode("ascii")
    return hdr + payload + b"\nendstream"


# Custom ToUnicode CMap mapping control bytes 0x01..0x06 to engineering Unicode symbols:
#   0x01 -> U+2300 (diameter)
#   0x02 -> U+00B1 (plus-minus)
#   0x03 -> U+2316 (position)
#   0x04 -> U+22A5 (perpendicularity)
#   0x05 -> U+23E5 (flatness)
#   0x06 -> U+00B0 (degree)
SYMBOL_MAP = {
    "\u2300": 0x01,  # ⌀
    "\u00d8": 0x01,  # Ø -> mapped via 0x01 -> Ø (U+00D8) below for readability
    "\u00b1": 0x02,  # ±
    "\u2316": 0x03,  # ⌖
    "\u22a5": 0x04,  # ⊥
    "\u23e5": 0x05,  # ⏥
    "\u00b0": 0x06,  # °
}

TO_UNICODE_CMAP = (
    b"/CIDInit /ProcSet findresource begin\n"
    b"12 dict begin\n"
    b"begincmap\n"
    b"/CIDSystemInfo << /Registry (Fid) /Ordering (Metro) /Supplement 0 >> def\n"
    b"/CMapName /FidMetro-UTF16 def\n"
    b"/CMapType 2 def\n"
    b"1 begincodespacerange\n"
    b"<00> <FF>\n"
    b"endcodespacerange\n"
    b"6 beginbfchar\n"
    b"<01> <00D8>\n"
    b"<02> <00B1>\n"
    b"<03> <2316>\n"
    b"<04> <22A5>\n"
    b"<05> <23E5>\n"
    b"<06> <00B0>\n"
    b"endbfchar\n"
    b"endcmap\n"
    b"CMapName currentdict /CMap defineresource pop\n"
    b"end\n"
    b"end\n"
)


def encode_pdf_hex_string(text: str) -> str:
    out = bytearray()
    for ch in text:
        if ch in SYMBOL_MAP:
            out.append(SYMBOL_MAP[ch])
        else:
            b = ord(ch)
            assert 0x20 <= b <= 0x7E, f"unexpected char {ch!r}"
            out.append(b)
    return "<" + out.hex().upper() + ">"


def make_vector_bracket(changed: dict[str, str] | None = None) -> tuple[bytes, bytes]:
    """`changed` has the callouts that a later revision of the drawing states otherwise."""
    # 12 dimensions + 3 GD&T feature control frames = 15 callouts on A3 landscape (420 x 297 mm).
    # Coordinates given in top-left sheet millimetres (x_mm, y_baseline_mm, font_mm, angle_deg, text, boxed)
    # Note: in PDF user space (origin bottom-left), y_pdf_pt = (A3_H_MM - y_baseline_mm) * PT_PER_MM.
    callouts = [
        # 12 Dimensions
        (45.0, 52.0, 3.5, 0, "120.0 \u00b10.1", False),
        (140.0, 52.0, 3.5, 0, "60.00 \u00b10.05", False),
        (235.0, 52.0, 3.5, 0, "\u00d812.00 \u00b10.05", False),
        (330.0, 52.0, 3.5, 0, "2X \u00d86.50 H7", False),
        (45.0, 102.0, 3.5, 0, "45.00 +0.02/-0.01", False),
        (140.0, 102.0, 3.5, 0, "30.00", False),
        (235.0, 102.0, 3.5, 0, "18.50 \u00b10.05", False),
        (330.0, 102.0, 3.5, 0, "8.00 \u00b10.02", False),
        (45.0, 152.0, 3.5, 0, "R4.0", False),
        (140.0, 152.0, 3.5, 0, "M6x1.0-6H", False),
        (235.0, 152.0, 3.5, 0, "2x45\u00b0", False),
        (330.0, 152.0, 3.5, 0, "Ra 1.6", False),
        # 3 GD&T Feature Control Frames (with vector boxes)
        (45.0, 212.0, 3.5, 0, "\u2316 | \u00d80.05 M | A | B | C", True),
        (185.0, 212.0, 3.5, 0, "\u22a5 | 0.02 | A", True),
        (295.0, 212.0, 3.5, 0, "\u23e5 | 0.01", True),
    ]

    callouts = [(*c[:4], (changed or {}).get(c[4], c[4]), c[5]) for c in callouts]

    lines = [
        "0.5 w",
        # Outer drawing border (10 mm margin)
        f"{10.0 * PT_PER_MM:.3f} {10.0 * PT_PER_MM:.3f} {(A3_W_MM - 20.0) * PT_PER_MM:.3f} {(A3_H_MM - 20.0) * PT_PER_MM:.3f} re S",
    ]

    truth_runs = []
    truth_boxes = []

    for idx, (x_mm, y_base_mm, font_mm, angle_deg, text, boxed) in enumerate(callouts):
        x_pt = x_mm * PT_PER_MM
        y_pt = (A3_H_MM - y_base_mm) * PT_PER_MM
        font_pt = font_mm * PT_PER_MM

        # Every character of Courier is 0.60 em wide.
        n_chars = len(text)
        w_mm = n_chars * font_mm * 0.60
        ascent_mm = font_mm * 0.80
        descent_mm = font_mm * 0.20

        x0_cmm = round(x_mm * 100)
        y0_cmm = round((y_base_mm - ascent_mm) * 100)
        x1_cmm = round((x_mm + w_mm) * 100)
        y1_cmm = round((y_base_mm + descent_mm) * 100)

        truth_runs.append(
            {
                "text": text,
                "bbox": {"x0": x0_cmm, "y0": y0_cmm, "x1": x1_cmm, "y1": y1_cmm},
                "font_h_cmm": round(font_mm * 100),
                "angle_mdeg": angle_deg * 1000,
                "kind": "gdt" if boxed else "dimension",
            }
        )

        if boxed:
            pad_mm = 2.0
            bx0_mm = x_mm - pad_mm
            by0_mm = y_base_mm - ascent_mm - pad_mm
            bw_mm = w_mm + 2.0 * pad_mm
            bh_mm = font_mm + 2.0 * pad_mm
            bx0_pt = bx0_mm * PT_PER_MM
            by_bot_pt = (A3_H_MM - (by0_mm + bh_mm)) * PT_PER_MM
            lines.append(f"{bx0_pt:.3f} {by_bot_pt:.3f} {bw_mm * PT_PER_MM:.3f} {bh_mm * PT_PER_MM:.3f} re S")
            truth_boxes.append(
                {
                    "x0": round(bx0_mm * 100),
                    "y0": round(by0_mm * 100),
                    "x1": round((bx0_mm + bw_mm) * 100),
                    "y1": round((by0_mm + bh_mm) * 100),
                }
            )

        hex_s = encode_pdf_hex_string(text)
        # Exercise both Tj and TJ operators across callouts
        if idx % 3 == 1:
            lines.append(f"BT /F1 {font_pt:.4f} Tf 1 0 0 1 {x_pt:.4f} {y_pt:.4f} Tm [{hex_s}] TJ ET")
        else:
            lines.append(f"BT /F1 {font_pt:.4f} Tf {x_pt:.4f} {y_pt:.4f} Td {hex_s} Tj ET")

    stream_bytes = ("\n".join(lines) + "\n").encode("ascii")

    objs = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        (
            f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {A3_W_PT:.6f} {A3_H_PT:.6f}] "
            f"/Resources << /Font << /F1 4 0 R >> >> /Contents 6 0 R >>"
        ).encode("ascii"),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Courier   /ToUnicode 5 0 R >>",
        pdf_stream_obj("", TO_UNICODE_CMAP, compress=True),
        pdf_stream_obj("", stream_bytes, compress=True),
    ]
    pdf_bytes = build_pdf(objs)

    truth = {
        "sheet_width_cmm": 42000,
        "sheet_height_cmm": 29700,
        "callout_count": len(truth_runs),
        "runs": truth_runs,
        "frame_boxes": truth_boxes,
    }
    truth_bytes = (json.dumps(truth, indent=2, sort_keys=True, ensure_ascii=False) + "\n").encode("utf-8")
    return pdf_bytes, truth_bytes


def make_scanned_only() -> bytes:
    # 16x16 solid light-gray raster XObject placed on A4 portrait page with zero text runs.
    img_pixels = bytes([240] * (16 * 16))
    content = b"q\n595.2756 0 0 841.8898 0 0 cm\n/Im1 Do\nQ\n"
    objs = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        (
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595.275591 841.889764] "
            b"/Resources << /XObject << /Im1 4 0 R >> >> /Contents 5 0 R >>"
        ),
        pdf_stream_obj(
            "/Type /XObject /Subtype /Image /Width 16 /Height 16 /ColorSpace /DeviceGray /BitsPerComponent 8",
            img_pixels,
            compress=True,
        ),
        pdf_stream_obj("", content, compress=True),
    ]
    return build_pdf(objs)


def make_two_sheets() -> bytes:
    """Two sheets; the second text of the first one is beyond its edge."""
    first = [(40.0, 50.0, "10.0 \u00b10.1"), (230.0, 50.0, "11.0 \u00b10.1"), (40.0, 100.0, "12.0 \u00b10.1")]
    return make_sheets([(first, []), ([(40.0, 50.0, "20.0 \u00b10.2")], [])])


def make_cut_off() -> bytes:
    """A frame without a box at the right edge, with its last datum beyond it, and a dimension far from it."""
    texts = [(190.0, 50.0, "\u2316|\u00d80.5|A|B"), (209.5, 50.0, "|C")]
    return make_sheets([(texts + [(40.0, 100.0, "12.0 \u00b10.1")], [])])


def make_split_callouts() -> bytes:
    """A frame with a drawn box and a text for each compartment, a dimension in four texts, one in a single text, and one with stacked deviations."""
    walls = [40.0, 47.0, 61.0, 68.0, 75.0, 82.0]
    cells = [(a, 46.5, b, 53.5) for a, b in zip(walls, walls[1:])]
    texts = [(42.0, 51.5, "\u2316"), (49.5, 51.5, "\u00d80.5"), (63.5, 51.5, "A"), (70.5, 51.5, "B"), (77.5, 51.5, "C")]
    texts += [(40.0, 90.0, "\u00d8"), (42.6, 90.0, "12.00"), (54.0, 90.0, "\u00b1"), (57.0, 90.0, "0.05")]
    texts += [(40.0, 120.0, "20.0 \u00b10.1")]
    texts += [(120.0, 90.0, "30.0"), (130.5, 88.0, "+0.2"), (130.5, 92.0, "-0.1")]
    return make_sheets([(texts, cells)])


def make_sheets(sheets: list[tuple]) -> bytes:
    """Sheets of 210 x 148 mm without compression. Each has texts, boxes and possibly more drawing; all places are from its top left
    corner. A text can have its own height."""
    width, height = 210.0 * PT_PER_MM, 148.0 * PT_PER_MM
    first = 5  # number of the first page object
    kids = " ".join(f"{first + 2 * i} 0 R" for i in range(len(sheets)))
    objs = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        f"<< /Type /Pages /Kids [{kids}] /Count {len(sheets)} >>".encode("ascii"),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /ToUnicode 4 0 R >>",
        pdf_stream_obj("", TO_UNICODE_CMAP, compress=False),
    ]
    for i, (texts, boxes, *more) in enumerate(sheets):
        page = f"/MediaBox [0 0 {width:.6f} {height:.6f}] /Resources << /Font << /F1 3 0 R >> >>"
        objs.append(f"<< /Type /Page /Parent 2 0 R {page} /Contents {first + 2 * i + 1} 0 R >>".encode("ascii"))
        lines = [
            f"BT /F1 {(font[0] if font else 3.5) * PT_PER_MM:.4f} Tf "
            f"{x * PT_PER_MM:.4f} {height - y * PT_PER_MM:.4f} Td {encode_pdf_hex_string(text)} Tj ET"
            for x, y, text, *font in texts
        ]
        corners = [(x0, height - y1 * PT_PER_MM, x1 - x0, y1 - y0) for x0, y0, x1, y1 in boxes]
        lines += [f"{x * PT_PER_MM:.4f} {y:.4f} {w * PT_PER_MM:.4f} {h * PT_PER_MM:.4f} re S" for x, y, w, h in corners]
        lines += more[0] if more else []
        objs.append(pdf_stream_obj("", ("\n".join(lines) + "\n").encode("ascii"), compress=False))
    return build_pdf(objs)


WIDTHS = {"\u2316": 0.5, "\u00d8": 0.5, "0": 0.556, "5": 0.556, ".": 0.278, "A": 0.667, "B": 0.667, "C": 0.722, " ": 0.278}


def make_drawn_frames() -> tuple[bytes, bytes]:
    """`position 0.5 | A | B | C` on each sheet, in three sizes and four styles of lines. Some have a letter missing
    in the text, or a sign that is drawn with lines and curves. Others have lines that do not belong to the frame."""

    def rect(x0, y0, x1, y1, end):
        return f"{x0 * PT_PER_MM:.4f} {y(y1):.4f} {(x1 - x0) * PT_PER_MM:.4f} {(y1 - y0) * PT_PER_MM:.4f} re {end}".strip()

    def y(mm):
        return (148.0 - mm) * PT_PER_MM

    def path(points, end):
        ops = [f"{px * PT_PER_MM:.4f} {y(py):.4f} {'l' if i else 'm'}" for i, (px, py) in enumerate(points)]
        return " ".join(ops + [end]).strip()

    def circle(cx, cy, r):
        k = 0.5523 * r
        ops = [f"{(cx + r) * PT_PER_MM:.4f} {y(cy):.4f} m"]
        quarters = [(1, 0, 0, 1), (0, 1, -1, 0), (-1, 0, 0, -1), (0, -1, 1, 0)]
        for ax, ay, bx, by in quarters:
            pts = [(cx + ax * r + bx * k, cy + ay * r + by * k), (cx + bx * r + ax * k, cy + by * r + ay * k), (cx + bx * r, cy + by * r)]
            ops.append(" ".join(f"{px * PT_PER_MM:.4f} {y(py):.4f}" for px, py in pts) + " c")
        return " ".join(ops) + " S"

    def letter_m(cx, cy, f):
        a, b = 0.25 * f, 0.3 * f
        return path([(cx - a, cy + b), (cx - a, cy - b), (cx, cy), (cx + a, cy - b), (cx + a, cy + b)], "S")

    def fine(*corners):
        """A line in pieces of at most a fifth of a millimetre, as CAD programs write curves and letters."""
        out = [corners[0]]
        for (x0, y0), (x1, y1) in zip(corners, corners[1:]):
            n = max(1, math.ceil(math.hypot(x1 - x0, y1 - y0) / 0.2))
            out += [(x0 + (x1 - x0) * i / n, y0 + (y1 - y0) * i / n) for i in range(1, n + 1)]
        return path(out, "S")

    def lines_of(style, walls, top, bottom):
        pairs = list(zip(walls, walls[1:]))
        if style == "cells":
            return [rect(a, top, b, bottom, "S") for a, b in pairs]
        if style == "one path":
            inner = [path([(x, top), (x, bottom)], "") for x in walls[1:-1]]
            return [" ".join([rect(walls[0], top, walls[-1], bottom, "")] + inner + ["S"])]
        if style == "single lines":
            ends = [((x, top), (x, bottom)) for x in walls]
            ends += [((a, v), (b, v)) for a, b in pairs for v in (top, bottom)]
            return [path(e, "S") for e in ends]
        assert style == "thin areas"
        t = 0.1
        bars = [rect(x - t, top - t, x + t, bottom + t, "f") for x in walls]
        return bars + [rect(walls[0] - t, v - t, walls[-1] + t, v + t, "f") for v in (top, bottom)]

    sheets, expected = [], []
    for size, (f, cell, row) in {"large": (3.5, 7.0, 7.0), "narrow": (3.5, 5.0, 5.0), "small": (2.5, 4.0, 5.0)}.items():
        walls = [40.0]
        for w in (max(cell, 1.6 * f), 3.2 * f, cell, cell, cell):
            walls.append(walls[-1] + w)
        top, bottom = 40.0, 40.0 + row
        base = (top + bottom) / 2 + 0.35 * f
        middle = (top + bottom) / 2
        whole = ["\u2316", "\u00d80.5", "A", "B", "C"]

        def placed(texts, base=base):
            out = []
            for i, text in enumerate(texts):
                if text:
                    width = f * sum(WIDTHS[c] for c in text)
                    out.append(((walls[i] + walls[i + 1] - width) / 2, base, text, f))
            return out

        def without(i):
            return [t if j != i else "" for j, t in enumerate(whole)]

        for style in ("cells", "one path", "single lines", "thin areas"):
            frame = lines_of(style, walls, top, bottom)

            def add(name, texts, more, clear):
                sheets.append((texts, [], frame + more))
                expected.append({"clear": clear, "name": f"{name}, {style}, {size}"})

            add("whole", placed(whole), [], True)
            for i, name in ((2, "A"), (3, "B"), (4, "C")):
                add(f"no {name}", placed(without(i)), [], False)
            if style == "cells":
                add("only A", placed(["\u2316", "\u00d80.5", "A", "", ""]), [], False)
                # A modifier so close to the wall that it could be taken for a part of it.
                r = 0.4 * f
                at = walls[2] - r - 0.1 * f
                ring = [(at + r * math.cos(math.tau * i / 48), middle + r * math.sin(math.tau * i / 48)) for i in range(49)]
                m = [(-0.2, 0.2), (-0.2, -0.2), (0.0, 0.1), (0.2, -0.2), (0.2, 0.2)]
                round_m = fine(*ring) + " " + fine(*((at + x * f, middle + y * f) for x, y in m))
                shifted = [(walls[1] + 0.05 * f if i == 1 else x, b, t, h) for i, (x, b, t, h) in enumerate(placed(whole))]
                add("drawn M close to the wall", shifted, [round_m], False)
            # One text over all compartments; spaces stand for the missing letter.
            run = [(walls[0] + 0.2 * f, base, "\u2316 \u00d80.5  A      C", f)]
            add("no B in one text", run, [], False)
            # A sign that is drawn into the space between two words of one text.
            if style in ("cells", "single lines"):
                at = walls[0] + 3.56 * f
                run = [(walls[0] + 0.2 * f, base, "\u2316 \u00d80.5     A  B  C", f)]
                add("one text", run, [], True)
                add("drawn M in one text", run, [circle(at, middle, 0.5 * f), letter_m(at, middle, 0.9 * f)], False)
                sign = walls[0] + 2.4 * f
                run = [(walls[0] + 0.2 * f, base, "\u2316        0.5     A  B  C", f)]
                drawn = [circle(sign, middle, 0.3 * f), path([(sign - 0.3 * f, middle + 0.4 * f), (sign + 0.3 * f, middle - 0.4 * f)], "S")]
                add("drawn diameter sign in one text", run, drawn, False)
            # Signs that are drawn: a modifier after the tolerance, after a datum, and the diameter sign.
            r = 0.55 * f
            at = walls[2] - 1.2 * r
            shifted = [(x - 0.4 * f if t == "\u00d80.5" else x, b, t, h) for x, b, t, h in placed(whole)]
            add("drawn M at the tolerance", shifted, [circle(at, middle, r), letter_m(at, middle, f)], False)
            at = walls[4] - 1.2 * r
            shifted = [(walls[3] + 0.1 * f if t == "B" else x, b, t, h) for x, b, t, h in placed(whole)]
            add("drawn M at B", shifted, [circle(at, middle, 0.5 * r), letter_m(at, middle, 0.5 * f)], False)
            sign = walls[1] + 0.5 * f
            drawn = [circle(sign, middle, 0.3 * f), path([(sign - 0.3 * f, middle + 0.4 * f), (sign + 0.3 * f, middle - 0.4 * f)], "S")]
            add("drawn diameter sign", placed(["\u2316", "0.5", "A", "B", "C"]), drawn, False)
            # What does not belong to the frame: a leader line to its side, an extension line through it, an area
            # behind each text, and edges that are not drawn.
            leader = path([(walls[0] - 12, 60.0), (walls[0] - 6, middle), (walls[0], middle)], "S")
            add("with a leader line", placed(whole), [leader], True)
            behind = [rect(x - 0.1, b - f, x + f * sum(WIDTHS[c] for c in t) + 0.1, b + 0.3, "f") for x, b, t, _ in placed(whole)]
            add("with areas behind", placed(whole), behind, True)
            # Letters drawn with lines, and the same as text over them, so that the file can be searched.
            over = [letter_m(x + 0.3 * f, b - 0.35 * f, f) for x, b, _, _ in placed(whole)]
            add("with drawn letters", placed(whole), over, True)
            add("with edges", placed(whole), [b[:-1] + "W n" for b in behind], True)
        # No line closes the last compartment, and its letter is missing.
        open_end = [path([(walls[0], v), (walls[-1], v)], "S") for v in (top, bottom)]
        open_end += [path([(x, top), (x, bottom)], "S") for x in walls[:-1]]
        sheets.append((placed(without(4)), [], open_end))
        expected.append({"clear": False, "name": f"no C, open, {size}"})
        # A view with many lines at the height of the frame, but far from it.
        if size == "large":
            view = [circle(150.0 + i % 50, top + 1.2 * (i // 50), 0.5) for i in range(300)]
            sheets.append((placed(whole), [], lines_of("cells", walls, top, bottom) + view))
            expected.append({"clear": True, "name": "a view beside it"})
        # Between two lines, with nothing that shows where a compartment begins.
        line = [(walls[0] + 0.2 * f, base, "\u2316 \u00d80.5 A B C", f)]
        sheets.append((line, [], [path([(walls[0], v), (walls[-1], v)], "S") for v in (top, bottom)]))
        expected.append({"clear": False, "name": f"two lines, {size}"})
        # Two rows in one outer box, with the inner lines through both.
        low = [(x, b + row, t, h) for x, b, t, h in placed(whole)]
        outer = [rect(walls[0], top, walls[-1], bottom + row, "S"), path([(walls[0], bottom), (walls[-1], bottom)], "S")]
        outer += [path([(x, top), (x, bottom + row)], "S") for x in walls[1:-1]]
        for name, texts, clear in (("whole", whole, True), ("no B", without(3), False), ("no C", without(4), False)):
            sheets.append((placed(texts) + low, [], outer))
            expected.append({"clear": clear, "name": f"two rows, {name}, {size}"})
    # A font is higher than its letters, so the box of a single letter can be narrower than the font is high.
    f, top, bottom, base = 4.9, 40.0, 47.0, 45.2
    walls = [40.0, 47.0, 57.0, 61.6]
    whole_row = [(41.5, base, "\u2316", f), (48.5, base, "0.5", f), (57.7, base, "A", f)]
    letter = path([(58.0, 45.0), (59.3, 42.0), (60.6, 45.0)], "S")
    cells = lines_of("cells", walls, top, bottom)
    # A letter that fills its compartment, so that it is close to both walls.
    tight = [fine((57.4, 45.0), (59.3, 42.0), (61.2, 45.0)), fine((58.0, 44.0), (60.6, 44.0))]
    apart = [path([(a + 0.05, v), (b - 0.05, v)], "S") for a, b in zip(walls, walls[1:]) for v in (top, bottom)]
    apart += [path([(x, top), (x, bottom)], "S") for x in walls]
    # Each edge is two lines that meet a little behind the third wall, and the first begins before its wall.
    ends = ((39.95, 58.9), (59.1, 67.0))
    longer = [path([(a, v), (b, v)], "S") for a, b in ends for v in (top, bottom)]
    longer += [path([(x, top), (x, bottom)], "S") for x in (*walls[:3], 67.0)]
    # The lower edge of the last compartment is there only in part.
    gap = lines_of("single lines", walls[:3], top, bottom) + [path([(walls[3], top), (walls[3], bottom)], "S")]
    gap += [path([(walls[2], top), (walls[3], top)], "S"), path([(walls[2], bottom), (walls[2] + 1.0, bottom)], "S")]
    for name, texts, lines, clear in (
        ("whole", whole_row, cells, True),
        ("no A", whole_row[:2], cells, False),
        ("drawn A", whole_row[:2], cells + [letter], False),
        ("drawn letter close to the walls", whole_row[:2], cells + tight, False),
        ("lines apart, whole", whole_row, apart, True),
        ("lines apart, no A", whole_row[:2], apart, False),
        ("edges in two lines, whole", whole_row[:2] + [(61.0, base, "A", f)], longer, True),
        ("edges in two lines, no A", whole_row[:2], longer, False),
        ("gap in an edge, no A", whole_row[:2], gap, False),
    ):
        sheets.append((texts, [], lines))
        expected.append({"clear": clear, "name": f"narrow datum, {name}"})
    text = json.dumps({"sheets": expected}, ensure_ascii=False, indent=1, sort_keys=True)
    return make_sheets(sheets), (text + "\n").encode()


def make_ocr_candidates() -> bytes:
    """Five callouts and a label, as a vision program could read them from `scanned_only.pdf`."""
    rows = [
        ("Ø10.00 ±0.02", 3000, 4000),
        ("25.4 ±0.1", 9000, 4000),
        ("⏥ 0.05", 3000, 9000),
        ("R3.0 ±0.5", 9000, 9000),
        ("2X Ø5.2 +0.1/0", 3000, 14000),
        ("DRAWN BY", 15000, 27000),
    ]
    height = 350
    candidates = [
        {
            "angle_mdeg": "0",
            "bbox": {"x0": str(x), "x1": str(x + 210 * len(text)), "y0": str(y), "y1": str(y + height)},
            "font_h_cmm": str(height),
            "text": text,
        }
        for text, x, y in rows
    ]
    text = json.dumps({"ocr_candidates": candidates}, ensure_ascii=False, indent=1, sort_keys=True)
    return (text + "\n").encode()


def main() -> int:
    check = "--check" in sys.argv[1:]
    vec_pdf, truth_json = make_vector_bracket()
    scan_pdf = make_scanned_only()
    frames_pdf, frames_json = make_drawn_frames()
    files = {
        "vector_bracket.pdf": vec_pdf,
        "vector_bracket.truth.json": truth_json,
        "vector_bracket_b.pdf": make_vector_bracket({"60.00 \u00b10.05": "60.30 \u00b10.02"})[0],
        "vector_bracket_c.pdf": make_vector_bracket({"18.50 \u00b10.05": "18.55 \u00b10.05"})[0],
        "scanned_only.pdf": scan_pdf,
        "two_sheets.pdf": make_two_sheets(),
        "empty_sheet.pdf": make_sheets([([], [])]),
        "cut_off.pdf": make_cut_off(),
        "split_callouts.pdf": make_split_callouts(),
        "drawn_frames.pdf": frames_pdf,
        "drawn_frames.json": frames_json,
        "ocr_candidates_5.json": make_ocr_candidates(),
    }

    bad = 0
    for name, want in sorted(files.items()):
        path = HERE / name
        if check:
            if not path.exists() or path.read_bytes() != want:
                print(f"DRIFT: {path}", file=sys.stderr)
                bad += 1
        else:
            path.write_bytes(want)

    if bad:
        return 1
    print(f"rpt-balloon-auto fixtures ok ({len(files)} files)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
