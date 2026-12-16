#!/usr/bin/env python3
"""Writes the tables for a frozen release of reference data (KRN.MAN.VAL.RUN): mappings.toml and one
file in criteria/ for each family of the generator. Stdlib only; CC-BY-4.0.

Every family of one shape has the same fit, and all families have the same limits, the internal table
rdl-mpe@1 of UNC.RDL.AST. Each has a file of its own, because the harness reports by family and a limit
that is ever changed for one of them has to be seen as that.

Usage: make_tables.py [--check]
"""

import importlib.util
import pathlib
import re
import sys
from decimal import Decimal

HERE = pathlib.Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location("asm_fixtures", HERE.parents[2] / "fixtures/man/asm/make_fixtures.py")
asm = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(asm)

# The version of every family of fid-rdl-gen.
VERSION = "1"
SCALAR = 'kind = "scalar"'
EITHER_WAY = 'kind = "direction"\nsign_invariant = true'


def axis(direction):
    return f'kind = "axis_point"\ndir_param = "{direction}"'


# Name in the generator: primitive, algorithm, seed, families besides the one of that name, and for each
# reference value where the fit has it and how the two are compared.
SHAPES = {
    "ls.line": ("line3", "fit.line3.ls@1.0.0", None, [], {
        "point": ("feature.p", axis("dir")), "dir": ("feature.d", EITHER_WAY)}),
    "ls.plane": ("plane", "fit.plane.ls@1.0.0", None, [], {
        "point": ("feature.p", 'kind = "plane_offset"\nnormal_param = "normal"'),
        "normal": ("feature.n", EITHER_WAY)}),
    "ls.circle": ("circle3", "fit.circle3.ls@1.0.0", None, ["partial", "noise", "outlier"], {
        "centre": ("feature.c", 'kind = "point3d"'), "normal": ("feature.n", EITHER_WAY),
        "radius": ("feature.r", SCALAR)}),
    "ls.sphere": ("sphere", "fit.sphere.ls@1.0.0", None, ["cap", "noise", "outlier"], {
        "centre": ("feature.c", 'kind = "point3d"'), "radius": ("feature.r", SCALAR)}),
    "ls.cylinder": ("cylinder", "fit.cylinder.ls@1.0.0", 1, ["partial", "aspect", "noise", "outlier"], {
        "point": ("feature.p", axis("dir")), "dir": ("feature.d", EITHER_WAY), "radius": ("feature.r", SCALAR)}),
    # The reference has a point on the axis and the radius there, the fit has the apex.
    "ls.cone": ("cone", "fit.cone.ls@1.0.0", 1, ["angle"], {
        "point": ("feature.apex", axis("dir")), "dir": ("feature.d", 'kind = "direction"\nsign_invariant = false'),
        "half_angle": ("feature.half_angle", SCALAR),
        "radius": (None, 'kind = "cone_radius"\npoint_param = "point"\ndir_param = "dir"\nangle_param = "half_angle"')}),
}


def limits():
    """rdl-mpe@1 in metres and radians, read from the spec page that has it."""
    text = (HERE.parents[2] / "spec/unc/rdl/ast/NODE.md").read_text(encoding="utf-8")
    table = re.findall(r"^- Internal MPE table `rdl-mpe@1` \(defaults: (\S+) µm for position and radius, "
                       r"(\S+) µrad for orientation, (\S+) µm for form\b", text, re.MULTILINE)
    if len(table) != 1:
        sys.exit("rdl-mpe@1 is not in the spec page of UNC.RDL.AST as expected")
    position, orientation, form = (f"{Decimal(x).scaleb(-6).normalize():e}" for x in table[0])
    return {"centre": position, "dir": orientation, "half_angle": orientation, "normal": orientation,
            "point": position, "radius": position, "rms": form}


LIMITS = limits()


def shifts(rules):
    """The values in a record that say how far the reference is from the shape the case was made around.
    They are about the case and no results of a fit."""
    names = []
    for name, (_, kind) in rules.items():
        if 'kind = "scalar"' in kind or "cone_radius" in kind:
            names.append(f"{name}_shift")
        else:
            names += [f"{name}_{axis}_shift" for axis in "xyz"]
            names += [f"{name}_shift_angle"] if 'kind = "direction"' in kind else []
    return names


def files():
    mappings = ["# The families of fid-rdl-gen to the fits of the kernel (KRN.MAN.VAL.RUN). Written by make_tables.py.",
                "# CC-BY-4.0.", 'version = "val-map-rdl@1"']
    out = {}
    for shape, (primitive, algorithm, seed, more, values) in SHAPES.items():
        rules = {**values, "rms": ("stats.rms", SCALAR)}
        for family in [shape] + [f"{shape}.{m}" for m in more]:
            mappings += ["\n[[mapping]]", f'set = "{family}"', f'primitive = "{primitive}"', 'case_type = "ls"',
                         f'algorithm = "{algorithm}"', f"params = '{asm.params({}).decode('ascii')}'"]
            mappings += [] if seed is None else [f"seed = {seed}"]
            mappings.append("not_compared = [" + ", ".join(f'"{n}"' for n in shifts(rules)) + "]")
            mappings += ["\n[mapping.output]"] + [f'{k} = "{path}"' for k, (path, _) in rules.items() if path]
            for param, (_, kind) in rules.items():
                mappings += ["\n[[mapping.compare_rules]]", f'param = "{param}"', kind]
            lines = "".join(f"{k} = {x}\n" for k, x in LIMITS.items() if k in rules)
            out[f"criteria/{family}-{VERSION}.toml"] = (
                "# The internal limits rdl-mpe@1 of UNC.RDL.AST [unverified against PTB's published test conditions],\n"
                "# in metres and radians. Written by make_tables.py. CC-BY-4.0.\n"
                f'set = "{family}"\nversion = "{VERSION}"\n\n[limits]\n{lines}')
    out["mappings.toml"] = "\n".join(mappings) + "\n"
    return {name: text.encode("ascii") for name, text in out.items()}


def main():
    want = files()
    have = {p.relative_to(HERE).as_posix() for p in HERE.rglob("*.toml")}
    if "--check" in sys.argv[1:]:
        stale = sorted(n for n in have | set(want) if n not in have or (HERE / n).read_bytes() != want.get(n))
        if stale:
            sys.exit("stale: " + ", ".join(stale))
    else:
        for name in have - set(want):
            (HERE / name).unlink()
        (HERE / "criteria").mkdir(exist_ok=True)
        for name, data in want.items():
            (HERE / name).write_bytes(data)
    print(f"ok: {len(want) - 1} families")


if __name__ == "__main__":
    main()
