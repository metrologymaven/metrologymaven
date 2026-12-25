#!/usr/bin/env python3
"""Writes sample-drawing.pdf, the drawing that `fid-slice --balloon-demo` shows (CC-BY-4.0).

An invented part, drawn the way a drawing office does it: two views, dimensions, feature control
frames, notes and a title block. The text is in the project's own font; the signs that this font
lacks are drawn as a second one.

Usage:
  python3 fixtures/slice/make_sample_drawing.py          # write
  python3 fixtures/slice/make_sample_drawing.py --check  # verify byte for byte
"""
import pathlib
import struct
import sys

HERE = pathlib.Path(__file__).resolve().parent
FONT = HERE.parents[1] / "crates/fid-report-pdf/assets/fonts/MavenReportSans-Regular.ttf"
OUT = HERE / "sample-drawing.pdf"
PT = 72 / 25.4
WIDTH, HEIGHT = 297.0, 210.0  # A4, landscape, in mm

CIRCLE = "{x1} 350 m {x1} {a} {b} {t} 500 {t} c {c} {t} {x0} {a} {x0} 350 c {x0} {d} {c} {u} 500 {u} c {b} {u} {x1} {d} {x1} 350 c s"


def circle(r):
    k = r * 0.5523
    return CIRCLE.format(x0=500 - r, x1=500 + r, a=350 + k, d=350 - k, b=500 + k, c=500 - k, t=350 + r, u=350 - r)


# Code, character, and how it is drawn in a square of 1000 units.
SIGNS = [
    (65, "⌖", f"{circle(250)} 100 350 m 900 350 l 500 -50 m 500 750 l S"),  # position
    (66, "⊥", "100 0 m 900 0 l 500 0 m 500 700 l S"),  # perpendicularity
    (67, "⏥", "50 50 m 700 50 l 950 650 l 300 650 l s"),  # flatness
    (68, "Ⓜ", f"{circle(430)} 300 130 m 300 570 l 500 250 l 700 570 l 700 130 l S"),  # maximum material
]
CODES = {sign: code for code, sign, _ in SIGNS}


def widths():
    """Widths of the WinAnsi characters 32 to 255 in the font, in 1/1000 em."""
    data = FONT.read_bytes()
    count = struct.unpack(">H", data[4:6])[0]
    tables = {}
    for i in range(count):
        tag, _, offset, length = struct.unpack(">4sLLL", data[12 + 16 * i : 28 + 16 * i])
        tables[tag.decode()] = data[offset : offset + length]
    units = struct.unpack(">H", tables["head"][18:20])[0]
    metrics = struct.unpack(">H", tables["hhea"][34:36])[0]
    cmap = tables["cmap"]
    subtables = [struct.unpack(">HHL", cmap[4 + 8 * i : 12 + 8 * i])[2] for i in range(struct.unpack(">H", cmap[2:4])[0])]
    start = next(o for o in subtables if struct.unpack(">H", cmap[o : o + 2])[0] == 4)
    n = struct.unpack(">H", cmap[start + 6 : start + 8])[0] // 2

    def column(i, kind=">H"):
        at = start + 14 + 2 * n * i + (2 if i else 0)
        return [struct.unpack(kind, cmap[at + 2 * j : at + 2 * j + 2])[0] for j in range(n)], at

    (ends, _), (starts, _), (deltas, _), (offsets, at) = column(0), column(1), column(2), column(3)

    def glyph(code):
        for j in range(n):
            if starts[j] <= code <= ends[j]:
                if not offsets[j]:
                    return (code + deltas[j]) % 65536
                p = at + 2 * j + offsets[j] + 2 * (code - starts[j])
                g = struct.unpack(">H", cmap[p : p + 2])[0]
                return (g + deltas[j]) % 65536 if g else 0
        return 0

    out = {}
    for byte in range(32, 256):
        char = bytes([byte]).decode("cp1252", "replace")
        g = min(glyph(ord(char)), metrics - 1)
        out[byte] = round(struct.unpack(">H", tables["hmtx"][4 * g : 4 * g + 2])[0] * 1000 / units)
    return out


WIDTHS = widths()


class Sheet:
    """Coordinates are in mm from the top left corner."""

    def __init__(self):
        self.ops = ["1 J 1 j"]

    def line(self, *points, width=0.25, dash="", close=False):
        path = " ".join(f"{x * PT:.2f} {(HEIGHT - y) * PT:.2f} {'l' if i else 'm'}" for i, (x, y) in enumerate(points))
        self.ops.append(f"{width * PT:.2f} w [{dash}] 0 d {path} {'s' if close else 'S'}")

    def box(self, x0, y0, x1, y1, width=0.25):
        self.line((x0, y0), (x1, y0), (x1, y1), (x0, y1), width=width, close=True)

    def circle(self, x, y, r, width=0.5):
        k = r * 0.5523
        p = [(x + r, y), (x + r, y - k), (x + k, y - r), (x, y - r), (x - k, y - r), (x - r, y - k), (x - r, y)]
        p += [(x - r, y + k), (x - k, y + r), (x, y + r), (x + k, y + r), (x + r, y + k), (x + r, y)]
        p = [f"{a * PT:.2f} {(HEIGHT - b) * PT:.2f}" for a, b in p]
        curves = " ".join(f"{p[i]} {p[i + 1]} {p[i + 2]} c" for i in range(1, 13, 3))
        self.ops.append(f"{width * PT:.2f} w [] 0 d {p[0]} m {curves} s")
        self.line((x - r - 2, y), (x + r + 2, y), width=0.13, dash="6 2 1 2")
        self.line((x, y - r - 2), (x, y + r + 2), width=0.13, dash="6 2 1 2")

    def arrow(self, x, y, dx, dy):
        """A tip at (x, y) that points in the direction (dx, dy), of length 1."""
        ax, ay, sx, sy = x - 2.5 * dx, y - 2.5 * dy, 0.5 * dy, -0.5 * dx
        p = [f"{a * PT:.2f} {(HEIGHT - b) * PT:.2f}" for a, b in ((x, y), (ax + sx, ay + sy), (ax - sx, ay - sy))]
        self.ops.append(f"{p[0]} m {p[1]} l {p[2]} l f")

    @staticmethod
    def width(text, size):
        return sum(1000 if c in CODES else WIDTHS[c.encode("cp1252")[0]] for c in text) * size / 1000

    def text(self, x, y, text, size=3.5):
        """With the baseline from (x, y)."""
        parts, sign = [], None
        for c in text:
            if (c in CODES) != sign:
                sign = c in CODES
                parts.append(("/S" if sign else "/T", bytearray()))
            parts[-1][1].append(CODES[c] if sign else c.encode("cp1252")[0])
        shown = " ".join(f"{font} {size * PT:.2f} Tf <{bytes(b).hex()}> Tj" for font, b in parts)
        self.ops.append(f"BT {x * PT:.2f} {(HEIGHT - y) * PT:.2f} Td {shown} ET")

    def basic(self, x, y, text):
        """A basic dimension: its text from (x, y) on, in a box."""
        self.text(x, y, text)
        self.box(x - 1, y - 4.3, x + self.width(text, 3.5) + 1, y + 1.5)

    def across(self, x0, x1, y, text, edge, basic=False):
        """A horizontal dimension with its text in the line, and extension lines from the height `edge`."""
        for x in (x0, x1):
            self.line((x, edge + (1 if y > edge else -1)), (x, y + (2 if y > edge else -2)), width=0.18)
        w = self.width(text, 3.5) if text else -3
        middle = (x0 + x1) / 2
        self.line((x0, y), (middle - w / 2 - 1.5, y), width=0.18)
        self.line((middle + w / 2 + 1.5, y), (x1, y), width=0.18)
        self.arrow(x0, y, -1, 0)
        self.arrow(x1, y, 1, 0)
        (self.basic if basic else self.text)(middle - w / 2, y + 1.3, text)

    def upright(self, y0, y1, x, text, edge, basic=False):
        out = 1 if x > edge else -1
        for y in (y0, y1):
            self.line((edge + out, y), (x + 2 * out, y), width=0.18)
        w = self.width(text, 3.5)
        middle = (y0 + y1) / 2
        self.line((x, y0), (x, middle - 3.5), width=0.18)
        self.line((x, middle + 3.5), (x, y1), width=0.18)
        self.arrow(x, y0, 0, -1)
        self.arrow(x, y1, 0, 1)
        (self.basic if basic else self.text)(x - w / 2, middle + 1.3, text)

    def datum(self, x, y, dx, dy, letter, length=6):
        """The sign of a datum feature on the surface at (x, y), from which it points along (dx, dy)."""
        a, b = (x + 1.75 * dy, y + 1.75 * dx), (x - 1.75 * dy, y - 1.75 * dx)
        p = [f"{u * PT:.2f} {(HEIGHT - v) * PT:.2f}" for u, v in (a, b, (x + 3 * dx, y + 3 * dy))]
        self.ops.append(f"{p[0]} m {p[1]} l {p[2]} l f")
        ex, ey = x + length * dx, y + length * dy
        self.line((x, y), (ex, ey), width=0.18)
        # The box touches the line with the middle of one side.
        bx, by = ex - 3 + 3 * dx, ey - 3.5 + 3.5 * dy
        self.box(bx, by, bx + 6, by + 7)
        self.text(bx + 1.8, by + 4.8, letter)

    def leader(self, x, y, dx, dy, length, shelf):
        ex, ey = x + dx * length, y + dy * length
        self.line((x, y), (ex, ey), (ex + shelf, ey), width=0.18)
        self.arrow(x, y, -dx, -dy)
        return ex + shelf, ey

    def frame(self, x, y, cells):
        """A feature control frame with its upper left corner at (x, y)."""
        for cell in cells:
            w = self.width(cell, 3.5) + 3
            self.box(x, y, x + w, y + 7)
            self.text(x + 1.5, y + 4.8, cell)
            x += w
        return x


def draw():
    s = Sheet()
    s.box(10, 10, WIDTH - 10, HEIGHT - 10, width=0.7)
    # Front view: a plate of 120 x 60 with rounded corners.
    x0, y0, x1, y1, r = 60, 60, 180, 120, 4
    for a, b in (((x0 + r, y0), (x1 - r, y0)), ((x1, y0 + r), (x1, y1 - r)), ((x1 - r, y1), (x0 + r, y1)), ((x0, y1 - r), (x0, y0 + r))):
        s.line(a, b, width=0.5)
    k = r * (1 - 0.5523)
    for cx, cy, dx, dy in ((x0, y0, 1, 1), (x1, y0, -1, 1), (x1, y1, -1, -1), (x0, y1, 1, -1)):
        p = [(cx, cy + dy * r), (cx, cy + dy * k), (cx + dx * k, cy), (cx + dx * r, cy)]
        p = [f"{a * PT:.2f} {(HEIGHT - b) * PT:.2f}" for a, b in p]
        s.ops.append(f"{0.5 * PT:.2f} w [] 0 d {p[0]} m {p[1]} {p[2]} {p[3]} c S")
    s.circle(120, 90, 6)
    s.circle(75, 90, 3.25)
    s.circle(165, 90, 3.25)
    s.across(x0, x1, 140, "120.0 ±0.1", y1)
    # Where the holes are is basic. All three are on one line.
    for a, b, text in ((x0, 75, "15"), (75, 120, "45"), (120, 165, "45")):
        s.across(a, b, 128, text, 97, basic=True)
    s.upright(90, y1, 193, "30", x1, basic=True)
    s.line((x0 - 4, 90), (x1 + 2, 90), width=0.13, dash="6 2 1 2")
    s.upright(y0, y1, 34, "60.00 ±0.05", x0)
    x, y = s.leader(120 + 6 * 0.6, 90 - 6 * 0.8, 0.6, -0.8, 64, 4)
    s.text(x + 1, y + 1.2, "Ø12.00 +0.02/-0.01")
    s.frame(x + 1, y + 4, ["⌖", "Ø0.1Ⓜ", "A", "B", "C"])
    s.frame(x + 1, y + 11, ["⊥", "Ø0.02", "A"])
    x, y = s.leader(75 - 3.25 * 0.28, 90 - 3.25 * 0.96, -0.28, -0.96, 48, -3)
    s.text(x - 25.5, y + 1.2, "2X Ø6.50 ±0.05")
    s.frame(x - 37, y + 4, ["⌖", "Ø0.1Ⓜ", "A", "B", "C"])
    x, y = s.leader(x1 - r * 0.2929, y1 - r * 0.2929, 0.7071, 0.7071, 14, 3)
    s.text(x + 1, y + 1.2, "4X R4.0")
    # Side view: 18.5 thick.
    s.box(225, y0, 243.5, y1, width=0.5)
    for y in (84, 96):
        s.line((225, y), (243.5, y), width=0.25, dash="3 2")
    s.line((221, 90), (247.5, 90), width=0.13, dash="6 2 1 2")
    s.across(225, 243.5, 140, "", y1)
    s.text(248, 141.3, "18.50 ±0.05")
    end = s.frame(252, 70, ["⏥", "0.01"])
    s.line((243.5, 73.5), (252, 73.5), width=0.18)
    s.arrow(243.5, 73.5, -1, 0)
    # Datum features: the back of the plate, its lower and its left edge.
    s.datum(243.5, 103.5, 1, 0, "A")
    s.datum(173, y1, 0, 1, "B", 4)
    s.datum(x0, 111.5, -1, 0, "C", 8)
    # Notes and title block.
    for i, note in enumerate(
        [
            "NOTES",
            "1. ALL DIMENSIONS ARE IN MILLIMETERS",
            "2. DIMENSIONING AND TOLERANCING PER ASME Y14.5-2018",
            "3. GENERAL TOLERANCE ±0.2",
            "4. BREAK SHARP EDGES",
        ]
    ):
        s.text(16, 170 + 6 * i, note, 2.8)
    s.box(177, 164, WIDTH - 10, HEIGHT - 10, width=0.5)
    for y in (176, 188):
        s.line((177, y), (WIDTH - 10, y))
    s.line((232, 176), (232, HEIGHT - 10))
    s.text(181, 172, "MOUNTING PLATE", 4)
    s.text(181, 183.5, "DRAWING EX-001", 2.8)
    s.text(236, 183.5, "REVISION A", 2.8)
    s.text(181, 195.5, "AL 6061-T6", 2.8)
    s.text(236, 195.5, "SAMPLE, NOT A REAL PART", 2.8)
    return ("\n".join(s.ops) + "\n").encode("ascii")


def stream(entries, data):
    return f"<< {entries} /Length {len(data)} >>\nstream\n".encode("ascii") + data + b"\nendstream"


def pdf():
    content, font = draw(), FONT.read_bytes()
    codes = "\n".join(f"<{code:02X}> <{ord(sign):04X}>" for code, sign, _ in SIGNS)
    to_unicode = (
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CMapName /Signs def\n/CMapType 2 def\n"
        f"1 begincodespacerange\n<00> <FF>\nendcodespacerange\n{len(SIGNS)} beginbfchar\n{codes}\nendbfchar\n"
        "endcmap\nend\nend\n"
    )
    names = [f"sign{code}" for code, _, _ in SIGNS]
    procs = " ".join(f"/{name} {10 + i} 0 R" for i, name in enumerate(names))
    advance = " ".join(str(WIDTHS[i]) for i in range(32, 256))
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {WIDTH * PT:.3f} {HEIGHT * PT:.3f}] /Contents 4 0 R"
        " /Resources << /Font << /T 5 0 R /S 8 0 R >> >> >>",
        stream("", content),
        "<< /Type /Font /Subtype /TrueType /BaseFont /MavenReportSans-Regular /FirstChar 32 /LastChar 255"
        f" /Widths [{advance}] /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R >>",
        "<< /Type /FontDescriptor /FontName /MavenReportSans-Regular /Flags 32 /FontBBox [-200 -250 1200 950]"
        " /ItalicAngle 0 /Ascent 950 /Descent -250 /CapHeight 700 /StemV 80 /FontFile2 7 0 R >>",
        stream(f"/Length1 {len(font)}", font),
        f"<< /Type /Font /Subtype /Type3 /FontBBox [0 -100 1000 800] /FontMatrix [0.001 0 0 0.001 0 0]"
        f" /FirstChar {SIGNS[0][0]} /LastChar {SIGNS[-1][0]} /Widths [{' '.join(['1000'] * len(SIGNS))}]"
        f" /Encoding << /Type /Encoding /Differences [{SIGNS[0][0]} {' '.join('/' + n for n in names)}] >>"
        f" /CharProcs << {procs} >> /Resources << >> /ToUnicode 9 0 R >>",
        stream("", to_unicode.encode("ascii")),
    ]
    objects += [stream("", f"1000 0 0 -100 1000 800 d1 70 w {how}".encode("ascii")) for _, _, how in SIGNS]
    out, offsets = bytearray(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n"), []
    for i, body in enumerate(objects, start=1):
        offsets.append(len(out))
        out += f"{i} 0 obj\n".encode("ascii") + (body if isinstance(body, bytes) else body.encode("ascii")) + b"\nendobj\n"
    at = len(out)
    out += f"xref\n0 {len(objects) + 1}\n0000000000 65535 f \n".encode("ascii")
    out += b"".join(f"{o:010d} 00000 n \n".encode("ascii") for o in offsets)
    out += f"trailer\n<< /Size {len(objects) + 1} /Root 1 0 R >>\nstartxref\n{at}\n%%EOF\n".encode("ascii")
    return bytes(out)


def main():
    made = pdf()
    if "--check" in sys.argv[1:]:
        if OUT.read_bytes() != made:
            sys.exit(f"{OUT.name} is not what {pathlib.Path(__file__).name} writes")
        print("ok")
    else:
        OUT.write_bytes(made)


if __name__ == "__main__":
    main()
