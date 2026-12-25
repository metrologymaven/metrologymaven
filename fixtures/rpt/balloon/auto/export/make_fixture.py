#!/usr/bin/env python3
"""Independent oracle for RPT.BALLOON.AUTO.EXPORT (ballooned drawing and Form 3 starter).

Written from the rules of spec/rpt/balloon/auto/export/NODE.md with the Python standard library
only; nothing here is produced by running the Rust code. The requirements are invented, after the
callouts of ../vector_bracket.pdf (D-038), CC-BY-4.0. Writes

  pack.json           the 15 balloons: number, place, zone and characteristic as given to
                      report.add_char_balloon@1, in an order that is not that of the numbers;
  form3-starter.csv   the table without results.

The cells of the table are stated by hand next to each characteristic, not derived from it.
"""
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent

HEADER = [
    "Balloon", "Sheet", "Zone", "Characteristic", "Type", "Nominal", "Lower limit", "Upper limit",
    "Limits are", "Tolerance", "Unit", "Also required", "Standards", "Result", "Result unit",
    "Decision", "Notes",
]
STANDARDS = "ASME Y14.5-2018"


def q(text, unit="mm"):
    return {"text": text, "unit": unit}


def linear(kind, nominal, low, high, size, **more):
    limits = {"as_limits": size}
    if low is not None:
        limits["min"] = low
    if high is not None:
        limits["max"] = high
    which = "angular" if kind == "Angle" else "linear"
    target = "angle" if kind == "Angle" else "length"
    return {
        "kind": {"qif": kind},
        "definition": {},
        "dimension": {"limits": {which: limits}},
        "nominal": {"target": {target: nominal}},
        **more,
    }


def datum(rank, label, material="NONE"):
    return {
        "precedence": {"known": rank},
        "datum": {"datum": {"label": label, "material": material, "component": "ACTUAL"}},
    }


def frame(kind, segments, definition=None):
    return {"kind": {"qif": kind}, "definition": definition or {}, "fcf": {"symbol": kind, "segments": segments}}


ABC = [datum("PRIMARY", "A"), datum("SECONDARY", "B"), datum("TERTIARY", "C")]


def with_(base, path, value):
    """`base` with the member at `path` set."""
    at = base
    for key in path[:-1]:
        at = at.setdefault(key, {})
    at[path[-1]] = value
    return base


# (zone, characteristic, the cells from "Characteristic" to "Also required")
BALLOONS = [
    ("A1", linear("Length", q("120.0"), q("-0.1"), q("+0.1"), False),
     ["", "Length", "120.0", "-0.1", "+0.1", "deviation", "", "mm", ""]),
    ("A2", linear("Length", q("60.00"), q("59.95"), q("60.05"), True),
     ["", "Length", "60.00", "59.95", "60.05", "size", "", "mm", ""]),
    ("A3", linear("Diameter", q("12.00"), q("-0.050"), q("0.05"), False),
     ["", "Diameter", "12.00", "-0.050", "0.05", "deviation", "", "mm", ""]),
    (None, with_(linear("Diameter", q("6.50"), None, None, False), ["dimension", "limits"],
                 {"fit": {"zone": "HOLE", "form": "H", "grade": "7"}}),
     ["", "Diameter", "6.50", "", "", "", "H7", "mm", "dimension.limits.fit.zone: HOLE"]),
    ("B1", with_(linear("Length", q("45.00"), q("-0.01"), q("0.02"), False), ["nominal", "target_dual"],
                 q("1.7717", "in")),
     ["", "Length", "45.00", "-0.01", "0.02", "deviation", "", "mm", "nominal.target_dual: 1.7717 in"]),
    ("B2", with_(linear("Length", q("30.00"), None, None, False), ["dimension", "limits"],
                 {"not_toleranced": "SET"}),
     ["", "Length", "30.00", "", "", "", "", "mm", "dimension.limits.not_toleranced: SET"]),
    # Two units: each number says its own, and a text that starts with a sign is no formula.
    ("B3", linear("Height", q("18.50"), q("-50", "um"), q("+50", "um"), False),
     ["", "Height", "18.50 mm", "'-50 um", "'+50 um", "deviation", "", "", ""]),
    ("B4", linear("Width", q("8.00"), None, q("0.02"), False),
     ["", "Width", "8.00", "", "0.02", "deviation", "", "mm", ""]),
    ("C1", with_(linear("Radius", q("4.0"), q("3.8"), q("4.2"), True), ["dimension", "controlled_radius"], True),
     ["", "Radius", "4.0", "3.8", "4.2", "size", "", "mm", "dimension.controlled_radius: yes"]),
    ("C2", linear("UserDefinedLinear", q("4.917"), q("4.917"), q("5.153"), True,
                  definition={"designator": "KC1", "name": "M6x1.0-6H"}, what_to_measure="Minor diameter, by gauge"),
     ["KC1 M6x1.0-6H", "UserDefinedLinear", "4.917", "4.917", "5.153", "size", "", "mm",
      "what_to_measure: Minor diameter, by gauge"]),
    ("C3", linear("Angle", q("45", "deg"), q("-0.5", "deg"), q("0.5", "deg"), False),
     ["", "Angle", "45", "-0.5", "0.5", "deviation", "", "deg", ""]),
    ("C4", frame("Flatness", [{"tolerance": q("0.0500")}],
                 {"name": "Top, all over", "description": "Line one\nline \"two\""}),
     ["Top, all over", "Flatness", "", "", "", "", "0.0500", "mm",
      "definition.description: Line one\nline \"two\""]),
    ("=1+1", frame("Position", [{
        "tolerance": q("0.20"), "zone_shape": {"diametrical": {}}, "material": "MAXIMUM",
        "datums": [datum("PRIMARY", "A"), datum("SECONDARY", "B", "MAXIMUM"), datum("TERTIARY", "C", "REGARDLESS")],
    }]),
     ["", "Position", "", "", "", "", "dia 0.20 (M) | A | B (M) | C (S)", "mm", ""]),
    ("D2", frame("Position", [
        {"tolerance": q("0.5"), "zone_shape": {"diametrical": {}}, "material": "NONE", "datums": ABC,
         "projected_zone": q("12")},
        {"tolerance": q("0.1"), "zone_shape": {"diametrical": {}}, "material": "NONE",
         "datums": [datum("PRIMARY", "A")]},
    ]),
     ["", "Position", "", "", "", "", "dia 0.5 | A | B | C / dia 0.1 | A", "mm",
      "fcf.segments.1.projected_zone: 12 mm"]),
    ("=CMD|'/C c'!A0", frame("SurfaceProfile", [{
        "tolerance": q("0.1"), "unequal_zone": q("0.03"),
        "datums": [{
            "precedence": {"known": "PRIMARY"},
            "datum": {"compound": {"members": [
                {"datum": {"label": "A", "material": "NONE", "component": "ACTUAL"}},
                {"datum": {"label": "B", "material": "NONE", "component": "ACTUAL", "translation": True}},
            ]}},
        }],
    }], {"name": "=CMD|'/C calc'!A0", "free_state": True}),
     ["=CMD|'/C calc'!A0", "SurfaceProfile", "", "", "", "", "0.1 | A-B", "mm",
      "definition.free_state: yes; fcf.segments.1.datums.1.datum.compound.members.2.datum.translation: yes; "
      "fcf.segments.1.unequal_zone: 0.03 mm"]),
]


def cell(text):
    """RFC 4180, with an apostrophe before what starts like a formula."""
    if text[:1] in ("=", "+", "-", "@") and not is_number(text):
        text = "'" + text
    if any(c in text for c in ',"\r\n'):
        return '"' + text.replace('"', '""') + '"'
    return text


def is_number(text):
    digits = text[1:] if text[:1] in "+-" else text
    whole, _, part = digits.partition(".")
    return whole.isdigit() and (part.isdigit() or "." not in digits)


def table(rows):
    return "".join(",".join(cell(c) for c in row) + "\r\n" for row in [HEADER, *rows])


def place(i):
    """Two columns of balloons beside the callouts, in 0.01 mm."""
    x, y = 4500 + 9500 * (i % 4), 5200 + 5000 * (i // 4)
    return {"anchor": {"x": str(x), "y": str(y)}, "label": {"x": str(x - 900), "y": str(y - 1100)}}


def build():
    entries = []
    for i, (zone, characteristic, _) in enumerate(BALLOONS):
        entries.append({"number": str(i + 1), "zone": zone, "characteristic": characteristic, **place(i)})
    # Placed in another order than that of the numbers.
    entries = entries[7:] + entries[:7]
    rows = [[str(i + 1), "1", zone or "", *cells, STANDARDS] for i, (zone, _, cells) in enumerate(BALLOONS)]
    plain = table([[*row, "", "", "not_evaluated", ""] for row in rows])
    return {
        "pack.json": json.dumps({"balloons": entries}, indent=1, sort_keys=True) + "\n",
        "form3-starter.csv": plain,
    }


def main() -> int:
    stale = []
    for name, text in build().items():
        path = HERE / name
        if "--check" in sys.argv[1:]:
            if not path.exists() or path.read_bytes() != text.encode("utf-8"):
                stale.append(name)
        else:
            path.write_bytes(text.encode("utf-8"))
            print(f"wrote {path}")
    if stale:
        print(f"stale: {', '.join(stale)}; run {Path(__file__).name}", file=sys.stderr)
    elif "--check" in sys.argv[1:]:
        print("balloon export fixtures up to date")
    return 1 if stale else 0


if __name__ == "__main__":
    sys.exit(main())
