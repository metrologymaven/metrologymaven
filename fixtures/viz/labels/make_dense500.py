#!/usr/bin/env python3
"""Generate and verify the synthetic fixture fixtures/viz/labels/dense500/ for VIZ.OVERLAY.LABEL.LAYOUT.

500 labels on one round part to the right of a legend, in a picture of 1920 by 1080 pixels, with mixed decisions.
Seed 5, and a generator that is written out here, so that every version of Python gives the same file.
License: CC-BY-4.0.

Usage:
    python3 fixtures/viz/labels/make_dense500.py
    python3 fixtures/viz/labels/make_dense500.py --check
"""

import sys
from pathlib import Path

FILE = Path(__file__).resolve().parent / "dense500" / "labels.csv"
RANKS = ["NONCONFORMS", "INDETERMINATE", "NOT_DECIDABLE", "CONFORMS", ""]


def numbers(state):
    """Whole numbers from 0 to 65535 (a linear congruential generator, the upper bits)."""
    while True:
        state = (state * 6364136223846793005 + 1442695040888963407) % 2**64
        yield state >> 48


def build():
    draw = numbers(5)
    lines = ["id,decision,x_px,y_px,w_px,h_px"]
    while len(lines) <= 500:
        # In quarters of a pixel, so that every number is exact.
        x, y = (next(draw) * 3360 // 65536 - 1680, next(draw) * 3360 // 65536 - 1680)
        if x * x + y * y > 1680 * 1680:
            continue
        number = next(draw) << 32 | next(draw) << 16 | next(draw)
        wide = 70 + next(draw) * 50 // 65536
        i = len(lines) - 1
        lines.append(
            f"00000000-0000-7000-8000-{number:012x},{RANKS[i % 5]},{1230 + x / 4:.2f},{540 + y / 4:.2f},{wide},24"
        )
    return "\n".join(lines) + "\n"


if __name__ == "__main__":
    text = build()
    if "--check" in sys.argv[1:]:
        if FILE.read_text(encoding="utf-8") != text:
            sys.exit("dense500/labels.csv differs from what this script makes")
        print("ok")
    else:
        FILE.write_text(text, encoding="utf-8", newline="\n")
