#!/usr/bin/env python3
# SPDX-License-Identifier: CC-BY-4.0
"""Own shapes in which a ball or a ring is cut by few other faces (CC-BY-4.0).

Such a part is hard when a flag is wrong: the other part of the ball is a sound solid too. An independent
program (Open CASCADE through the Python package `cadquery-ocp`, 7.8.1.1; a tool, never linked) makes and
writes them. `python3 make_cut.py [DIR]` writes the files and `values.json` with points as
`[x, y, z, signed distance]` in mm, positive outside of the material.

`patches_overlap.stp` is not from here: STEP text written by the project itself, two halves of a ball of radius
1 mm as loose faces that overlap by 0.01 mm at their common circle.
"""
import json
import math
import random
import sys
from pathlib import Path

from OCP.BRepAdaptor import BRepAdaptor_Curve
from OCP.BRepAlgoAPI import BRepAlgoAPI_Common, BRepAlgoAPI_Cut, BRepAlgoAPI_Fuse
from OCP.BRepBuilderAPI import BRepBuilderAPI_MakeEdge, BRepBuilderAPI_MakeFace, BRepBuilderAPI_MakeVertex, BRepBuilderAPI_MakeWire
from OCP.BRepClass3d import BRepClass3d_SolidClassifier
from OCP.BRepFilletAPI import BRepFilletAPI_MakeFillet
from OCP.BRepExtrema import BRepExtrema_DistShapeShape
from OCP.BRepPrimAPI import BRepPrimAPI_MakeBox, BRepPrimAPI_MakeCylinder, BRepPrimAPI_MakeRevol, BRepPrimAPI_MakeSphere
from OCP.BRep import BRep_Builder
from OCP.GeomAbs import GeomAbs_CurveType
from OCP.GC import GC_MakeArcOfCircle
from OCP.gp import gp_Ax1, gp_Ax2, gp_Dir, gp_Pnt
from OCP.STEPControl import STEPControl_AsIs, STEPControl_Writer
from OCP.TopAbs import TopAbs_EDGE, TopAbs_FACE, TopAbs_IN
from OCP.TopExp import TopExp_Explorer
from OCP.TopoDS import TopoDS, TopoDS_Compound


def ball(r, x=0.0):
    return BRepPrimAPI_MakeSphere(gp_Ax2(gp_Pnt(x, 0, 0), gp_Dir(0, 0, 1)), r).Shape()


def box(a, b):
    return BRepPrimAPI_MakeBox(gp_Pnt(*a), gp_Pnt(*b)).Shape()


def boss_and_knob():
    """A plate with a boss whose foot is rounded, and a ball on a neck at its side."""
    up = lambda x, z: gp_Ax2(gp_Pnt(x, 0, z), gp_Dir(0, 0, 1))
    s = BRepAlgoAPI_Fuse(box((-30, -15, 0), (30, 15, 6)), BRepPrimAPI_MakeCylinder(up(-15, 6), 6, 10).Shape()).Shape()
    f = BRepFilletAPI_MakeFillet(s)
    e = TopExp_Explorer(s, TopAbs_EDGE)
    while e.More():
        c = BRepAdaptor_Curve(TopoDS.Edge_s(e.Current()))
        if c.GetType() == GeomAbs_CurveType.GeomAbs_Circle and abs(c.Circle().Location().Z() - 6) < 1e-9:
            f.Add(2.0, TopoDS.Edge_s(e.Current()))
            break
        e.Next()
    neck = BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(20, 0, 3), gp_Dir(1, 0, 0)), 2, 18).Shape()
    s = BRepAlgoAPI_Fuse(f.Shape(), neck).Shape()
    return BRepAlgoAPI_Fuse(s, BRepPrimAPI_MakeSphere(up(42, 3), 6).Shape()).Shape()


def knife():
    """A rod whose end is hollowed by a ball that touches its rim."""
    rod = BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(0, 0, 0), gp_Dir(1, 0, 0)), 8, 8).Shape()
    return BRepAlgoAPI_Cut(rod, ball(8, 8)).Shape()


def weld():
    """A concave bead between a floor and a wall, a third of the way round."""
    q, p = math.sqrt(0.5), lambda x, z: gp_Pnt(x, 0, z)
    w = BRepBuilderAPI_MakeWire(BRepBuilderAPI_MakeEdge(p(5, 0), p(9, 0)).Edge())
    arc = GC_MakeArcOfCircle(p(9, 0), p(9 - 4 * q, 4 - 4 * q), p(5, 4)).Value()
    w.Add(BRepBuilderAPI_MakeEdge(arc).Edge())
    w.Add(BRepBuilderAPI_MakeEdge(p(5, 4), p(5, 0)).Edge())
    f = BRepBuilderAPI_MakeFace(w.Wire(), True).Face()
    return BRepPrimAPI_MakeRevol(f, gp_Ax1(gp_Pnt(0, 0, 0), gp_Dir(0, 0, 1)), 2.0).Shape()


PARTS = {
    "ball_cap": BRepAlgoAPI_Common(ball(10), box((6, -20, -20), (20, 20, 20))).Shape(),
    "ball_half": BRepAlgoAPI_Cut(ball(10), box((-20, -20, -20), (0, 20, 20))).Shape(),
    "cavity": BRepAlgoAPI_Cut(
        box((-30,) * 3, (30,) * 3), BRepAlgoAPI_Common(ball(10), box((3, -20, -20), (20, 20, 20))).Shape()
    ).Shape(),
    "knob": BRepAlgoAPI_Fuse(
        BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(0, 0, 0), gp_Dir(1, 0, 0)), 3, 20).Shape(), ball(8, 26)
    ).Shape(),
    "weld_bead": weld(),
    "boss_and_knob": boss_and_knob(),
    "knife": knife(),
}


def skin(shape):
    out, b, e = TopoDS_Compound(), BRep_Builder(), TopExp_Explorer(shape, TopAbs_FACE)
    b.MakeCompound(out)
    while e.More():
        b.Add(out, e.Current())
        e.Next()
    return out


def points(shape):
    rnd, faces, out = random.Random(4), skin(shape), []
    reach = 34.5
    while len(out) < 40:
        q = [round(rnd.uniform(-reach, reach), 6) for _ in range(3)]
        d = BRepExtrema_DistShapeShape(BRepBuilderAPI_MakeVertex(gp_Pnt(*q)).Vertex(), faces).Value()
        inside = BRepClass3d_SolidClassifier(shape, gp_Pnt(*q), 1e-9).State() == TopAbs_IN
        # As many inside as outside, and none near the skin.
        if d > 0.05 and sum((p[3] < 0) == inside for p in out) < (20 if d < 5 else 5):
            out.append(q + [round(-d if inside else d, 7)])
    return out


def main():
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).resolve().parent
    for name, shape in PARTS.items():
        w = STEPControl_Writer()
        w.Transfer(shape, STEPControl_AsIs)
        w.Write(str(out / f"{name}.stp"))
    text = json.dumps({n: points(s) for n, s in PARTS.items()}, indent=None)
    (out / "values.json").write_text(text.replace("], [", "],\n[") + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
