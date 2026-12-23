#!/usr/bin/env python3
# SPDX-License-Identifier: CC-BY-4.0
"""A wavy sheet that an independent program (OCCT) made thick, so that one side is an offset surface.

    python make_offset.py DIR

`sheet_2`: 2 mm thick, everywhere less than the waves are bent. `truth.json` has points of it as
`[x, y, z, signed distance]` in mm (CC-BY-4.0).
"""
import json
import math
import random
import sys

from OCP.BRep import BRep_Builder
from OCP.BRepAdaptor import BRepAdaptor_Surface
from OCP.BRepBuilderAPI import BRepBuilderAPI_MakeFace, BRepBuilderAPI_MakeVertex
from OCP.BRepExtrema import BRepExtrema_DistShapeShape
from OCP.BRepOffset import BRepOffset_MakeOffset, BRepOffset_Mode
from OCP.BRepTools import BRepTools
from OCP.GeomAbs import GeomAbs_JoinType, GeomAbs_Shape
from OCP.GeomAPI import GeomAPI_PointsToBSplineSurface
from OCP.IGESControl import IGESControl_Writer
from OCP.STEPControl import STEPControl_AsIs, STEPControl_Writer
from OCP.TColgp import TColgp_Array2OfPnt
from OCP.TopAbs import TopAbs_FACE, TopAbs_REVERSED
from OCP.TopExp import TopExp_Explorer
from OCP.TopoDS import TopoDS, TopoDS_Compound
from OCP.gp import gp_Pnt, gp_Vec

OUT = sys.argv[1]


def faces(shape):
    e = TopExp_Explorer(shape, TopAbs_FACE)
    while e.More():
        yield TopoDS.Face_s(e.Current())
        e.Next()


def sheet(thick):
    n = 13
    p = TColgp_Array2OfPnt(1, n, 1, n)
    for i in range(n):
        for j in range(n):
            x, y = 5.0 * i, 3.5 * j
            p.SetValue(i + 1, j + 1, gp_Pnt(x, y, 3 * math.sin(x / 7) * math.cos(y / 8)))
    s = GeomAPI_PointsToBSplineSurface(p, 3, 8, GeomAbs_Shape.GeomAbs_C2, 1e-4).Surface()
    f = BRepBuilderAPI_MakeFace(s, 1e-6).Face()
    m = BRepOffset_MakeOffset()
    m.Initialize(f, thick, 1e-6, BRepOffset_Mode.BRepOffset_Skin, False, False, GeomAbs_JoinType.GeomAbs_Arc, True)
    m.MakeOffsetShape()
    return m.Shape()


def points(shape):
    skin, b, out = TopoDS_Compound(), BRep_Builder(), []
    b.MakeCompound(skin)
    for f in faces(shape):
        b.Add(skin, f)
    rnd = random.Random(3)
    for f in faces(shape):
        a = BRepAdaptor_Surface(f)
        u0, u1, v0, v1 = BRepTools.UVBounds_s(f)
        for _ in range(12):
            p, x, y = gp_Pnt(), gp_Vec(), gp_Vec()
            a.D1(u0 + (u1 - u0) * rnd.uniform(0.1, 0.9), v0 + (v1 - v0) * rnd.uniform(0.1, 0.9), p, x, y)
            n = x.Crossed(y)
            n.Normalize()
            h = 0.1 * (-1 if f.Orientation() == TopAbs_REVERSED else 1)
            q = [round(c, 9) for c in (p.X() + h * n.X(), p.Y() + h * n.Y(), p.Z() + h * n.Z())]
            d = BRepExtrema_DistShapeShape(BRepBuilderAPI_MakeVertex(gp_Pnt(*q)).Vertex(), skin).Value()
            out.append(q + [round(d, 7)])
    return out


truth = {}
for name, thick in (("sheet_2", 2.0), ("sheet_05", 0.5)):
    s = sheet(thick)
    w = STEPControl_Writer()
    w.Transfer(s, STEPControl_AsIs)
    w.Write(f"{OUT}/{name}.stp")
    if name == "sheet_2":
        w = IGESControl_Writer("MM", 1)
        w.AddShape(s)
        w.ComputeModel()
        w.Write(f"{OUT}/{name}.igs")
    truth[name] = points(s)
with open(f"{OUT}/truth.json", "w", encoding="utf-8") as f:
    f.write(json.dumps(truth, separators=(",", ":")).replace("],[", "],\n[") + "\n")
