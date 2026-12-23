#!/usr/bin/env python3
# SPDX-License-Identifier: CC-BY-4.0
"""Bodies with faces on closed surfaces for GEO.CAD.TOPO.TRIM and GEO.CAD.TOPO.VALID (CC-BY-4.0).

Own shapes: balls, tori, cylinders and cones cut by planes, boxes and cylinders. An independent
program (Open CASCADE, through the Python package `cadquery-ocp`; a tool, never linked) cuts them and
measures area and volume; this script writes its topology as a body script of the tests, in metres.
No reader of this repository has a part in it.

    python3 make_side_fixtures.py            writes sides.json, slim.json and rounds.json
    python3 make_side_fixtures.py --check    looks at the files without Open CASCADE

slim.json has rings and slices of balls, rounds.json parts with rounded edges and with holes and slots that
touch each other. The files are not rebuilt in CI: the digits of the curves are those of the version of Open CASCADE.
"""
import json
import math
import sys
from itertools import chain
from pathlib import Path

HERE = Path(__file__).resolve().parent
MM = 1000.0


def shapes():
    from OCP.BRepAlgoAPI import BRepAlgoAPI_Common, BRepAlgoAPI_Cut
    from OCP.BRepPrimAPI import (BRepPrimAPI_MakeBox, BRepPrimAPI_MakeCone, BRepPrimAPI_MakeCylinder,
                                 BRepPrimAPI_MakeSphere, BRepPrimAPI_MakeTorus)
    from OCP.gp import gp_Ax2, gp_Dir, gp_Pnt

    def ax(z=(0, 0, 1), x=(1, 0, 0), p=(0, 0, 0)):
        return gp_Ax2(gp_Pnt(*p), gp_Dir(*z), gp_Dir(*x))

    def cyl(r, h, p, z):
        return BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(*p), gp_Dir(*z)), r, h).Shape()

    def box(a, b):
        return BRepPrimAPI_MakeBox(gp_Pnt(*a), gp_Pnt(*b)).Shape()

    def cut(a, *tools):
        for t in tools:
            a = BRepAlgoAPI_Cut(a, t).Shape()
        return a

    def common(a, b):
        return BRepAlgoAPI_Common(a, b).Shape()

    axes = {"z": ax(), "x": ax((1, 0, 0), (0, 1, 0)), "s": ax((1, 2, 3), (3, 0, -1))}
    holes = [cyl(4, 60, (-8, -6, -30), (0, 0, 1)), cyl(3, 60, (-30, 5, 6), (1, 0, 0)), cyl(2, 60, (9, -30, -7), (0, 1, 0))]

    def ball(a):
        return BRepPrimAPI_MakeSphere(axes[a], 20.0).Shape()

    def wedge(a, deg):
        return BRepPrimAPI_MakeSphere(axes[a], 20.0, math.radians(deg)).Shape()

    def torus(a, *deg):
        return BRepPrimAPI_MakeTorus(axes[a], 20.0, 6.0, *(math.radians(d) for d in deg)).Shape()

    octant = box((0, 0, 0), (30, 30, 30))
    cone = BRepPrimAPI_MakeCone(axes["z"], 20.0, 0.0, 40.0).Shape()
    rod = BRepPrimAPI_MakeCylinder(axes["z"], 10.0, 40.0).Shape()
    cross = [cyl(3, 60, (-30, 0, 10), (1, 0, 0)), cyl(2, 60, (0, -30, 20), (0, 1, 0))]
    yield "ball_10_across", common(ball("z"), box((-30, -30, -30), (30, 30, -16)))
    yield "ball_95_across", common(ball("z"), box((-30, -30, -30), (30, 30, 18)))
    yield "ball_60_along", common(ball("x"), box((-30, -30, -30), (30, 30, 4)))
    yield "ball_75_askew", common(ball("s"), box((-30, -30, -30), (30, 30, 10)))
    for deg in (90, 180, 190, 270, 342):
        yield f"ball_wedge_{deg}", wedge("z", deg)
    yield "ball_wedge_270_askew", wedge("s", 270)
    for a in "zxs":
        yield f"ball_less_octant_{a}", cut(ball(a), octant)
    yield "ball_pole_box", cut(ball("z"), box((-4, -5, 10), (6, 5, 30)))
    yield "ball_1_hole", cut(ball("z"), holes[0])
    yield "ball_3_holes", cut(ball("z"), *holes)
    yield "ball_less_octant_2_holes", cut(ball("s"), octant, *holes[:2])
    yield "ball_hole_through_poles", cut(ball("z"), cyl(6, 60, (0, 0, -30), (0, 0, 1)))
    yield "ball_hole_beside_pole", cut(ball("z"), cyl(6, 60, (6, 0, 0), (0, 0, 1)))
    for deg in (40, 170, 350):
        yield f"torus_{deg}", torus("z", deg)
    yield "torus_hole", cut(torus("z"), cyl(2, 60, (-20, 0, -30), (0, 0, 1)))
    yield "torus_most_across", common(torus("z"), box((-40, -40, -9), (40, 40, 5)))
    yield "torus_inner_band", common(torus("z"), cyl(15, 60, (0, 0, -30), (0, 0, 1)))
    yield "torus_outer_band", cut(torus("z"), cyl(15, 60, (0, 0, -30), (0, 0, 1)))
    yield "torus_less_quarter", cut(torus("z"), box((0, 0, -9), (40, 40, 9)))
    yield "torus_askew_less_quarter", cut(torus("s"), box((0, 0, -9), (40, 40, 9)))
    yield "torus_askew_less_half", cut(torus("s"), box((0, -40, -9), (40, 40, 9)))
    yield "cone_2_holes", cut(cone, *cross)
    yield "cone_less_tip", cut(cone, box((0, 0, 20), (30, 30, 60)))
    yield "rod_2_holes", cut(rod, *cross)
    yield "rod_less_corner", cut(rod, box((0, 0, 20), (30, 30, 60)))


def tori():
    """The seven tori of tools/real-parts/tori, which someone else made: read from their STEP files."""
    from OCP.STEPControl import STEPControl_Reader

    for path in sorted((HERE / "../../../../tools/real-parts/tori").resolve().glob("*.stp")):
        r = STEPControl_Reader()
        r.ReadFile(str(path))
        r.TransferRoots()
        yield f"tori_{path.stem}", r.OneShape()


def script(shape):
    """The topology of a solid as a body script; ends of zero length (poles, an apex) are left out."""
    from OCP.BRep import BRep_Tool
    from OCP.BRepAdaptor import BRepAdaptor_Curve, BRepAdaptor_Surface
    from OCP.BRepTools import BRepTools, BRepTools_WireExplorer
    from OCP.GeomAbs import GeomAbs_CurveType as C, GeomAbs_SurfaceType as S
    from OCP.TopAbs import (TopAbs_EDGE, TopAbs_FACE, TopAbs_FORWARD, TopAbs_REVERSED, TopAbs_SOLID, TopAbs_VERTEX,
                            TopAbs_WIRE)
    from OCP.TopExp import TopExp, TopExp_Explorer
    from OCP.TopoDS import TopoDS
    from OCP.TopTools import TopTools_IndexedMapOfShape

    def point(p):
        return [p.X() / MM, p.Y() / MM, p.Z() / MM]

    def vector(d):
        return [d.X(), d.Y(), d.Z()]

    def left(ax2):
        """Whether the frame is left-handed, as the mirrored patches of a rounded part have it."""
        x, y, z = (vector(d) for d in (ax2.XDirection(), ax2.YDirection(), ax2.Direction()))
        turn = [x[1] * y[2] - x[2] * y[1], x[2] * y[0] - x[0] * y[2], x[0] * y[1] - x[1] * y[0]]
        return sum(a * b for a, b in zip(turn, z)) < 0

    def frame(ax2, turned=False):
        assert left(ax2) == turned, "left-handed frame"
        z = vector(ax2.Direction())
        return {"origin": point(ax2.Location()), "axis": [-c for c in z] if turned else z,
                "ref_dir": vector(ax2.XDirection())}

    def curve(edge):
        a = BRepAdaptor_Curve(edge)
        lo, hi, kind = a.FirstParameter(), a.LastParameter(), a.GetType()
        if kind == C.GeomAbs_Line:
            d = vector(a.Line().Direction())
            k = min(range(3), key=lambda i: abs(d[i]))
            e = [float(i == k) for i in range(3)]
            z = [d[1] * e[2] - d[2] * e[1], d[2] * e[0] - d[0] * e[2], d[0] * e[1] - d[1] * e[0]]
            n = math.sqrt(sum(c * c for c in z))
            origin = point(a.Line().Location())
            return [lo / MM, hi / MM], {"type": "line", "origin": origin, "axis": [c / n for c in z], "ref_dir": d}
        if kind == C.GeomAbs_Circle:
            c = a.Circle()
            return [lo, hi], {"type": "circle", **frame(c.Position()), "radius": c.Radius() / MM}
        if kind == C.GeomAbs_Ellipse:
            c = a.Ellipse()
            return [lo, hi], {"type": "ellipse", **frame(c.Position()), "semi_axis_1": c.MajorRadius() / MM,
                              "semi_axis_2": c.MinorRadius() / MM}
        b = a.BSpline()
        if b.IsPeriodic():
            b.SetNotPeriodic()
        knots = [b.Knot(i) for i in range(1, b.NbKnots() + 1) for _ in range(b.Multiplicity(i))]
        weights = [b.Weight(i) for i in range(1, b.NbPoles() + 1)] if b.IsRational() else None
        return [lo, hi], {"type": "nurbs", "degree": b.Degree(), "knots": knots, "weights": weights, "periodic": False,
                          "ctrl": [point(b.Pole(i)) for i in range(1, b.NbPoles() + 1)]}

    def surface(face):
        """The surface, and whether its own normal is the other one than in Open CASCADE."""
        a = BRepAdaptor_Surface(face, False)
        kind = a.GetType()
        at = {S.GeomAbs_Plane: a.Plane, S.GeomAbs_Cylinder: a.Cylinder, S.GeomAbs_Cone: a.Cone,
              S.GeomAbs_Sphere: a.Sphere, S.GeomAbs_Torus: a.Torus}[kind]()
        turned = left(at.Position())
        assert not (turned and kind == S.GeomAbs_Cone), "left-handed cone"
        out = frame(at.Position(), turned)
        if kind == S.GeomAbs_Plane:
            # X x Y either way.
            return {"type": "plane", **out}, False
        if kind == S.GeomAbs_Cylinder:
            return {"type": "cylinder", **out, "radius": at.Radius() / MM}, turned
        if kind == S.GeomAbs_Sphere:
            return {"type": "sphere", **out, "radius": at.Radius() / MM}, turned
        if kind == S.GeomAbs_Torus:
            radii = {"major_radius": at.MajorRadius() / MM, "minor_radius": at.MinorRadius() / MM}
            return {"type": "torus", **out, **radii}, turned
        angle, radius = at.SemiAngle(), at.RefRadius()
        if angle < 0:
            # The same cone with its axis turned: the half angle positive, the normal the same.
            out = {"origin": out["origin"], "axis": [-c for c in out["axis"]], "ref_dir": out["ref_dir"]}
            angle = -angle
        return {"type": "cone", **out, "radius": radius / MM, "half_angle": angle}, False

    def all_of(kind, of):
        e = TopExp_Explorer(of, kind)
        while e.More():
            yield e.Current()
            e.Next()

    solid, = all_of(TopAbs_SOLID, shape)
    vertices, edges = TopTools_IndexedMapOfShape(), TopTools_IndexedMapOfShape()
    TopExp.MapShapes_s(solid, TopAbs_VERTEX, vertices)
    out = {"body_id": "51de" * 8, "vertices": [], "edges": [], "coedges": [], "loops": [], "faces": [], "shells": []}
    for i in range(1, vertices.Extent() + 1):
        out["vertices"].append({"point": point(BRep_Tool.Pnt_s(TopoDS.Vertex_s(vertices.FindKey(i))))})
    number = {}
    for face in all_of(TopAbs_FACE, solid):
        face = TopoDS.Face_s(face)
        plain, looks = TopoDS.Face_s(face.Oriented(TopAbs_FORWARD)), face.Orientation() == TopAbs_REVERSED
        outer, loops = BRepTools.OuterWire_s(plain), []
        surf, turned = surface(plain)
        # A cone whose axis was turned keeps its normal, so its sense stays too.
        for wire in all_of(TopAbs_WIRE, plain):
            uses, walk = [], BRepTools_WireExplorer(TopoDS.Wire_s(wire), plain)
            while walk.More():
                edge = TopoDS.Edge_s(walk.Current())
                walk.Next()
                if BRep_Tool.Degenerated_s(edge):
                    continue
                k = edges.Add(edge)
                if k not in number:
                    number[k] = len(out["edges"])
                    ends = [vertices.FindIndex(v) - 1 for v in (TopExp.FirstVertex_s(edge), TopExp.LastVertex_s(edge))]
                    rng, geometry = curve(TopoDS.Edge_s(edge.Oriented(TopAbs_FORWARD)))
                    out["edges"].append({"start": ends[0], "end": ends[1], "range": rng, "curve": geometry})
                uses.append((number[k], edge.Orientation() == TopAbs_FORWARD))
            if looks:
                uses = [(e, not f) for e, f in reversed(uses)]
            first = len(out["coedges"])
            out["coedges"] += [{"edge": e, "sense": "same" if f else "reversed", "pcurve": None} for e, f in uses]
            if uses:
                loops.append(len(out["loops"]))
                out["loops"].append({"coedges": list(range(first, first + len(uses))), "outer": wire.IsSame(outer)})
        out["faces"].append({"surface": surf, "sense": "reversed" if looks != turned else "same", "loops": loops})
    out["shells"].append({"faces": list(range(len(out["faces"]))), "closed": True})
    return out


def slim():
    """Rings cut askew from a tube, slices of a ball, and a plate of 10 nm."""
    from OCP.BRepAlgoAPI import BRepAlgoAPI_Common, BRepAlgoAPI_Cut
    from OCP.BRepPrimAPI import BRepPrimAPI_MakeBox, BRepPrimAPI_MakeCylinder, BRepPrimAPI_MakeSphere
    from OCP.gp import gp_Ax2, gp_Dir, gp_Pnt

    def cylinder(r):
        return BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(0, 0, -200), gp_Dir(0, 0, 1)), r, 400).Shape()

    for r, wall, width, tilt, turn in ((33, 0.5, 0.3, 45, 90), (33, 0.5, 0.3, 45, 270), (33, 0.05, 0.3, 45, 30),
                                       (15, 0.1, 1, 30, 60), (10, 0.05, 0.3, 20, 0)):
        a, b = math.radians(tilt), math.radians(turn)
        d = (math.sin(a) * math.cos(b), math.sin(a) * math.sin(b), math.cos(a))
        lower = gp_Pnt(*(-width / 2 * x for x in d))
        disc = BRepPrimAPI_MakeCylinder(gp_Ax2(lower, gp_Dir(*d)), 300, width).Shape()
        tube = BRepAlgoAPI_Cut(cylinder(r), cylinder(r - wall)).Shape()
        yield f"ring_{r}_{wall}_{width}_{tilt}_{turn}", BRepAlgoAPI_Common(tube, disc).Shape()
    for width in (0.01, 0.05):
        ball = BRepPrimAPI_MakeSphere(20.0).Shape()
        slab = BRepPrimAPI_MakeBox(gp_Pnt(0, 0, -30), gp_Pnt(30, width, 30)).Shape()
        yield f"slice_{width}", BRepAlgoAPI_Common(ball, slab).Shape()
    yield "foil", BRepPrimAPI_MakeBox(gp_Pnt(0, 0, 0), gp_Pnt(20, 20, 0.00001)).Shape()


def rounds():
    """A box with rounded edges, bosses with a rounded foot, a knife edge, a ball with a bore that touches its seam."""
    from OCP.BRepAdaptor import BRepAdaptor_Curve
    from OCP.BRepAlgoAPI import BRepAlgoAPI_Cut, BRepAlgoAPI_Fuse
    from OCP.BRepBuilderAPI import BRepBuilderAPI_MakeEdge, BRepBuilderAPI_MakeFace, BRepBuilderAPI_MakeWire
    from OCP.BRepFilletAPI import BRepFilletAPI_MakeFillet
    from OCP.BRepPrimAPI import (BRepPrimAPI_MakeBox, BRepPrimAPI_MakeCylinder, BRepPrimAPI_MakeRevol,
                                 BRepPrimAPI_MakeSphere)
    from OCP.GC import GC_MakeArcOfCircle
    from OCP.GeomAbs import GeomAbs_Circle
    from OCP.gp import gp_Ax1, gp_Ax2, gp_Dir, gp_Pnt
    from OCP.TopAbs import TopAbs_EDGE
    from OCP.TopExp import TopExp
    from OCP.TopoDS import TopoDS
    from OCP.TopTools import TopTools_IndexedMapOfShape

    def box(a, b):
        return BRepPrimAPI_MakeBox(gp_Pnt(*a), gp_Pnt(*b)).Shape()

    def cylinder(r, h, p):
        return BRepPrimAPI_MakeCylinder(gp_Ax2(gp_Pnt(*p), gp_Dir(0, 0, 1)), r, h).Shape()

    def rounded(shape, r, circles):
        edges, make = TopTools_IndexedMapOfShape(), BRepFilletAPI_MakeFillet(shape)
        TopExp.MapShapes_s(shape, TopAbs_EDGE, edges)
        for i in range(1, edges.Extent() + 1):
            edge = TopoDS.Edge_s(edges.FindKey(i))
            if not circles or BRepAdaptor_Curve(edge).GetType() == GeomAbs_Circle:
                make.Add(r, edge)
        return make.Shape()

    yield "box", rounded(box((0, 0, 0), (30, 20, 10)), 2, False)
    boss = rounded(BRepAlgoAPI_Fuse(box((-20, -20, 0), (20, 20, 8)), cylinder(8, 20, (0, 0, 0))).Shape(), 1.5, True)
    yield "boss", boss
    yield "boss_cut", BRepAlgoAPI_Cut(boss, box((0, 0, -1), (90, 90, 30))).Shape()
    # A hole whose rounded mouth runs out to nothing on the lower side: a true knife edge.
    wire = BRepBuilderAPI_MakeWire()
    corners = [gp_Pnt(6, 0, 0), gp_Pnt(20, 0, 0), gp_Pnt(20, 0, 8), gp_Pnt(8, 0, 8), gp_Pnt(8, 0, 2)]
    for a, b in zip(corners, corners[1:]):
        wire.Add(BRepBuilderAPI_MakeEdge(a, b).Edge())
    middle = gp_Pnt(6 + math.sqrt(2), 0, 2 - math.sqrt(2))
    wire.Add(BRepBuilderAPI_MakeEdge(GC_MakeArcOfCircle(corners[-1], middle, corners[0]).Value()).Edge())
    profile = BRepBuilderAPI_MakeFace(wire.Wire()).Face()
    yield "knife", BRepPrimAPI_MakeRevol(profile, gp_Ax1(gp_Pnt(0, 0, 0), gp_Dir(0, 0, 1))).Shape()
    ball = BRepPrimAPI_MakeSphere(20.0).Shape()
    yield "bore_beside_seam", BRepAlgoAPI_Cut(ball, cylinder(4, 60, (8, 4, -30))).Shape()


def build(shapes):
    from OCP.BRepCheck import BRepCheck_Analyzer
    from OCP.BRepGProp import BRepGProp
    from OCP.GProp import GProp_GProps

    bodies = []
    for name, shape in shapes:
        assert BRepCheck_Analyzer(shape).IsValid(), name
        volume, area = GProp_GProps(), GProp_GProps()
        BRepGProp.VolumeProperties_s(shape, volume, 1e-9)
        BRepGProp.SurfaceProperties_s(shape, area, 1e-9)
        bodies.append({"name": name, "area_m2": area.Mass() / MM**2, "volume_m3": volume.Mass() / MM**3,
                       "script": script(shape)})
    head = {"description": "own shapes cut by Open CASCADE, with its areas and volumes; see make_side_fixtures.py",
            "license": "CC-BY-4.0"}
    lines = ",\n".join(json.dumps(b, separators=(",", ":")) for b in bodies)
    return json.dumps(head)[:-1] + ', "bodies": [\n' + lines + "\n]}\n"


def main():
    files = {"sides.json": lambda: chain(shapes(), tori()), "slim.json": slim, "rounds.json": rounds}
    for name, make in files.items():
        path = HERE / name
        if "--check" in sys.argv[1:]:
            for b in json.loads(path.read_text(encoding="utf-8"))["bodies"]:
                s = b["script"]
                uses = [c["edge"] for c in s["coedges"]]
                assert sorted(uses) == sorted(list(range(len(s["edges"]))) * 2), b["name"]
                assert b["volume_m3"] > 0 and b["area_m2"] > 0, b["name"]
        else:
            path.write_text(build(make()), encoding="utf-8", newline="\n")
    print("ok" if "--check" in sys.argv[1:] else "written")
    return 0


if __name__ == "__main__":
    sys.exit(main())
