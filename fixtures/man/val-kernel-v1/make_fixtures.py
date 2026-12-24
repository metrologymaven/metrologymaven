#!/usr/bin/env python3
"""Cases for the validation harness that lead to pinned calls of the kernel (KRN.MAN.VAL.RUN).

Stdlib only; CC-BY-4.0, invented data. The points are those of fixtures/man/asm, whose golden-v1.txt has
the kernel's answers, so the harness can be tested with real answers and without the kernel. The
references are the shapes that the points were made for, before each was moved by at most 5 um. They are
no least-squares results, so the limits here are wide, and passing says nothing about accuracy.

Writes release.json, mappings.toml and criteria/kernel-calls-1.0.toml.

Usage: make_fixtures.py [--check]
"""

import hashlib
import importlib.util
import json
import pathlib
import sys
from fractions import Fraction as Q

HERE = pathlib.Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location("asm_fixtures", HERE.parent / "asm" / "make_fixtures.py")
asm = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(asm)

R = Q(1, 80)
HALF_ANGLE = 0.4636476090008061  # arc tangent of 1/2
# Case: primitive, reference. The axis and the normal of every shape is E3 and goes through O, only the
# line runs along E1.
AXIS = {"point": asm.O, "direction": asm.E3}
SHAPES = {
    "line3": ("line", {"point": asm.O, "direction": asm.E1}),
    "plane": ("plane", AXIS),
    "circle3": ("circle", {"centre": asm.O, "direction": asm.E3, "radius": R}),
    "sphere": ("sphere", {"centre": asm.O, "radius": R}),
    "cylinder": ("cylinder", {**AXIS, "radius": R}),
    # The radius of a cone is that at its reference point.
    "cone": ("cone", {**AXIS, "radius": Q(1, 200), "half_angle": HALF_ANGLE}),
    # The kernel refuses two points.
    "plane-two-points": ("plane", AXIS),
}
POINT, DIRECTION = 'kind = "axis_point"\ndir_param = "direction"', 'kind = "direction"\nsign_invariant = true'
# Primitive: where the values are in the output of the fit, and how they are compared.
RULES = {
    "line": {"point": ("feature.p", POINT), "direction": ("feature.d", DIRECTION)},
    "plane": {"point": ("feature.p", 'kind = "plane_offset"\nnormal_param = "direction"'),
              "direction": ("feature.n", DIRECTION)},
    "circle": {"centre": ("feature.c", 'kind = "point3d"'), "direction": ("feature.n", DIRECTION),
               "radius": ("feature.r", 'kind = "scalar"')},
    "sphere": {"centre": ("feature.c", 'kind = "point3d"'), "radius": ("feature.r", 'kind = "scalar"')},
    "cylinder": {"point": ("feature.p", POINT), "direction": ("feature.d", DIRECTION),
                 "radius": ("feature.r", 'kind = "scalar"')},
    "cone": {"point": ("feature.apex", POINT), "direction": ("feature.d", 'kind = "direction"\nsign_invariant = false'),
             "half_angle": ("feature.half_angle", 'kind = "scalar"'),
             "radius": (None, 'kind = "cone_radius"\npoint_param = "point"\ndir_param = "direction"\n'
                              'angle_param = "half_angle"')},
}
LIMITS = {"centre": "2e-5", "direction": "1e-3", "half_angle": "1e-3", "point": "2e-5", "radius": "2e-5", "rms": "1e-5"}
# None of these fits has settings, the sixth member of some cases.
CALLS = {case[0]: case[1:5] for case in asm.CASES}


def value(x):
    return ["0x" + asm.bits(c) for c in x] if isinstance(x, tuple) else "0x" + asm.bits(x)


def release():
    cases = []
    for name, (primitive, reference) in SHAPES.items():
        of, n = CALLS[name][1], 2 if name == "plane-two-points" else asm.N
        cases.append({
            "case_id": name, "set": "kernel-calls", "set_version": "1.0", "primitive": primitive, "case_type": "ls",
            "points": [value(of(k)) for k in range(n)],
            "reference": {k: {"value": value(x), "uncertainty": value(0)} for k, x in {**reference, "rms": 0}.items()},
        })
    digest = hashlib.sha256(asm.canonical(cases)).hexdigest()
    doc = {"schema": "val-release/v1", "license": "CC-BY-4.0", "release_id": "val-kernel-v1",
           "suite_digest": "sha256:" + digest, "cases": cases}
    return json.dumps(doc, sort_keys=True, indent=1) + "\n"


def mappings():
    out = ["# Cases of val-kernel-v1 to calls of the kernel (KRN.MAN.VAL.RUN). Written by make_fixtures.py. CC-BY-4.0.",
           'version = "val-map-kernel@1"']
    for name, (primitive, _) in SHAPES.items():
        if name == "plane-two-points":
            continue
        algorithm, _, constraints, seed = CALLS[name]
        rules = {**RULES[primitive], "rms": ("stats.rms", 'kind = "scalar"')}
        out += ["\n[[mapping]]", 'set = "kernel-calls"', f'primitive = "{primitive}"', 'case_type = "ls"',
                f'algorithm = "{algorithm}"', f"params = '{asm.params(constraints).decode('ascii')}'"]
        out += [] if seed is None else [f"seed = {seed}"]
        out += ["\n[mapping.output]"] + [f'{k} = "{path}"' for k, (path, _) in rules.items() if path]
        for param, (_, kind) in rules.items():
            out += ["\n[[mapping.compare_rules]]", f'param = "{param}"', kind]
    return "\n".join(out) + "\n"


def criteria():
    head = "# Wide limits: these references are the shapes that the points were made for. CC-BY-4.0.\n"
    limits = "".join(f"{k} = {x}\n" for k, x in LIMITS.items())
    return f'{head}set = "kernel-calls"\nversion = "1.0"\n\n[limits]\n{limits}'


def main():
    files = {"release.json": release(), "mappings.toml": mappings(), "criteria/kernel-calls-1.0.toml": criteria()}
    for name, text in files.items():
        path, data = HERE / name, text.encode("ascii")
        if "--check" not in sys.argv[1:]:
            path.parent.mkdir(exist_ok=True)
            path.write_bytes(data)
        elif not path.exists() or path.read_bytes() != data:
            sys.exit(f"stale: {name}")
    print(f"ok: {len(SHAPES)} cases")


if __name__ == "__main__":
    main()
