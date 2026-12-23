#!/usr/bin/env python3
"""The icon of the app in the packages, until the project has a logo: a part with a hole between the arrows of a
dimension. Drawn here, from nothing (CC0-1.0). Writes app.png (256 pixels, Linux), app.ico (Windows) and app.icns
(macOS) beside this file.

Usage: python packaging/icon/make_icon.py [--check]     (Python standard library only)

`--check` compares what is drawn, not the bytes, since other versions of zlib pack the same picture differently.
"""

import struct
import sys
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent
GROUND, PART, LINE = (31, 58, 95), (214, 224, 236), (255, 255, 255)
SAMPLES = 4


def rounded(x, y, left, top, right, bottom, r):
    if not (left <= x <= right and top <= y <= bottom):
        return False
    dx = max(left + r - x, x - (right - r), 0)
    dy = max(top + r - y, y - (bottom - r), 0)
    return dx * dx + dy * dy <= r * r


def colour(x, y):
    """The colour at a place of the unit square, None outside of the icon."""
    if not rounded(x, y, 0.03, 0.03, 0.97, 0.97, 0.2):
        return None
    # The dimension: a line with an arrow at each end, and two short lines down to the part.
    arrow = min(x - 0.2, 0.8 - x)
    if (0.2 <= x <= 0.8 and abs(y - 0.24) <= 0.017) or (0 <= arrow <= 0.11 and abs(y - 0.24) <= arrow * 0.55):
        return LINE
    if 0.16 <= y <= 0.4 and min(abs(x - 0.185), abs(x - 0.815)) <= 0.015:
        return LINE
    if rounded(x, y, 0.17, 0.44, 0.83, 0.84, 0.05):
        return GROUND if (x - 0.5) ** 2 + (y - 0.64) ** 2 <= 0.115**2 else PART
    return GROUND


def pixels(size):
    rows = []
    for py in range(size):
        row = bytearray()
        for px in range(size):
            seen = [
                colour((px + (i + 0.5) / SAMPLES) / size, (py + (j + 0.5) / SAMPLES) / size)
                for j in range(SAMPLES)
                for i in range(SAMPLES)
            ]
            hit = [c for c in seen if c]
            mean = [(2 * sum(c[k] for c in hit) + len(hit)) // (2 * len(hit)) for k in range(3)] if hit else [0, 0, 0]
            row += bytes([*mean, (2 * 255 * len(hit) + len(seen)) // (2 * len(seen))])
        rows.append(bytes(row))
    return rows


def png(size):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    data = zlib.compress(b"".join(b"\0" + r for r in pixels(size)), 9)
    head = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", data) + chunk(b"IEND", b"")


def drawn(blob):
    """Every picture in a file: its size and its unpacked data."""
    out = []
    at = blob.find(b"\x89PNG\r\n\x1a\n")
    while at >= 0:
        size, data = struct.unpack(">I", blob[at + 16 : at + 20])[0], blob.find(b"IDAT", at)
        length = struct.unpack(">I", blob[data - 4 : data])[0]
        out.append((size, zlib.decompress(blob[data + 4 : data + 4 + length])))
        at = blob.find(b"\x89PNG\r\n\x1a\n", at + 8)
    return out


def main():
    made = {n: png(n) for n in (16, 32, 48, 128, 256, 512)}
    sizes = [16, 32, 48, 256]
    at, rows = 6 + 16 * len(sizes), b""
    for n in sizes:
        rows += struct.pack("<BBBBHHII", n % 256, n % 256, 0, 0, 1, 32, len(made[n]), at)
        at += len(made[n])
    ico = struct.pack("<HHH", 0, 1, len(sizes)) + rows + b"".join(made[n] for n in sizes)
    # The types of icns for these sizes that hold a PNG.
    parts = b"".join(
        kind + struct.pack(">I", 8 + len(made[n])) + made[n] for kind, n in ((b"ic07", 128), (b"ic08", 256), (b"ic09", 512))
    )
    files = {"app.png": made[256], "app.ico": ico, "app.icns": b"icns" + struct.pack(">I", 8 + len(parts)) + parts}
    if sys.argv[1:] == ["--check"]:
        wrong = [n for n, b in files.items() if not (HERE / n).is_file() or drawn((HERE / n).read_bytes()) != drawn(b)]
        if wrong:
            sys.exit(f"packaging/icon: not as drawn: {', '.join(wrong)}")
        print(f"packaging/icon: {len(files)} files as drawn")
        return
    for name, data in files.items():
        (HERE / name).write_bytes(data)


main()
