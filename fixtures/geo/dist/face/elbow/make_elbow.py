#!/usr/bin/env python3
# SPDX-License-Identifier: CC-BY-4.0
"""An elbow with a free section, and distances to it, by Open CASCADE (CC-BY-4.0).

An independent program (through the Python package `cadquery-ocp`; a tool, never linked) turns an oval of
splines by 1.2 rad about the line y = -40, z = 0 (mm) as spline surfaces, and measures the distance of 900
points up to 5 mm around its edges. The seam, which the program writes as a spline, is a circle of that
radius: this script writes it as one, as other systems do. `python3 make_elbow.py DIR` writes `elbow.stp`,
from which `fixtures/geo/cad/topo/step/reference/body_json.rs` makes `elbow.json`, and `points.txt`: x y z,
the distance (mm) and whether the point is outside (1) of the material.

The side comes from the program, but below z = 0, where the part has none (it is turned away from there),
since the program calls some points there inside.
"""
import math
import random
import re
import sys
from pathlib import Path

from OCP.BRepAdaptor import BRepAdaptor_Curve
from OCP.BRepBuilderAPI import (BRepBuilderAPI_MakeEdge, BRepBuilderAPI_MakeFace, BRepBuilderAPI_MakeVertex,
                                BRepBuilderAPI_MakeWire, BRepBuilderAPI_NurbsConvert)
from OCP.BRepClass3d import BRepClass3d_SolidClassifier
from OCP.BRepExtrema import BRepExtrema_DistShapeShape
from OCP.BRepPrimAPI import BRepPrimAPI_MakeRevol
from OCP.collections import HArray1_gp_Pnt
from OCP.GeomAPI import GeomAPI_Interpolate
from OCP.gp import gp_Ax1, gp_Dir, gp_Pnt
from OCP.STEPControl import STEPControl_AsIs, STEPControl_Writer
from OCP.TopAbs import TopAbs_EDGE, TopAbs_OUT, TopAbs_SHELL
from OCP.TopExp import TopExp_Explorer
from OCP.TopoDS import TopoDS

SEAM = ("#27 = CIRCLE('',#900001,40.);#900001=AXIS2_PLACEMENT_3D('',#900002,#900003,#900004);"
        "#900002=CARTESIAN_POINT('',(20.,-40.,0.));#900003=DIRECTION('',(1.,0.,0.));"
        "#900004=DIRECTION('',(0.,1.,0.));")


def main():
    out = Path(sys.argv[1])
    h = HArray1_gp_Pnt(1, 9)
    for k in range(9):
        a = 2 * math.pi * k / 9
        h.SetValue(k + 1, gp_Pnt((20 + 3 * math.sin(3 * a)) * math.cos(a), (9 + 2 * math.cos(2 * a)) * math.sin(a), 0))
    g = GeomAPI_Interpolate(h, True, 1e-9)
    g.Perform()
    c = g.Curve()
    c.SetNotPeriodic()
    w = BRepBuilderAPI_MakeWire(BRepBuilderAPI_MakeEdge(c).Edge()).Wire()
    f = BRepBuilderAPI_MakeFace(w, True).Face()
    s = BRepPrimAPI_MakeRevol(f, gp_Ax1(gp_Pnt(0, -40, 0), gp_Dir(1, 0, 0)), 1.2).Shape()
    s = BRepBuilderAPI_NurbsConvert(s, True).Shape()
    w = STEPControl_Writer()
    w.Transfer(s, STEPControl_AsIs)
    w.Write(str(out / "elbow.stp"))
    text = re.sub(r"\n\s*", "", (out / "elbow.stp").read_text())
    text, n = re.subn(r"#27 = \( ?BOUNDED_CURVE\(\) ?B_SPLINE_CURVE\(2.*?;", SEAM, text, count=1)
    assert n == 1
    (out / "elbow.stp").write_text(text.replace(";", ";\n"))

    rnd = random.Random(9)
    side = BRepClass3d_SolidClassifier(s)
    shell = TopExp_Explorer(s, TopAbs_SHELL).Current()
    e = TopExp_Explorer(s, TopAbs_EDGE)
    lines = []
    while e.More():
        c = BRepAdaptor_Curve(TopoDS.Edge(e.Current()))
        e.Next()
        a, z = c.FirstParameter(), c.LastParameter()
        for k in range(150):
            p = c.Value(a + (z - a) * (rnd.random() if k % 2 else rnd.choice([0, 1])))
            d = 5 * rnd.random()
            u = [rnd.gauss(0, 1) for _ in range(3)]
            r = d / math.hypot(*u)
            q = gp_Pnt(p.X() + r * u[0], p.Y() + r * u[1], p.Z() + r * u[2])
            side.Perform(q, 1e-7)
            far = BRepExtrema_DistShapeShape(BRepBuilderAPI_MakeVertex(q).Vertex(), shell).Value()
            outside = side.State() == TopAbs_OUT or q.Z() < 0
            lines.append(f"{q.X()!r} {q.Y()!r} {q.Z()!r} {far!r} {int(outside)}")
    (out / "points.txt").write_text("\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
