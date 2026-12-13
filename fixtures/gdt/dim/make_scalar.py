#!/usr/bin/env python3
"""Reference data for GDT.DIM.SCALAR (scalar property and min/max checks), stdlib only.

Writes three files next to this script:

- `scalar_props.json`: one synthetic element per registered kind (a cone of half-angle 15
  degrees, a cylinder of length 40 mm, a line and a slot) and one case per registered property
  and unit, with the expected SI value and the expected value in that unit.
- `minmax_set.json`: 1,000 seeded deviations (whole nanometres within 0.5 mm) with two equal
  maxima at indices 173 and 842 and two equal minima at 519 and 900, and the expected minimum,
  maximum, range and indices.
- `scalar_table.json`: the synthetic DMT rows `dmt:asme/scalar/none@1` and
  `dmt:asme/minmax/none@1` the command tests resolve. They are inputs, not expected values, and
  are not an interpretation of any standard.

This script does not run or mirror the Rust code. Expected values are computed in `decimal` at
50 digits from the dimensions as written below and rounded once to binary64.

With `--check` the files are rebuilt in memory and compared byte for byte with the committed
ones. All data is synthetic; no standards text; CC0.
"""

import json
import random
import sys
from decimal import Decimal as D
from decimal import getcontext
from pathlib import Path

getcontext().prec = 50
HERE = Path(__file__).resolve().parent
PI = D("3.14159265358979323846264338327950288419716939937510")
SEED = 20261123

# Dimensions in metres and degrees.
ELEMENTS = {
    "cone": {"half_angle_deg": "15", "length": "0.03"},
    "cylinder": {"length": "0.04"},
    "line": {"length": "0.1234567"},
    "slot": {"length": "0.0254", "width": "0.006"},
}
PROPERTIES = [
    ("cone", "apex_angle", "half_angle_deg", 2),
    ("cone", "half_angle", "half_angle_deg", 1),
    ("cone", "length", "length", 1),
    ("cylinder", "length", "length", 1),
    ("line", "length", "length", 1),
    ("slot", "length", "length", 1),
    ("slot", "width", "width", 1),
]
LENGTH_UNITS = {"m": D(1), "mm": D("0.001"), "um": D("0.000001"), "in": D("0.0254")}


def props():
    elements, cases = {}, []
    for kind, dims in ELEMENTS.items():
        elements[kind] = {}
        for name, text in dims.items():
            if name == "half_angle_deg":
                elements[kind]["half_angle_rad"] = float(D(text) * PI / 180)
            else:
                elements[kind][name] = float(text)
    for kind, prop, source, factor in PROPERTIES:
        size = D(ELEMENTS[kind][source]) * factor
        if source == "half_angle_deg":
            si, values = size * PI / 180, {"deg": size, "rad": size * PI / 180}
        else:
            si, values = size, {u: size / scale for u, scale in LENGTH_UNITS.items()}
        for unit, value in values.items():
            cases.append(
                {"property": f"{kind}.{prop}", "unit": unit, "value_authored": float(value), "value_si": float(si)}
            )
    return {
        "cases": cases,
        "elements": elements,
        "license": "CC0-1.0",
        "schema": "fid-gdt-dim-scalar-props-fixture/2",
    }


def minmax():
    rng = random.Random(SEED)
    nm = [rng.randrange(-499_000, 499_001) for _ in range(1000)]
    nm[173] = nm[842] = 500_000
    nm[519] = nm[900] = -500_000
    low, high = min(nm), max(nm)
    return {
        "expected_max_index": nm.index(high),
        "expected_max_si": float(D(high).scaleb(-9)),
        "expected_min_index": nm.index(low),
        "expected_min_si": float(D(low).scaleb(-9)),
        "expected_range_si": float(D(high - low).scaleb(-9)),
        "license": "CC0-1.0",
        "quantity_kind": "length",
        "schema": "fid-gdt-dim-minmax-fixture/2",
        "seed": SEED,
        "values": [float(D(v).scaleb(-9)) for v in nm],
    }


def row(characteristic, variant, alg):
    return {
        "actual_value": f"av.synthetic.{characteristic}@1",
        "characteristic": characteristic,
        "clauses": [{"clause": "0", "designator": "asme-y14.5", "edition": "2018"}],
        "decision_rule_hint": "dr.synthetic.default@1",
        "default_variant": variant,
        "dialect": "asme",
        "editions": ["y14.5-2018"],
        "key": f"dmt:asme/{characteristic}/none@1",
        "limitations": [],
        "modifiers": [],
        "notes": f"Synthetic {characteristic} row for GDT.DIM.SCALAR tests; not an interpretation of any standard.",
        "ors_cases": [f"ors:synthetic/{characteristic}.001"],
        "review": {"state": "under_review"},
        "status": "supported",
        "synthetic": True,
        "variants": [
            {
                "steps": [
                    {"alg": "syn.partition.whole_feature@0.1.0", "kind": "partition", "params": {}},
                    {"alg": "syn.extract.all_points@0.1.0", "kind": "extraction", "params": {}},
                    {"alg": alg, "kind": "evaluation", "params": {}},
                ],
                "variant": variant,
            }
        ],
    }


def table():
    return {
        "license": "CC0-1.0",
        "rows": [
            row("scalar", "registry_property", "gdt.dim.scalar@1.0.0"),
            row("minmax", "total_order_scan", "gdt.dim.minmax@1.0.0"),
        ],
    }


def main():
    files = {"scalar_props.json": props(), "minmax_set.json": minmax(), "scalar_table.json": table()}
    stale = []
    for name, doc in files.items():
        data = (json.dumps(doc, indent=2) + "\n").encode("ascii")
        path = HERE / name
        if "--check" not in sys.argv[1:]:
            path.write_bytes(data)
        elif not path.exists() or path.read_bytes().replace(b"\r\n", b"\n") != data:
            stale.append(name)
    if stale:
        sys.exit("stale: " + ", ".join(stale))
    print(f"ok: {len(files)} files")


if __name__ == "__main__":
    main()
