#!/usr/bin/env python3
"""Fixture generator for spec node IO.CAD.STEP.CMD (Metrology Maven).

CC-BY-4.0 project data. Every fixture is an invented part written by this script (D-038): no
exporter output, no third-party STEP file or dataset, no standards text. The shapes come from the
generators of IO.CAD.STEP.BREP and IO.CAD.STEP.ASM next door. Lengths are millimetres. The
matching scans, with their known offsets, are made in crates/fid-compose/tests/import_cad.rs.

Run (stdlib only, Python 3.8+):
  python fixtures/io/cad/step/cmd/make_cases.py           # rewrite the fixtures
  python fixtures/io/cad/step/cmd/make_cases.py --check   # fail if any file is stale
"""

import importlib.util
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("asm_cases", HERE.parent / "asm" / "make_cases.py")
asm = importlib.util.module_from_spec(_spec)
sys.dont_write_bytecode = True
_spec.loader.exec_module(asm)
brep, Assembly, ORIGIN = asm.brep, asm.Assembly, asm.ORIGIN


def block():
    s = brep.Step("block.stp", "The nominal of an alignment and a comparison: 100 x 60 x 40 mm, a corner at the origin.")
    brep.shape(s, [brep.solid(s, "block", brep.box_faces(s, (100, 60, 40)))])
    return s.text([])


def pin(s, r, h):
    low, high = brep.cylinder_edges(s, r, (0, h))
    side = s.add("CYLINDRICAL_SURFACE('',#{},{})".format(s.axis2(*ORIGIN), brep.num(r)))
    loops = [(s.loop([(low, True)]), True, True), (s.loop([(high, False)]), False, True)]
    return brep.solid(s, "pin", [
        s.face("side", side, loops),
        s.face("foot", s.plane((0, 0, 0), (0, 0, -1), (1, 0, 0)), [(s.loop([(low, False)]), True, True)]),
        s.face("head", s.plane((0, 0, h), (0, 0, 1), (1, 0, 0)), [(s.loop([(high, True)]), True, True)]),
    ])


def placed():
    a = Assembly("placed.stp", "A pin of radius 10 mm and length 40 mm that lies along x from (5,20,30) mm in its assembly.")
    s = a.s
    there = s.axis2((5, 20, 30), (1, 0, 0), (0, 1, 0))
    root = a.part("R", "holder", [there])
    home = s.axis2(*ORIGIN)
    part = a.part("P", "pin", [home, pin(s, 10, 40)])
    a.use(root, part, "pin 1", a.move(home, there))
    return s.text([])


FILES = {"block.stp": block, "placed.stp": placed}

if __name__ == "__main__":
    brep.main(HERE, FILES, sys.argv[1:])
