#!/usr/bin/env python3
"""Writes the STEP parts of `fixtures/io/cad/step/brep/occt` as IGES with an independent program.

Needs OCCT through `cadquery-ocp` (7.8.1.1 was used), a tool to test against and never a part of
the product: `python make_igs.py ../../step/brep/occt .`. Each part is written twice: `__faces` as
loose trimmed surfaces in groups, `__brep` as solids (186). CC-BY-4.0, Metrology Maven project data.
The files hold the time of writing, so a new run differs in the global section.
"""

import sys
from pathlib import Path

from OCP.IGESControl import IGESControl_Controller, IGESControl_Writer
from OCP.STEPControl import STEPControl_Reader


def main(source, target):
    IGESControl_Controller.Init_s()
    for path in sorted(Path(source).glob("*.stp")):
        if "__" in path.stem:
            continue
        reader = STEPControl_Reader()
        if int(reader.ReadFile(str(path))) != 1:
            sys.exit("cannot read %s" % path)
        reader.TransferRoots()
        shape = reader.OneShape()
        for unit in ["MM", "INCH"] if path.stem in ("bracket", "plate", "revolve") else ["MM"]:
            for mode, name in ((0, "faces"), (1, "brep")):
                writer = IGESControl_Writer(unit, mode)
                writer.AddShape(shape)
                writer.ComputeModel()
                middle = "__INCH" if unit == "INCH" else ""
                writer.Write(str(Path(target) / ("%s%s__%s.igs" % (path.stem, middle, name))))


if __name__ == "__main__":
    main(*sys.argv[1:3])
