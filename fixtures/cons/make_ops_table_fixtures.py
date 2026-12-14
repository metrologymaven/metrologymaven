#!/usr/bin/env python3
"""Fixtures for `KRN.CONS.OPS.TABLE`: the support table as its own list, and a case for each row.

The list below is written by hand from the specs of the operations (`spec/krn/cons/ops/`), not
from the Rust table, so that a wrong row in either shows as a difference.

- `table.json`: the canonical JSON that `fid_construct::ops_table::table_json` must give, byte for
  byte, and its SHA-256 in `table.sha256`.
- `cases.tsv`: one call for each row, and one more with the inputs the other way round for each row
  that allows it: operation, variant (`-` for none), inputs, named values, the algorithm that has to
  run and whether its inputs are swapped. The numbers are in SI units.

Usage: python fixtures/cons/make_ops_table_fixtures.py [--check]
"""

import hashlib
import json
import struct
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent / "ops-table-v1"


def bits(x):
    return struct.pack(">d", x).hex()


def choices(name, required, *names):
    return {
        "choices": [{"name": n, "value": bits(float(i))} for i, n in enumerate(names)],
        "kind": "count",
        "name": name,
        "required": required,
    }


SIDE = choices("branch", True, "first", "second")
MAYBE_SIDE = choices("branch", False, "first", "second")
ANGLE = choices("branch", True, "acute", "obtuse")
RULE = choices("rule", False, "common_perpendicular_midpoint", "strict")
CROSSING = choices("allow_intersecting", False, "false", "true")
DISTANCE = {"choices": [], "kind": "length", "name": "distance", "required": True}

COMMAND = {
    "bisect": "construct.bisect_elements@1",
    "intersect": "construct.intersect_elements@1",
    "midpoint": "construct.midpoint_elements@1",
    "offset": "construct.offset_element@1",
    "project": "construct.project_element@1",
    "symmetry": "construct.symmetry_elements@1",
}
SETS = {
    "direction": ["line3", "plane"],
    "located": ["point", "circle3", "sphere", "cone", "torus", "slot", "rectangle", "ellipse", "paraboloid"],
}

# operation, kinds, variant, parameter or None. The order is the one of the table: by operation,
# then by the kinds in the order point, line2, line3, plane, circle2, circle3, sphere, cylinder, cone.
ROWS = [
    ("bisect", "line3 line3", "lines", ANGLE),
    ("bisect", "plane plane", "planes", ANGLE),
    ("intersect", "line2 line2", "line_line", RULE),
    ("intersect", "line3 line3", "line_line", RULE),
    ("intersect", "line3 plane", "line_plane", None),
    ("intersect", "line3 sphere", "line_sphere", SIDE),
    ("intersect", "line3 cylinder", "line_cylinder", SIDE),
    ("intersect", "line3 cone", "line_cone", SIDE),
    ("intersect", "plane plane", "plane_plane", None),
    ("intersect", "plane plane plane", "plane3", None),
    ("intersect", "plane sphere", "plane_sphere", None),
    ("intersect", "plane cylinder", "plane_cylinder", MAYBE_SIDE),
    ("intersect", "plane cone", "plane_cone", None),
    ("intersect", "circle2 circle2", "circle_circle", SIDE),
    ("intersect", "circle3 circle3", "circle_circle", SIDE),
    ("intersect", "sphere sphere", "sphere_sphere", None),
    ("midpoint", "located located", "points", None),
    ("offset", "point direction", "point_dir", DISTANCE),
    ("offset", "line3 direction", "line_dir", DISTANCE),
    ("offset", "plane", "plane_normal", DISTANCE),
    ("offset", "circle2", "circle_radial", DISTANCE),
    ("offset", "circle3", "circle_axial", DISTANCE),
    ("offset", "circle3", "circle_radial", DISTANCE),
    ("project", "point line3", "point_line", None),
    ("project", "point plane", "point_plane", None),
    ("project", "line3 plane", "line_plane", None),
    ("project", "circle3 plane", "circle_plane", None),
    ("symmetry", "line3 line3", "lines", CROSSING),
    ("symmetry", "plane plane", "planes", CROSSING),
    ("symmetry", "circle3 circle3", "circles", None),
]

# Inputs for which the operation has a result, by operation and variant; two of one kind differ.
TILTED = "plane 0.001 0.002 0.003 0.1 -0.2 0.95"
LINE = "line3 0.002 0.001 -0.05 0.1 0.05 0.9"
CASES = {
    ("bisect", "lines"): ["line3 0 0 0 1 0.2 0", "line3 0.01 0 0.003 0.1 1 0.3"],
    ("bisect", "planes"): ["plane 0 0 0 1 0.2 0", "plane 0.01 0 0.003 0.1 1 0.3"],
    ("intersect", "line_line", "line2"): ["line2 0 0 1 0.2", "line2 0.01 0.03 0.1 1"],
    ("intersect", "line_line", "line3"): ["line3 0 0 0 1 0.2 0", "line3 0.01 0 0.003 0.1 1 0.3"],
    ("intersect", "line_plane"): [LINE, TILTED],
    ("intersect", "line_sphere"): [LINE, "sphere 0.001 0 0.002 0.02"],
    ("intersect", "line_cylinder"): [LINE, "cylinder 0.001 0 0.002 1 0.1 0 0.02"],
    ("intersect", "line_cone"): [LINE, "cone -0.04 0 0 1 0.1 0 0.5"],
    ("intersect", "plane_plane"): [TILTED, "plane 0.01 0 0 1 0.1 0.2"],
    ("intersect", "plane3"): [TILTED, "plane 0.01 0 0 1 0.1 0.2", "plane 0 0.02 0 -0.1 1 0.3"],
    ("intersect", "plane_sphere"): [TILTED, "sphere 0.001 0 0.002 0.02"],
    ("intersect", "plane_cylinder"): [TILTED, "cylinder 0.001 0 0.002 0.1 0.1 1 0.02"],
    ("intersect", "plane_cone"): [TILTED, "cone 0 0 -0.03 0.05 0 1 0.4"],
    ("intersect", "circle_circle", "circle2"): ["circle2 0 0 0.02", "circle2 0.025 0.004 0.015"],
    ("intersect", "circle_circle", "circle3"): ["circle3 0 0 0.01 0 0 1 0.02", "circle3 0.025 0.004 0.01 0 0 1 0.015"],
    ("intersect", "sphere_sphere"): ["sphere 0 0 0 0.02", "sphere 0.025 0.004 0.001 0.015"],
    ("midpoint", "points"): ["point 0.001 0.002 0.003", "sphere 0.025 0.004 0.001 0.015"],
    ("offset", "point_dir"): ["point 0.001 0.002 0.003", TILTED],
    ("offset", "line_dir"): [LINE, "line3 0 0 0 1 0.2 0"],
    ("offset", "plane_normal"): [TILTED],
    ("offset", "circle_axial"): ["circle3 0 0 0.01 0.1 0.2 1 0.02"],
    ("offset", "circle_radial", "circle2"): ["circle2 0.025 0.004 0.015"],
    ("offset", "circle_radial", "circle3"): ["circle3 0 0 0.01 0.1 0.2 1 0.02"],
    ("project", "point_line"): ["point 0.001 0.002 0.003", "line3 0 0 0 1 0.2 0"],
    ("project", "point_plane"): ["point 0.1 0.2 0.3", TILTED],
    ("project", "line_plane"): ["line3 0 0 0 1 0.2 0", TILTED],
    ("project", "circle_plane"): ["circle3 0 0 0.01 0.1 0.6 1 0.02", TILTED],
    ("symmetry", "lines"): ["line3 0 0 0 1 0.2 0", "line3 0.01 0 0.003 -1 -0.2 0"],
    ("symmetry", "planes"): ["plane 0 0 0 1 0.2 0", "plane 0.01 0 0.003 -1 -0.2 0"],
    ("symmetry", "circles"): ["circle3 0 0 0 0 0 1 0.02", "circle3 0 0 0.01 0 0 -1 0.03"],
}


def table():
    rows = []
    for op, kinds, variant, param in ROWS:
        kinds = kinds.split()
        rows.append(
            {
                "algorithm": f"construct.{op}.{variant}@1.0.0",
                "command": COMMAND[op],
                "kinds": kinds,
                "op": op,
                "params": [param] if param else [],
                "symmetric": op == "intersect" and len(set(kinds)) == 2,
            }
        )
    doc = {"format": "construct.ops_table@1", "kind_sets": SETS, "rows": rows}
    return json.dumps(doc, sort_keys=True, separators=(",", ":"))


def cases():
    lines = ["# op\tvariant\tinputs\tvalues\talgorithm\tswapped"]
    for op, kinds, variant, param in ROWS:
        inputs = CASES.get((op, variant)) or CASES[(op, variant, kinds.split()[0])]
        for text, kind in zip(inputs, kinds.split(), strict=True):
            assert text.split()[0] in SETS.get(kind, [kind]), (op, variant, text)
        named = "-"
        if param is DISTANCE:
            named = "distance=-0.004"
        elif param:
            named = f"{param['name']}=1"  # The last choice: the first is the default of some.
        pick = variant if (op, kinds) == ("offset", "circle3") else "-"
        algorithm = f"construct.{op}.{variant}@1.0.0"
        if param is RULE and kinds == "line3 line3":
            named = "rule=0"  # These lines are skew, and the other rule refuses that.
        lines.append("\t".join([op, pick, "; ".join(inputs), named, algorithm, "no"]))
        if op == "intersect" and len(set(kinds.split())) == 2:
            lines.append("\t".join([op, pick, "; ".join(reversed(inputs)), named, algorithm, "yes"]))
    return "\n".join(lines) + "\n"


def main():
    text = table()
    files = {
        "table.json": text,
        "table.sha256": "sha256:" + hashlib.sha256(text.encode()).hexdigest() + "\n",
        "cases.tsv": cases(),
    }
    if "--check" in sys.argv[1:]:
        for name, want in files.items():
            path = HERE / name
            if not path.exists() or path.read_text(encoding="utf-8") != want:
                print(f"mismatch: {path}", file=sys.stderr)
                return 1
        print(f"ok: {len(files)} fixture files verified in {HERE}")
        return 0
    HERE.mkdir(parents=True, exist_ok=True)
    for name, content in files.items():
        (HERE / name).write_text(content, encoding="utf-8", newline="\n")
    print(f"wrote {len(files)} fixture files to {HERE}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
