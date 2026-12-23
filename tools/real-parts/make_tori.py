#!/usr/bin/env python3
"""Makes the tori of `tori/` with Open CASCADE: a torus with radii of 20 and 6 mm, whole and cut. Open CASCADE
writes both circles where its surface closes as seam edges, and a cut across one of them leaves a part of it out.

    python make_tori.py FOLDER
"""

import os
import sys


def main():
    from OCP.BRepAlgoAPI import BRepAlgoAPI_Cut
    from OCP.BRepPrimAPI import (
        BRepPrimAPI_MakeBox,
        BRepPrimAPI_MakeCylinder,
        BRepPrimAPI_MakeTorus,
    )
    from OCP.gp import gp_Ax2, gp_Dir, gp_Pnt
    from OCP.STEPControl import STEPControl_AsIs, STEPControl_Writer

    torus = BRepPrimAPI_MakeTorus(20.0, 6.0).Shape()

    def without(tool):
        return BRepAlgoAPI_Cut(torus, tool.Shape()).Shape()

    def box(a, b):
        return BRepPrimAPI_MakeBox(gp_Pnt(*a), gp_Pnt(*b))

    def drill(x, y):
        return BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(x, y, -10), gp_Dir(0, 0, 1)), 2.0, 20.0)

    bodies = {
        "whole": torus,
        "half": without(box((-30, -30, -9), (30, 0, 9))),
        "slot_v0": without(box((23, -3, -3), (30, 3, 3))),
        "slot_outer_away": without(box((-3, 23, -3), (3, 30, 3))),
        "slot_top_u0": without(box((17, -3, 3), (23, 3, 9))),
        "drill": without(drill(20, 0)),
        "drill_off": without(drill(14, 14)),
    }
    os.makedirs(sys.argv[1], exist_ok=True)
    os.chdir(sys.argv[1])
    for name, body in bodies.items():
        writer = STEPControl_Writer()
        writer.Transfer(body, STEPControl_AsIs)
        writer.Write(f"{name}.stp")


if __name__ == "__main__":
    main()
