#!/usr/bin/env python3
"""Independent oracle for RPT.BALLOON.GAUGE (gauge citation checks).

Written from the rules of spec/rpt/balloon/gauge/NODE.md with the Python standard library
only; nothing here is produced by running the Rust code. Invented gauges (D-038), CC-BY-4.0.
Writes gauge_register.json:

  gauges    the register: per gauge its states, each in force from a date until the next one;
  checks    calls with the expected result or error code;
  decimals  per resolution the decimals it supports in every unit of its kind, as a string of
            digits in the order of `units`; "x" stands for report.resolution_too_fine.

Decimals (REQ-003), computed with fractions:

  - one unit is a whole multiple of the other, and the resolution written in the reading's unit
    ends after at most nine decimals: the number of those decimals;
  - otherwise: the smallest d with 10^-d <= resolution;
  - d above 9: too fine.
"""
import json
import sys
from fractions import Fraction
from pathlib import Path

OUT = Path(__file__).resolve().parent / "gauge_register.json"

PI = Fraction(31415926535897932384626433832795028841971693993751, 10**49)
MM = Fraction(1, 1000)
DEG = PI / 180

# To metres and to radians.
LENGTHS = {
    "cm": 10 * MM,
    "ft": Fraction(3048, 10) * MM,
    "in": Fraction(254, 10) * MM,
    "m": Fraction(1),
    "mm": MM,
    "nm": MM / 10**6,
    "thou": Fraction(254, 10000) * MM,
    "um": MM / 1000,
}
ANGLES = {"arcmin": DEG / 60, "arcsec": DEG / 3600, "deg": DEG, "gon": PI / 200, "rad": Fraction(1)}
KINDS = {"angle": ANGLES, "length": LENGTHS}

RESOLUTIONS = [
    "0.0001", "0.0005", "0.001", "0.002", "0.005", "0.01", "0.02", "0.025", "0.05", "0.1", "0.25", "0.5",
    "1", "5", "25.4", "0.0078125", "0.00000001", "0.000000001", "1000", "123.456789", "0.0254", "57.2957795",
    "15", "1.5", "3", "0.0174532925", "0.0174532926",
]

MODEL = "sha256:" + "5a" * 32
OTHER_MODEL = "sha256:" + "c3" * 32


def state(since, value, unit, due, status="active", model=None, accepted=None):
    return {
        "accepted": accepted,
        "calibration_due": due,
        "model": model,
        "resolution": [value, unit],
        "since": since,
        "status": status,
    }


GAUGES = {
    # Caliper, micrometer with an accepted model, retired height gauge: the spec's fixture.
    "G-01": [state("2026-01-01", "0.01", "mm", "2026-12-31")],
    "G-02": [state("2026-01-01", "0.001", "mm", "2026-06-30", model=MODEL, accepted="UEC-1")],
    "G-03": [state("2025-01-01", "0.02", "mm", "2026-03-31", status="retired")],
    # No due date; a model that is not accepted.
    "G-04": [state("2026-01-01", "0.5", "mm", None, model=OTHER_MODEL)],
    # Calibrated again on 2026-07-05, retired on 2026-11-01.
    "G-05": [
        state("2026-01-01", "0.0005", "in", "2026-06-30"),
        state("2026-07-05", "0.0005", "in", "2027-06-30"),
        state("2026-11-01", "0.0005", "in", "2027-06-30", status="retired"),
    ],
    "G-06": [state("2026-01-01", "0.25", "deg", "2026-12-31", model=MODEL, accepted="UEC-3")],
    "Bevel protractor 5'": [state("2026-01-01", "5", "arcmin", "2026-12-31")],
}


def kind_of(unit):
    return next((units for units in KINDS.values() if unit in units), None)


def places(q):
    """Decimals of q written out, or None if they do not end within nine."""
    d = q.denominator
    twos = fives = 0
    while d % 2 == 0:
        d, twos = d // 2, twos + 1
    while d % 5 == 0:
        d, fives = d // 5, fives + 1
    return max(twos, fives) if d == 1 and max(twos, fives) <= 9 else None


def decimals(value, unit, to):
    units = kind_of(unit)
    if units is None or to not in units:
        return "report.unit_incompatible"
    ratio = units[unit] / units[to]
    size = Fraction(value) * ratio
    if 1 in (ratio.numerator, ratio.denominator) and places(size) is not None:
        return str(places(size))
    for d in range(10):
        if size * 10**d >= 1:
            return str(d)
    return "report.resolution_too_fine"


def check(gauge, date, unit):
    states = [s for s in GAUGES.get(gauge, []) if s["since"] <= date]
    call = {"date": date, "gauge": gauge, "unit": unit}
    if not states:
        return {"call": call, "error": "report.gauge_unknown"}
    s = states[-1]
    due = s["calibration_due"]
    shown = None if unit is None else decimals(*s["resolution"], unit)
    if shown is not None and not shown.isdigit():
        return {"call": call, "error": shown}
    return {
        "call": call,
        "result": {
            "calibration": "no_due_date" if due is None else "overdue" if date > due else "current",
            "gauge": gauge,
            "max_decimals": shown,
            "status": s["status"],
            "uncertainty": {
                "class": s["accepted"] or "UEC-0",
                "model_ref": s["model"] if s["accepted"] else None,
            },
        },
    }


CALLS = [
    ("G-01", "2026-12-31", "mm"),
    ("G-01", "2027-01-01", "mm"),
    ("G-02", "2026-06-30", "in"),
    ("G-02", "2026-07-01", "mm"),
    ("G-03", "2026-03-31", "mm"),
    ("G-99", "2026-03-31", "mm"),
    ("G-01", "2026-12-31", None),
    ("G-01", "2026-12-31", "um"),
    ("G-01", "2026-12-31", "deg"),
    ("G-01", "2026-12-31", "furlong"),
    ("G-01", "2025-12-31", "mm"),
    ("G-04", "2030-02-28", "mm"),
    ("G-05", "2026-07-04", "in"),
    ("G-05", "2026-07-05", "mm"),
    ("G-05", "2026-10-31", "in"),
    ("G-05", "2026-11-01", "thou"),
    ("Bevel protractor 5'", "2026-12-31", "deg"),
    ("Bevel protractor 5'", "2026-12-31", "rad"),
    ("Bevel protractor 5'", "2026-12-31", "mm"),
    ("G-06", "2026-12-31", "arcmin"),
]


def table():
    rows = []
    for kind, units in sorted(KINDS.items()):
        for unit in sorted(units):
            for value in RESOLUTIONS:
                row = [decimals(value, unit, to) for to in sorted(units)]
                rows.append([value, unit, "".join(p if p.isdigit() else "x" for p in row)])
    return rows


def build():
    checks = [check(*c) for c in CALLS]

    # The acceptance criteria as the spec states them, checked against the rules above.
    def result(i):
        r = checks[i]["result"]
        return r["status"], r["calibration"], r["max_decimals"], r["uncertainty"]["class"]

    assert result(0) == ("active", "current", "2", "UEC-0")
    assert result(1)[1] == "overdue"
    assert result(2) == ("active", "current", "5", "UEC-1")
    assert checks[2]["result"]["uncertainty"]["model_ref"] == MODEL
    assert result(4)[0] == "retired"
    assert decimals("0.25", "mm", "mm") == "2" and decimals("15", "arcmin", "deg") == "2"
    assert decimals("0.0005", "in", "mm") == "2" and decimals("0.01", "mm", "in") == "4"
    assert checks[5]["error"] == "report.gauge_unknown"

    doc = {
        "about": "Independent oracle for RPT.BALLOON.GAUGE, generated by make_fixture.py from the spec rules with the "
        "Python standard library; never produced by the Rust code. Invented gauges (D-038), CC-BY-4.0.",
        "checks": checks,
        "decimals": table(),
        "gauges": GAUGES,
        "units": {kind: sorted(units) for kind, units in KINDS.items()},
    }
    body = json.dumps({k: v for k, v in doc.items() if k != "decimals"}, indent=1, sort_keys=True)
    rows = ",\n".join("  " + json.dumps(r) for r in doc["decimals"])
    return body[:-2] + ',\n "decimals": [\n' + rows + "\n ]\n}\n"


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
