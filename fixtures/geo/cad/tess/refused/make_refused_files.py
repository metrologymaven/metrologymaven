#!/usr/bin/env python3
# SPDX-License-Identifier: CC-BY-4.0
"""Parts with a face that GEO.CAD.TESS.FACE refuses though it is sound (seen 2026-12-23); CC-BY-4.0.

Own shapes, written by an independent program (Open CASCADE through the Python package
`cadquery-ocp`; a tool, never linked). `python3 make_refused_files.py [DIR]` prints volume (mm3)
and area (mm2) of each.

    ball78h        ball r 20 without an octant, a hole r 4 along z: a part of the ball, SelfIntersectingBoundary
    coneholes      cone r 20 h 40 with two holes across: the cone, SelfIntersectingBoundary
    coneholes_mir  the same mirrored: the cone, FarFromSurface
    coneholes_1    the cone as an IGES solid: the cone, ChartExtent of GEO.CAD.TOPO.TRIM
"""
import sys
from pathlib import Path

from OCP.BRepAlgoAPI import BRepAlgoAPI_Cut
from OCP.BRepBuilderAPI import BRepBuilderAPI_Transform
from OCP.BRepGProp import BRepGProp
from OCP.BRepPrimAPI import (BRepPrimAPI_MakeBox, BRepPrimAPI_MakeCone, BRepPrimAPI_MakeCylinder,
                             BRepPrimAPI_MakeSphere)
from OCP.gp import gp_Ax2, gp_Dir, gp_Pnt, gp_Trsf
from OCP.GProp import GProp_GProps
from OCP.IGESControl import IGESControl_Writer
from OCP.STEPControl import STEPControl_AsIs, STEPControl_Writer


def cyl(r, h, p, d):
    return BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(*p), gp_Dir(*d)), r, h).Shape()


def cut(a, *tools):
    for t in tools:
        a = BRepAlgoAPI_Cut(a, t).Shape()
    return a


def main():
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).resolve().parent
    octant = BRepPrimAPI_MakeBox(gp_Pnt(0, 0, 0), gp_Pnt(30, 30, 30)).Shape()
    ball = BRepPrimAPI_MakeSphere(gp_Pnt(0, 0, 0), 20.0).Shape()
    cone = BRepPrimAPI_MakeCone(20.0, 0.0, 40.0).Shape()
    holes = [cyl(3, 60, (-30, 0, 10), (1, 0, 0)), cyl(2, 60, (0, -30, 20), (0, 1, 0))]
    shapes = {"ball78h": cut(ball, octant, cyl(4, 60, (-8, -6, -30), (0, 0, 1))), "coneholes": cut(cone, *holes)}
    turn = gp_Trsf()
    turn.SetMirror(gp_Ax2(gp_Pnt(0, 0, 0), gp_Dir(1, 2, 3)))
    shapes["coneholes_mir"] = BRepBuilderAPI_Transform(shapes["coneholes"], turn, True).Shape()
    for name, shape in shapes.items():
        volume, area = GProp_GProps(), GProp_GProps()
        BRepGProp.VolumeProperties_s(shape, volume)
        BRepGProp.SurfaceProperties_s(shape, area)
        w = STEPControl_Writer()
        w.Transfer(shape, STEPControl_AsIs)
        w.Write(str(out / f"{name}.stp"))
        print(f"{name}: {volume.Mass():.2f} mm3, {area.Mass():.2f} mm2", file=sys.stderr)
    w = IGESControl_Writer("MM", 1)
    w.AddShape(shapes["coneholes"])
    w.ComputeModel()
    w.Write(str(out / "coneholes_1.igs"))


if __name__ == "__main__":
    main()
