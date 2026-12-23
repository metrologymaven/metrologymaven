#!/usr/bin/env python3
# SPDX-License-Identifier: CC-BY-4.0
"""Own shapes whose torus face Open CASCADE 7.8 writes against its neighbours (CC-BY-4.0).

An independent program (through the Python package `cadquery-ocp`, 7.8.1.1; a tool, never linked)
makes, measures and writes them. In its memory every edge is used once in each direction; in the file
the edges of the torus face are used twice in the same one. `python3 make_turned.py [DIR]` writes the
files and `values.json` (mm2, mm3, and the area of the torus faces).

`boss_edges_aside.stp` is not from here: a reviewer of the reader made it with the same program, a boss with
rounds whose edges are moved off their faces by 1e-3 mm in random directions (own shape, CC-BY-4.0).
"""
import json
import math
import sys
from pathlib import Path

from OCP.BRepAdaptor import BRepAdaptor_Curve, BRepAdaptor_Surface
from OCP.BRepAlgoAPI import BRepAlgoAPI_Fuse
from OCP.BRepBuilderAPI import BRepBuilderAPI_Transform
from OCP.BRepFilletAPI import BRepFilletAPI_MakeFillet
from OCP.BRepGProp import BRepGProp
from OCP.BRepPrimAPI import BRepPrimAPI_MakeBox, BRepPrimAPI_MakeCylinder, BRepPrimAPI_MakeTorus
from OCP.GeomAbs import GeomAbs_CurveType, GeomAbs_SurfaceType
from OCP.gp import gp_Ax2, gp_Dir, gp_Pnt, gp_Trsf
from OCP.GProp import GProp_GProps
from OCP.STEPControl import STEPControl_AsIs, STEPControl_Writer
from OCP.TopAbs import TopAbs_EDGE, TopAbs_FACE
from OCP.TopExp import TopExp_Explorer
from OCP.TopoDS import TopoDS


def every(shape, kind):
    e = TopExp_Explorer(shape, kind)
    while e.More():
        yield e.Current()
        e.Next()


def boss():
    """A plate 60 x 60 x 10 with a boss r 9 h 15 and a round of 2 mm at its foot."""
    plate = BRepPrimAPI_MakeBox(gp_Pnt(-30, -30, 0), gp_Pnt(30, 30, 10)).Shape()
    rod = BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(0, 0, 10), gp_Dir(0, 0, 1)), 9, 15).Shape()
    body = BRepAlgoAPI_Fuse(plate, rod).Shape()
    round_ = BRepFilletAPI_MakeFillet(body)
    for e in every(body, TopAbs_EDGE):
        c = BRepAdaptor_Curve(TopoDS.Edge_s(e))
        if c.GetType() == GeomAbs_CurveType.GeomAbs_Circle and abs(c.Circle().Location().Z() - 10) < 1e-9:
            round_.Add(2.0, TopoDS.Edge_s(e))
            break
    round_.Build()
    return round_.Shape()


def mirrored(shape):
    t = gp_Trsf()
    t.SetMirror(gp_Ax2(gp_Pnt(0, 0, 0), gp_Dir(1, 2, 3)))
    return BRepBuilderAPI_Transform(shape, t, True).Shape()


def area(shape):
    g = GProp_GProps()
    BRepGProp.SurfaceProperties_s(shape, g, 1e-10)
    return g.Mass()


def main():
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).resolve().parent
    part = BRepPrimAPI_MakeTorus(20.0, 6.0, math.pi / 2).Shape()
    parts = {"boss_rounded": boss(), "torus_part_mirrored": mirrored(part)}
    values = {}
    for name, shape in parts.items():
        volume = GProp_GProps()
        BRepGProp.VolumeProperties_s(shape, volume, 1e-10)
        tori = [f for f in every(shape, TopAbs_FACE)
                if BRepAdaptor_Surface(TopoDS.Face_s(f)).GetType() == GeomAbs_SurfaceType.GeomAbs_Torus]
        values[name] = {"area": area(shape), "volume": volume.Mass(), "torus": sum(area(f) for f in tori)}
        w = STEPControl_Writer()
        w.Transfer(shape, STEPControl_AsIs)
        w.Write(str(out / f"{name}.stp"))
    (out / "values.json").write_text(json.dumps(values, indent=1) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
