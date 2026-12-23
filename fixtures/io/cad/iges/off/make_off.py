"""Parts whose edges lie off their faces, written by an independent program (OCCT) as STEP and IGES.

    python make_off.py .

Every edge keeps its ends and gets a curve in space that is moved by up to `d` mm in the middle, in a
random direction. The trimming curves in the parameter planes stay where they were.
"""
import json
import math
import random
import sys

from OCP.BRep import BRep_Builder, BRep_Tool
from OCP.BRepAdaptor import BRepAdaptor_Curve, BRepAdaptor_Surface
from OCP.BRepAlgoAPI import BRepAlgoAPI_Cut
from OCP.BRepBndLib import BRepBndLib
from OCP.BRepBuilderAPI import BRepBuilderAPI_Copy, BRepBuilderAPI_MakeEdge, BRepBuilderAPI_MakeVertex, BRepBuilderAPI_MakeWire
from OCP.BRepClass3d import BRepClass3d_SolidClassifier
from OCP.BRepExtrema import BRepExtrema_DistShapeShape
from OCP.BRepMesh import BRepMesh_IncrementalMesh
from OCP.BRepOffsetAPI import BRepOffsetAPI_ThruSections
from OCP.BRepPrimAPI import BRepPrimAPI_MakeBox, BRepPrimAPI_MakeCylinder
from OCP.Bnd import Bnd_Box
from OCP.Geom import Geom_TrimmedCurve
from OCP.GeomAPI import GeomAPI_Interpolate
from OCP.GeomConvert import GeomConvert
from OCP.IGESControl import IGESControl_Writer
from OCP.STEPControl import STEPControl_AsIs, STEPControl_Writer
from OCP.TColgp import TColgp_HArray1OfPnt
from OCP.TopAbs import TopAbs_EDGE, TopAbs_FACE, TopAbs_IN, TopAbs_REVERSED, TopAbs_VERTEX
from OCP.TopExp import TopExp, TopExp_Explorer
from OCP.TopLoc import TopLoc_Location
from OCP.TopTools import TopTools_IndexedMapOfShape
from OCP.TopoDS import TopoDS, TopoDS_Compound
from OCP.gp import gp_Ax2, gp_Dir, gp_Pnt, gp_Vec

OUT = sys.argv[1]
# mm: digits of a file, a coarse writer, and as far as the reader promises.
WRITE = {1e-6: ("stp", "faces"), 1e-2: ("stp", "brep"), 1e-1: ("stp", "faces", "brep")}


def each(shape, kind):
    e = TopExp_Explorer(shape, kind)
    while e.More():
        yield e.Current()
        e.Next()


def spline(points, closed=False):
    a = TColgp_HArray1OfPnt(1, len(points))
    for i, q in enumerate(points):
        a.SetValue(i + 1, gp_Pnt(*q))
    i = GeomAPI_Interpolate(a, closed, 1e-9)
    i.Perform()
    return i.Curve()


def edge(*a):
    return BRepBuilderAPI_MakeEdge(*a).Edge()


def drill(shape, r, at, way):
    return BRepAlgoAPI_Cut(shape, BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(*at), gp_Dir(*way)), r, 40.0).Shape()).Shape()


def plate():
    return drill(BRepPrimAPI_MakeBox(40.0, 30.0, 8.0).Shape(), 6.0, (15, 15, -10), (0, 0.2, 1))


def sheet():
    t = BRepOffsetAPI_ThruSections(True, False, 1e-6)
    for k in range(6):
        top = [(float(x), 8.0 * k, 2 * math.sin(x / 6 + k)) for x in range(0, 41, 5)]
        low = [(x, y, z - 3) for x, y, z in top]
        w = BRepBuilderAPI_MakeWire(edge(spline(top)))
        w.Add(edge(gp_Pnt(*top[-1]), gp_Pnt(*low[-1])))
        w.Add(edge(spline(low)))
        w.Add(edge(gp_Pnt(*top[0]), gp_Pnt(*low[0])))
        t.AddWire(w.Wire())
    t.Build()
    return drill(t.Shape(), 4.0, (20, 20, -20), (0, 0, 1))


def blade():
    t = BRepOffsetAPI_ThruSections(True, False, 1e-6)
    # Else the start of each section is moved, and the skin crosses itself.
    t.CheckCompatibility(False)
    for k in range(5):
        chord, turn, thick = 20 - 2 * k, 0.25 * k, 1.6 - 0.2 * k
        p = []
        for i in range(24):
            s = 2 * math.pi * i / 24
            x = chord * 0.5 * math.cos(s)
            y = thick * math.sin(s) * (1 + 0.35 * math.cos(s)) + 0.08 * chord * math.sin(s / 2) ** 2
            p.append((x * math.cos(turn) - y * math.sin(turn), x * math.sin(turn) + y * math.cos(turn), 6.0 * k))
        t.AddWire(BRepBuilderAPI_MakeWire(edge(spline(p, True))).Wire())
    t.Build()
    return t.Shape()


def moved(shape, d, seed=1):
    """`shape` with the curves of its edges moved by up to `d`."""
    shape = BRepBuilderAPI_Copy(shape, True, False).Shape()
    random.seed(seed)
    b = BRep_Builder()
    edges = TopTools_IndexedMapOfShape()
    TopExp.MapShapes_s(shape, TopAbs_EDGE, edges)
    for i in range(1, edges.Extent() + 1):
        e = TopoDS.Edge_s(edges.FindKey(i))
        if BRep_Tool.Degenerated_s(e):
            continue
        a = BRepAdaptor_Curve(e)
        f, g = a.FirstParameter(), a.LastParameter()
        c = GeomConvert.CurveToBSplineCurve_s(Geom_TrimmedCurve(BRep_Tool.Curve_s(e, f, g), f, g))
        if c.IsPeriodic():
            c.SetNotPeriodic()
        while c.NbPoles() < 6:
            if c.Degree() < 5:
                c.IncreaseDegree(c.Degree() + 1)
            else:
                c.InsertKnot((c.FirstParameter() + c.LastParameter()) / 2)
        n, v = c.NbPoles(), [random.gauss(0, 1) for _ in range(3)]
        for k in range(2, n):
            q, w = c.Pole(k), math.sin(math.pi * (k - 1) / (n - 1)) * d / math.hypot(*v)
            c.SetPole(k, gp_Pnt(q.X() + v[0] * w, q.Y() + v[1] * w, q.Z() + v[2] * w))
        b.UpdateEdge(e, c, TopLoc_Location(), max(2 * d, 1e-7))
        b.Range(e, f, g, False)
        for x in each(e, TopAbs_VERTEX):
            b.UpdateVertex(TopoDS.Vertex_s(x), max(2 * d, 1e-7))
    return shape


def distance(shape, p):
    d = BRepExtrema_DistShapeShape(BRepBuilderAPI_MakeVertex(gp_Pnt(*p)).Vertex(), shape)
    return d.Value()


def points(shape):
    """Points 0.1 mm outside in the middle of triangles, with their distance from the skin and from the edges."""
    skin, wires, b, out = TopoDS_Compound(), TopoDS_Compound(), BRep_Builder(), []
    b.MakeCompound(skin)
    b.MakeCompound(wires)
    for f in each(shape, TopAbs_FACE):
        b.Add(skin, f)
    for e in each(shape, TopAbs_EDGE):
        if not BRep_Tool.Degenerated_s(TopoDS.Edge_s(e)):
            b.Add(wires, e)
    BRepMesh_IncrementalMesh(shape, 0.3, False, 0.4)
    for f in each(shape, TopAbs_FACE):
        f = TopoDS.Face_s(f)
        t, a = BRep_Tool.Triangulation_s(f, TopLoc_Location()), BRepAdaptor_Surface(f)
        side = -1 if f.Orientation() == TopAbs_REVERSED else 1
        n = t.NbTriangles()
        for k in range(1, n + 1, max(1, n // 15)):
            uv = [t.UVNode(j) for j in t.Triangle(k).Get()]
            p, x, y = gp_Pnt(), gp_Vec(), gp_Vec()
            a.D1(sum(q.X() for q in uv) / 3, sum(q.Y() for q in uv) / 3, p, x, y)
            m = x.Crossed(y)
            if m.Magnitude() < 1e-9:
                continue
            m.Normalize()
            q = [c + side * 0.1 * e for c, e in zip((p.X(), p.Y(), p.Z()), (m.X(), m.Y(), m.Z()))]
            q = [round(c, 9) for c in q]
            # On a narrow part the point can be in the material behind.
            inside = BRepClass3d_SolidClassifier(shape, gp_Pnt(*q), 1e-7).State() == TopAbs_IN
            out.append(q + [round(distance(skin, q) * (-1 if inside else 1), 7), round(distance(wires, q), 4)])
    return out


def step(shape, path):
    w = STEPControl_Writer()
    w.Transfer(shape, STEPControl_AsIs)
    w.Write(path)


# Two more ways to move the edges of the blade: with the first the trimming curve of an edge jumped, with
# the second a bound ran beside the end of the tube.
step(moved(blade(), 0.03, 16), f"{OUT}/blade__0.03__seed16.stp")
step(moved(blade(), 0.1, 9), f"{OUT}/blade__0.1__seed9.stp")
truth = {}
for name, make in dict(plate=plate, sheet=sheet, blade=blade).items():
    shape = make()
    box = Bnd_Box()
    BRepBndLib.AddOptimal_s(shape, box, False, False)
    lo, hi = box.CornerMin(), box.CornerMax()
    truth[name] = {
        "faces": len(list(each(shape, TopAbs_FACE))),
        "size_mm": [round(hi.X() - lo.X(), 4), round(hi.Y() - lo.Y(), 4), round(hi.Z() - lo.Z(), 4)],
        "points": points(shape),
    }
    for d, kinds in WRITE.items():
        m = moved(shape, d)
        for kind in kinds:
            path = f"{OUT}/{name}__{d:g}__{kind}"
            if kind == "stp":
                step(m, f"{path}.stp")
            else:
                w = IGESControl_Writer("MM", 1 if kind == "brep" else 0)
                w.AddShape(m)
                w.ComputeModel()
                w.Write(f"{path}.igs")
with open(f"{OUT}/truth.json", "w") as f:
    f.write(json.dumps(truth, separators=(",", ":"), sort_keys=True).replace("],[", "],\n["))
    f.write("\n")
