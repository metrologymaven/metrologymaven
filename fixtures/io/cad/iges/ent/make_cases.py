#!/usr/bin/env python3
"""Makes the IGES files of IO.CAD.IGES.ENT (Metrology Maven project data, CC-BY-4.0).

Every file is invented here; no file of anybody else was used. The shapes have a size that can be
worked out by hand; the tests hold those numbers, not this script. Written from knowledge of the
fixed-column form and of the entities [unverified: against the text of the standard].

  python fixtures/io/cad/iges/ent/make_cases.py           write the files
  python fixtures/io/cad/iges/ent/make_cases.py --check   fail if a file is not up to date
"""

import math
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
CASES = {}
PI = math.pi


def case(f):
    CASES[f.__name__] = f
    return f


class File:
    """Entities of one file. An entity is named by its directory number."""

    def __init__(self, flag=2, name="MM", scale=1.0, resolution=1e-6, largest=0.0):
        self.glob = (flag, name, scale, resolution, largest)
        self.all = []

    def add(self, kind, *params, form=0, matrix=0, status="00000000", label=""):
        self.all.append((kind, form, matrix, status, label, params))
        return 2 * len(self.all) - 1

    def text(self):
        flag, name, scale, resolution, largest = self.glob
        head = [",", ";", "maven", "case.igs", "make_cases", "1", 32, 38, 6, 308, 15, "maven", scale, flag, name,
                1, 0.1, "20261223.000000", resolution, largest, "maven", "maven", 11, 0, "20261223.000000"]
        g = self.pack([self.show(p) for p in head], 72)
        d, p = [], []
        for i, (kind, form, matrix, status, label, params) in enumerate(self.all):
            body = self.pack([str(kind)] + [self.show(q) for q in params], 64)
            de = 2 * i + 1
            at = len(p) + 1
            p += ["%-64s%8d" % (line, de) for line in body]
            d.append("%8d%8d%8d%8d%8d%8d%8d%8d%8s" % (kind, at, 0, 0, 0, 0, matrix, 0, status))
            d.append("%8d%8d%8d%8d%8d%8s%8s%8s%8d" % (kind, 0, 0, len(body), form, "", "", label, 0))
        s = ["Test data of the Metrology Maven project, CC-BY-4.0."]
        out = []
        for letter, lines in (("S", s), ("G", g), ("D", d), ("P", p)):
            out += ["%-72s%s%07d" % (line, letter, n + 1) for n, line in enumerate(lines)]
        out.append("%-72sT0000001" % ("S%07dG%07dD%07dP%07d" % (len(s), len(g), len(d), len(p))))
        return "\n".join(out) + "\n"

    @staticmethod
    def show(p):
        if isinstance(p, str):
            return "%dH%s" % (len(p), p)
        if isinstance(p, int):
            return str(p)
        r = repr(float(p) + 0.0)
        return r.upper() if "." in r or "e" in r else r + "."

    @staticmethod
    def pack(tokens, width):
        lines, cur = [], ""
        for i, t in enumerate(tokens):
            t += ";" if i + 1 == len(tokens) else ","
            if len(cur) + len(t) > width:
                lines.append(cur)
                cur = ""
            cur += t
        return lines + [cur]

    # Curves.

    def line(self, a, b, **k):
        return self.add(110, *map(float, (*a, *b)), **k)

    def chain(self, curves, **k):
        return curves[0] if len(curves) == 1 else self.add(102, len(curves), *curves, **k)

    def polygon(self, points):
        return self.chain([self.line(p, points[(i + 1) % len(points)]) for i, p in enumerate(points)])

    def matrix(self, x, y, z, o, matrix=0):
        """Takes the axes of the entity to `x`, `y`, `z` and its origin to `o`."""
        return self.add(124, *[float(v) for i in range(3) for v in (x[i], y[i], z[i], o[i])], matrix=matrix)

    def flat(self):
        """The matrix that puts an arc into the plane of X and Z: its Y becomes Z."""
        return self.matrix((1, 0, 0), (0, 0, 1), (0, -1, 0), (0, 0, 0))

    def arc(self, z, c, a, b, matrix=0):
        return self.add(100, *map(float, (z, *c, *a, *b)), matrix=matrix)

    def circle(self, z, r):
        return self.arc(z, (0, 0), (r, 0), (r, 0))

    # Faces.

    def plane(self, a, b, c):
        """The plane through three points, without a boundary."""
        u, v = [[q[i] - a[i] for i in range(3)] for q in (b, c)]
        n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]]
        return self.add(108, *map(float, (*n, sum(x * y for x, y in zip(n, a)))), 0, *map(float, a), 1.0)

    def trimmed(self, surface, outer, holes=(), status="00000000", matrix=0):
        def bound(c):
            return self.add(142, 1, surface, 0, c, 2)

        o = bound(outer) if outer else 0
        return self.add(144, surface, 1 if outer else 0, len(holes), o, *[bound(h) for h in holes],
                        status=status, matrix=matrix)

    def side(self, points, **k):
        """A flat face with straight edges."""
        return self.trimmed(self.plane(*points[:3]), self.polygon(points), **k)

    def block(self, lo, hi, skip=(), shift=(), inwards=False, **k):
        """Six loose faces; those of `skip` are missing, and side 5 is moved by `shift`."""
        for i, points in enumerate(box(lo, hi)):
            if i in skip:
                continue
            if shift and i == 5:
                points = [tuple(p + s for p, s in zip(q, shift)) for q in points]
            # Every other loop runs the wrong way.
            self.side(points[::-1] if i % 2 else points, **k)

    def prism(self, bottom, top, walls):
        """Two caps at Z = 0 and 10 with the given closed curves, and walls that stand alone."""
        self.trimmed(self.plane((0, 0, 0), (1, 0, 0), (0, 1, 0)), bottom)
        self.trimmed(self.plane((0, 0, 10), (1, 0, 10), (0, 1, 10)), top)
        return walls

    # Solids.

    def solid(self, shells, flags=None, matrix=0, back=(), wrong=(), free=False, curve=None, place=None):
        """A solid (186) of shells of flat faces, each a list of points that runs counterclockwise
        as seen from outside of the shell. The faces of `back` are written against their shell,
        with the flag 0; those of `wrong` as well, but with the flag 1. `free` leaves out the 186.
        `curve` may give another curve than a line, and `place` another place to a vertex."""
        numbers = []
        for faces in shells:
            points = sorted({p for f in faces for p in f})
            at = {p: i + 1 for i, p in enumerate(points)}
            vertices = self.add(502, len(points), *[float(c) for p in points for c in (place(p) if place else p)],
                                form=1)
            edges, uses = [], []
            for f in faces:
                loop = []
                for a, b in zip(f, f[1:] + f[:1]):
                    if (a, b) in edges or (b, a) in edges:
                        forward = (a, b) in edges
                        loop.append((edges.index((a, b) if forward else (b, a)) + 1, int(forward)))
                    else:
                        edges.append((a, b))
                        loop.append((len(edges), 1))
                uses.append(loop)
            curves = [(curve and curve(a, b)) or self.line(a, b) for a, b in edges]
            row = [v for c, (a, b) in zip(curves, edges) for v in (c, vertices, at[a], vertices, at[b])]
            listed = self.add(504, len(edges), *row, form=1)
            made = []
            for i, (f, loop) in enumerate(zip(faces, uses)):
                turned = i in back or i in wrong
                if turned:
                    f, loop = f[::-1], [(e, 1 - s) for e, s in loop[::-1]]
                l = self.add(508, len(loop), *[v for e, s in loop for v in (0, listed, e, s, 0)], form=1)
                u, v = [[q[i] - f[0][i] for i in range(3)] for q in (f[1], f[2])]
                n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]]
                made.append(self.add(510, self.level(f[0], n), 1, 1, l, form=1))
            row = [v for i, m in enumerate(made) for v in (m, 0 if i in back else 1)]
            numbers.append(self.add(514, len(made), *row, form=1))
        if free:
            return numbers[0]
        flags = flags or [1] + [0] * (len(numbers) - 1)
        rest = [v for n, f in zip(numbers[1:], flags[1:]) for v in (n, f)]
        return self.add(186, numbers[0], flags[0], len(numbers) - 1, *rest, matrix=matrix)

    def point(self, p, **k):
        return self.add(116, *map(float, p), 0, **k)

    def direction(self, d):
        l = math.sqrt(sum(c * c for c in d))
        return self.add(123, *[c / l for c in d])

    def level(self, p, n):
        return self.add(190, self.point(p), self.direction(n))


def box(lo, hi):
    """The sides of a box, counterclockwise from outside."""
    (a, b, c), (d, e, f) = lo, hi
    p = [(x, y, z) for z in (c, f) for y in (b, e) for x in (a, d)]
    return [[p[i] for i in s] for s in
            ((0, 2, 3, 1), (4, 5, 7, 6), (0, 1, 5, 4), (3, 2, 6, 7), (2, 0, 4, 6), (1, 3, 7, 5))]


WEDGE = [
    [(0, 0, 0), (0, 5, 0), (20, 0, 0)],
    [(0, 0, 10), (20, 0, 10), (0, 5, 10)],
    [(0, 0, 0), (20, 0, 0), (20, 0, 10), (0, 0, 10)],
    [(20, 0, 0), (0, 5, 0), (0, 5, 10), (20, 0, 10)],
    [(0, 5, 0), (0, 0, 0), (0, 0, 10), (0, 5, 10)],
]


# Curves, points and what is not read.


@case
def curves():
    f = File(flag=1, name="INCH")
    f.line((0, 0, 0), (3, 4, 0), label="EDGE")
    f.arc(2.0, (1, 1), (3, 1), (1, 3))
    w = math.sqrt(0.5)
    f.add(126, 2, 2, 1, 0, 0, 0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0, w, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0,
          0.0, 0.0, 1.0, 0.0, 0.0, 1.0)
    held = "00010000"
    a = f.line((0, 0, 0), (1, 0, 0), status=held)
    b = f.add(100, 0.0, 1.0, 1.0, 1.0, 0.0, 2.0, 1.0, status=held)
    f.add(102, 2, a, b, label="PATH")
    return f


@case
def curve_types():
    f = File()
    # x2/25 + y2/9 = 1, upper half; y = x2/8 from -4 to 4; x2/16 - y2/9 = 1, right branch.
    f.add(104, 1 / 25, 0.0, 1 / 9, 0.0, 0.0, -1.0, 2.0, 5.0, 0.0, -5.0, 0.0, form=1)
    f.add(104, 1 / 8, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, -4.0, 2.0, 4.0, 2.0, form=3)
    f.add(104, 1 / 16, 0.0, -1 / 9, 0.0, 0.0, -1.0, 0.0, 5.0, -2.25, 5.0, 2.25, form=2)
    # The same ellipse turned by 45 degrees: 17 x2 - 16 x y + 17 y2 = 225.
    s = math.sqrt(0.5)
    f.add(104, 17.0, -16.0, 17.0, 0.0, 0.0, -225.0, 0.0, 5 * s, 5 * s, -5 * s, -5 * s, form=1)
    f.add(106, 1, 4, 7.0, 0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0, form=63)
    f.add(106, 2, 3, 0.0, 0.0, 0.0, 1.0, 2.0, 3.0, 4.0, 4.0, 4.0, form=12)
    # y = x3 on [0, 2] in two pieces.
    f.add(112, 3, 2, 2, 2, 0.0, 1.0, 2.0,
          0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0,
          1.0, 1.0, 0.0, 0.0, 1.0, 3.0, 3.0, 1.0, 0.0, 0.0, 0.0, 0.0,
          2.0, 1.0, 0.0, 0.0, 8.0, 12.0, 6.0, 1.0, 0.0, 0.0, 0.0, 0.0)
    # A cubic B-spline without clamped ends, of which only [4, 6] is used.
    knots = [float(k) for k in range(11)]
    points = [(0, 0), (1, 2), (2, 0), (3, 2), (4, 0), (5, 2), (6, 0)]
    f.add(126, 6, 3, 1, 0, 1, 0, *knots, *[1.0] * 7, *[float(c) for p in points for c in (*p, 0)], 4.0, 6.0,
          0.0, 0.0, 1.0)
    f.add(106, 2, 2, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, form=2)
    # A curve of a parameter plane, and one of an entity that is not read.
    f.line((0, 0, 0), (1, 1, 0), status="00000500")
    f.line((0, 0, 0), (1, 1, 0), status="00010000")
    f.line((0, 0, 0), (9, 9, 9), status="01000000")
    return f


@case
def transformed_point():
    f = File()
    outer = f.matrix((1, 0, 0), (0, 1, 0), (0, 0, 1), (0, 0, 100))
    inner = f.matrix((0, 1, 0), (-1, 0, 0), (0, 0, 1), (10, 0, 0), matrix=outer)
    f.point((1, 2, 3), matrix=inner)
    return f


@case
def mixed_unsupported():
    f = File()
    a = f.solid([box((0, 0, 0), (1, 1, 1))])
    f.add(184, 1, a, 0)
    f.add(184, 1, a, 0)
    f.add(212, 1, 4, 1.0, 1.0, 1, PI / 2, 0.0, 0, 0, 0.0, 0.0, 0.0, "NOTE")
    p = f.point((1, 1, 1), status="00010000")
    f.add(308, 0, "PART", 1, p)
    f.add(314, 100.0, 0.0, 0.0, "RED")
    f.point((5, 5, 5))
    return f


@case
def cyclic_124():
    f = File()
    one = f.add(124, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, matrix=3)
    f.add(124, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, matrix=one)
    f.point((1, 2, 3), matrix=one)
    f.point((4, 5, 6))
    return f


@case
def sheared_124():
    f = File()
    f.point((1, 2, 3), matrix=f.matrix((1, 0, 0), (0.1, 1, 0), (0, 0, 1), (0, 0, 0)))
    f.point((1, 2, 3), matrix=f.matrix((2, 0, 0), (0, 2, 0), (0, 0, 2), (0, 0, 0)))
    return f


# Trimming.


def patch(f, turned, plane_only=False):
    """A flat B-spline patch of 100 by 50 with a cut-out of 60 by 30 and a round hole of 5."""
    net = f.add(128, 1, 1, 1, 1, 0, 0, 1, 0, 0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0, *[1.0] * 4,
                *map(float, (0, 0, 0, 100, 0, 0, 0, 50, 0, 100, 50, 0)), 0.0, 1.0, 0.0, 1.0)
    corners = [(10, 10, 0), (70, 10, 0), (70, 40, 0), (10, 40, 0)]
    if plane_only:
        flat = f.polygon([(x / 100, y / 50, 0) for x, y, _ in corners])
        return f.add(144, net, 1, 0, f.add(142, 1, net, flat, 0, 1))
    outer = f.polygon(corners[::-1] if turned else corners)
    m = f.matrix((1, 0, 0), (0, -1, 0), (0, 0, -1), (0, 0, 0)) if turned else 0
    y = -25 if turned else 25
    hole = f.arc(0.0, (40, y), (45, y), (45, y), matrix=m)
    return f.trimmed(net, outer, [hole])


@case
def trimmed_patch():
    f = File()
    patch(f, False)
    return f


@case
def trimmed_patch_reversed():
    f = File()
    patch(f, True)
    return f


@case
def trimmed_in_parameters():
    f = File()
    patch(f, False, plane_only=True)
    return f


@case
def trimmed_in_parameters_of_a_plane():
    f = File()
    s = f.plane((0, 0, 0), (1, 0, 0), (0, 1, 0))
    flat = f.polygon([(0, 0, 0), (1, 0, 0), (1, 1, 0)])
    f.add(144, s, 1, 0, f.add(142, 1, s, flat, 0, 1))
    return f


@case
def open_loop():
    f = File()
    lines = [f.line(a, b) for a, b in (((0, 0, 0), (1, 0, 0)), ((1, 0, 0), (1, 1, 0)), ((1, 1, 0), (0, 0.5, 0)))]
    f.trimmed(f.plane((0, 0, 0), (1, 0, 0), (0, 1, 0)), f.chain(lines))
    f.block((10, 0, 0), (20, 10, 10))
    return f


# Cubes of loose faces.


@case
def cube():
    f = File()
    f.block((0, 0, 0), (10, 10, 10))
    return f


@case
def cube_open():
    f = File()
    f.block((0, 0, 0), (10, 10, 10), skip=(1,))
    return f


@case
def cube_gap_large():
    f = File()
    f.block((0, 0, 0), (10, 10, 10), shift=(0.1, 0, 0))
    return f


@case
def cube_gap_small():
    f = File()
    f.block((0, 0, 0), (10, 10, 10), shift=(0.005, 0, 0))
    return f


@case
def cube_split():
    f = File()
    f.block((0, 0, 0), (10, 10, 10), skip=(1,))
    f.side([(0, 0, 10), (4, 0, 10), (4, 10, 10), (0, 10, 10)])
    f.side([(4, 0, 10), (4, 10, 10), (10, 10, 10), (10, 0, 10)])
    return f


@case
def cube_blanked():
    f = File()
    f.block((0, 0, 0), (10, 10, 10))
    f.block((0, 0, 0), (10, 10, 10), status="01000000")
    return f


@case
def cubes_touching():
    f = File()
    f.block((0, 0, 0), (10, 10, 10))
    f.block((20, 0, 0), (30, 10, 10))
    f.block((30, 0, 0), (40, 10, 10))
    return f


@case
def cubes_touching_in_groups():
    f = File()
    for x in (0, 10):
        first = len(f.all)
        f.block((x, 0, 0), (x + 10, 10, 10))
        faces = [2 * i + 1 for i in range(first, len(f.all)) if f.all[i][0] == 144]
        f.add(402, len(faces), *faces, form=7)
    return f


@case
def cube_void():
    f = File()
    f.block((0, 0, 0), (10, 10, 10))
    f.block((2, 3, 4), (4, 6, 8))
    return f


@case
def scale_half():
    f = File(scale=0.5)
    f.block((0, 0, 0), (5, 5, 5))
    return f


@case
def scale_two():
    f = File(scale=2.0)
    f.block((0, 0, 0), (20, 20, 20))
    return f


@case
def scale_invalid():
    f = File(scale=-1.0)
    f.block((0, 0, 0), (10, 10, 10))
    return f


@case
def unit_contradicted():
    f = File(flag=1, name="MM")
    f.block((0, 0, 0), (10, 10, 10))
    return f


@case
def larger_than_stated():
    f = File(largest=1.0)
    f.block((0, 0, 0), (30, 30, 30))
    return f


@case
def size_unusual():
    f = File(flag=6, name="M", resolution=1e-9)
    f.block((0, 0, 0), (100, 100, 100))
    return f


# Solids of the file.


@case
def solid_wedge():
    f = File()
    f.solid([WEDGE])
    return f


@case
def solid_mirrored():
    f = File()
    f.solid([WEDGE], matrix=f.matrix((-1, 0, 0), (0, 1, 0), (0, 0, 1), (0, 0, 0)))
    return f


@case
def solid_void():
    f = File()
    f.solid([box((0, 0, 0), (10, 10, 10)), box((2, 3, 4), (4, 6, 8))])
    return f


@case
def solid_inside_out():
    f = File()
    f.solid([[side[::-1] for side in WEDGE]])
    return f


@case
def solid_open():
    f = File()
    f.solid([WEDGE[:4]])
    return f


@case
def solid_faces_against_their_shell():
    f = File()
    f.solid([WEDGE], back=(0, 2, 3))
    return f


@case
def shell_free():
    """A closed shell without a solid, every face against it."""
    f = File()
    f.solid([WEDGE], back=range(5), free=True)
    return f


@case
def solid_wrong_flag():
    f = File()
    f.solid([WEDGE], wrong=(3,))
    return f


@case
def solid_void_flag():
    """A void whose faces look the wrong way."""
    f = File()
    f.solid([box((0, 0, 0), (10, 10, 10)), box((2, 3, 4), (4, 6, 8))], flags=[1, 1])
    return f


@case
def solid_void_outside():
    f = File()
    f.solid([box((0, 0, 0), (10, 10, 10)), box((22, 3, 4), (24, 6, 8))])
    return f


@case
def solid_pin_past_its_start():
    """A pin of 5 and 10 whose circles end 0.00001 past their start, at a vertex of their own."""
    f = File()
    e = (5.0, 0.00001)
    circles = [f.arc(z, (0, 0), (5, 0), e) for z in (0.0, 10.0)]
    vertices = f.add(502, 4, *[c for z in (0.0, 10.0) for x, y in ((5.0, 0.0), e) for c in (x, y, z)], form=1)
    edges = f.add(504, 2, *[v for i, c in enumerate(circles) for v in (c, vertices, 2 * i + 1, vertices, 2 * i + 2)],
                  form=1)

    def loop(i, forward):
        return f.add(508, 1, 0, edges, i, forward, 0, form=1)

    wall = f.add(192, f.point((0, 0, 0)), f.direction((0, 0, 1)), 5.0)
    faces = [f.add(510, wall, 2, 1, loop(1, 1), loop(2, 0), form=1),
             f.add(510, f.level((0, 0, 0), (0, 0, -1)), 1, 1, loop(1, 0), form=1),
             f.add(510, f.level((0, 0, 10), (0, 0, 1)), 1, 1, loop(2, 1), form=1)]
    f.add(186, f.add(514, 3, *[v for n in faces for v in (n, 1)], form=1), 1, 0)
    return f


@case
def solid_with_a_hair_of_an_arc():
    """The same with arcs of 0.00001 there, whose vertices were put at one place."""
    h = 0.00001
    flat = [(0.0, 0.0), (10.0, 0.0), (10.0, h), (10.0, 10.0), (0.0, 10.0)]
    f = File()

    def curve(a, b):
        if a[0] == b[0] == 10.0 and a[2] == b[2] and abs(a[1] - b[1]) < 1.0:
            # Always counterclockwise; the edge may be named the other way.
            return f.arc(a[2], (5, 0), (10, 0), (10, h)) if a[1] < b[1] else None
        return None

    walls = [[(*p, 0.0), (*q, 0.0), (*q, 10.0), (*p, 10.0)] for p, q in zip(flat, flat[1:] + flat[:1])]
    f.solid([walls[1:2] + [[(*p, 10.0) for p in flat], [(*p, 0.0) for p in flat[::-1]]] + walls[:1] + walls[2:]],
            curve=curve, place=lambda p: (p[0], 0.0, p[2]) if p[1] == h else p)
    return f


@case
def solid_cone_that_looks_the_wrong_way():
    """A cone (120) of 5 and 5 in a solid. The normal of a 120 goes with the way that its curve runs; here
    that is inwards, and neither the flag nor the loop says so."""
    f = File()
    cone = f.add(120, f.line((0, 0, 0), (0, 0, 1)), f.line((5, 0, 0), (0, 0, 5)), 0.0, 2 * PI)
    vertices = f.add(502, 2, 5.0, 0.0, 0.0, 0.0, 0.0, 5.0, form=1)
    edges = f.add(504, 2, f.circle(0.0, 5), vertices, 1, vertices, 1, f.line((5, 0, 0), (0, 0, 5)), vertices, 1,
                  vertices, 2, form=1)

    def loop(*uses):
        return f.add(508, len(uses), *[v for e, forward in uses for v in (0, edges, e, forward, 0)], form=1)

    faces = [f.add(510, cone, 1, 1, loop((1, 1), (2, 1), (2, 0)), form=1),
             f.add(510, f.level((0, 0, 0), (0, 0, -1)), 1, 1, loop((1, 0)), form=1)]
    f.add(186, f.add(514, 2, *[v for n in faces for v in (n, 1)], form=1), 1, 0)
    return f


@case
def ball_with_rounded_poles():
    """A ball of 5 as a B-spline (128) in a solid with its seam alone; the rows at its poles have a
    radius of 0.000002."""
    f = File()
    w = math.sqrt(0.5)
    round_ = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1), (1, 0)]
    half = [(2e-6, -5, 1.0), (5, -5, w), (5, 0, 1.0), (5, 5, w), (2e-6, 5, 1.0)]
    knots_u = [0.0] * 3 + [0.25] * 2 + [0.5] * 2 + [0.75] * 2 + [1.0] * 3
    knots_v = [0.0] * 3 + [0.5] * 2 + [1.0] * 3
    weights = [a * (w if i % 2 else 1.0) for _, _, a in half for i in range(9)]
    points = [float(c) for r, z, _ in half for x, y in round_ for c in (r * x, r * y, z)]
    ball = f.add(128, 8, 4, 2, 2, 1, 0, 0, 0, 0, *knots_u, *knots_v, *weights, *points, 0.0, 1.0, 0.0, 1.0)
    seam = f.arc(0.0, (0, 0), (0, -5), (0, 5), matrix=f.flat())
    vertices = f.add(502, 2, 0.0, 0.0, -5.0, 0.0, 0.0, 5.0, form=1)
    edges = f.add(504, 1, seam, vertices, 1, vertices, 2, form=1)
    l = f.add(508, 2, 0, edges, 1, 1, 0, 0, edges, 1, 0, 0, form=1)
    f.add(186, f.add(514, 1, f.add(510, ball, 1, 1, l, form=1), 1, form=1), 1, 0)
    return f


def drums(gap, again=False):
    """Two drums of 5 and 10 on each other in one solid, each wall with its seam. Every circle ends at a
    vertex of its own, `gap` past its start. `again` names the wall's loop twice."""
    f = File()
    zs = (0.0, 10.0, 20.0)
    ends = ((5.0, 0.0), (5.0, gap))
    curves = [f.arc(z, (0, 0), *ends) for z in zs] + [f.line((5, 0, z), (5, 0, z + 10)) for z in zs[:2]]
    vertices = f.add(502, 6, *[c for z in zs for x, y in ends for c in (x, y, z)], form=1)
    places = [(1, 2), (3, 4), (5, 6), (1, 3), (3, 5)]
    edges = f.add(504, 5, *[v for c, (p, q) in zip(curves, places) for v in (c, vertices, p, vertices, q)], form=1)

    def loop(*uses):
        return f.add(508, len(uses), *[v for e, forward in uses for v in (0, edges, e, forward, 0)], form=1)

    wall = f.add(192, f.point((0, 0, 0)), f.direction((0, 0, 1)), 5.0)
    sides = [loop((1, 1), (4, 1), (2, 0), (4, 0)), loop((2, 1), (5, 1), (3, 0), (5, 0))]
    faces = [f.add(510, wall, *((2, 1, l, l) if again else (1, 1, l)), form=1) for l in sides]
    faces += [f.add(510, f.level((0, 0, 0), (0, 0, -1)), 1, 1, loop((1, 0)), form=1),
              f.add(510, f.level((0, 0, 20), (0, 0, 1)), 1, 1, loop((3, 1)), form=1)]
    f.add(186, f.add(514, 4, *[v for n in faces for v in (n, 1)], form=1), 1, 0)
    return f


@case
def solid_drums():
    return drums(0.0)


@case
def solid_drums_past_their_start():
    return drums(0.00001)


@case
def solid_with_a_loop_named_twice():
    return drums(0.0, again=True)


@case
def solid_with_a_hair():
    """A block of 10 with a corner that is two, a millionth apart."""
    flat = [(0.0, 0.0), (10.0, 0.0), (10.0, 1e-6), (10.0, 10.0), (0.0, 10.0)]
    f = File()
    f.solid([[[(*p, 0.0) for p in flat[::-1]], [(*p, 10.0) for p in flat]]
             + [[(*p, 0.0), (*q, 0.0), (*q, 10.0), (*p, 10.0)] for p, q in zip(flat, flat[1:] + flat[:1])]])
    return f


@case
def solid_void_in_void():
    f = File()
    f.solid([box((0, 0, 0), (10, 10, 10)), box((1, 1, 1), (9, 9, 9)), box((4, 4, 4), (6, 6, 6))])
    return f


@case
def solid_voids_overlapping():
    f = File()
    f.solid([box((0, 0, 0), (10, 10, 10)), box((1, 1, 1), (6, 6, 6)), box((4, 4, 4), (9, 9, 9))])
    return f


@case
def solid_voids_crossing():
    """Two bars through each other, neither with a corner in the other."""
    f = File()
    f.solid([box((0, 0, 0), (10, 10, 10)), box((1, 4, 4), (9, 6, 6)), box((4, 1, 4.5), (6, 9, 5.5))])
    return f


@case
def solid_void_through_the_wall():
    """A void with four sides whose last corner stands 4 outside."""
    a, b, c, tip = (2, 2, 2), (2, 8, 2), (2, 5, 8), (14, 5, 4)
    f = File()
    f.solid([box((0, 0, 0), (10, 10, 10)), [[a, c, b], [a, b, tip], [b, c, tip], [c, a, tip]]])
    return f


# What a coarse look takes for something else.


@case
def tube_thin():
    """A tube of 250 and 248 and 1000 long; the holes in its ends are two half circles."""
    f = File()
    axis = f.line((0, 0, 0), (0, 0, 1))
    for z in (0, 1000):
        halves = [f.arc(float(z), (0, 0), (248, 0), (-248, 0)), f.arc(float(z), (0, 0), (-248, 0), (248, 0))]
        f.trimmed(f.plane((0, 0, z), (1, 0, z), (0, 1, z)), f.circle(float(z), 250), [f.chain(halves)])
    for r in (250, 248):
        f.add(120, axis, f.line((r, 0, 0), (r, 0, 1000)), 0.0, 2 * PI)
    return f


@case
def void_in_a_corner():
    f = File()
    f.block((0, 0, 0), (100, 100, 100))
    f.block((10, 10, 10), (15, 15, 15))
    return f


@case
def part_in_a_pocket():
    """A block of 10 in the channel of a U, 1 above its floor and beside its wall."""
    f = File()
    flat = [(0, 0), (60, 0), (60, 50), (40, 50), (40, 5), (20, 5), (20, 50), (0, 50)]
    n = len(flat)
    f.side([(*p, 0) for p in flat])
    f.side([(*p, 50) for p in flat])
    for i, a in enumerate(flat):
        b = flat[(i + 1) % n]
        f.side([(*a, 0), (*b, 0), (*b, 50), (*a, 50)])
    f.block((21, 6, 20), (31, 16, 30))
    return f


@case
def insert_in_a_group():
    f = File()
    for lo, hi in (((0, 0, 0), (30, 30, 30)), ((10, 10, 10), (20, 20, 20))):
        first = len(f.all)
        f.block(lo, hi)
        faces = [2 * i + 1 for i in range(first, len(f.all)) if f.all[i][0] == 144]
        f.add(402, len(faces), *faces, form=7)
    return f


@case
def corner_of_a_hair():
    """A block of 10 whose corner is an arc 0.0001 long between the lines of its caps."""
    f = File()
    f.block((0, 0, 0), (10, 10, 10), skip=(0, 1))
    a = 0.0001 / 5
    p, q = (10.0, 0.0), (5 + 5 * math.cos(a), 5 * math.sin(a))
    for z in (0.0, 10.0):
        edge = [f.line((0, 0, z), (*p, z)), f.arc(z, (5, 0), p, q), f.line((*q, z), (10, 10, z)),
                f.line((10, 10, z), (0, 10, z)), f.line((0, 10, z), (0, 0, z))]
        f.trimmed(f.plane((0, 0, z), (1, 0, z), (0, 1, z)), f.chain(edge))
    return f


def seamed(gap):
    """A cylinder of 5 and 10 whose wall has a seam: circle, line, circle, line. The circles end
    `gap` past their start."""
    f = File()
    down = f.matrix((-1, 0, 0), (0, 1, 0), (0, 0, -1), (0, 0, 0))
    low = f.arc(0.0, (0, 0), (5, 0), (5, gap))
    top = f.arc(-10.0, (0, 0), (-5, 0), (-5, gap), matrix=down)
    wall = f.add(192, f.point((0, 0, 0)), f.direction((0, 0, 1)), 5.0)
    f.trimmed(wall, f.chain([low, f.line((5, 0, 0), (5, 0, 10)), top, f.line((5, 0, 10), (5, 0, 0))]))
    for z in (0.0, 10.0):
        f.trimmed(f.plane((0, 0, z), (1, 0, z), (0, 1, z)), f.arc(z, (0, 0), (5, 0), (5, gap)))
    return f


@case
def seam_with_a_rounding_error():
    return seamed(-2.4e-15)


@case
def seam_with_a_gap():
    return seamed(1e-5)


@case
def cylinder_without_an_end():
    """A wall with one circle, and the cap there."""
    f = File()
    wall = f.add(192, f.point((0, 0, 0)), f.direction((0, 0, 1)), 5.0)
    f.trimmed(wall, f.circle(0.0, 5))
    f.trimmed(f.plane((0, 0, 0), (1, 0, 0), (0, 1, 0)), f.circle(0.0, 5))
    return f


@case
def needle():
    """A cone of 5 and 100 with 30 voids along its axis. A twelfth of it is cut out as far as the axis
    between 2 and 4 above its base, so that its wall has a hole beside its ring."""
    f = File()
    a = PI / 12

    def at(z, w):
        return (5 - z / 20) * math.cos(w * a), (5 - z / 20) * math.sin(w * a), z

    side = f.add(120, f.line((0, 0, 0), (0, 0, 1)), f.line((5, 0, 0), (0, 0, 100)), 0.0, 2 * PI)

    def arc(z):
        return f.arc(float(z), (0, 0), at(z, -1)[:2], at(z, 1)[:2])

    window = f.chain([arc(2), f.line(at(2, 1), at(4, 1)), arc(4), f.line(at(4, -1), at(2, -1))])
    f.trimmed(side, f.circle(0.0, 5), [window])
    f.trimmed(f.plane((0, 0, 0), (1, 0, 0), (0, 1, 0)), f.circle(0.0, 5))
    for z in (2, 4):
        o = (0, 0, z)
        f.trimmed(f.plane(o, (1, 0, z), (0, 1, z)),
                  f.chain([f.line(o, at(z, -1)), arc(z), f.line(at(z, 1), o)]))
    for w in (-1, 1):
        f.side([(0, 0, 2), at(2, w), at(4, w), (0, 0, 4)])
    for i in range(30):
        z = 10 + 2.5 * i
        f.block((-0.05, -0.05, z), (0.05, 0.05, z + 0.1))
    return f


@case
def wave():
    """A block of 32 by 9 by 10 with a side of 32 half waves, whose curve has a knot more on the caps
    than on the wall."""
    f = File()

    def curve(z, more):
        knots = [0.0, 0.0] + [float(i) for i in range(33)] + [32.0, 32.0]
        points = [(0.0, 0.0)] + [(i + 0.5, (-1.0) ** i) for i in range(32)] + [(32.0, 0.0)]
        if more:
            t = 0.5
            new = [points[0]]
            for i in (1, 2):
                a = (t - knots[i]) / (knots[i + 2] - knots[i])
                new.append(tuple((1 - a) * u + a * v for u, v in zip(points[i - 1], points[i])))
            points = new + points[2:]
            knots.insert(3, t)
        n = len(points)
        return f.add(126, n - 1, 2, 1, 0, 1, 0, *knots, *[1.0] * n, *[c for x, y in points for c in (x, y, z)],
                     0.0, 32.0, 0.0, 0.0, 1.0)

    f.add(122, curve(0.0, False), 0.0, 0.0, 10.0)
    for z in (0.0, 10.0):
        rest = [(32, 0, z), (32, -9, z), (0, -9, z), (0, 0, z)]
        f.trimmed(f.plane((0, 0, z), (1, 0, z), (0, 1, z)),
                  f.chain([curve(z, True)] + [f.line(a, b) for a, b in zip(rest, rest[1:])]))
    for a, b in (((0, 0), (0, -9)), ((0, -9), (32, -9)), ((32, -9), (32, 0))):
        f.side([(*a, 0), (*b, 0), (*b, 10), (*a, 10)])
    return f


def plate(end):
    """A plate of 50 by 50 by 5 with a hole of 10, whose circles end at `end`."""
    f = File()
    f.block((0, 0, 0), (50, 50, 5), skip=(0, 1))
    for z in (0.0, 5.0):
        square = f.polygon([(0, 0, z), (50, 0, z), (50, 50, z), (0, 50, z)])
        hole = f.arc(z, (25, 25), (35, 25), end)
        f.trimmed(f.plane((0, 0, z), (1, 0, z), (0, 1, z)), square, [hole])
    f.add(120, f.line((25, 25, 0), (25, 25, 1)), f.line((35, 25, 0), (35, 25, 5)), 0.0, 6.28319)
    return f


@case
def hole_a_hair_past_its_start():
    return plate((35, 25.00001))


@case
def hole_too_far_past_its_start():
    return plate((35, 25.0011))


@case
def ruled_in_parameters():
    """118 between two lines of 10, trimmed in its parameters to a quarter of its length and half of
    its height of 10."""
    return ruled_between(lambda f, z: f.line((0, 0, z), (10, 0, z)))


@case
def ruled_in_parameters_of_arcs():
    """The parameter of an arc is its angle, which that of a B-spline is not."""
    return ruled_between(lambda f, z: f.circle(float(z), 5))


def ruled_between(curve):
    f = File()
    s = f.add(118, curve(f, 0), curve(f, 10), 0, 0)
    flat = f.polygon([(0.25, 0, 0), (0.5, 0, 0), (0.5, 0.5, 0), (0.25, 0.5, 0)])
    f.add(144, s, 1, 0, f.add(142, 1, s, flat, 0, 1))
    return f


@case
def construction():
    f = File()
    f.block((0, 0, 0), (10, 10, 10))
    f.block((50, 0, 0), (60, 10, 10), status="00000600")
    f.line((0, 0, 0), (1, 1, 1), status="00000600")
    return f


# Each surface type as a wall of something with a known volume.


@case
def capsule():
    """120: a cylinder of 5 and 10 between two half balls."""
    f = File()
    axis = f.line((0, 0, 0), (0, 0, 1))
    m = f.flat()
    f.add(120, axis, f.line((5, 0, 0), (5, 0, 10)), 0.0, 2 * PI)
    f.add(120, axis, f.arc(0.0, (0, 10), (5, 10), (0, 15), matrix=m), 0.0, 2 * PI)
    f.add(120, axis, f.arc(0.0, (0, 0), (0, -5), (5, 0), matrix=m), 0.0, 2 * PI)
    return f


@case
def cone_quarter():
    """120 over a quarter turn: a cone of 6 and 9, closed by two flat sides and its base."""
    f = File()
    f.add(120, f.line((0, 0, 0), (0, 0, 1)), f.line((6, 0, 0), (0, 0, 9)), 0.0, PI / 2)
    f.side([(0, 0, 0), (6, 0, 0), (0, 0, 9)])
    f.side([(0, 0, 0), (0, 6, 0), (0, 0, 9)])
    base = f.plane((0, 0, 0), (1, 0, 0), (0, 1, 0))
    f.trimmed(base, f.chain([f.line((0, 0, 0), (6, 0, 0)), f.arc(0.0, (0, 0), (6, 0), (0, 6)),
                             f.line((0, 6, 0), (0, 0, 0))]))
    return f


def ring(outside):
    """Half of a round section of 3 about an axis at 10, closed by a cylinder of 10."""
    f = File()
    axis = f.line((0, 0, 0), (0, 0, 1))
    ends = ((10, -3), (10, 3)) if outside else ((10, 3), (10, -3))
    f.add(120, axis, f.arc(0.0, (10, 0), *ends, matrix=f.flat()), 0.0, 2 * PI)
    f.add(120, axis, f.line((10, 0, -3), (10, 0, 3)), 0.0, 2 * PI)
    return f


@case
def ring_outside():
    return ring(True)


@case
def ring_inside():
    return ring(False)


def slim(torus):
    """A ring from 18.5 to 20 about Z and 2 high, whose outside is a half round of 1: flat above
    and below as far as 19."""
    f = File()
    axis = f.line((0, 0, 0), (0, 0, 1))
    f.add(120, axis, f.line((18.5, 0, -1), (18.5, 0, 1)), 0.0, 2 * PI)
    for z in (-1.0, 1.0):
        f.trimmed(f.plane((0, 0, z), (1, 0, z), (0, 1, z)), f.circle(z, 19), [f.circle(z, 18.5)])
    torus(f, axis)
    return f


@case
def ring_slim():
    return slim(lambda f, axis: f.add(120, axis, f.arc(0.0, (19, 0), (19, -1), (19, 1), matrix=f.flat()), 0.0, 2 * PI))


@case
def ring_slim_of_circles():
    """The half round is a trimmed surface between two circles, without a seam."""
    def torus(f, axis):
        s = f.add(120, axis, f.arc(0.0, (19, 0), (19, -1), (19, 1), matrix=f.flat()), 0.0, 2 * PI)
        f.trimmed(s, f.circle(-1.0, 19), [f.circle(1.0, 19)])
    return slim(torus)


def bend(circles):
    """A quarter of a ring of 10 with a round section of 3 about Z, half of it on either side of X;
    `circles` leaves its seam out."""
    f = File()
    c, s = math.cos(PI / 4), math.sin(PI / 4)
    section = [f.arc(0.0, (10, 0), (13, 0), (13, 0), matrix=f.matrix((c, w * s, 0), (0, 0, 1), (w * s, -c, 0), (0, 0, 0)))
               for w in (-1, 1)]
    tube = f.add(120, f.line((0, 0, 0), (0, 0, 1)), section[0], 0.0, PI / 2)
    if circles:
        f.trimmed(tube, section[0], [section[1]])
    for w, e in zip((-1, 1), section):
        f.trimmed(f.plane((0, 0, 0), (c, w * s, 0), (0, 0, 1)), e)
    return f


@case
def bend_with_a_seam():
    return bend(False)


@case
def bend_of_circles():
    return bend(True)


@case
def torus():
    f = File()
    f.add(120, f.line((0, 0, 0), (0, 0, 1)), f.arc(0.0, (10, 0), (13, 0), (13, 0), matrix=f.flat()), 0.0, 2 * PI)
    return f


@case
def spindle():
    """120 with a B-spline: r = 2 z (10 - z) / 10, a parabola from pole to pole."""
    f = File()
    c = f.add(126, 2, 2, 1, 0, 1, 0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 10.0, 0.0, 5.0,
              0.0, 0.0, 10.0, 0.0, 1.0, 0.0, -1.0, 0.0)
    f.add(120, f.line((0, 0, 0), (0, 0, 1)), c, 0.0, 2 * PI)
    return f


@case
def ball_drilled():
    """A ball of 13 (120) with two round holes, given as a surface without an outer edge, and the
    wall of 5 between the holes."""
    f = File()
    axis = f.line((0, 0, 0), (0, 0, 1))
    ball = f.add(120, axis, f.arc(0.0, (0, 0), (0, -13), (0, 13), matrix=f.flat()), 0.0, 2 * PI)
    f.trimmed(ball, 0, [f.circle(-12.0, 5), f.circle(12.0, 5)])
    f.add(120, axis, f.line((5, 0, -12), (5, 0, 12)), 0.0, 2 * PI)
    return f


def prism_of(f, curve, chord=None):
    """Caps and walls (122) over a curve that `chord` closes."""
    up = f.matrix((1, 0, 0), (0, 1, 0), (0, 0, 1), (0, 0, 10))
    low, top = curve(0), curve(up)
    if chord:
        a, b = chord
        lift = [tuple(p[:2]) + (10,) for p in chord]
        f.prism(f.chain([low, f.line(a, b)]), f.chain([top, f.line(*lift)]), None)
        f.side([a, b, lift[1], lift[0]])
    else:
        f.prism(low, top, None)
    return low


@case
def prism_ellipse():
    f = File()

    def curve(m):
        return f.add(104, 1 / 25, 0.0, 1 / 9, 0.0, 0.0, -1.0, 0.0, 5.0, 0.0, 5.0, 0.0, form=1, matrix=m)

    low = prism_of(f, curve)
    f.add(122, low, 5.0, 0.0, 10.0)
    return f


@case
def prism_parabola():
    f = File()

    def curve(m):
        return f.add(104, 1 / 8, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, -4.0, 2.0, 4.0, 2.0, form=3, matrix=m)

    low = prism_of(f, curve, ((4, 2, 0), (-4, 2, 0)))
    f.add(122, low, -4.0, 2.0, 10.0)
    return f


@case
def prism_hyperbola():
    f = File()

    def curve(m):
        return f.add(104, 1 / 16, 0.0, -1 / 9, 0.0, 0.0, -1.0, 0.0, 5.0, -2.25, 5.0, 2.25, form=2, matrix=m)

    low = prism_of(f, curve, ((5, 2.25, 0), (5, -2.25, 0)))
    f.add(122, low, 5.0, -2.25, 10.0)
    return f


@case
def prism_spline():
    """112: y = x3 from 0 to 1 in units of 10, closed by the straight line."""
    f = File()

    def curve(m):
        return f.add(112, 3, 2, 2, 1, 0.0, 10.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.01, 0.0, 0.0, 0.0, 0.0,
                     10.0, 1.0, 0.0, 0.0, 10.0, 3.0, 0.6, 0.06, 0.0, 0.0, 0.0, 0.0, matrix=m)

    low = prism_of(f, curve, ((10, 10, 0), (0, 0, 0)))
    f.add(122, low, 0.0, 0.0, 10.0)
    return f


@case
def prism_polyline():
    """106 form 63 as the edge of the caps, and walls of flat faces: an L."""
    f = File()
    flat = [(0, 0), (20, 0), (20, 5), (5, 5), (5, 15), (0, 15)]
    low, top = [f.add(106, 1, 7, z, *[float(c) for p in flat + flat[:1] for c in p], form=63) for z in (0.0, 10.0)]
    f.prism(low, top, None)
    for a, b in zip(flat, flat[1:] + flat[:1]):
        f.side([(*a, 0), (*b, 0), (*b, 10), (*a, 10)])
    return f


def twisted(f):
    """A block of 10 by 10 without its top, whose corners stand at 10, 10, 20 and 10."""
    a, b, c, d = (0, 0), (10, 0), (10, 10), (0, 10)
    h = {a: 10, b: 10, c: 20, d: 10}
    f.side([(*p, 0) for p in (a, b, c, d)])
    for p, q in ((a, b), (b, c), (c, d), (d, a)):
        f.side([(*p, 0), (*q, 0), (*q, h[q]), (*p, h[p])])


@case
def top_ruled():
    """118 between two lines: z = 10 + x y / 10."""
    f = File()
    twisted(f)
    f.add(118, f.line((0, 0, 10), (10, 0, 10)), f.line((10, 10, 20), (0, 10, 10)), 1, 0)
    return f


@case
def top_net():
    """128 that is larger than the part of it that is used."""
    f = File()
    twisted(f)
    p = [(x, y, 10 + x * y / 10) for y in (-10, 10, 30) for x in (0, 20)]
    f.add(128, 1, 2, 1, 1, 0, 0, 1, 0, 0, 0.0, 0.0, 2.0, 2.0, 0.0, 0.0, 1.0, 2.0, 2.0, *[1.0] * 6,
          *[float(c) for q in p for c in q], 0.0, 1.0, 0.5, 1.0)
    return f


@case
def top_spline():
    """114 of two by one patches with the same shape."""
    f = File()
    twisted(f)
    none = [0.0] * 48
    values = []
    for x0 in (0.0, 5.0):
        x = [x0, 1.0, 0.0, 0.0] + [0.0] * 12
        y = [0.0, 0.0, 0.0, 0.0, 1.0] + [0.0] * 11
        z = [10.0, 0.0, 0.0, 0.0, x0 / 10, 0.1] + [0.0] * 10
        values += x + y + z + none
    f.add(114, 3, 1, 2, 1, 0.0, 5.0, 10.0, 0.0, 10.0, *values, *none, *none)
    return f


@case
def frustum_ruled():
    """118 between two circles of 10 and 5."""
    f = File()
    low, top = f.circle(0.0, 10), f.circle(10.0, 5)
    f.prism(low, top, None)
    f.add(118, low, top, 0, 0)
    return f


@case
def pin_offset():
    """140: the wall of a pin of 10 as the offset by 2 of a cylinder of 8 (120)."""
    return pin_of(1.0)


@case
def pin_offset_from_the_middle():
    """The same with the vector of the outside in the middle of the parameters."""
    return pin_of(-1.0)


def pin_of(toward):
    f = File()
    low, top = f.circle(0.0, 10), f.circle(10.0, 10)
    f.prism(low, top, None)
    s = f.add(120, f.line((0, 0, 0), (0, 0, 1)), f.line((8, 0, 0), (8, 0, 10)), 0.0, 2 * PI)
    o = f.add(140, toward, 0.0, 0.0, 2.0, s)
    up = f.line((10, 0, 0), (10, 0, 10))
    down = f.line((10, 0, 10), (10, 0, 0))
    back = f.arc(-10.0, (0, 0), (-10, 0), (-10, 0), matrix=f.matrix((-1, 0, 0), (0, 1, 0), (0, 0, -1), (0, 0, 0)))
    f.trimmed(o, f.chain([low, up, back, down]))
    return f


@case
def pin_bounded():
    """190 and 192 with 143 and 141, one curve against its sense."""
    f = File()
    low, top = f.circle(0.0, 10), f.circle(10.0, 10)
    up = f.line((10, 0, 0), (10, 0, 10))
    down = f.line((10, 0, 10), (10, 0, 0))
    origin, z = f.point((0, 0, 0)), f.direction((0, 0, 1))
    wall = f.add(192, origin, z, 10.0)

    def face(s, *uses):
        b = f.add(141, 0, 0, s, len(uses), *[v for c, turn in uses for v in (c, turn, 0)])
        f.add(143, 0, s, 1, b)

    face(wall, (low, 1), (up, 1), (top, 2), (down, 1))
    face(f.level((0, 0, 0), (0, 0, 1)), (low, 1))
    face(f.level((0, 0, 10), (0, 0, 1)), (top, 1))
    return f


@case
def cone_bounded():
    """194 with half an angle of 45 degrees from a radius of 10 to its apex."""
    f = File()
    low = f.circle(0.0, 10)
    cone = f.add(194, f.point((0, 0, 0)), f.direction((0, 0, -1)), 10.0, 45.0)
    f.trimmed(cone, low)
    f.trimmed(f.plane((0, 0, 0), (1, 0, 0), (0, 1, 0)), low)
    return f


@case
def ball_and_torus():
    """196 and 198, which stand alone, apart from each other."""
    f = File()
    f.add(196, f.point((0, 0, 0)), 3.0)
    f.add(198, f.point((100, 0, 0)), f.direction((1, 1, 0)), 10.0, 2.0)
    return f


@case
def plane_with_an_edge():
    """108 with a boundary of its own, and one without."""
    f = File()
    c = f.circle(0.0, 5)
    f.add(108, 0.0, 0.0, 2.0, 0.0, c, 0.0, 0.0, 0.0, 1.0, form=1)
    f.add(108, 0.0, 0.0, 1.0, 5.0, 0, 0.0, 0.0, 0.0, 1.0)
    return f


@case
def malformed():
    """Entities with wrong numbers and references beside a sound cube."""
    f = File()
    f.block((0, 0, 0), (10, 10, 10))
    f.add(100, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0)
    f.add(110, 0.0, 0.0, 0.0)
    f.add(126, 1000000, 3, 0, 0, 0, 0, 0.0)
    f.add(128, 1, 1, 1, 1, 0, 0, 1, 0, 0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0, -1.0, 1.0, 1.0,
          *[0.0] * 12, 0.0, 1.0, 0.0, 1.0)
    f.add(144, 9999, 0, 0, 0)
    f.add(120, 1, 1, 0.0, 1.0)
    f.add(102, 1, 2 * len(f.all) + 1)
    f.add(196, 1, 3.0)
    return f


def main():
    check = "--check" in sys.argv[1:]
    stale = []
    for name, make in CASES.items():
        path = HERE / (name + ".igs")
        text = make().text()
        if check:
            if not path.exists() or path.read_bytes() != text.encode("ascii"):
                stale.append(path.name)
        else:
            path.write_bytes(text.encode("ascii"))
    known = {n + ".igs" for n in CASES}
    stale += [p.name + " (nobody makes it)" for p in HERE.glob("*.igs") if p.name not in known]
    if stale:
        sys.exit("not up to date: " + ", ".join(stale))
    print("%d files %s" % (len(CASES), "are up to date" if check else "written"))


if __name__ == "__main__":
    main()
