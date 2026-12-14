#!/usr/bin/env python3
"""Writes callouts_corpus.json: drawing texts with the requirements they state (RPT.BALLOON.AUTO.PARSE).

What each text means is written down here by hand, from ASME Y14.5, ISO 129-1, ISO 286-1 and
ISO 1101 and not from the parser. The program only works out the boxes of the texts, the wire form
and the confidence word, which is the worst of the reasons.

  python make_corpus.py          writes the file
  python make_corpus.py --check  compares it
"""

import json
import sys
from math import cos, radians, sin
from pathlib import Path

HERE = Path(__file__).parent
H = 350  # height of the letters, 0.01 mm

MEDIUM = """stacked_limits missing_tolerance decimal_comma typical feature_symbol dual_dimension
    plain_letter_modifier inch_style count_from_above drawn_box details_in_text""".split()
LOW = """bare_integer ambiguous_number ambiguous_count ambiguous_tolerance ambiguous_letter ambiguous_symbol missing_unit
    unit_conflict missing_value missing_datum unexpected_datum boxed_tolerance text_nearby unparsed_text""".split()
# The order in which reasons are listed.
ORDER = """stacked_tolerance stacked_limits missing_tolerance decimal_comma typical feature_symbol
    dual_dimension plain_letter_modifier count_from_above drawn_box details_in_text inch_style bare_integer
    ambiguous_number ambiguous_count ambiguous_tolerance ambiguous_letter ambiguous_symbol missing_unit unit_conflict
    missing_value missing_datum unexpected_datum boxed_tolerance text_nearby unparsed_text""".split()


def want(requirement, *reasons, count=1, unit=("mm", "given")):
    assert all(r in ORDER for r in reasons), reasons
    word = "low" if set(reasons) & set(LOW) else "medium" if set(reasons) & set(MEDIUM) else "high"
    return {
        "confidence": word,
        "count": str(count),
        "reasons": sorted(reasons, key=ORDER.index),
        "requirement": requirement,
        "unit": unit and unit[0],
        "unit_source": unit and unit[1],
    }


def dim(form, nominal, *limits, t=None, fit=None, angle=None, **more):
    """`limits` are upper and lower, then the reasons."""
    upper, lower, *reasons = [*limits, None, None][: max(2, len(limits))]
    t = t or ("none" if upper is None and lower is None and not fit else "fit" if fit else "deviations")
    d = {"chamfer_angle": angle, "fit": fit, "form": form, "lower": lower, "nominal": nominal, "toleranced": t, "upper": upper}
    return want({"dimension": d}, *reasons, **more)


def plain(form, nominal, *reasons, **more):
    return dim(form, nominal, None, None, *reasons, **more)


def fcf(symbol, tolerance, datums="", *reasons, zone=None, mods=(), **more):
    """`datums` such as `A B:maximum C-D`."""
    names = [d.partition(":") for d in datums.split()]
    names = [{"label": n, "modifiers": m.split(",") if m else []} for n, _, m in names]
    f = {"datums": names, "modifiers": list(mods), "symbol": symbol, "tolerance": tolerance, "zone": zone}
    return want({"frame": f}, *reasons, **more)


def other(what, count=1):
    return want({"other": {"recognised": what}}, "details_in_text", count=count, unit=None)


DEG = ("deg", "callout")
MM = ("mm", "callout")
INCH = ("in", "callout")

# One text each.
SINGLE = {
    # Symmetric deviations. Trailing zeros stay.
    "120.0 ±0.1": [dim("linear", "120.0", "+0.1", "-0.1")],
    "60.00±0.05": [dim("linear", "60.00", "+0.05", "-0.05")],
    "12.000 ± 0.015": [dim("linear", "12.000", "+0.015", "-0.015")],
    "25.400 %%p0.025": [dim("linear", "25.400", "+0.025", "-0.025")],
    "0.500 +/-0.005": [dim("linear", "0.500", "+0.005", "-0.005")],
    "30 ±0.2": [dim("linear", "30", "+0.2", "-0.2")],
    "12.00 mm ±0.05 mm": [dim("linear", "12.00", "+0.05", "-0.05", unit=MM)],
    "12.00±0.05mm": [dim("linear", "12.00", "+0.05", "-0.05", unit=MM)],
    "1.250 in ±0.005": [dim("linear", "1.250", "+0.005", "-0.005", unit=INCH)],
    '1.250" ±0.005"': [dim("linear", "1.250", "+0.005", "-0.005", unit=INCH)],
    "12,5 ±0,1": [dim("linear", "12.5", "+0.1", "-0.1", "decimal_comma")],
    ".500 ±.005": [dim("linear", "0.500", "+0.005", "-0.005", "inch_style")],
    "80.00 ±0.05 THRU": [dim("linear", "80.00", "+0.05", "-0.05")],
    # Two deviations.
    "45.00 +0.02/-0.01": [dim("linear", "45.00", "+0.02", "-0.01")],
    "12.000 +0.018 -0.000": [dim("linear", "12.000", "+0.018", "-0.000")],
    "80.000 +0.000/-0.025": [dim("linear", "80.000", "+0.000", "-0.025")],
    "50.0 +0.2 / 0": [dim("linear", "50.0", "+0.2", "0")],
    "50.0 0/-0.2": [dim("linear", "50.0", "0", "-0.2")],
    "50.0 0 -0.2": [dim("linear", "50.0", "0", "-0.2")],
    "16.50 +0.10/+0.05": [dim("linear", "16.50", "+0.10", "+0.05")],
    "16.50 −0.05/−0.10": [dim("linear", "16.50", "-0.05", "-0.10")],
    # Limits.
    "11.985 - 12.015": [dim("linear", None, "12.015", "11.985", t="limits")],
    "24.95-25.05": [dim("linear", None, "25.05", "24.95", t="limits")],
    "12.015 / 11.985": [dim("linear", None, "12.015", "11.985", t="limits")],
    "Ø15.980 - 16.020": [dim("diameter", None, "16.020", "15.980", t="limits")],
    "9.0 - 10.0": [dim("linear", None, "10.0", "9.0", t="limits")],
    "R0.5 MAX": [dim("radius", None, "0.5", None, t="limits")],
    "3.2 MIN": [dim("linear", None, None, "3.2", t="limits")],
    # Fits.
    "Ø12 H7": [dim("diameter", "12", fit="H7")],
    "2X Ø6.50 H7": [dim("diameter", "6.50", fit="H7", count=2)],
    "Ø25H7/g6": [dim("diameter", "25", fit="H7/g6")],
    "20 js6": [dim("linear", "20", fit="js6")],
    "25 h9": [dim("linear", "25", fit="h9")],
    "10 C9/h9": [dim("linear", "10", fit="C9/h9")],
    "Ø12 R7": [dim("diameter", "12", fit="R7")],
    "Ø100 H18": [dim("diameter", "100", fit="H18")],
    # Diameters, spheres, squares.
    "Ø12.00 ±0.05": [dim("diameter", "12.00", "+0.05", "-0.05")],
    "%%c12.00 ±0.05": [dim("diameter", "12.00", "+0.05", "-0.05")],
    "4X Ø8.000 +0.015/-0.000": [dim("diameter", "8.000", "+0.015", "-0.000", count=4)],
    "⌀20.000 +0.021/-0.000": [dim("diameter", "20.000", "+0.021", "-0.000")],
    "6x ø4.20 ±0.05": [dim("diameter", "4.20", "+0.05", "-0.05", count=6)],
    "8× Ø5.00 +0.05/-0.00": [dim("diameter", "5.00", "+0.05", "-0.00", count=8)],
    "(2X) Ø5.00 ±0.1": [dim("diameter", "5.00", "+0.1", "-0.1", count=2)],
    "Ø32.00": [plain("diameter", "32.00", "missing_tolerance")],
    "3X Ø10.50": [plain("diameter", "10.50", "missing_tolerance", count=3)],
    "12.7 DIA": [plain("diameter", "12.7", "missing_tolerance")],
    "SØ18.00 ±0.02": [dim("spherical_diameter", "18.00", "+0.02", "-0.02")],
    "2X SØ10.00": [plain("spherical_diameter", "10.00", "missing_tolerance", count=2)],
    "□14.0 ±0.1": [dim("square", "14.0", "+0.1", "-0.1")],
    "Ø5.00 ±0.1 4 PLACES": [dim("diameter", "5.00", "+0.1", "-0.1", count=4)],
    "Ø5.00 ±0.1 3 PLCS": [dim("diameter", "5.00", "+0.1", "-0.1", count=3)],
    "Ø5.00 ±0.1 6 PL": [dim("diameter", "5.00", "+0.1", "-0.1", count=6)],
    "Ø5.00 ±0.1 4 PLS": [dim("diameter", "5.00", "+0.1", "-0.1", count=4)],
    "Ø5.00 ±0.1 4 OFF": [dim("diameter", "5.00", "+0.1", "-0.1", count=4)],
    "Ø5.00 ±0.1 (4X)": [dim("diameter", "5.00", "+0.1", "-0.1", count=4)],
    "Ø5.00 ±0.1 (4 PLACES)": [dim("diameter", "5.00", "+0.1", "-0.1", count=4)],
    "25.4 (REF)": [plain("linear", "25.4", t="reference")],
    "25.4 REF.": [plain("linear", "25.4", t="reference")],
    # With datums it is no arc.
    **{
        f"Ø25 {w}": [dim("diameter", "25", None, None, fit=w)]
        for w in "A11 C11 D10 E9 F7 G6 JS6 K7 M7 N9 P7 R7 S7 a11 c11 m6 r6 h5".split()
    },
    "⌒ 0.1 A B": [fcf("LineProfile", "0.1", "A B", "unparsed_text")],
    "25.4 (REF.)": [plain("linear", "25.4", t="reference")],
    "25.4 REFERENCE": [plain("linear", "25.4", t="reference")],
    "R3.0 MAXIMUM": [dim("radius", None, "3.0", t="limits")],
    "R3.0 MIN.": [dim("radius", None, None, "3.0", t="limits")],
    "Ø5.00 ±0.1 2 HOLES": [dim("diameter", "5.00", "+0.1", "-0.1", count=2)],
    "Ø6 ±0.1 TYP": [dim("diameter", "6", "+0.1", "-0.1", "typical")],
    # Radii.
    "R4.0": [plain("radius", "4.0", "missing_tolerance")],
    "4X R3": [plain("radius", "3", "missing_tolerance", count=4)],
    "R2.50 ±0.10": [dim("radius", "2.50", "+0.10", "-0.10")],
    "2X R6.50 +0.20/-0.00": [dim("radius", "6.50", "+0.20", "-0.00", count=2)],
    "SR15.00 ±0.05": [dim("spherical_radius", "15.00", "+0.05", "-0.05")],
    "CR8.0 ±0.5": [dim("controlled_radius", "8.0", "+0.5", "-0.5")],
    # Angles and chamfers.
    "45° ±0.5°": [dim("angle", "45", "+0.5", "-0.5", unit=DEG)],
    "90.0%%d ±0.1%%d": [dim("angle", "90.0", "+0.1", "-0.1", unit=DEG)],
    "30° +0.5°/-0.0°": [dim("angle", "30", "+0.5", "-0.0", unit=DEG)],
    "60.00°": [plain("angle", "60.00", "missing_tolerance", unit=DEG)],
    "2X 45°": [plain("angle", "45", "missing_tolerance", count=2, unit=DEG)],
    "2x45°": [plain("chamfer", "2", "missing_tolerance", angle="45")],
    "1.5 x 45°": [plain("chamfer", "1.5", "missing_tolerance", angle="45")],
    "1.5 ±0.1 × 30°": [dim("chamfer", "1.5", "+0.1", "-0.1", angle="30")],
    "C2.0": [plain("chamfer", "2.0", "missing_tolerance", angle="45")],
    "4X C1.0": [plain("chamfer", "1.0", "missing_tolerance", angle="45", count=4)],
    # Basic, reference, dual.
    "[25.00]": [plain("linear", "25.00", t="basic")],
    "[Ø40.000]": [plain("diameter", "40.000", t="basic")],
    "25.00 BSC": [plain("linear", "25.00", t="basic")],
    "(10.0)": [plain("linear", "10.0", t="reference")],
    "125.00 REF": [plain("linear", "125.00", t="reference")],
    # The values say which of them is in inches.
    "12.00 ±0.05 [0.472]": [dim("linear", "12.00", "+0.05", "-0.05", "dual_dimension", unit=("mm", "callout"))],
    "1.000 [25.40]": [plain("linear", "1.000", "missing_tolerance", "dual_dimension", unit=("in", "callout"))],
    "R0.2 (0.008)": [plain("radius", "0.2", "missing_tolerance", "dual_dimension", unit=("mm", "callout"))],
    "12.0 [0.47]": [plain("linear", "12.0", "missing_tolerance", "dual_dimension", unit=("mm", "callout"))],
    # Holes with a second part.
    "Ø6.6 THRU ⌴ Ø11 ↧ 6.8": [
        plain("diameter", "6.6", "missing_tolerance"),
        plain("diameter", "11", "missing_tolerance", "feature_symbol"),
        plain("depth", "6.8", "missing_tolerance"),
    ],
    "4X Ø5.0 ±0.1 ↧12 ±0.5": [
        dim("diameter", "5.0", "+0.1", "-0.1", count=4),
        dim("depth", "12", "+0.5", "-0.5", count=4),
    ],
    "Ø5.0 ±0.1 12.0 DEEP": [
        dim("diameter", "5.0", "+0.1", "-0.1"),
        plain("depth", "12.0", "missing_tolerance"),
    ],
    # Recognised, not taken apart.
    "M6x1.0-6H": [other("thread")],
    "4X M8x1.25-6H ↧16": [other("thread", 4)],
    "1/4-20 UNC-2B": [other("thread")],
    "Ra 1.6": [other("surface_texture")],
    "Rz 6.3": [other("surface_texture")],
    # Without a tolerance.
    "30.00": [plain("linear", "30.00", "missing_tolerance")],
    "2X 15.00": [plain("linear", "15.00", "missing_tolerance", count=2)],
    "25": [plain("linear", "25", "bare_integer")],
    # Feature control frames with a character for the line between two compartments.
    "⌖|Ø0.05Ⓜ|A|B|C": [fcf("Position", "0.05", "A B C", zone="diameter", mods=["maximum"])],
    "⌖ | Ø0.10 Ⓜ | A | BⓂ": [fcf("Position", "0.10", "A B:maximum", zone="diameter", mods=["maximum"])],
    "⌖ | Ø0.025 Ⓛ | A | B | C": [fcf("Position", "0.025", "A B C", zone="diameter", mods=["least"])],
    "⌖ | Ø0.05 M | A | B | C": [fcf("Position", "0.05", "A B C", "plain_letter_modifier", zone="diameter", mods=["maximum"])],
    "⌖ | Ø0.05 (M) | A": [fcf("Position", "0.05", "A", "plain_letter_modifier", zone="diameter", mods=["maximum"])],
    "⌖ | SØ0.2 | A": [fcf("Position", "0.2", "A", zone="spherical_diameter")],
    "4X ⌖ | 0.050 | A | B": [fcf("Position", "0.050", "A B", count=4)],
    "⊥ | 0.02 | A": [fcf("Perpendicularity", "0.02", "A")],
    "⟂ | Ø0.03Ⓟ | A": [fcf("Perpendicularity", "0.03", "A", zone="diameter", mods=["projected"])],
    "⏥ | 0.01": [fcf("Flatness", "0.01")],
    "○ | 0.008 Ⓕ": [fcf("Circularity", "0.008", mods=["free_state"])],
    "⌭ | 0.010": [fcf("Cylindricity", "0.010")],
    "⏤ | 0.012": [fcf("Straightness", "0.012")],
    "∥ | 0.025Ⓣ | A": [fcf("Parallelism", "0.025", "A", mods=["tangent_plane"])],
    "∠ | 0.04 | A": [fcf("Angularity", "0.04", "A")],
    "⌓ | 0.05 | A | B | C": [fcf("SurfaceProfile", "0.05", "A B C")],
    "⌒ | 0.02": [fcf("LineProfile", "0.02")],
    "↗ | 0.015 | A": [fcf("CircularRunout", "0.015", "A")],
    "⌰ | 0.030 | A-B": [fcf("TotalRunout", "0.030", "A-B")],
    "◎ | Ø0.02 | A": [fcf("Concentricity", "0.02", "A", zone="diameter")],
    "⌯ | 0.04 | A": [fcf("Symmetry", "0.04", "A")],
    "⌖ | 0.1 | A | AA": [fcf("Position", "0.1", "A AA")],
    "⌖ 0.1 D E F": [fcf("Position", "0.1", "D E F", "unparsed_text")],
    "⏥ 0.1": [fcf("Flatness", "0.1", "", "unparsed_text")],
    "⊥ 0.02 A": [fcf("Perpendicularity", "0.02", "A", "unparsed_text")],
}

# Texts that say too little or can be read in two ways. Nothing may be made up.
UNCLEAR = {
    "12.00 +0.05": [dim("linear", "12.00", "+0.05", None, "ambiguous_tolerance")],
    "12.00 -0.05": [dim("linear", "12.00", None, "-0.05", "ambiguous_tolerance")],
    "12.00 -0.05/+0.05": [dim("linear", "12.00", "-0.05", "+0.05", "ambiguous_tolerance")],
    "12.00 +0.05/+0.05": [dim("linear", "12.00", "+0.05", "+0.05", "ambiguous_tolerance")],
    # Too far apart, or written differently, for the limits of one dimension.
    "R5 - 6": [dim("radius", None, "6", "5", "ambiguous_tolerance", t="limits")],
    "8.9 - 10.0": [dim("linear", None, "10.0", "8.9", "ambiguous_tolerance", t="limits")],
    "Ø25.40/1.000": [dim("diameter", None, "25.40", "1.000", "ambiguous_tolerance", t="limits")],
    "1.6/3.2": [dim("linear", None, "3.2", "1.6", "ambiguous_tolerance", t="limits")],
    "1.234-5.678": [dim("linear", None, "5.678", "1.234", "ambiguous_tolerance", t="limits")],
    # The digits alone are close: 130 and 125.
    "1.30 - 12.5": [dim("linear", None, "12.5", "1.30", "ambiguous_tolerance", t="limits")],
    # In brackets or a box a whole number may be the number of a note or of a sheet.
    "(3)": [plain("linear", "3", "bare_integer", t="reference")],
    "[3]": [plain("linear", "3", "bare_integer", t="basic")],
    # The second number is not the first one in another unit.
    "12.00 [0.474]": [plain("linear", "12.00", "missing_tolerance", "unparsed_text")],
    "2.0 [0]": [plain("linear", "2.0", "missing_tolerance", "unparsed_text")],
    "30 (1)": [plain("linear", "30", "bare_integer", "unparsed_text")],
    "12.00 mm [304.8]": [plain("linear", "12.00", "missing_tolerance", "dual_dimension", "unit_conflict", unit=("mm", "callout"))],
    "12.5 (30.0)": [plain("linear", "12.5", "missing_tolerance", "unparsed_text")],
    "3X 25 (75)": [plain("linear", "25", "missing_tolerance", "unparsed_text", count=3)],
    "4x12.5 ±0.1": [dim("linear", "12.5", "+0.1", "-0.1", "ambiguous_count", count=4)],
    "Ø10 H7 (+0.015/0)": [dim("diameter", "10", None, None, "unparsed_text", fit="H7")],
    "5 B2": [plain("linear", "5", "bare_integer", "ambiguous_letter")],
    "12 G4": [plain("linear", "12", "bare_integer", "ambiguous_letter")],
    "12 F7": [plain("linear", "12", "bare_integer", "ambiguous_letter")],
    "12 h4": [plain("linear", "12", "bare_integer", "ambiguous_letter")],
    "0.0 [0.00]": [plain("linear", "0.0", "missing_tolerance", "unparsed_text")],
    # A thread or a radius after a diameter, a steel or a format.
    **{
        f"Ø{n} {w}": [plain("diameter", n, "missing_tolerance", "ambiguous_letter")]
        for n, w in [x.split() for x in "5.0 M6|6.8 M8|8.5 M10|20 C1|25 C2|40 R2|10.0 R5|40 R6|25 A4|25 B5|20 H4".split("|")]
    },
    "⌒ 25.4": [fcf("LineProfile", "25.4", "", "ambiguous_symbol", "unparsed_text")],
    "12.00 - 12.015": [dim("linear", None, "12.015", "12.00", "ambiguous_tolerance", t="limits")],
    # A class of ISO 286, or another callout, a steel, a format?
    "25.0 R5": [plain("linear", "25.0", "missing_tolerance", "ambiguous_letter")],
    "10.0 C2": [plain("linear", "10.0", "missing_tolerance", "ambiguous_letter")],
    "4 M6": [plain("linear", "4", "bare_integer", "ambiguous_letter")],
    "25 A4": [plain("linear", "25", "bare_integer", "ambiguous_letter")],
    "Ø20 L7": [plain("diameter", "20", "missing_tolerance", "unparsed_text")],
    "Ø20 H19": [plain("diameter", "20", "missing_tolerance", "unparsed_text")],
    "Ø12 x6": [plain("diameter", "12", "missing_tolerance", "unparsed_text")],
    "Ø6.0 DP12": [plain("diameter", "6.0", "missing_tolerance", "unparsed_text")],
    "2x 45°": [plain("angle", "45", "missing_tolerance", "ambiguous_count", count=2, unit=DEG)],
    "12.00 ±": [plain("linear", "12.00", "missing_tolerance", "unparsed_text")],
    "Ø12.00 ±0.0#": [plain("diameter", "12.00", "missing_tolerance", "unparsed_text")],
    "12.00 - 0.05": [plain("linear", "12.00", "ambiguous_tolerance")],
    "1,234 ±0.1": [dim("linear", "1.234", "+0.1", "-0.1", "ambiguous_number")],
    "2X45°": [plain("chamfer", "2", "missing_tolerance", "ambiguous_count", angle="45")],
    "C2": [plain("chamfer", "2", "missing_tolerance", "ambiguous_letter", angle="45")],
    "⌖ | A": [fcf("Position", None, "A", "missing_value")],
    "⊥ | 0.02": [fcf("Perpendicularity", "0.02", "", "missing_datum")],
    "↗ | 0.02": [fcf("CircularRunout", "0.02", "", "missing_datum")],
    "⌰ | 0.02": [fcf("TotalRunout", "0.02", "", "missing_datum")],
    "⌯ | 0.02": [fcf("Symmetry", "0.02", "", "missing_datum")],
    # What else stands in a frame is no datum.
    "⌖ | Ø0.1 CZ | A | B": [fcf("Position", "0.1", "A B", "unparsed_text", zone="diameter")],
    "⌓ | 0.2 CZ": [fcf("SurfaceProfile", "0.2", "", "unparsed_text")],
    "⌓ 0.2 UZ": [fcf("SurfaceProfile", "0.2", "", "unparsed_text")],
    "⌖ | Ø0.1 S | A": [fcf("Position", "0.1", "A", "unparsed_text", zone="diameter")],
    "∥ | 0.1 T | A": [fcf("Parallelism", "0.1", "A", "unparsed_text")],
    "⌖ 0.1 S A": [fcf("Position", "0.1", "S A", "ambiguous_letter", "unparsed_text")],
    "⌖ | 0.1 | A | B MD | C": [fcf("Position", "0.1", "A B C", "unparsed_text")],
    "⌓ | 0.1 | A TO B": [fcf("SurfaceProfile", "0.1", "A", "unparsed_text")],
    "⌓ | 1.0 Ⓤ | A": [fcf("SurfaceProfile", "1.0", "A", "missing_value", mods=["unequal"])],
    "⌓ | 1.0 Ⓤ 0.3 | A": [fcf("SurfaceProfile", "1.0", "A", "unparsed_text", mods=["unequal"])],
    "⏥ | 0.02 | A": [fcf("Flatness", "0.02", "A", "unexpected_datum")],
    "⌖ | 0.02 | A | A": [fcf("Position", "0.02", "A A", "unexpected_datum")],
    "⌖ 0.05 M A": [fcf("Position", "0.05", "A", "ambiguous_letter", "unparsed_text")],
    "⌖ | 0.1 | A | B | C | D | E | F": [fcf("Position", "0.1", "A B C D E", "unparsed_text")],
    "12.00 mm ±0.1 in": [dim("linear", "12.00", "+0.1", "-0.1", "unit_conflict", unit=("mm", "callout"))],
    "⌖ | 0.05 | A | ?": [fcf("Position", "0.05", "A", "unparsed_text")],
    "Ø5.0 ±0.1 SEE NOTE 3": [dim("diameter", "5.0", "+0.1", "-0.1", "unparsed_text")],
}

NOTES = {
    "note_only": """4X ±0.1|6061 T6|7075 T6|1.5 m2|0.25 ft3|12 IT7|12 x6|DIMENSIONS APPLY BEFORE PLATING 0.02 MM MAX|DRAWN BY: J. SMITH|DRAWN BY|CHECKED BY|SCALE 1:1|1:1|REV C|C|SHEET 1 OF 2|1 OF 2
        |UNLESS OTHERWISE SPECIFIED|THIRD ANGLE PROJECTION|MATERIAL: 6061-T6 ALUMINUM|6061-T6|DO NOT SCALE DRAWING
        |DATE: 2026-11-22|2026-11-22|22/11/2026|22.11.2026|PROPRIETARY AND CONFIDENTIAL|3 REMOVE ALL BURRS|3. DEBURR
        |1.25 kg|7.85 g/cm3|A|SECTION A-A|+0.018|±0.1|Ø|4X|%%u|12.|12..5|1.2.3|-|"|(|[|12.00)|[12.00|⌴|X|(X|4X (
        |123456789012345678901234567890123456789012.5|Ⓜ|°|½|٣٫٥|Ａ|1/4""",
    "units": """ALL DIMENSIONS IN MILLIMETERS|UNITS: MM|DIMENSIONS ARE IN INCHES|DIMENSIONS ARE IN MM [INCHES]|DIMENSIONS IN [ ] ARE IN MILLIMETERS""",
    "general_tolerance": """GENERAL TOLERANCES ISO 2768-mK|TOLERANCES:|.XX ±0.01|X.XXX ±.005|ANGLES ±0.5°|ANGULAR: ±1°""",
}


def width(text, h):
    return max(1, len(text)) * h * 6 // 10


def text(t, x, y, h=H, turn=0):
    """A text at its upper left corner, as seen by a reader of the text. Turned counter-clockwise."""
    w = width(t, h)
    box = {0: (x, y, x + w, y + h), 90: (y, -x - w, y + h, -x), 180: (-x - w, -y - h, -x, -y), 270: (-y - h, x, -y, x + w)}[turn]
    return {"text": t, "box": box, "h": h, "turn": turn}


def slanted(t, u, v, degrees, h=H):
    """A text turned counter-clockwise by any angle: `u` along the text and `v` down from it, from a
    place in the middle of the sheet. The box is the one around the turned text."""
    s, c = sin(radians(degrees)), cos(radians(degrees))
    w = width(t, h)
    u, v = u + w / 2, v + h / 2
    x, y = 20000 + u * c + v * s, 15000 - u * s + v * c
    dx, dy = (w * abs(c) + h * abs(s)) / 2, (w * abs(s) + h * abs(c)) / 2
    return {"text": t, "box": tuple(map(round, (x - dx, y - dy, x + dx, y + dy))), "h": h, "turn": degrees}


def moved(items, dx, dy):
    """Back on the sheet."""
    for i in items:
        x0, y0, x1, y1 = i["box"]
        i["box"] = (x0 + dx, y0 + dy, x1 + dx, y1 + dy)
    return items


def rect(b):
    return dict(zip(("x0", "y0", "x1", "y1"), map(str, b)))


def case(name, runs, lines, boxes=(), given="mm", stated=None):
    """`lines` are pairs of the indices of their runs, in reading order, and the callouts or the tag."""
    order = sorted(range(len(runs)), key=lambda i: (runs[i]["box"][1], runs[i]["box"][0], i))
    number = {i: n + 1 for n, i in enumerate(order)}
    callouts, notes = [], []
    for ids, found in lines:
        at = [runs[i]["box"] for i in ids]
        box = (min(b[0] for b in at), min(b[1] for b in at), max(b[2] for b in at), max(b[3] for b in at))
        place = {
            "bbox": rect(box),
            "raw_text": {"text": " ".join(runs[i]["text"] for i in ids), "untrusted": True},
            "run_ids": [str(number[i]) for i in ids],
        }
        key = (box[1], box[0])
        if isinstance(found, str):
            notes.append((key, {**place, "tag": found}))
        else:
            callouts += [(key, {**f, **place}) for f in found]
    assert sorted(i for ids, _ in lines for i in ids) == list(range(len(runs))), name
    in_order = lambda found: [f for _, f in sorted(found, key=lambda kf: kf[0])]  # keeps equal ones as they are
    return {
        "boxes": [rect(b) for b in boxes],
        "expected": {"callouts": in_order(callouts), "notes": in_order(notes), "stated_unit": stated},
        "given_unit": given,
        "name": name,
        "runs": [
            {"angle_mdeg": str(round(runs[i]["turn"] * 1000)), "bbox": rect(runs[i]["box"]), "font_h_cmm": str(runs[i]["h"]), "text": runs[i]["text"]}
            for i in order
        ],
    }


def beside_texts(at, small):
    """Texts next to a callout that may belong to it. They are not used, and the callout says so."""
    near = "text_nearby"
    dia = lambda *why: dim("diameter", "6.50", "+0.10", "-0.10", *why)
    hole = ("Ø6.50 ±0.10", 5000, 5000)
    under = """4 PLACES|TYP|MAX|(4 HOLES)|4 SURFACES|4 SLOTS|X4|(TYP)|TYP.|TYPICAL|(REF)|(H7)|(+0.1/0)|MAXIMUM|Ⓔ
[.256±.004]|-0.05|(+0.1 / -0.2 mm)
4 HOLES EQ SP|4 PLACES EQUALLY SPACED|TYP 4 PLACES ON BOTH SIDES|+0.1 -0.2 AFTER HEAT TREATMENT|THRU 4X|THRU 4 PLACES|IN 4 PLACES
QTY 4|TOL ±0.05|DEEP 12|ON 5 SURFACES EQUALLY SPACED|2 PLACES THIS SIDE|H7 AFTER PLATING|(TYP 4 PLACES)|TYPICAL FOR ALL HOLES ON THIS FACE"""
    for t in under.replace("\n", "|").split("|"):
        name = "under_a_dimension_" + t
        yield case(name, at(hole, (t, 5000, 5500)), [([0], [dia(near)]), ([1], "note_only")])
    # These say nothing about the dimension.
    for t in "A|SECTION A-A|A-A|SCALE 2:1|VIEW B SCALE 2X|2:1|REV 3|SEE NOTE 5|SEE DWG 6061-12|FINISH EQUALLY|3 REMOVE ALL BURRS|1 2 3 4 5 6 7 8 9 10 11|*".split("|"):
        name = "not_about_the_dimension_" + t
        yield case(name, at(hole, (t, 5000, 5500)), [([0], [dia()]), ([1], "note_only")])
    for name, t in (("places", "4 PLACES"), ("typical", "TYP"), ("max", "MAX")):
        yield case(f"{name}_farther_down", at(hole, (t, 5000, 5710)), [([0], [dia()]), ([1], "note_only")])
    yield case("count_over_a_dimension", at(("4X", 5000, 4500), hole), [([0], "note_only"), ([1], [dia(near)])])
    yield case("count_in_brackets_over_a_dimension", at(("(4X)", 5000, 4500), hole), [([0], "note_only"), ([1], [dia(near)])])
    frame = fcf("Position", "0.2", "A B", near, zone="diameter")
    yield case("count_over_a_frame", at(("4X", 5000, 4500), ("⌖|Ø0.2|A|B", 5000, 5000)), [([0], "note_only"), ([1], [frame])])
    two = [([0], [dim("linear", "12.00", "+0.05", "-0.05", near)]), ([1], [plain("linear", "0.472", near, t="basic")])]
    yield case("another_unit_below", at(("12.00 ±0.05", 5000, 5000), ("[0.472]", 5000, 5500)), two)
    two = [
        ([0], [dim("linear", "25.4", "+0.1", "-0.1", near)]),
        ([1], [dim("linear", "1.000", "+0.004", "-0.004", near)]),
    ]
    yield case("another_unit_below_with_a_tolerance", at(("25.4 ±0.1", 5000, 5000), ("1.000 ±0.004", 5000, 5500)), two)
    two[1] = ([1], [dim("linear", "1.1", "+0.004", "-0.004")])
    two[0] = ([0], [dim("linear", "25.4", "+0.1", "-0.1")])
    angle = [([0], [dim("angle", "25.4", "+1", "-1", unit=("deg", "callout"))]), ([1], [dim("linear", "1.000", "+0.004", "-0.004")])]
    yield case("an_angle_is_no_length", at(("25.4° ±1°", 5000, 5000), ("1.000 ±0.004", 5000, 5500)), angle)
    yield case("not_another_unit_below", at(("25.4 ±0.1", 5000, 5000), ("1.1 ±0.004", 5000, 5500)), two)
    two = [([i], [plain("linear", n, "missing_tolerance", near)]) for i, n in enumerate(("45.0", "48.0"))]
    yield case("the_smaller_number_on_top", at(("45.0", 5000, 5000), ("48.0", 5000, 5400)), two)
    two = [([i], [plain("linear", n, "missing_tolerance", near)]) for i, n in enumerate(("12.5", "30.0"))]
    yield case("two_numbers_side_by_side", at(("12.5", 5000, 5000), ("30.0", 6000, 5000)), two)
    for t in ("A ↔ B", "Ⓟ 25", "0.05|A", "4X"):
        runs = at(("⌖|Ø0.2|A|B", 5000, 5000), (t, 5000, 5500))
        yield case("under_a_frame_" + t, runs, [([0], [frame]), ([1], "note_only")])
    runs = at(("⌖|Ø0.2|A|B", 5000, 5000), ("Ø0.05|A", 5000, 5500))
    row = plain("diameter", "0.05", "missing_tolerance", near, "unparsed_text")
    yield case("under_a_frame_another_row", runs, [([0], [frame]), ([1], [row])])
    runs = at(("Ø8.0 ±0.1 4 SLOTS", 5000, 5000), ("⌖|Ø0.2|A|B", 5000, 5900))
    rows = [([0], [dim("diameter", "8.0", "+0.1", "-0.1", "unparsed_text")]), ([1], [frame])]
    yield case("an_unclear_count_over_a_frame", runs, rows)
    runs = at(("4X", 5000, 4500), ("Ø6.50 ±0.10", 5000, 5000), ("⌖|Ø0.2|A|B", 5000, 5600))
    yield case("count_on_its_own_over_a_dimension_and_a_frame", runs, [([0], "note_only"), ([1], [dia(near)]), ([2], [frame])])
    runs = at(("(4X) Ø6.50 ±0.10", 5000, 5000), ("⌖|Ø0.2|A|B", 5000, 5500))
    four = fcf("Position", "0.2", "A B", "count_from_above", zone="diameter", count=4)
    rows = [([0], [dim("diameter", "6.50", "+0.10", "-0.10", count=4)]), ([1], [four])]
    yield case("count_in_brackets_on_the_line_over_a_frame", runs, rows)
    arc = [([0], [fcf("LineProfile", None, "", "ambiguous_symbol", "missing_value", near)]), ([1], [dim("linear", "25.4", "+0.1", "-0.1", near)])]
    yield case("an_arc_over_a_length", at(("⌒", 5000, 4600), ("25.4 ±0.1", 5000, 5000)), arc)
    two = [([0], [dim("linear", None, None, "3.0", near, t="limits")]), ([1], [dim("linear", None, None, "0.118", near, t="limits")])]
    yield case("another_unit_below_with_one_limit", at(("3.0 MIN", 5000, 5000), ("0.118 MIN", 5000, 5500)), two)

    # Slanted texts are compared along their own direction, whatever the angle.
    for degrees in (22.5, 30, 45, 60, 80, 88.7, 135, 200, 271.3, 315):
        yield case(f"count_before_a_dimension_at_{degrees}", [slanted("4X", 0, 0, degrees), slanted("Ø6.50 ±0.10", 700, 0, degrees)], [([0], "note_only"), ([1], [dia(near)])])
        runs = [slanted("Ø6.50 ±0.10", 0, 0, degrees), slanted("(+0.1/0)", 2310 + 350, 0, degrees), slanted("Ø6.50 ±0.10", 0, 1100, degrees)]
        yield case(f"tolerance_after_a_dimension_at_{degrees}", runs, [([0], [dia(near)]), ([1], "note_only"), ([2], [dia()])])
        runs = [slanted("Ø6.50 ±0.10", 0, 0, degrees), slanted("4 PLACES", 0, 500, degrees), slanted("TYP", 5000, 0, degrees)]
        yield case(f"count_under_a_dimension_at_{degrees}", runs, [([0], [dia(near)]), ([1], "note_only"), ([2], "note_only")])
        runs = [slanted("Ø6.50 ±0.10", 0, 0, degrees), slanted("TYP", 3200, 0, degrees)]
        yield case(f"far_along_a_dimension_at_{degrees}", runs, [([0], [dia()]), ([1], "note_only")])
    # One degree from a quarter turn is still read as turned by it.
    for degrees in (1, 89, 271, 359):
        runs = [slanted("4X", 0, 0, degrees), slanted("Ø6.50 ±0.10", 700, 0, degrees)]
        yield case(f"count_before_a_dimension_at_{degrees}", runs, [([0, 1], [dim("diameter", "6.50", "+0.10", "-0.10", count=4)])])
    runs = [slanted("Ø6.50 ±0.10", 0, 0, 30), slanted("4X", -700, -500, 210)]
    yield case("slanted_texts_of_opposite_directions", runs, [([0], [dia()]), ([1], "note_only")])
    # Far apart, though each has about the same place in its own directions.
    runs = [slanted("Ø6.50 ±0.10", 0, 0, 30), slanted("4X", 12810, -1330, 60)]
    yield case("slanted_texts_of_two_angles", runs, [([0], [dia()]), ([1], "note_only")])
    for name, a, b, why in (("far_apart", "0.5", "0.3", ()), ("with_other_decimals", "12.5", "12.45", ()), ("over_the_tenth", "10.0", "8.9", ())):
        two = [([i], [plain("linear", n, "missing_tolerance", near)]) for i, n in enumerate((a, b))]
        yield case(f"two_numbers_{name}", at((a, 5000, 5000), (b, 5000, 5400)), two)
    two = [([i], [plain("linear", n, "missing_tolerance")]) for i, n in enumerate(("0.5", "0.3"))]
    yield case("two_numbers_that_do_not_touch", at(("0.5", 5000, 5000), ("0.3", 5000, 5600)), two)
    limits = dim("linear", None, "10.0", "9.0", "stacked_limits", t="limits")
    yield case("two_numbers_a_tenth_apart", at(("10.0", 5000, 5000), ("9.0", 5000, 5400)), [([0, 1], [limits])])
    lone = [([0], [plain("diameter", "12.00", "missing_tolerance", near)]), ([1], "note_only")]
    yield case("tolerance_under_a_dimension", at(("Ø12.00", 5000, 5000), ("±0.05", 5000, 5450)), lone)
    runs = [text("Ø25", 5000, 5000), text("H7", 5700, 4800, small), text("g6", 5700, 5250, small)]
    fits = [([0], [plain("diameter", "25", "missing_tolerance", near)]), ([1], "note_only"), ([2], "note_only")]
    yield case("fit_on_two_lines", runs, fits)
    runs = at(("25.00 ±0.1", 5000, 5000), ("↧ 12", 5000, 5500))
    two = [([0], [dim("linear", "25.00", "+0.1", "-0.1", near)]), ([1], [plain("depth", "12", "missing_tolerance", near)])]
    yield case("a_length_has_no_depth", runs, two)
    runs = at(("⌖|Ø0.2|A|B", 5000, 5000), ("Ø0.05", 5800, 5650))
    two = [([0], [frame]), ([1], [plain("diameter", "0.05", "drawn_box", near, t="basic")])]
    yield case("second_row_of_a_frame", runs, two, [(5650, 5500, 7000, 6150)])
    # 1.2 letter heights join, more do not.
    runs = at(("12.00", 5000, 5000), ("±0.1", 6050 + 420, 5000))
    yield case("as_far_as_lines_join", runs, [([0, 1], [dim("linear", "12.00", "+0.1", "-0.1")])])
    runs = at(("12.00", 5000, 5000), ("±0.1", 6050 + 430, 5000))
    yield case("too_far_to_join", runs, [([0], [plain("linear", "12.00", "missing_tolerance", near)]), ([1], "note_only")])
    runs = at(("4X Ø8.0 ±0.1", 5000, 5000), ("⌖|Ø0.2|A|B", 5000, 5500), ("⊥|0.1|A", 5000, 6000))
    rows = [
        ([0], [dim("diameter", "8.0", "+0.1", "-0.1", count=4)]),
        ([1], [fcf("Position", "0.2", "A B", "count_from_above", zone="diameter", count=4)]),
        ([2], [fcf("Perpendicularity", "0.1", "A", "count_from_above", count=4)]),
    ]
    yield case("two_frames_under_a_count", runs, rows)


def layouts():
    at = lambda *texts, **kw: [text(*t, **kw) for t in texts]
    small = H * 6 // 10
    stacked = [("12.000", 5000, 5000), ("+0.018", 6330, 4800), ("-0.000", 6330, 5200)]
    yes = [dim("linear", "12.000", "+0.018", "-0.000", "stacked_tolerance")]
    for turn in (0, 90, 180, 270):
        runs = [text("12.000", 5000, 5000, turn=turn)]
        runs += [text("+0.018", 6330, 4900, small, turn), text("-0.000", 6330, 5210, small, turn)]
        dx, dy = {0: (0, 0), 90: (0, 20000), 180: (20000, 20000), 270: (20000, 0)}[turn]
        yield case(f"stacked_turned_{turn}", moved(runs, dx, dy), [([0, 1, 2], yes)])
    runs = [text("4X Ø8.0", 5000, 5000), text("+0.2", 6500, 4800), text("0", 6500, 5200)]
    yield case("stacked_with_count_and_zero", runs, [([0, 1, 2], [dim("diameter", "8.0", "+0.2", "0", "stacked_tolerance", count=4)])])
    # The tolerance of a shaft begins with a 0.
    shaft = lambda n, low, zero="0", form="diameter": dim(form, n, zero, low, "stacked_tolerance")
    for name, a, found in (
        ("a_diameter", "Ø20", shaft("20", "-0.021")),
        ("a_length", "12.00", shaft("12.00", "-0.021", form="linear")),
        ("a_whole_number", "12", shaft("12", "-0.021", form="linear")),
    ):
        x = 5000 + width(a, H) + 170
        yield case(f"zero_over_a_deviation_after_{name}", [text(a, 5000, 5000), text("0", x, 4790), text("-0.021", x, 5210)], [([0, 1, 2], [found])])
    runs = [text("Ø20", 5000, 5000), text("0.00", 5800, 4790), text("-0.10", 5800, 5210)]
    yield case("zero_with_decimals_over_a_deviation", runs, [([0, 1, 2], [shaft("20", "-0.10", "0.00")])])
    yield case("zero_and_a_deviation_in_one_text", at(("Ø20", 5000, 5000), ("0/-0.021", 5800, 5000)), [([0, 1], [dim("diameter", "20", "0", "-0.021")])])
    yield case("places_after_a_dimension", at(("Ø8.5 ±0.1", 5000, 5000), ("4 PLACES", 7100, 5000)), [([0, 1], [dim("diameter", "8.5", "+0.1", "-0.1", count=4)])])
    runs = at(("Ø8.5 ±0.1", 5000, 5000), ("20 DEEP", 7100, 5000))
    yield case("depth_after_a_dimension", runs, [([0, 1], [dim("diameter", "8.5", "+0.1", "-0.1"), plain("depth", "20", "missing_tolerance")])])
    runs = [text("Ø12.015", 5000, 5000), text("Ø11.985", 5000, 5400)]
    limits = dim("diameter", None, "12.015", "11.985", "stacked_limits", t="limits")
    yield case("stacked_limits", runs, [([0, 1], [limits])])
    runs = [text("2X", 4400, 5200), text("12.015", 5000, 5000), text("11.985", 5000, 5400)]
    limits = dim("linear", None, "12.015", "11.985", "stacked_limits", t="limits", count=2)
    yield case("stacked_limits_after_a_count", runs, [([0, 1, 2], [limits])])
    runs = at(("12.50", 5000, 5000), ("25.00", 5000, 5400))
    two = [([0], [plain("linear", "12.50", "missing_tolerance", "text_nearby")]), ([1], [plain("linear", "25.00", "missing_tolerance", "text_nearby")])]
    yield case("numbers_far_apart_are_no_limits", runs, two)
    runs = at(("12.50", 5000, 5000), ("12.60", 5000, 5400), ("12.70", 5000, 5800))
    column = [([i], [plain("linear", n, "missing_tolerance", "text_nearby")]) for i, n in enumerate(("12.50", "12.60", "12.70"))]
    yield case("a_column_of_numbers_is_no_limits", runs, column)
    runs = [text("12.015", 5000, 5000), text("11.985", 5000, 5400, small)]
    two = [([i], [plain("linear", n, "missing_tolerance", "text_nearby")]) for i, n in enumerate(("12.015", "11.985"))]
    yield case("numbers_of_two_sizes_are_no_limits", runs, two)
    runs = at(("12.015", 5000, 5000), ("Ø11.985", 5000, 5400))
    two = [([0], [plain("linear", "12.015", "missing_tolerance", "text_nearby")]), ([1], [plain("diameter", "11.985", "missing_tolerance", "text_nearby")])]
    yield case("a_length_over_a_diameter_is_no_limit", runs, two)
    runs = at(("12.50", 5000, 5000), ("12.60", 5000, 5900))
    two = [([i], [plain("linear", n, "missing_tolerance")]) for i, n in enumerate(("12.50", "12.60"))]
    yield case("two_dimension_lines", runs, two)

    runs = at(("4X", 5000, 5000), ("Ø", 5560, 5000), ("6.60", 5790, 5000), ("±0.05", 6700, 5000))
    yield case("pieces_of_one_line", runs, [([0, 1, 2, 3], [dim("diameter", "6.60", "+0.05", "-0.05", count=4)])])
    runs = at(("12.", 5000, 5000), ("000", 5630, 5000))
    yield case("a_number_in_two_pieces", runs, [([0, 1], [plain("linear", "12.000", "missing_tolerance")])])
    runs = at(("12.5", 5000, 5000), ("0", 5770, 5000))
    yield case("overlapping_texts_are_no_number", runs, [([0, 1], "note_only")])
    runs = at(("12.00", 5000, 4880), ("30.00", 5100, 5120), ("±0.1", 6300, 5000))
    two = [([0], [plain("linear", "12.00", "missing_tolerance", "text_nearby")]), ([1, 2], [dim("linear", "30.00", "+0.1", "-0.1", "text_nearby")])]
    yield case("the_nearest_number_gets_the_tolerance", runs, two)
    runs = at(("12.00", 5000, 5000), ("30.00", 7000, 5000))
    two = [([i], [plain("linear", n, "missing_tolerance")]) for i, n in enumerate(("12.00", "30.00"))]
    yield case("two_dimensions_side_by_side", runs, two)
    runs = [text("12.00", 5000, 5000), text("±0.1", 5000, 6100, turn=90)]
    runs[1]["box"] = (6100, 4800, 6450, 5640)
    yield case("other_directions_do_not_join", runs, [([0], [plain("linear", "12.00", "missing_tolerance")]), ([1], "note_only")])
    runs = [slanted("12.00", 0, 0, 37), slanted("±0.1", 1100, 0, 37)]
    yield case("slanted_texts_stay_alone", runs, [([0], [plain("linear", "12.00", "missing_tolerance", "text_nearby")]), ([1], "note_only")])
    runs = [text("Ø6.50 ±0.10", 5000, 5000), text("4X", 9000, 5000)]
    runs[0]["turn"] = 37
    yield case("a_slanted_text_alone", runs, [([0], [dim("diameter", "6.50", "+0.10", "-0.10")]), ([1], "note_only")])

    runs = at(("⌖", 5000, 5000), ("Ø0.05", 5800, 5000), ("Ⓜ", 6900, 5000), ("A", 7600, 5000), ("B", 8400, 5000))
    cells = [(4850, 4850, 5500, 5500), (5500, 4850, 7350, 5500), (7350, 4850, 8050, 5500), (8050, 4850, 8800, 5500)]
    frame = fcf("Position", "0.05", "A B", zone="diameter", mods=["maximum"])
    yield case("frame_of_cells", runs, [([0, 1, 2, 3, 4], [frame])], cells)
    # Nothing shows where the compartments end, and whether one of them is empty.
    frame = fcf("Position", "0.05", "A B", "unparsed_text", zone="diameter", mods=["maximum"])
    yield case("frame_in_one_box", runs, [([0, 1, 2, 3, 4], [frame])], [(4850, 4850, 8800, 5500)])
    runs = at(("⌖", 5000, 5000), ("0.05", 6000, 5000), ("M", 8000, 5000), ("A", 9000, 5000))
    cells = [(4850, 4850, 5900, 5500), (5900, 4850, 7900, 5500), (7900, 4850, 8900, 5500), (8900, 4850, 9900, 5500)]
    frame = fcf("Position", "0.05", "A", "ambiguous_letter", "unparsed_text")
    yield case("a_letter_in_its_own_cell", runs, [([0, 1, 2, 3], [fcf("Position", "0.05", "M A")])], cells)
    runs = at(("⌖", 5000, 5000), ("0.05", 5500, 5000), ("M", 6500, 5000), ("A", 7000, 5000))
    yield case("a_letter_without_cells", runs, [([0, 1, 2, 3], [frame])])

    runs = at(("4X Ø8.00 ±0.10", 5000, 5000), ("⌖|Ø0.2|A|B", 5000, 5500))
    frame = fcf("Position", "0.2", "A B", "count_from_above", zone="diameter", count=4)
    yield case("frame_under_a_count", runs, [([0], [dim("diameter", "8.00", "+0.10", "-0.10", count=4)]), ([1], [frame])])
    runs = at(("4X Ø6.6 THRU", 5000, 5000), ("⌴ Ø11", 5000, 5500), ("↧ 6.8", 5000, 6000), ("⌖|Ø0.2|A|B", 5000, 6500))
    hole = [
        plain("diameter", "6.6", "missing_tolerance", count=4),
        plain("diameter", "11", "missing_tolerance", "feature_symbol", count=4),
        plain("depth", "6.8", "missing_tolerance", count=4),
    ]
    yield case("counterbored_holes", runs, [([0, 1, 2], hole), ([3], [frame])])

    runs = at(("25.00", 5000, 5000))
    yield case("basic_by_its_box", runs, [([0], [plain("linear", "25.00", "drawn_box", t="basic")])], [(4850, 4850, 6200, 5500)])
    yield case("a_large_box_means_nothing", runs, [([0], [plain("linear", "25.00", "missing_tolerance")])], [(3000, 4000, 9000, 7000)])
    yield case("a_high_box_means_nothing", runs, [([0], [plain("linear", "25.00", "missing_tolerance")])], [(4850, 4000, 6200, 6000)])
    yield case("a_long_box_means_nothing", runs, [([0], [plain("linear", "25.00", "missing_tolerance")])], [(4850, 4850, 9000, 5500)])
    runs = at(("4X", 4300, 5000), ("25.00", 5000, 5000))
    yield case("count_before_a_box", runs, [([0, 1], [plain("linear", "25.00", "drawn_box", t="basic", count=4)])], [(4850, 4850, 6200, 5500)])
    runs = at(("25.00 ±0.1", 5000, 5000))
    boxed = dim("linear", "25.00", "+0.1", "-0.1", "boxed_tolerance")
    yield case("tolerance_in_a_box", runs, [([0], [boxed])], [(4850, 4850, 7250, 5500)])
    runs = at(("3", 5000, 5000), ("12.50", 5700, 5000), ("STEEL", 7400, 5000))
    cells = [(4850, 4850, 5500, 5500), (5500, 4850, 7200, 5500), (7200, 4850, 8700, 5500)]
    yield case("row_of_a_table", runs, [([0, 1, 2], "note_only")], cells)

    def units(name, note, given, source, *reasons, stated, number="12.00 ±0.1"):
        runs = [text(number, 5000, 5000), *(text(n, 5000, 20000 + 1000 * i) for i, n in enumerate(note))]
        nominal = number.split()[0]
        found = dim("linear", "0" * nominal.startswith(".") + nominal, "+0.1", "-0.1", *reasons, unit=source)
        return case(name, runs, [([0], [found]), *(([i + 1], "units") for i in range(len(note)))], given=given, stated=stated)

    mm, inch = "ALL DIMENSIONS IN MILLIMETERS", "DIMENSIONS ARE IN INCHES"
    yield units("no_unit_anywhere", [], None, None, "missing_unit", stated=None)
    yield units("unit_of_the_sheet", [mm], None, ("mm", "sheet"), stated="mm")
    yield units("unit_of_the_sheet_agrees", [mm], "mm", ("mm", "given"), stated="mm")
    yield units("unit_of_the_sheet_differs", [inch], "mm", ("mm", "given"), "unit_conflict", stated="in")
    yield units("two_units_on_the_sheet", [mm, inch], None, None, "missing_unit", stated=None)
    yield units("two_units_and_a_given_one", [mm, inch], "in", ("in", "given"), "unit_conflict", stated=None)
    yield units("inch_style_in_inches", [inch], None, ("in", "sheet"), stated="in", number=".500 ±.1")
    yield case("empty_sheet", [], [])
    yield from beside_texts(at, small)


def sheet(cases):
    """Every callout far from the others, with notes between them: nothing may change."""
    runs, lines = [], []
    for i, (t, found) in enumerate(cases):
        runs.append(text(t, 1000 + 20000 * (i % 4), 1000 + 1500 * (i // 4)))
        lines.append(([i], found))
    return case("the_whole_sheet", runs, lines)


def build():
    singles = {**SINGLE, **UNCLEAR}
    notes = [(t.strip(), tag) for tag, texts in NOTES.items() for t in texts.split("|") if t.strip()]
    units = {"ALL DIMENSIONS IN MILLIMETERS": "mm", "UNITS: MM": "mm", "DIMENSIONS ARE IN INCHES": "in"}
    cases = [case(f"callout: {t}", [text(t, 5000, 5000)], [([0], found)]) for t, found in singles.items()]
    cases += [case(f"note: {t}", [text(t, 5000, 5000)], [([0], tag)], stated=units.get(t)) for t, tag in notes]
    cases += layouts()
    cases.append(sheet([*singles.items(), *((t, tag) for t, tag in notes if tag != "units")]))
    assert len(SINGLE) >= 100, len(SINGLE)
    return {"cases": cases, "counts": {"notes": str(len(notes)), "single": str(len(SINGLE)), "unclear": str(len(UNCLEAR))}}


def main():
    data = json.dumps(build(), ensure_ascii=False, separators=(",", ":"), sort_keys=True).encode()
    path = HERE / "callouts_corpus.json"
    if "--check" in sys.argv[1:]:
        if not path.exists() or path.read_bytes() != data:
            sys.exit(f"{path.name} is out of date; run {Path(__file__).name}")
        print(f"{path.name} up to date")
    else:
        path.write_bytes(data)
        print(f"wrote {path.name}")


if __name__ == "__main__":
    main()
