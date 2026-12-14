#!/usr/bin/env python3
"""Independent oracle for RPT.BALLOON.BLOCK (ballooned-drawing report block).

Written from the rules of spec/rpt/balloon/block/NODE.md with the Python standard library
only; nothing here is produced by running the Rust code. Invented sheets (D-038), CC-BY-4.0.
Writes ballooned_a3.json:

  sheets    key -> [width, height] in 0.01 mm;
  sets      balloons by set: [number, sheet, anchor x, y, label x, y]; balloon n has
            characteristic Cn;
  outcomes  the decisions; every other characteristic has no result;
  cases     a set, a frame, a payload and the content that the block has.

Places are computed as fractions: the centre of the region goes to the centre of the frame, and
each coordinate is rounded once, half to even.
"""
import json
import sys
from fractions import Fraction
from math import gcd
from pathlib import Path

OUT = Path(__file__).resolve().parent / "ballooned_a3.json"

SHEETS = {"A3": (42000, 29700), "A4": (21000, 29700), "ODD": (41999, 29701)}

SETS = {
    # Ten balloons, all coordinates even.
    "ten": [(n, "A3", 4000 * n, 2000 + 2400 * n, 4000 * n - 1000, 1000 + 2400 * n) for n in range(1, 11)],
    # Odd coordinates, long numbers, two sheets, balloons near and on the edges.
    "mixed": [
        (1, "ODD", 1, 1, 701, 701),
        (2, "ODD", 3, 5, 699, 703),
        (3, "ODD", 20999, 14850, 22001, 13999),
        (4, "A4", 100, 200, 1000, 1200),
        (7, "ODD", 21000, 14851, 20001, 15555),
        (99, "ODD", 41999, 29701, 41000, 29000),
        (100, "ODD", 0, 0, 5000, 5000),
        (999, "ODD", 12345, 23456, 13579, 24680),
        (1000, "ODD", 12347, 23458, 700, 24680),
        (1001, "ODD", 12349, 23460, 780, 24680),
        (4294967295, "ODD", 30001, 10003, 31001, 9003),
    ],
}

OUTCOMES = {"C1": "CONFORMS", "C2": "NONCONFORMS", "C4": "INDETERMINATE", "C5": "NOT_DECIDABLE"}

MARKS = {
    "CONFORMS": ("conforms", "conforms"),
    "NONCONFORMS": ("nonconforms", "nonconforms"),
    "INDETERMINATE": ("indeterminate", "indeterminate"),
    "NOT_DECIDABLE": ("not-decidable", "not decidable"),
    None: ("not-evaluated", "not evaluated"),
}

RADIUS, TYPE_SIZE, DIGIT_WIDTH, LINE_WIDTH = 350, 283, 160, 25


def payload(sheet="A3", crop=None, scale=None, marks=False, leaders=True):
    sides = None if crop is None else dict(zip(("x0", "y0", "x1", "y1"), map(str, crop)))
    return {"crop": sides, "outcome_marking": marks, "scale": scale, "sheet": sheet, "show_leaders": leaders}


# Holds the anchors of balloons 999 to 1001.
TIGHT = (12000, 23000, 13000, 24000)

CASES = [
    # AC-1: an A3 sheet in a frame of half its size.
    ("half_size", "ten", (21000, 14850), payload()),
    ("marked", "ten", (21000, 14850), payload(marks=True)),
    # AC-4: balloon 5 has its anchor at x = 20000, balloon 6 at 24000.
    ("left_half", "ten", (21000, 14850), payload(crop=(0, 0, 21000, 29700))),
    # The edges of the crop go through the anchors of balloons 2 and 5, which are shown.
    ("edges_of_the_crop", "ten", (16000, 9000), payload(crop=(8000, 6800, 20000, 14000))),
    ("one_unit_less", "ten", (16000, 9000), payload(crop=(8001, 6800, 20000, 13999))),
    ("tall_frame", "ten", (9999, 20001), payload()),
    ("wide_frame", "ten", (20001, 9999), payload()),
    ("no_leaders", "ten", (21000, 14850), payload(leaders=False)),
    ("nothing_in_the_crop", "ten", (21000, 14850), payload(crop=(0, 0, 10, 10))),
    # Halves are rounded to even, below and above zero.
    ("odd_sheet", "mixed", (21000, 14850), payload("ODD", marks=True)),
    ("halves", "mixed", (21000, 14851), payload("ODD", scale="1:2")),
    ("halves_of_an_odd_frame", "mixed", (21001, 14850), payload("ODD", scale="1:2")),
    ("same_size", "mixed", (41999, 29701), payload("ODD")),
    ("the_other_sheet", "mixed", (21000, 29700), payload("A4")),
    # A fixed scale does not fill the frame, or goes over it.
    ("smaller_than_the_frame", "ten", (21000, 14850), payload(scale="1:5")),
    ("larger_than_the_frame", "ten", (21000, 14850), payload(scale="1:1")),
    ("larger_with_a_crop", "ten", (9000, 9000), payload(crop=(8000, 6800, 20000, 14000), scale="2:1")),
    # The anchor of balloon 3 is exactly on the left edge of the frame, or a unit off it.
    ("anchor_on_the_edge_of_the_frame", "ten", (18000, 29700), payload(scale="1:1")),
    ("anchor_off_the_edge_of_the_frame", "ten", (17998, 29700), payload(scale="1:1")),
    # The same for balloon 10 and the lower edge.
    ("anchor_on_the_lower_edge", "ten", (42000, 22300), payload(scale="1:1")),
    ("anchor_off_the_lower_edge", "ten", (42000, 22298), payload(scale="1:1")),
    # The upper edge touches balloon 1, or cuts it.
    ("balloon_at_the_upper_edge", "ten", (42000, 23600), payload(scale="1:1")),
    ("balloon_over_the_upper_edge", "ten", (42000, 23598), payload(scale="1:1")),
    ("largest_scale", "ten", (200000, 200000), payload(scale="9999:1")),
    ("smallest_scale", "ten", (200000, 200000), payload(scale="1:9999")),
    ("smallest_frame", "ten", (100, 100), payload()),
    ("crop_of_one_unit", "ten", (20000, 20000), payload(crop=(8000, 6800, 8001, 6801))),
    # A whole balloon fits with its centre exactly one radius from the edge (number 100), and a
    # wider one for a number of four digits does not.
    ("as_near_to_the_edge_as_fits", "mixed", (41999, 29701), payload("ODD", scale="1:1", crop=(0, 0, 41999, 29701))),
    # The balloon is as high for a long number as for a short one.
    ("long_number_near_the_lower_edge", "mixed", (30000, 3100), payload("ODD", scale="1:1", crop=TIGHT)),
    # A crop close around an anchor, with the label far off.
    ("label_far_outside", "ten", (10000, 10000), payload(crop=(3900, 4300, 4100, 4500))),
    # Each edge of the frame touches a balloon from outside, or shows one unit of it.
    ("label_outside_left", "ten", (35300, 29700), payload(scale="1:1")),
    ("label_cut_left", "ten", (35302, 29700), payload(scale="1:1")),
    ("long_number_outside_left", "mixed", (22740, 3100), payload("ODD", scale="1:1", crop=TIGHT)),
    ("label_outside_above", "ten", (42000, 22200), payload(scale="1:1")),
    ("label_cut_above", "ten", (42000, 22202), payload(scale="1:1")),
    ("label_outside_right", "mixed", (8300, 9000), payload("ODD", scale="1:1", crop=(0, 0, 1000, 1000))),
    ("label_outside_below", "mixed", (9000, 8300), payload("ODD", scale="1:1", crop=(0, 0, 1000, 1000))),
    ("label_cut_right_and_below", "mixed", (8302, 8302), payload("ODD", scale="1:1", crop=(0, 0, 1000, 1000))),
]


def resolve(balloons, frame, p):
    w, h = frame
    sheet_w, sheet_h = SHEETS[p["sheet"]]
    c = p["crop"]
    x0, y0, x1, y1 = (int(c[k]) for k in ("x0", "y0", "x1", "y1")) if c else (0, 0, sheet_w, sheet_h)
    if p["scale"]:
        num, den = map(int, p["scale"].split(":"))
        s = Fraction(num, den)
    else:
        s = min(Fraction(w, x1 - x0), Fraction(h, y1 - y0))
    dx = Fraction(w, 2) - s * Fraction(x0 + x1, 2)
    dy = Fraction(h, 2) - s * Fraction(y0 + y1, 2)
    common = 1
    for f in (s, dx, dy):
        common = common * f.denominator // gcd(common, f.denominator)

    def place(x, y):
        return {"x": str(round(s * x + dx)), "y": str(round(s * y + dy))}

    glyphs, excluded, cut = [], [], []
    for number, sheet, ax, ay, lx, ly in sorted(balloons):
        if sheet != p["sheet"]:
            continue
        if not (x0 <= ax <= x1 and y0 <= ay <= y1):
            excluded.append({"number": str(number), "reason": "outside_crop"})
            continue
        anchor, label = place(ax, ay), place(lx, ly)
        if not (0 <= int(anchor["x"]) <= w and 0 <= int(anchor["y"]) <= h):
            excluded.append({"number": str(number), "reason": "outside_frame"})
            continue
        half = RADIUS + max(0, len(str(number)) - 3) * DIGIT_WIDTH // 2
        cx, cy = int(label["x"]), int(label["y"])
        if cx + half <= 0 or cx - half >= w or cy + RADIUS <= 0 or cy - RADIUS >= h:
            excluded.append({"number": str(number), "reason": "label_outside_frame"})
            continue
        if cx - half < 0 or cx + half > w or cy - RADIUS < 0 or cy + RADIUS > h:
            cut.append(str(number))
        token, word = MARKS[OUTCOMES.get(f"C{number}")]
        mark = {"colour_role": f"status.{token}", "label": word, "symbol": f"state.{token}"}
        glyphs.append(
            {
                "anchor": anchor,
                "half_width": str(half),
                "label": label,
                "leader": p["show_leaders"],
                "number": str(number),
                "outcome": mark if p["outcome_marking"] else None,
            }
        )
    return {
        "cut": cut,
        "excluded": excluded,
        "frame": {"h": str(h), "w": str(w)},
        "glyphs": glyphs,
        "region": {"x0": str(x0), "x1": str(x1), "y0": str(y0), "y1": str(y1)},
        "style": {
            "digit_width": str(DIGIT_WIDTH),
            "line_width": str(LINE_WIDTH),
            "radius": str(RADIUS),
            "type_size": str(TYPE_SIZE),
        },
        "transform": {"den": str(common), "dx": str(dx * common), "dy": str(dy * common), "num": str(s * common)},
    }


def build() -> str:
    cases = [
        {
            "content": resolve(SETS[balloons], frame, p),
            "frame": list(map(str, frame)),
            "name": name,
            "payload": p,
            "set": balloons,
        }
        for name, balloons, frame, p in CASES
    ]
    head = {
        "about": "Independent oracle for RPT.BALLOON.BLOCK, generated by make_fixture.py from the spec rules with the "
        "Python standard library; never produced by the Rust code. Invented sheets (D-038), CC-BY-4.0.",
        "outcomes": OUTCOMES,
        "sets": {k: [[str(v) for v in b] for b in balloons] for k, balloons in SETS.items()},
        "sheets": {k: list(map(str, v)) for k, v in SHEETS.items()},
    }
    rows = ",\n".join("  " + json.dumps(c, sort_keys=True) for c in cases)
    parts = [f" {json.dumps(k)}: {json.dumps(v, sort_keys=True)}" for k, v in head.items()]
    return "{\n" + ",\n".join(parts) + ',\n "cases": [\n' + rows + "\n ]\n}\n"


def main() -> int:
    text = build()
    json.loads(text)
    if "--check" in sys.argv[1:]:
        have = OUT.read_text(encoding="utf-8") if OUT.exists() else ""
        if have != text:
            print(f"{OUT} is stale; run {Path(__file__).name}", file=sys.stderr)
            return 1
        print(f"{OUT.name} up to date")
        return 0
    OUT.write_text(text, encoding="utf-8", newline="\n")
    print(f"wrote {OUT}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
