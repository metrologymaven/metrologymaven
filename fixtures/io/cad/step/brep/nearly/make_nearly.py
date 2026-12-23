#!/usr/bin/env python3
# SPDX-License-Identifier: CC-BY-4.0
"""Own shapes with a free wall that closes on itself, written by Open CASCADE (CC-BY-4.0).

An independent program (through the Python package `cadquery-ocp`; a tool, never linked) makes and
writes them: an oval of splines, 30 mm high, about 44 x 18 mm. The tests move the last control points of
the wall by nanometres to tenths of a millimetre, as a writer with fewer digits or a tolerance of its own
leaves them. `python3 make_nearly.py [DIR]` writes

- `swept.stp`: the wall as an extruded curve; `spline.stp`: as a spline surface, closed in u;
- `spline_v.stp`: the same with u and v of the wall exchanged (by text), closed in v;
- `half.stp`: the half at y < 0, whose wall ends at the end of the extruded curve;
- `notch.stp`: a cut that takes the upper third of the seam away;
- `slot.stp`: a spline that does not close by 5 um, joined by a plane face of that width;

and prints their volumes (mm3) and areas (mm2).
"""
import math
import re
import sys
from pathlib import Path

from OCP.BRepAlgoAPI import BRepAlgoAPI_Common, BRepAlgoAPI_Cut
from OCP.BRepBuilderAPI import (BRepBuilderAPI_MakeEdge, BRepBuilderAPI_MakeFace, BRepBuilderAPI_MakeWire,
                                BRepBuilderAPI_NurbsConvert)
from OCP.BRepGProp import BRepGProp
from OCP.BRepPrimAPI import BRepPrimAPI_MakeBox, BRepPrimAPI_MakePrism
from OCP.collections import HArray1_gp_Pnt
from OCP.GeomAPI import GeomAPI_Interpolate
from OCP.gp import gp_Pnt, gp_Vec
from OCP.GProp import GProp_GProps
from OCP.STEPControl import STEPControl_AsIs, STEPControl_Writer


def oval(n):
    turns = [2 * math.pi * k / n for k in range(n)]
    return [((20 + 3 * math.sin(3 * a)) * math.cos(a), (9 + 2 * math.cos(2 * a)) * math.sin(a), 0.0) for a in turns]


def through(points, closed):
    h = HArray1_gp_Pnt(1, len(points))
    for i, p in enumerate(points):
        h.SetValue(i + 1, gp_Pnt(*p))
    g = GeomAPI_Interpolate(h, closed, 1e-9)
    g.Perform()
    c = g.Curve()
    if closed:
        c.SetNotPeriodic()
    return BRepBuilderAPI_MakeEdge(c).Edge()


def prism(*edges):
    w = BRepBuilderAPI_MakeWire()
    for e in edges:
        w.Add(e)
    return BRepPrimAPI_MakePrism(BRepBuilderAPI_MakeFace(w.Wire(), True).Face(), gp_Vec(0, 0, 30)).Shape()


def box(a, b):
    return BRepPrimAPI_MakeBox(gp_Pnt(*a), gp_Pnt(*b)).Shape()


def splines(shape):
    return BRepBuilderAPI_NurbsConvert(shape, True).Shape()


def exchanged(text):
    """u and v of the first spline surface exchanged, and the sense of its face with them."""
    flat = re.sub(r"\n\s*", "", text)
    ents = dict(re.findall(r"#(\d+) ?= ?([^;]*);", flat))
    n, s = next((k, v) for k, v in ents.items() if v.startswith("B_SPLINE_SURFACE"))
    lists = r"\([^()]*\)"
    m = re.fullmatch(r"(\w+\(''),(\d),(\d),\(\s*(.*\))\s*\),([.\w]+),(\.\w\.),(\.\w\.),(\.\w\.),"
                     rf"({lists}),({lists}),({lists}),({lists}),(.*)", re.sub(r",\s+", ",", s))
    head, p, q, net, form, cu, cv, si, mu, mv, ku, kv, rest = m.groups()
    rows = zip(*(re.findall(r"#\d+", r) for r in net.split("),")))
    net = ",".join("(" + ",".join(r) + ")" for r in rows)
    flat = flat.replace(s, ",".join([head, q, p, f"({net})", form, cv, cu, si, mv, mu, kv, ku, rest]))
    for v in ents.values():
        if v.startswith("ADVANCED_FACE") and f"#{n}," in v:
            flat = flat.replace(v, v.replace(".F.", ".X.").replace(".T.", ".F.").replace(".X.", ".T."))
    return flat.replace(";", ";\n")


def main():
    out = Path(sys.argv[1] if len(sys.argv) > 1 else Path(__file__).parent)
    swept = prism(through(oval(9), True))
    points = oval(12)
    (x, y, _) = points[0]
    points.append((x, y - 5e-3, 0.0))
    line = BRepBuilderAPI_MakeEdge(gp_Pnt(*points[-1]), gp_Pnt(*points[0])).Edge()
    parts = {
        "swept": swept,
        "spline": splines(swept),
        "half": BRepAlgoAPI_Common(swept, box((-60, -60, -10), (60, 0, 60))).Shape(),
        "notch": BRepAlgoAPI_Cut(swept, box((15, -1, 20), (60, 3, 60))).Shape(),
        "slot": splines(prism(through(points, False), line)),
    }
    for name, shape in parts.items():
        w = STEPControl_Writer()
        w.Transfer(shape, STEPControl_AsIs)
        w.Write(str(out / f"{name}.stp"))
        v, a = GProp_GProps(), GProp_GProps()
        BRepGProp.VolumeProperties_s(shape, v, 1e-10)
        BRepGProp.SurfaceProperties_s(shape, a, 1e-10)
        print(name, repr(v.Mass()), repr(a.Mass()))
    (out / "spline_v.stp").write_text(exchanged((out / "spline.stp").read_text()))


if __name__ == "__main__":
    main()
