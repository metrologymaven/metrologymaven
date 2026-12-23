#!/usr/bin/env python3
"""Planted minimum zones for KRN.MZ.EXT.CONE, .PLAN, .ELL and .CURVE (CC-BY-4.0 project data).

Writes cases.txt in fixtures/fit/mz-cone-v1, mz-plan-v1, mz-ell-v1 and mz-curve-v1. Nothing here runs the Rust code:
stdlib only, every value in Decimal at 60 digits, never with the platform libm.

1. A nominal shape is drawn. Places on it are known with their normal, so a point at the signed distance
   e from the shape is the place plus e times the normal, and the first-order change of e with a motion of
   the shape or a change of its lengths is minus the speed of the place along the normal.
2. With n free parameters n + 1 places are drawn. Their n + 1 rows of n such changes have a vector m with
   m^T G = 0. The points are put at e = sign(m_k) w / 2. Then |m| are the multipliers of "the largest |e|
   is least": the shape is the minimum-zone one to first order and w the width of its zone. Places are
   drawn again until every |m_k| is at least 0.02 of their sum, so that n + 1 contacts hold it alone
   (`full`). For the rectangle, whose sides move freely, m has zeros: the width is w and the rest of the
   shape is not fixed (`width`).
3. Every other point is at a random distance of at most 0.8 w / 2.
4. `lobes`: e = (w / 2) cos(k theta) on five sections of a cone. The 2 k extremes of a section, with
   equal multipliers of alternating sign, balance every change for k >= 3, so the width is w.
5. Every coordinate is rounded once to binary64, which moves the answer by some 1e-17 m at these sizes
   (1e-15 m for the cases a metre away).
6. A curve is a list of corners that are rounded first. Two outlines: a wing section of 50 mm with a blunt
   end, and a cam; and one open arc. The script checks with every piece that the distance of each point is
   what was planted.

Lines (hex = 16 lowercase hex digits of an IEEE-754 double):
  case <name>
  kind cone | slot | rect | ellipse | curve
  nominal <x y per corner>         curve: where it is given
  closed 0 | 1                     curve
  points <x y z per point>
  fixed <hex>                      given half-angle, slot width or corner radius (optional)
  corner sharp | fixed | free      rectangle
  full 0 | 1                       whether the contacts fix the whole shape
  width <hex>                      the width of the zone
  contacts <index:side ...>        ascending; side 0 outside (only with full 1)
  ref <hex ...>                    cone: axis 3, foot of the centroid's place on the axis 3, half-angle;
                                   slot: centre 2, direction 2, length, width; rect: the same and corner
                                   radius; ellipse: centre 2, direction 2, a, b; curve: shift 2, turn
  end
"""

import random
import struct
import sys
from decimal import Decimal, getcontext
from fractions import Fraction
from pathlib import Path

from make_mcc_cyl_fixtures import PI, basis, cross, dec, dot, sin_cos, unit

getcontext().prec = 60
HERE = Path(__file__).parent
D = Decimal
UM = D("1e-6")


def u01(rng):
    return D(rng.getrandbits(52)) / D(2**52)


def hx(x):
    return "%016x" % struct.unpack("<Q", struct.pack("<d", float(Fraction(x))))[0]


def null_vector(rows):
    """m with m^T rows = 0 for n + 1 rows of n numbers, or None when it is not unique."""
    n = len(rows[0])
    # Eliminate on the transposed system: n equations, n + 1 unknowns.
    m = [[rows[k][i] for k in range(n + 1)] for i in range(n)]
    lead = []
    r = 0
    for col in range(n + 1):
        piv = max(range(r, n), key=lambda i: abs(m[i][col]), default=None) if r < n else None
        if piv is None or abs(m[piv][col]) < D("1e-30"):
            continue
        m[r], m[piv] = m[piv], m[r]
        p = m[r][col]
        m[r] = [x / p for x in m[r]]
        for i in range(n):
            if i != r:
                f = m[i][col]
                m[i] = [x - f * y for x, y in zip(m[i], m[r])]
        lead.append(col)
        r += 1
    free = [c for c in range(n + 1) if c not in lead]
    if len(free) != 1:
        return None
    out = [D(0)] * (n + 1)
    out[free[0]] = D(1)
    for i, c in enumerate(lead):
        out[c] = -m[i][free[0]]
    s = sum(abs(x) for x in out)
    return [x / s for x in out]


class Cone:
    def __init__(self, rng, far, degrees=None):
        self.d = unit([2 * u01(rng) - 1 for _ in range(3)])
        self.e1, self.e2 = basis(self.d)
        self.p = [far * (2 * u01(rng) - 1) for _ in range(3)]
        self.al = (dec(degrees) if degrees else 5 + 55 * u01(rng)) * PI / 180
        self.sn, self.cs = sin_cos(self.al)
        self.r = D("0.008") + D("0.01") * u01(rng)
        # Half the length along the generator, which stays clear of the apex.
        self.h = min(D("0.015"), D("0.7") * self.r / self.sn)

    def place(self, rng):
        return self.at(2 * PI * u01(rng), self.h * (2 * u01(rng) - 1))

    def at(self, theta, s):
        sn, cs = sin_cos(theta)
        out = [cs * a + sn * b for a, b in zip(self.e1, self.e2)]
        rho, z = self.r + s * self.sn, s * self.cs
        f = [p + z * d + rho * o for p, d, o in zip(self.p, self.d, out)]
        return f, [self.cs * o - self.sn * d for o, d in zip(out, self.d)], s

    def changes(self, place, fixed):
        f, n, s = place
        w = [a - b for a, b in zip(f, self.p)]
        g = [-dot(cross(a, w), n) / self.h for a in (self.e1, self.e2)]
        g += [-dot(a, n) for a in (self.e1, self.e2)] + [D(-1)]
        return g if fixed else g + [-s / self.h]

    def ref(self):
        return self.d + self.p + [self.al]


class Outline:
    """A box of half lengths p and q grown by r: a slot for q = 0."""

    def __init__(self, rng, far, kind, corner):
        self.kind = kind
        self.turn = PI * u01(rng)
        self.sn, self.cs = sin_cos(self.turn)
        self.c = [far * (2 * u01(rng) - 1) for _ in range(2)]
        self.p = D("0.02") + D("0.02") * u01(rng)
        if kind == "slot":
            self.q, self.r = D(0), D("0.004") + D("0.01") * u01(rng)
        else:
            self.q = D("0.006") + D("0.01") * u01(rng)
            self.r = D(0) if corner == "sharp" else D("0.003") + D("0.003") * u01(rng)

    def place(self, rng, segment=None):
        """A place on a side or a corner arc in turn, clear of the ends."""
        k = rng.randrange(8) if segment is None else segment % 8
        if self.r == 0:
            k -= k % 2
        if self.kind == "slot" and k in (2, 6):
            k += 1
        t = D("0.05") + D("0.9") * u01(rng)
        corners = [(self.p, -self.q), (self.p, self.q), (-self.p, self.q), (-self.p, -self.q)]
        dirs = [(D(0), D(-1)), (D(1), D(0)), (D(0), D(1)), (D(-1), D(0))]
        j = k // 2
        if k % 2 == 0:
            n = dirs[j]
            a, b = corners[(j + 3) % 4], corners[j]
            f = [a[i] + t * (b[i] - a[i]) + self.r * n[i] for i in range(2)]
        else:
            sn, cs = sin_cos(t * PI / 2)
            n = [cs * a + sn * b for a, b in zip(dirs[j], dirs[(j + 1) % 4])]
            f = [corners[j][i] + self.r * n[i] for i in range(2)]
        return f, n

    def changes(self, place, fixed):
        f, n = place
        g = [-n[0], -n[1], -(n[1] * f[0] - n[0] * f[1]) / self.p]
        if self.kind == "slot":
            return g + [-abs(n[0])] + ([] if fixed else [D(-1)])
        return g + [-abs(n[0]), -abs(n[1])] + ([] if fixed else [abs(n[0]) + abs(n[1]) - 1])

    def space(self, x):
        return [self.c[0] + self.cs * x[0] - self.sn * x[1], self.c[1] + self.sn * x[0] + self.cs * x[1], D(0)]

    def ref(self):
        lengths = [2 * self.p, 2 * self.r] if self.kind == "slot" else [2 * (self.p + self.r), 2 * (self.q + self.r), self.r]
        if self.kind != "slot" and lengths[0] < lengths[1]:
            raise SystemExit("the long side comes first")
        return self.c + [self.cs, self.sn] + lengths


class Ellipse(Outline):
    def __init__(self, rng, far, ratio):
        self.kind = "ellipse"
        self.turn = PI * u01(rng)
        self.sn, self.cs = sin_cos(self.turn)
        self.c = [far * (2 * u01(rng) - 1) for _ in range(2)]
        self.a = D("0.01") + D("0.03") * u01(rng)
        self.b = self.a * dec(ratio)

    def place(self, rng, segment=None):
        return self.at(2 * PI * u01(rng))

    def at(self, t):
        sn, cs = sin_cos(t)
        return [self.a * cs, self.b * sn], unit([self.b * cs, self.a * sn, D(0)])[:2]

    def changes(self, place, fixed):
        f, n = place
        g = [-n[0], -n[1], -(n[1] * f[0] - n[0] * f[1]) / self.a]
        return g + [-n[0] * f[0] / self.a, -n[1] * f[1] / self.b]

    def ref(self):
        return self.c + [self.cs, self.sn, self.a, self.b]


class Curve(Outline):
    """A nominal of straight pieces, turned about the origin and shifted."""

    def __init__(self, rng, far, corners, closed, turn):
        self.kind = "curve"
        self.closed = closed
        self.corners = [[dec(float(x)) for x in c] for c in corners]
        self.turn = dec(turn)
        self.sn, self.cs = sin_cos(self.turn)
        self.c = [far * (2 * u01(rng) - 1) for _ in range(2)]
        n = len(corners)
        self.pieces = [(self.corners[i], self.corners[(i + 1) % n]) for i in range(n if closed else n - 1)]
        area = sum(a[0] * b[1] - a[1] * b[0] for a, b in self.pieces)
        # Outward for a closed curve, to the left for an open one.
        self.flip = D(-1) if closed and area > 0 else D(1)

    def normal(self, a, b):
        d = unit([b[0] - a[0], b[1] - a[1], D(0)])
        return [-d[1] * self.flip, d[0] * self.flip]

    def place(self, rng, segment=None):
        a, b = self.pieces[rng.randrange(len(self.pieces)) if segment is None else segment % len(self.pieces)]
        t = D("0.1") + D("0.8") * u01(rng)
        return [a[i] + t * (b[i] - a[i]) for i in range(2)], self.normal(a, b)

    def changes(self, place, fixed):
        f, n = place
        return [-n[0], -n[1], -(n[1] * f[0] - n[0] * f[1]) * 50]

    def check(self, place, e):
        x = [a + e * b for a, b in zip(*place)]
        least = None
        for a, b in self.pieces:
            d = [b[0] - a[0], b[1] - a[1]]
            t = ((x[0] - a[0]) * d[0] + (x[1] - a[1]) * d[1]) / (d[0] ** 2 + d[1] ** 2)
            t = min(max(t, D(0)), D(1))
            r = ((x[0] - a[0] - t * d[0]) ** 2 + (x[1] - a[1] - t * d[1]) ** 2).sqrt()
            least = r if least is None or r < least else least
        if abs(least - abs(e)) > D("1e-40"):
            raise SystemExit("a point is nearer to another piece")

    def ref(self):
        return self.c + [self.turn]


def wing():
    """Clockwise from the blunt end: the lower side to the nose and back on the upper one."""
    def half(x):
        return D("0.12") * 5 * (D("0.2969") * x.sqrt() - D("0.1260") * x - D("0.3516") * x**2 + D("0.2843") * x**3 - D("0.1015") * x**4)

    xs = [(1 - sin_cos(PI * k / 2 / 40)[1]) for k in range(41)]
    lower = [[x, -half(x) + D("0.04") * x * (1 - x)] for x in reversed(xs)]
    upper = [[x, half(x) + D("0.04") * x * (1 - x)] for x in xs[1:]]
    return [[D("0.05") * a for a in c] for c in lower + upper]


def cam():
    out = []
    for k in range(180):
        t = 2 * PI * k / 180
        sn, cs = sin_cos(t)
        lift = D("0.004") * (1 + cs) ** 3 / 8 + D("0.0005") * sin_cos(2 * t)[0]
        r = D("0.015") + lift
        out.append([r * cs, r * sn])
    return out


def arc():
    out = []
    for k in range(60):
        sn, cs = sin_cos(PI * k / 59)
        out.append([D("0.03") * cs, D("0.012") * sn * (1 + cs / 4)])
    return out


def point(shape, place, e):
    f, n = place[0], place[1]
    x = [a + e * b for a, b in zip(f, n)]
    return x if isinstance(shape, Cone) else shape.space(x)


def case(name, kind, shape, points, w, full, contacts=(), fixed=None, corner=None):
    out = [f"case {name}", f"kind {kind}"]
    if kind == "curve":
        out += ["nominal " + " ".join(hx(x) for c in shape.corners for x in c), f"closed {int(shape.closed)}"]
    out.append("points " + " ".join(hx(x) for p in points for x in p))
    if fixed is not None:
        out.append(f"fixed {hx(fixed)}")
    if corner:
        out.append(f"corner {corner}")
    out += [f"full {int(full)}", f"width {hx(w)}"]
    if full:
        out.append("contacts " + " ".join(f"{i}:{s}" for i, s in sorted(contacts)))
    out += ["ref " + " ".join(hx(x) for x in shape.ref()), "end"]
    return "\n".join(out)


def planted(name, kind, shape, rng, n, w, fixed=None, corner=None, full=True):
    w = dec(w)
    held = fixed is not None or corner == "sharp"
    count = len(shape.changes(shape.place(rng), held)) + 1
    for _ in range(100000):
        places = [shape.place(rng) for _ in range(count)]
        m = null_vector([shape.changes(p, held) for p in places])
        if m is not None and (min(abs(x) for x in m) >= D("0.02") or not full):
            break
    else:
        raise SystemExit(f"{name}: no contacts")
    points = [(point(shape, p, w / 2 if x > 0 else -w / 2), k) for k, (p, x) in enumerate(zip(places, m))]
    for k in range(n):
        p = shape.place(rng) if isinstance(shape, (Cone, Ellipse)) else shape.place(rng, k)
        e = D("0.4") * w * (2 * u01(rng) - 1)
        if kind == "curve":
            shape.check(p, e)
        points.append((point(shape, p, e), None))
    rng.shuffle(points)
    contacts = [(i, 0 if m[k] > 0 else 1) for i, (_, k) in enumerate(points) if k is not None]
    return case(name, kind, shape, [p for p, _ in points], w, full, contacts, fixed, corner)


def write(folder, cases):
    path = HERE / folder / "cases.txt"
    text = "# Generated by make_mz_ext_fixtures.py; do not edit.\n" + "\n".join(cases) + "\n"
    if "--check" in sys.argv:
        if not path.is_file() or path.read_text(encoding="ascii") != text:
            raise SystemExit(f"{folder}: stale")
        return
    path.parent.mkdir(exist_ok=True)
    path.write_text(text, encoding="ascii", newline="\n")


def cones():
    out = []
    for k, (degrees, n, w, far, fixed) in enumerate([
        (5, 60, "1e-5", 0, False), (15, 200, "2e-6", 0, False), (30, 40, "3e-5", 0, False), (45, 300, "5e-7", 0, False),
        (60, 100, "1e-5", 1, False), (20, 80, "1e-4", 1, False), (30, 60, "1e-5", 0, True), (60, 200, "2e-6", 1, True),
    ]):
        rng = random.Random(f"mz-cone-v1/{k}")
        c = Cone(rng, D(far), degrees)
        out.append(planted(f"planted-{k}", "cone", c, rng, n, w, c.al if fixed else None))
    for lobes, degrees in [(3, 10), (5, 45)]:
        rng = random.Random(f"mz-cone-v1/lobes-{lobes}")
        c = Cone(rng, D(0), degrees)
        w = dec("1.2e-5")
        points = []
        for s in (-1, D("-0.5"), 0, D("0.5"), 1):
            for j in range(8 * lobes):
                _, e = sin_cos(PI * j / 4)
                points.append(point(c, c.at(2 * PI * j / (8 * lobes), c.h * s), e * w / 2))
        out.append(case(f"lobes-{lobes}", "cone", c, points, w, False))
    return out


def outlines():
    out = []
    for k, (kind, corner, n, w, far, fixed) in enumerate([
        ("slot", None, 120, "1e-5", 0, False), ("slot", None, 300, "1e-6", 1, False), ("slot", None, 120, "5e-5", 0, True),
        ("rect", "sharp", 120, "1e-5", 0, False), ("rect", "sharp", 400, "1e-6", 1, False),
        ("rect", "sharp", 100, "2e-4", 0, False), ("rect", "fixed", 160, "1e-5", 0, True),
        ("rect", "free", 160, "1e-5", 0, False), ("rect", "free", 400, "2e-6", 1, False),
    ]):
        rng = random.Random(f"mz-plan-v1/{k}")
        s = Outline(rng, D(far), kind, corner)
        given = None if not fixed else 2 * s.r if kind == "slot" else s.r
        out.append(planted(f"{kind}-{corner or 'width'}-{k}", kind, s, rng, n, w, given, corner, corner != "sharp"))
    return out


def ellipses():
    out = []
    for k, (ratio, n, w, far) in enumerate([
        ("0.3", 80, "1e-5", 0), ("0.5", 200, "1e-6", 0), ("0.7", 40, "4e-5", 1), ("0.85", 300, "2e-6", 0), ("0.95", 100, "1e-5", 1),
    ]):
        rng = random.Random(f"mz-ell-v1/{k}")
        out.append(planted(f"planted-{k}", "ellipse", Ellipse(rng, D(far), ratio), rng, n, w))
    return out


def curves():
    out = []
    for k, (name, corners, closed, n, w, far, turn) in enumerate([
        ("wing", wing(), True, 200, "1e-5", D("0.002"), "0.03"), ("wing", wing(), True, 320, "2e-6", D(1), "2.2"),
        ("cam", cam(), True, 360, "2e-5", D("0.001"), "-0.4"), ("cam", cam(), True, 180, "1e-6", D("0.5"), "-3"),
        ("arc", arc(), False, 118, "1e-5", D("0.001"), "0.05"),
    ]):
        rng = random.Random(f"mz-curve-v1/{k}")
        out.append(planted(f"{name}-{k}", "curve", Curve(rng, far, corners, closed, turn), rng, n, w))
    return out


if __name__ == "__main__":
    write("mz-cone-v1", cones())
    write("mz-plan-v1", outlines())
    write("mz-ell-v1", ellipses())
    write("mz-curve-v1", curves())
