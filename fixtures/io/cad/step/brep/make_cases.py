#!/usr/bin/env python3
"""Fixture generator for spec node IO.CAD.STEP.BREP (Metrology Maven).

CC-BY-4.0 project data. Every fixture is invented geometry written by this script (D-038): no
exporter output, no third-party STEP file or dataset, no standards text.

Lengths in the files are millimetres. The expected counts, names, entity numbers and gaps are
written by hand in crates/fid-io-step/tests/brep.rs from the shapes described here.

Run (stdlib only, Python 3.8+):
  python fixtures/io/cad/step/brep/make_cases.py           # rewrite the fixtures
  python fixtures/io/cad/step/brep/make_cases.py --check   # fail if any file is stale
"""

import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCHEMA = "AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF { 1 0 10303 442 1 1 4 }"
CONTEXT = 9005
UNITS = """#9001=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));
#9002=(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.));
#9003=(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT());
#9004=UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-05),#9001,'distance_accuracy_value','synthetic');
#9005=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#9004))GLOBAL_UNIT_ASSIGNED_CONTEXT((#9001,#9002,#9003))REPRESENTATION_CONTEXT('ctx','3D'));"""


def num(x):
    s = repr(float(x))
    if "e" in s:
        m, e = s.split("e")
        return (m if "." in m else m + ".") + "E" + e
    return s[:-1] if s.endswith(".0") else s


def triple(p):
    return "({})".format(",".join(num(x) for x in p))


def refs(ns):
    return "({})".format(",".join("#{}".format(n) for n in ns))


class Step:
    """Numbers entities from 1 upward and writes them in order."""

    def __init__(self, name, note, first=1):
        self.name, self.note, self.next, self.lines = name, note, first, []
        self.vertices, self.edges = {}, {}

    def add(self, text):
        n = self.next
        self.next += 1
        self.lines.append("#{}={};".format(n, text))
        return n

    def point(self, p):
        return self.add("CARTESIAN_POINT('',{})".format(triple(p)))

    def direction(self, d):
        return self.add("DIRECTION('',{})".format(triple(d)))

    def axis2(self, o, z, x):
        o, z, x = self.point(o), self.direction(z), self.direction(x)
        return self.add("AXIS2_PLACEMENT_3D('',#{},#{},#{})".format(o, z, x))

    def vertex(self, p, name=""):
        p = tuple(float(x) for x in p)
        if p not in self.vertices:
            self.vertices[p] = self.add("VERTEX_POINT('{}',#{})".format(name, self.point(p)))
        return self.vertices[p]

    def line(self, a, b, shift=(0, 0, 0)):
        """A line from a towards b with a vector of the edge's length, moved by shift."""
        d = [q - p for p, q in zip(a, b)]
        length = sum(x * x for x in d) ** 0.5
        o = self.point([p + s for p, s in zip(a, shift)])
        v = self.add("VECTOR('',#{},{})".format(self.direction([x / length for x in d]), num(length)))
        return self.add("LINE('',#{},#{})".format(o, v))

    def edge(self, a, b, shift=(0, 0, 0)):
        """The straight edge between two points, made once; returns (entity, runs a to b)."""
        a, b = tuple(float(x) for x in a), tuple(float(x) for x in b)
        if (b, a) in self.edges:
            return self.edges[(b, a)], False
        if (a, b) not in self.edges:
            va, vb = self.vertex(a), self.vertex(b)
            c = self.line(a, b, shift)
            self.edges[(a, b)] = self.add("EDGE_CURVE('',#{},#{},#{},.T.)".format(va, vb, c))
        return self.edges[(a, b)], True

    def loop(self, uses, name=""):
        o = [self.add("ORIENTED_EDGE('',*,*,#{},{})".format(e, ".T." if f else ".F.")) for e, f in uses]
        return self.add("EDGE_LOOP('{}',{})".format(name, refs(o)))

    def polygon(self, points, name=""):
        return self.loop([self.edge(a, b) for a, b in zip(points, points[1:] + points[:1])], name)

    def face(self, name, surface, loops, same=True):
        """loops: (entity, outer, orientation)."""
        b = [
            self.add("{}('',#{},{})".format("FACE_OUTER_BOUND" if o else "FACE_BOUND", l, ".T." if s else ".F."))
            for l, o, s in loops
        ]
        return self.add("ADVANCED_FACE('{}',{},#{},{})".format(name, refs(b), surface, ".T." if same else ".F."))

    def plane(self, o, z, x):
        return self.add("PLANE('',#{})".format(self.axis2(o, z, x)))

    def planar(self, name, points, z, x, holes=()):
        """A planar face with outward normal z; points run counter-clockwise about z."""
        outer = self.polygon(points)
        return self.face(name, self.plane(points[0], z, x), [(outer, True, True)] + [(h, False, True) for h in holes])

    def text(self, tail):
        return "\n".join(
            [
                "ISO-10303-21;",
                "HEADER;",
                "/* Invented geometry for the STEP reader tests (Metrology Maven), CC-BY-4.0. {} */".format(self.note),
                "FILE_DESCRIPTION(('invented geometry fixture'),'2;1');",
                "FILE_NAME('{}','2026-12-22T00:00:00',('Fixture Author'),('Metrology Maven'),'make_cases.py','fid synthetic generator','');".format(self.name),
                "FILE_SCHEMA(('{}'));".format(SCHEMA),
                "ENDSEC;",
                "DATA;",
            ]
            + self.lines
            + list(tail)
            + [UNITS, "ENDSEC;", "END-ISO-10303-21;", ""]
        )


BOX_FACES = [
    # name, corner selectors counter-clockwise from outside, normal, reference direction
    ("bottom", [(0, 0, 0), (0, 1, 0), (1, 1, 0), (1, 0, 0)], (0, 0, -1), (1, 0, 0)),
    ("top", [(0, 0, 1), (1, 0, 1), (1, 1, 1), (0, 1, 1)], (0, 0, 1), (1, 0, 0)),
    ("front", [(0, 0, 0), (1, 0, 0), (1, 0, 1), (0, 0, 1)], (0, -1, 0), (1, 0, 0)),
    ("back", [(0, 1, 0), (0, 1, 1), (1, 1, 1), (1, 1, 0)], (0, 1, 0), (1, 0, 0)),
    ("left", [(0, 0, 0), (0, 0, 1), (0, 1, 1), (0, 1, 0)], (-1, 0, 0), (0, 1, 0)),
    ("right", [(1, 0, 0), (1, 1, 0), (1, 1, 1), (1, 0, 1)], (1, 0, 0), (0, 1, 0)),
]


def box_faces(s, size, holes=None, skip=()):
    out = []
    for name, corners, z, x in BOX_FACES:
        if name in skip:
            continue
        pts = [tuple(c * d for c, d in zip(k, size)) for k in corners]
        out.append(s.planar(name, pts, z, x, (holes or {}).get(name, ())))
    return out


def solid(s, name, faces):
    shell = s.add("CLOSED_SHELL('',{})".format(refs(faces)))
    return s.add("MANIFOLD_SOLID_BREP('{}',#{})".format(name, shell))


def shape(s, items, name="shape"):
    return s.add("ADVANCED_BREP_SHAPE_REPRESENTATION('{}',{},#{})".format(name, refs(items), CONTEXT))


def cylinder_edges(s, r, zs, at=(0, 0)):
    """Full circles of radius r about the vertical through `at`, one closed edge per height."""
    out = []
    for z in zs:
        v = s.vertex((at[0] + r, at[1], z))
        c = s.add("CIRCLE('',#{},{})".format(s.axis2((at[0], at[1], z), (0, 0, 1), (1, 0, 0)), num(r)))
        out.append(s.add("EDGE_CURVE('',#{},#{},#{},.T.)".format(v, v, c)))
    return out


def cube_ap242():
    s = Step("cube_ap242.stp", "AC-1: a 20 mm cube, 6 named faces; one is red and one lies on a layer.")
    faces = box_faces(s, (20, 20, 20))
    body = solid(s, "cube", faces)
    rgb = s.add("COLOUR_RGB('',1.,0.,0.)")
    fill = s.add("FILL_AREA_STYLE_COLOUR('',#{})".format(rgb))
    fill = s.add("FILL_AREA_STYLE('',(#{}))".format(fill))
    fill = s.add("SURFACE_STYLE_FILL_AREA(#{})".format(fill))
    side = s.add("SURFACE_SIDE_STYLE('',(#{}))".format(fill))
    use = s.add("SURFACE_STYLE_USAGE(.BOTH.,#{})".format(side))
    psa = s.add("PRESENTATION_STYLE_ASSIGNMENT((#{}))".format(use))
    s.add("STYLED_ITEM('',(#{}),#{})".format(psa, faces[1]))
    s.add("PRESENTATION_LAYER_ASSIGNMENT('datums','',(#{}))".format(faces[0]))
    shape(s, [body])
    return s.text([])


def block_with_hole():
    s = Step("block_with_hole.stp", "AC-2: a 40 x 30 x 10 mm block with a 10 mm through hole at (20, 15), its wall one face with two loops.")
    low, high = cylinder_edges(s, 5, (0, 10), (20, 15))
    # Seen from outside the solid the hole's rim runs clockwise.
    holes = {"bottom": [s.loop([(low, True)])], "top": [s.loop([(high, False)])]}
    faces = box_faces(s, (40, 30, 10), holes)
    wall = s.add("CYLINDRICAL_SURFACE('',#{},5.)".format(s.axis2((20, 15, 0), (0, 0, 1), (1, 0, 0))))
    # The solid lies outside the cylinder, so the face runs against the surface normal.
    faces.append(s.face("bore", wall, [(s.loop([(low, False)]), False, True), (s.loop([(high, True)]), False, True)], False))
    shape(s, [solid(s, "block", faces)])
    return s.text([])


def open_loop():
    s = Step("open_loop.stp", "AC-3: two square faces in an open shell; the second one's far edge curve lies 0.5 mm off its vertices.")
    a = s.planar("whole", [(0, 0, 0), (10, 0, 0), (10, 10, 0), (0, 10, 0)], (0, 0, 1), (1, 0, 0))
    s.edge((20, 0, 0), (20, 10, 0), shift=(0.5, 0, 0))
    b = s.planar("gap", [(10, 0, 0), (20, 0, 0), (20, 10, 0), (10, 10, 0)], (0, 0, 1), (1, 0, 0))
    shell = s.add("OPEN_SHELL('',{})".format(refs([a, b])))
    shape(s, [s.add("SHELL_BASED_SURFACE_MODEL('sheet',(#{}))".format(shell))])
    return s.text([])


def skipped_surface():
    s = Step("skipped_surface.stp", "AC-4: the cube with one face on a surface type the reader does not support.")
    faces = box_faces(s, (20, 20, 20), skip=("top",))
    odd = s.add("RECTANGULAR_COMPOSITE_SURFACE('',())")
    pts = [(0, 0, 20), (20, 0, 20), (20, 20, 20), (0, 20, 20)]
    faces.append(s.face("top", odd, [(s.polygon(pts), True, True)]))
    shape(s, [solid(s, "cube", faces)])
    return s.text([])


def box_at(s, o, size, skip=()):
    out = []
    for name, corners, z, x in BOX_FACES:
        if name not in skip:
            pts = [tuple(b + c * d for b, c, d in zip(o, k, size)) for k in corners]
            out.append(s.planar(name, pts, z, x))
    return out


def variants():
    s = Step("variants.stp", "Shapes beyond AC-1..4: a void, an extrusion with pcurves, an unpaired closed shell, split vertices, an edge of three faces.")
    items = []

    # A 20 mm cube with a 10 mm cube cut out of its middle; the void's shell is written with
    # outward normals and used reversed.
    outer = s.add("CLOSED_SHELL('outer',{})".format(refs(box_at(s, (0, 0, 0), (20, 20, 20)))))
    inner = s.add("CLOSED_SHELL('inner',{})".format(refs(box_at(s, (5, 5, 5), (10, 10, 10)))))
    void = s.add("ORIENTED_CLOSED_SHELL('',*,#{},.F.)".format(inner))
    items.append(s.add("BREP_WITH_VOIDS('hollow',#{},(#{}))".format(outer, void)))

    # An arch: a quadratic B-spline (100,0,0) (105,0,10) (110,0,0) extruded 7 mm along y by a
    # vector of 1 mm, so the face lies outside the vector's own length. The far edge runs
    # against its curve; it and one straight edge carry pcurves.
    def arch(y):
        ps = [s.point((100, y, 0)), s.point((105, y, 10)), s.point((110, y, 0))]
        return s.add("B_SPLINE_CURVE_WITH_KNOTS('',2,{},.UNSPECIFIED.,.F.,.F.,(3,3),(0.,1.),.UNSPECIFIED.)".format(refs(ps)))

    near, far = arch(0), arch(7)
    along = s.add("VECTOR('',#{},1.)".format(s.direction((0, 1, 0))))
    surface = s.add("SURFACE_OF_LINEAR_EXTRUSION('',#{},#{})".format(near, along))
    plane2 = s.add("(GEOMETRIC_REPRESENTATION_CONTEXT(2)PARAMETRIC_REPRESENTATION_CONTEXT()REPRESENTATION_CONTEXT('2D SPACE',''))")

    def pcurve(curve, o, d, length):
        o = s.add("CARTESIAN_POINT('',({},{}))".format(num(o[0]), num(o[1])))
        v = s.add("VECTOR('',#{},{})".format(s.add("DIRECTION('',({},{}))".format(num(d[0]), num(d[1]))), num(length)))
        rep = s.add("DEFINITIONAL_REPRESENTATION('',(#{}),#{})".format(s.add("LINE('',#{},#{})".format(o, v)), plane2))
        pc = s.add("PCURVE('',#{},#{})".format(surface, rep))
        return s.add("SURFACE_CURVE('',#{},(#{}),.CURVE_3D.)".format(curve, pc))

    a, b, c, d = (100, 0, 0), (110, 0, 0), (110, 7, 0), (100, 7, 0)
    va, vb, vc, vd = (s.vertex(p) for p in (a, b, c, d))
    low = s.add("EDGE_CURVE('low',#{},#{},#{},.T.)".format(va, vb, near))
    right = s.add("EDGE_CURVE('right',#{},#{},#{},.T.)".format(vb, vc, pcurve(s.line(b, c), (1, 0), (0, 1), 7)))
    high = s.add("EDGE_CURVE('high',#{},#{},#{},.F.)".format(vc, vd, pcurve(far, (0, 7), (1, 0), 1)))
    left = s.add("EDGE_CURVE('left',#{},#{},#{},.T.)".format(vd, va, s.line(d, a)))
    # The surface normal points up; the loop runs anticlockwise seen from above.
    face = s.face("arch", surface, [(s.loop([(low, True), (right, True), (high, True), (left, True)]), True, True)])
    s.add("OPEN_SHELL('free',(#{}))".format(face))

    # A cube without its lid, declared closed.
    items.append(solid(s, "lidless", box_at(s, (200, 0, 0), (20, 20, 20), skip=("top",))))

    # Two squares; the second one's edges end on vertices 0.25 mm apart, so it is no closed loop.
    good = s.planar("good", [(300, 0, 0), (310, 0, 0), (310, 10, 0), (300, 10, 0)], (0, 0, 1), (1, 0, 0))
    pts = [(320, 0, 0), (330, 0, 0), (330, 10, 0), (320, 10, 0)]
    e = [s.edge(pts[0], pts[1]), s.edge(pts[1], pts[2]), s.edge(pts[2], pts[3]), s.edge(pts[3], (320, 0.25, 0))]
    split = s.face("split", s.plane(pts[0], (0, 0, 1), (1, 0, 0)), [(s.loop(e, "split loop"), True, True)])
    shell = s.add("OPEN_SHELL('',{})".format(refs([good, split])))
    items.append(s.add("SHELL_BASED_SURFACE_MODEL('split',(#{}))".format(shell)))

    # Three squares that share one edge.
    p, q = (400, 0, 0), (400, 10, 0)
    fins = [
        s.planar("east", [p, (410, 0, 0), (410, 10, 0), q], (0, 0, 1), (1, 0, 0)),
        s.planar("west", [p, q, (390, 10, 0), (390, 0, 0)], (0, 0, 1), (1, 0, 0)),
        s.planar("up", [p, q, (400, 10, 10), (400, 0, 10)], (1, 0, 0), (0, 1, 0)),
    ]
    shell = s.add("OPEN_SHELL('',{})".format(refs(fins)))
    items.append(s.add("SHELL_BASED_SURFACE_MODEL('fins',(#{}))".format(shell)))
    shape(s, items)
    return s.text([])


FILES = {
    "cube_ap242.stp": cube_ap242,
    "block_with_hole.stp": block_with_hole,
    "open_loop.stp": open_loop,
    "skipped_surface.stp": skipped_surface,
    "variants.stp": variants,
}


def main(here, files, argv):
    stale = []
    for name, make in files.items():
        path, text = here / name, make()
        if "--check" in argv:
            if not path.exists() or path.read_bytes() != text.encode():
                stale.append(name)
        else:
            path.write_bytes(text.encode())
    if stale:
        sys.exit("stale: " + ", ".join(stale))


if __name__ == "__main__":
    main(HERE, FILES, sys.argv[1:])
