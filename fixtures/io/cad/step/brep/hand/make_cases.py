#!/usr/bin/env python3
"""Hand-made STEP parts for IO.CAD.STEP.BREP (Metrology Maven, CC-BY-4.0).

Usage: python3 make_cases.py [--check]

Every part is small enough to be checked by hand. The writer below knows only entities and
their numbers; each case says in its note what a reader has to get right.
"""
import math
import pathlib
import sys

HERE = pathlib.Path(__file__).resolve().parent
SCHEMA = "AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF { 1 0 10303 442 1 1 4 }"


def num(x):
    s = repr(float(x))
    if "e" in s:
        m, e = s.split("e")
        return (m if "." in m else m + ".") + "E" + e
    return s[:-1] if s.endswith(".0") else s


class Step:
    def __init__(self, uncertainty=1e-6, unit="MM"):
        self.lines = []
        self.n = 0
        self.points = {}
        self.vertices = {}
        self.edges = {}
        self.uncertainty = uncertainty
        self.unit = unit

    def add(self, text):
        self.n += 1
        self.lines.append(f"#{self.n}={text};")
        return self.n

    def point(self, p):
        return self.add("CARTESIAN_POINT('',(%s))" % ",".join(num(x) for x in p))

    def direction(self, d):
        return self.add("DIRECTION('',(%s))" % ",".join(num(x) for x in d))

    def place(self, o=(0, 0, 0), z=(0, 0, 1), x=(1, 0, 0)):
        return self.add(f"AXIS2_PLACEMENT_3D('',#{self.point(o)},#{self.direction(z)},#{self.direction(x)})")

    def vertex(self, p, own=False):
        key = tuple(round(x, 9) for x in p)
        if own or key not in self.vertices:
            v = self.add(f"VERTEX_POINT('',#{self.point(p)})")
            if own:
                return v
            self.vertices[key] = v
        return self.vertices[key]

    def line(self, p, d, length=1.0):
        v = self.add(f"VECTOR('',#{self.direction(d)},{num(length)})")
        return self.add(f"LINE('',#{self.point(p)},#{v})")

    def edge(self, a, b, curve, same=True):
        return self.add(f"EDGE_CURVE('',#{a},#{b},#{curve},.{'T' if same else 'F'}.)")

    def straight(self, p, q, own=False):
        """The edge between two points, shared by both faces: (edge, forward)."""
        for a, b, f in ((p, q, True), (q, p, False)):
            if not own and (tuple(a), tuple(b)) in self.edges:
                return self.edges[(tuple(a), tuple(b))], f
        d = [y - x for x, y in zip(p, q)]
        n = math.sqrt(sum(x * x for x in d))
        e = self.edge(self.vertex(p, own), self.vertex(q, own), self.line(p, [x / n for x in d]))
        if not own:
            self.edges[(tuple(p), tuple(q))] = e
        return e, True

    def loop(self, uses):
        o = [self.add(f"ORIENTED_EDGE('',*,*,#{e},.{'T' if f else 'F'}.)") for e, f in uses]
        return self.add("EDGE_LOOP('',(%s))" % ",".join(f"#{x}" for x in o))

    def bound(self, loop, outer=True, same=True):
        return self.add(f"FACE_{'OUTER_' if outer else ''}BOUND('',#{loop},.{'T' if same else 'F'}.)")

    def face(self, bounds, surface, same=True, name=""):
        return self.add("ADVANCED_FACE('%s',(%s),#%d,.%s.)" % (
            name, ",".join(f"#{b}" for b in bounds), surface, "T" if same else "F"))

    def polygon(self, pts, own=False):
        return self.loop([self.straight(p, q, own) for p, q in zip(pts, pts[1:] + pts[:1])])

    def flat(self, pts, name="", own=False, inner=()):
        """A plane face with its normal by the right-hand rule."""
        a, b, c = pts[0], pts[1], pts[2]
        u = [y - x for x, y in zip(a, b)]
        v = [y - x for x, y in zip(b, c)]
        z = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]]
        n = math.sqrt(sum(x * x for x in z))
        m = math.sqrt(sum(x * x for x in u))
        plane = self.add(f"PLANE('',#{self.place(a, [x / n for x in z], [x / m for x in u])})")
        bounds = [self.bound(self.polygon(pts, own))] + [self.bound(l, False) for l in inner]
        return self.face(bounds, plane, name=name)

    def shell(self, faces, closed=True):
        return self.add("%s_SHELL('',(%s))" % ("CLOSED" if closed else "OPEN", ",".join(f"#{f}" for f in faces)))

    def solid(self, shell, name="part"):
        return self.add(f"MANIFOLD_SOLID_BREP('{name}',#{shell})")

    def finish(self, items, rep="ADVANCED_BREP_SHAPE_REPRESENTATION", product="part"):
        factor = {"MM": "SI_UNIT(.MILLI.,.METRE.)", "M": "SI_UNIT($,.METRE.)"}[self.unit]
        length = self.add(f"(LENGTH_UNIT()NAMED_UNIT(*){factor})")
        angle = self.add("(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.))")
        solid = self.add("(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT())")
        unc = self.add(f"UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE({num(self.uncertainty)}),#{length},"
                       "'distance_accuracy_value','')")
        ctx = self.add(f"(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#{unc}))"
                       f"GLOBAL_UNIT_ASSIGNED_CONTEXT((#{length},#{angle},#{solid}))REPRESENTATION_CONTEXT('',''))")
        r = self.add("%s('',(%s),#%d)" % (rep, ",".join(f"#{i}" for i in items), ctx))
        app = self.add("APPLICATION_CONTEXT('')")
        pc = self.add(f"PRODUCT_CONTEXT('',#{app},'mechanical')")
        p = self.add(f"PRODUCT('{product}','{product}','',(#{pc}))")
        f = self.add(f"PRODUCT_DEFINITION_FORMATION('','',#{p})")
        dc = self.add(f"PRODUCT_DEFINITION_CONTEXT('part definition',#{app},'design')")
        d = self.add(f"PRODUCT_DEFINITION('design','',#{f},#{dc})")
        s = self.add(f"PRODUCT_DEFINITION_SHAPE('','',#{d})")
        self.add(f"SHAPE_DEFINITION_REPRESENTATION(#{s},#{r})")

    def text(self, name, note):
        head = [
            "ISO-10303-21;", "HEADER;",
            f"/* Hand-made part for IO.CAD.STEP.BREP (Metrology Maven), CC-BY-4.0. {note} */",
            "FILE_DESCRIPTION(('hand-made part'),'2;1');",
            f"FILE_NAME('{name}','2026-12-22T00:00:00',(''),(''),'make_cases.py','Metrology Maven','');",
            f"FILE_SCHEMA(('{SCHEMA}'));", "ENDSEC;", "DATA;"]
        return "\n".join(head + self.lines + ["ENDSEC;", "END-ISO-10303-21;", ""])


NAMES = ["bottom", "top", "front", "right", "back", "left"]


def corners(a, b):
    (x0, y0, z0), (x1, y1, z1) = a, b
    p = [(x0, y0, z0), (x1, y0, z0), (x1, y1, z0), (x0, y1, z0), (x0, y0, z1), (x1, y0, z1), (x1, y1, z1), (x0, y1, z1)]
    return [[p[i] for i in f] for f in
            ((0, 3, 2, 1), (4, 5, 6, 7), (0, 1, 5, 4), (1, 2, 6, 5), (2, 3, 7, 6), (3, 0, 4, 7))]


def cube(s, a=(0, 0, 0), b=(20, 20, 20), own=False):
    return [s.flat(f, n, own) for f, n in zip(corners(a, b), NAMES)]


CASES = {}


def case(note, **kw):
    def wrap(f):
        def run(name):
            s = Step(**kw)
            f(s)
            return s.text(name, note)
        CASES[f.__name__ + ".stp"] = run
        return f
    return wrap


@case("A cube of 20 mm with named faces, one red face and a layer.")
def cube_ap242(s):
    faces = cube(s)
    b = s.solid(s.shell(faces), "cube")
    c = s.add("COLOUR_RGB('',0.8,0.1,0.1)")
    a = s.add(f"FILL_AREA_STYLE_COLOUR('',#{c})")
    a = s.add(f"FILL_AREA_STYLE('',(#{a}))")
    a = s.add(f"SURFACE_STYLE_FILL_AREA(#{a})")
    a = s.add(f"SURFACE_SIDE_STYLE('',(#{a}))")
    a = s.add(f"SURFACE_STYLE_USAGE(.BOTH.,#{a})")
    a = s.add(f"PRESENTATION_STYLE_ASSIGNMENT((#{a}))")
    s.add(f"STYLED_ITEM('',(#{a}),#{faces[1]})")
    s.add(f"PRESENTATION_LAYER_ASSIGNMENT('datums','',(#{faces[0]},#{faces[1]}))")
    s.finish([b], product="cube 20")


def ring(s, r, z, start=0.0, centre=(0, 0)):
    """A full circle as one edge with one vertex."""
    v = s.vertex((centre[0] + r * math.cos(start), centre[1] + r * math.sin(start), z))
    c = s.add(f"CIRCLE('',#{s.place((*centre, z))},{num(r)})")
    return s.edge(v, v, c)


@case("A block 40 x 40 x 10 mm with a hole of 10 mm radius. The cylinder has no seam edge: two loops go once round it.")
def block_with_hole(s):
    lo, hi = ring(s, 10, 0, centre=(20, 20)), ring(s, 10, 10, centre=(20, 20))
    f = corners((0, 0, 0), (40, 40, 10))
    faces = [s.flat(f[0], inner=[s.loop([(lo, True)])]), s.flat(f[1], inner=[s.loop([(hi, False)])])]
    faces += [s.flat(q) for q in f[2:]]
    cyl = s.add(f"CYLINDRICAL_SURFACE('',#{s.place((20, 20, 0))},10.)")
    faces.append(s.face([s.bound(s.loop([(lo, False)]), False), s.bound(s.loop([(hi, True)]), False)], cyl, False, "hole"))
    s.finish([s.solid(s.shell(faces))])


def square(s, dx, own):
    a, b, c, d = (0, 0, 0), (10, 0, 0), (10, 10, 0), (0, 10, 0)
    uses = [s.straight(a, b), s.straight(b, c), s.straight(c, d)]
    if own:
        e = (0, dx, 0)
        uses.append((s.edge(s.vertex(d), s.vertex(e, True), s.line(d, (0, -1, 0))), True))
    else:
        # The last edge joins the right vertices, but its line runs beside them.
        uses.append((s.edge(s.vertex(d), s.vertex(a), s.line((-dx, 10, 0), (0, -1, 0))), True))
    plane = s.add(f"PLANE('',#{s.place()})")
    face = s.face([s.bound(s.loop(uses))], plane)
    other = s.flat([(0, 0, 5), (10, 0, 5), (10, 10, 5), (0, 10, 5)])
    s.finish([s.add(f"SHELL_BASED_SURFACE_MODEL('sheets',(#{s.shell([face, other], False)}))")],
             "MANIFOLD_SURFACE_SHAPE_REPRESENTATION")


@case("A square whose fourth edge runs 0.1 mm beside its two vertices.")
def open_loop(s):
    square(s, 0.1, False)


@case("A square whose fourth edge ends 1 mm before the first one starts, at a vertex of its own.")
def loop_apart(s):
    square(s, 1.0, True)


@case("A cube of which one face lies on a surface that the reader does not know.")
def skipped_surface(s):
    f = corners((0, 0, 0), (20, 20, 20))
    faces = [s.flat(q) for q in f[:5]]
    base = s.add(f"PLANE('',#{s.place()})")
    t = s.add(f"CARTESIAN_TRANSFORMATION_OPERATOR_3D('','','',$,$,#{s.point((0, 0, 0))},$,$)")
    odd = s.add(f"SURFACE_REPLICA('',#{base},#{t})")
    faces.append(s.face([s.bound(s.polygon(f[5]))], odd))
    s.finish([s.solid(s.shell(faces))])


@case("Three square faces that share one edge.")
def non_manifold(s):
    a, b = (0, 0, 0), (0, 0, 10)
    faces = [s.flat([a, (x, y, 0), (x, y, 10), b]) for x, y in ((10, 0), (-5, 8), (-5, -8))]
    s.finish([s.shell(faces, False)], "MANIFOLD_SURFACE_SHAPE_REPRESENTATION")


@case("A cube called closed whose six faces each have edges and vertices of their own.")
def unsewn(s):
    s.finish([s.solid(s.shell(cube(s, own=True)))])


@case("A cube of 40 mm with a cubic void of 10 mm. The shell of the void is that of a solid, turned round.")
def void(s):
    outer = s.shell(cube(s, b=(40, 40, 40)))
    inner = s.shell(cube(s, (10, 10, 10), (20, 20, 20)))
    turned = s.add(f"ORIENTED_CLOSED_SHELL('',*,#{inner},.F.)")
    s.finish([s.add(f"BREP_WITH_VOIDS('hollow',#{outer},(#{turned}))")])


@case("A sphere of 10 mm radius with a seam and an edge without length at each pole, as some systems write it.")
def sphere_poles(s):
    south, north = s.vertex((0, 0, -10)), s.vertex((0, 0, 10))
    arc = s.add(f"CIRCLE('',#{s.place(z=(0, -1, 0))},10.)")
    seam = s.edge(south, north, arc)
    ends = []
    for v, z in ((south, -10), (north, 10)):
        pts = ",".join(f"#{s.point((0, 0, z))}" for _ in range(2))
        c = s.add(f"B_SPLINE_CURVE_WITH_KNOTS('',1,({pts}),.UNSPECIFIED.,.F.,.F.,(2,2),(0.,1.),.UNSPECIFIED.)")
        ends.append(s.edge(v, v, c))
    ball = s.add(f"SPHERICAL_SURFACE('',#{s.place()},10.)")
    loop = s.loop([(ends[0], True), (seam, True), (ends[1], False), (seam, False)])
    s.finish([s.solid(s.shell([s.face([s.bound(loop)], ball)]))])


@case("A cone of 10 mm radius and 20 mm height without a seam: a circle, and the apex as a loop of one vertex.")
def cone_vertex_loop(s):
    rim = ring(s, 10, 0)
    apex = s.add(f"VERTEX_LOOP('',#{s.vertex((0, 0, 20))})")
    cone = s.add(f"CONICAL_SURFACE('',#{s.place(z=(0, 0, -1))},10.,{num(math.atan(0.5))})")
    plane = s.add(f"PLANE('',#{s.place(z=(0, 0, -1))})")
    faces = [s.face([s.bound(s.loop([(rim, True)])), s.bound(apex, False)], cone),
             s.face([s.bound(s.loop([(rim, False)]))], plane)]
    s.finish([s.solid(s.shell(faces))])


@case("A cube of flat faces that are given by their corners alone.")
def faceted(s):
    faces = []
    pts = {}
    for f in corners((0, 0, 0), (20, 20, 20)):
        ids = [pts.setdefault(p, None) or pts.__setitem__(p, s.point(p)) or pts[p] for p in f]
        loop = s.add("POLY_LOOP('',(%s))" % ",".join(f"#{i}" for i in ids))
        u = [y - x for x, y in zip(f[0], f[1])]
        v = [y - x for x, y in zip(f[1], f[2])]
        z = [(u[1] * v[2] - u[2] * v[1]) / 400, (u[2] * v[0] - u[0] * v[2]) / 400, (u[0] * v[1] - u[1] * v[0]) / 400]
        plane = s.add(f"PLANE('',#{s.place(f[0], z, [x / 20 for x in u])})")
        faces.append(s.add(f"FACE_SURFACE('',(#{s.bound(loop)}),#{plane},.T.)"))
    s.finish([s.add(f"FACETED_BREP('',#{s.shell(faces)})")], "FACETED_BREP_SHAPE_REPRESENTATION")


@case("A cylinder, a cone and two planes written as a straight line swept about an axis or along a direction. "
      "Radius 10 mm to 20 mm height, then a cone to 5 mm radius at 30 mm.")
def swept_lines(s):
    axis = s.add(f"AXIS1_PLACEMENT('',#{s.point((0, 0, 0))},#{s.direction((0, 0, 1))})")
    k = math.sqrt(0.2)

    def turned(p, d):
        return s.add(f"SURFACE_OF_REVOLUTION('',#{s.line(p, d)},#{axis})")
    rings = [ring(s, 10, 0), ring(s, 10, 20), ring(s, 5, 30)]
    up = s.add(f"VECTOR('',#{s.direction((0, 1, 0))},1.)")
    top = s.add(f"SURFACE_OF_LINEAR_EXTRUSION('',#{s.line((0, 0, 30), (1, 0, 0))},#{up})")
    # The normal of a sweep is that of the turn times that of the line.
    faces = [
        s.face([s.bound(s.loop([(rings[0], False)]))], turned((1, 0, 0), (1, 0, 0)), True, "bottom"),
        s.face([s.bound(s.loop([(rings[0], True)])), s.bound(s.loop([(rings[1], False)]), False)],
               turned((10, 0, 0), (0, 0, 1)), True, "cylinder"),
        s.face([s.bound(s.loop([(rings[1], True)])), s.bound(s.loop([(rings[2], False)]), False)],
               turned((10, 0, 20), (-k, 0, 2 * k)), True, "cone"),
        s.face([s.bound(s.loop([(rings[2], True)]))], top, True, "top")]
    s.finish([s.solid(s.shell(faces))])


@case("A cylinder of 12 mm radius written as the offset of one of 10 mm, and a plane written as the offset of a "
      "trimmed plane with reversed normal.")
def offsets(s):
    lo, hi = ring(s, 12, 0), ring(s, 12, 20)
    base = s.add(f"CYLINDRICAL_SURFACE('',#{s.place()},10.)")
    side = s.add(f"OFFSET_SURFACE('',#{base},2.,.F.)")
    plane = s.add(f"PLANE('',#{s.place((0, 0, 17))})")
    trimmed = s.add(f"RECTANGULAR_TRIMMED_SURFACE('',#{plane},-50.,50.,-50.,50.,.T.,.F.)")
    top = s.add(f"OFFSET_SURFACE('',#{trimmed},-3.,.F.)")
    bottom = s.add(f"PLANE('',#{s.place(z=(0, 0, -1))})")
    faces = [s.face([s.bound(s.loop([(lo, True)])), s.bound(s.loop([(hi, False)]), False)], side),
             s.face([s.bound(s.loop([(hi, True)]))], top, False),
             s.face([s.bound(s.loop([(lo, False)]))], bottom)]
    s.finish([s.solid(s.shell(faces))])


@case("A closed B-spline (a circle of 10 mm radius) cut in two edges of which one goes over the seam of the curve, "
      "and an edge that runs against its curve.")
def spline_seam(s):
    w = math.sqrt(0.5)
    c = [(10, 0), (10, 10), (0, 10), (-10, 10), (-10, 0), (-10, -10), (0, -10), (10, -10), (10, 0)]
    pts = ",".join(f"#{s.point((*p, 0))}" for p in c)
    ws = ",".join(num(1 if i % 2 == 0 else w) for i in range(9))
    curve = s.add(f"(BOUNDED_CURVE()B_SPLINE_CURVE(2,({pts}),.UNSPECIFIED.,.T.,.F.)"
                  "B_SPLINE_CURVE_WITH_KNOTS((3,2,2,2,3),(0.,1.,2.,3.,4.),.UNSPECIFIED.)CURVE()"
                  f"GEOMETRIC_REPRESENTATION_ITEM()RATIONAL_B_SPLINE_CURVE(({ws}))REPRESENTATION_ITEM(''))")
    a, b = s.vertex((0, 10, 0)), s.vertex((0, -10, 0))
    left = s.edge(a, b, curve)
    right = s.edge(a, b, curve, False)
    plane = s.add(f"PLANE('',#{s.place()})")
    s.finish([s.shell([s.face([s.bound(s.loop([(left, True), (right, False)]))], plane)], False)],
             "MANIFOLD_SURFACE_SHAPE_REPRESENTATION")


@case("A plate bounded by a parabola, a hyperbola and straight lines.")
def conics(s):
    # y = x^2 / 20 from x = -10 to 10 below; x^2 / 100 - (y - 5)^2 / ... would be another way above.
    a, b, c, d = (-10, 5, 0), (10, 5, 0), (10, 20, 0), (-10, 20, 0)
    par = s.add(f"PARABOLA('',#{s.place(x=(0, 1, 0))},5.)")
    # (y / 10)^2 - (x / 10)^2 = 1 moved so that it passes c and d.
    top = 20 - 10 * math.sqrt(2)
    hyp = s.add(f"HYPERBOLA('',#{s.place((0, top, 0), x=(0, 1, 0))},10.,10.)")
    # The curve parameter grows towards -x, since y_dir is -x there.
    low = s.edge(s.vertex(b), s.vertex(a), par)
    high = s.edge(s.vertex(c), s.vertex(d), hyp)
    uses = [(low, False), s.straight(b, c), (high, True), s.straight(d, a)]
    plane = s.add(f"PLANE('',#{s.place()})")
    s.finish([s.shell([s.face([s.bound(s.loop(uses))], plane)], False)], "MANIFOLD_SURFACE_SHAPE_REPRESENTATION")


@case("Curves and points without any face.")
def wires(s):
    c = s.add(f"CIRCLE('',#{s.place()},10.)")
    p = s.point((1, 2, 3))
    g = s.add(f"GEOMETRIC_CURVE_SET('',(#{c},#{p}))")
    s.finish([g], "GEOMETRICALLY_BOUNDED_WIREFRAME_SHAPE_REPRESENTATION")


@case("The cube of 20 mm in metres, with an uncertainty of 1 mm that no body can be checked with.", unit="M",
      uncertainty=1e-3)
def metres(s):
    s.finish([s.solid(s.shell(cube(s, b=(0.02, 0.02, 0.02))))])


def capped(s, r, h, z0):
    """A cylinder of radius `r` from z = 0 to `h` (none when `h` is 0) under the part of a ball around
    (0, 0, z0) that lies above its rim. No face has a seam."""
    rings = []
    for z in ([0.0, h] if h else [0.0]):
        circle = s.add(f"CIRCLE('',#{s.place((0, 0, z))},{num(r)})")
        v = s.vertex((r, 0, z))
        rings.append(s.edge(v, v, circle))
    top = h
    ball = s.add(f"SPHERICAL_SURFACE('',#{s.place((0, 0, z0))},{num(math.hypot(r, top - z0))})")
    floor = s.add(f"PLANE('',#{s.place(z=(0, 0, -1))})")
    faces = [s.face([s.bound(s.loop([(rings[0], False)]))], floor)]
    if h:
        side = s.add(f"CYLINDRICAL_SURFACE('',#{s.place()},{num(r)})")
        faces.append(s.face([s.bound(s.loop([(rings[0], True)])), s.bound(s.loop([(rings[1], False)]), False)], side))
    faces.append(s.face([s.bound(s.loop([(rings[-1], True)]))], ball))
    s.finish([s.solid(s.shell(faces))])


@case("Half a ball of 20 mm radius on its disc. Neither face has a seam.")
def half_ball(s):
    capped(s, 20.0, 0.0, 0.0)


@case("A pin of 10 mm radius and 20 mm length with half a ball on its end, which goes on smoothly. No seams.")
def dome(s):
    capped(s, 10.0, 20.0, 20.0)


@case("A pin of 10 mm radius with a flat cap: the smaller part of a ball of 25 mm radius. No seams.")
def flat_cap(s):
    capped(s, 10.0, 20.0, 20.0 - math.sqrt(525.0))


@case("A pin of 10 mm radius with a knob: the larger part of a ball of 25 mm radius. No seams.")
def knob(s):
    capped(s, 10.0, 20.0, 20.0 + math.sqrt(525.0))


@case("A pin of 10 mm radius and 20 mm length whose round face lies on a cylinder of 10.5 mm: its outline is half a "
      "millimetre off it, so nobody knows which part of the cylinder is meant.")
def outline_aside(s):
    lo, hi = ring(s, 10, 0), ring(s, 10, 20)
    side = s.add(f"CYLINDRICAL_SURFACE('',#{s.place()},10.5)")
    top, bottom = s.add(f"PLANE('',#{s.place((0, 0, 20))})"), s.add(f"PLANE('',#{s.place(z=(0, 0, -1))})")
    faces = [s.face([s.bound(s.loop([(lo, True)])), s.bound(s.loop([(hi, False)]), False)], side),
             s.face([s.bound(s.loop([(hi, True)]))], top),
             s.face([s.bound(s.loop([(lo, False)]))], bottom)]
    s.finish([s.solid(s.shell(faces))])


def sheet(s, a, b, c, d, below, above, surface):
    """One face between four corners; `below` runs from a to b and `above` from d to c."""
    uses = [(s.edge(s.vertex(a), s.vertex(b), below), True), s.straight(b, c),
            (s.edge(s.vertex(d), s.vertex(c), above), False), s.straight(d, a)]
    face = s.face([s.bound(s.loop(uses))], surface)
    s.finish([s.add(f"SHELL_BASED_SURFACE_MODEL('sheet',(#{s.shell([face], False)}))")],
             "MANIFOLD_SURFACE_SHAPE_REPRESENTATION")


@case("A roof of two planes, as one B-spline of degree 1 with a ridge, moved out by 1 mm. The two halves come apart at "
      "the ridge, so no surface without a gap is the offset.")
def offset_ridge(s):
    n = 1 / math.sqrt(1.09)
    pts = [[(x, y, z) for y in (0, 20)] for x, z in ((-10, 0), (0, 3), (10, 0))]
    grid = ",".join("(%s)" % ",".join(f"#{s.point(p)}" for p in row) for row in pts)
    roof = s.add(f"B_SPLINE_SURFACE_WITH_KNOTS('',1,1,({grid}),.UNSPECIFIED.,.F.,.F.,.F.,(2,1,2),(2,2),(0.,1.,2.),"
                 "(0.,1.),.UNSPECIFIED.)")
    side = s.add(f"OFFSET_SURFACE('',#{roof},1.,.F.)")
    dx, dz = 0.3 * n, n
    ends = []
    for y in (0, 20):
        line = [(-10 - dx, y, dz), (-dx, y, 3 + dz), (dx, y, 3 + dz), (10 + dx, y, dz)]
        row = ",".join(f"#{s.point(p)}" for p in line)
        ends.append(s.add(f"B_SPLINE_CURVE_WITH_KNOTS('',1,({row}),.UNSPECIFIED.,.F.,.F.,(2,1,1,2),(0.,1.,2.,3.),"
                          ".UNSPECIFIED.)"))
    a, b, c, d = ((-10 - dx, 0, dz), (10 + dx, 0, dz), (10 + dx, 20, dz), (-10 - dx, 20, dz))
    sheet(s, a, b, c, d, *ends, side)


@case("A flat of 20 mm that runs into a parabola with a radius of 10 mm at its sharpest, moved in by 12 mm: past the "
      "middle of the bend, so the offset runs back over itself.")
def offset_deep(s):
    pts = [[(x, y, z) for y in (0, 20)] for x, z in ((-20, 0), (-10, 0), (0, 0), (10, 0), (20, 20))]
    grid = ",".join("(%s)" % ",".join(f"#{s.point(p)}" for p in row) for row in pts)
    base = s.add(f"B_SPLINE_SURFACE_WITH_KNOTS('',2,1,({grid}),.UNSPECIFIED.,.F.,.F.,.F.,(3,2,3),(2,2),(0.,1.,2.),"
                 "(0.,1.),.UNSPECIFIED.)")
    side = s.add(f"OFFSET_SURFACE('',#{base},12.,.F.)")

    def at(x):
        # z = x^2 / 20, its normal (-x / 10, 0, 1) / n and the tangent of the offset.
        slope = x / 10 if x > 0 else 0
        n = math.hypot(slope, 1)
        return x - 12 * slope / n, (x * x / 20 if x > 0 else 0) + 12 / n

    ends = []
    for y in (0, 20):
        line = [at(-20)] + [at(20 * i / 200) for i in range(201)]
        row = ",".join(f"#{s.point((x, y, z))}" for x, z in line)
        ms = ",".join(["2"] + ["1"] * (len(line) - 2) + ["2"])
        ks = ",".join(num(k) for k in range(len(line)))
        ends.append(s.add(f"B_SPLINE_CURVE_WITH_KNOTS('',1,({row}),.UNSPECIFIED.,.F.,.F.,({ms}),({ks}),.UNSPECIFIED.)"))
    (x0, z0), (x1, z1) = at(-20), at(20)
    sheet(s, (x0, 0, z0), (x1, 0, z1), (x1, 20, z1), (x0, 20, z0), *ends, side)


def main():
    bad = []
    for name, make in CASES.items():
        path = HERE / name
        text = make(name)
        if "--check" in sys.argv:
            if not path.exists() or path.read_text() != text:
                bad.append(name)
        else:
            path.write_text(text)
    if bad:
        sys.exit("differs: " + ", ".join(bad))


if __name__ == "__main__":
    main()
