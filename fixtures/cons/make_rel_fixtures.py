#!/usr/bin/env python3
"""Independent reference values for KRN.CONS.REL.MATH (AC-1, CC-BY-4.0).

Writes `fixtures/cons/rel-v1/<variant>.tsv`, 500 seeded cases for each of the 14 relationships.
Half of the cases lie 1.7 km from the origin. The references are computed with 60 digits from the
doubles in the file. The angles and the distances from a line, a circle and a cylinder and between lines
use other formulas than the program: feet of perpendiculars and half angles instead of cross products and
atan2. For the other seven the definition leaves no second formula, so those files check the arithmetic
and the order of the features, not the idea.

A third of the directions are not of unit length. Every fifth angle is close to 0 and every fifth close
to a right angle, down to 1e-9 rad. Half of the parallel things are tilted by up to 1e-3 rad, so that it
counts from which feature the distance is taken.

Run: python3 fixtures/cons/make_rel_fixtures.py [--check]
Licence: CC-BY-4.0.
"""

from __future__ import annotations

from decimal import Decimal, getcontext
import math
import random
import sys
from pathlib import Path

getcontext().prec = 60

HERE = Path(__file__).resolve().parent / "rel-v1"
SEED = 2026121501
N_CASES = 500
KM = 1000.0

D = Decimal


def dec(v):
    return tuple(D(x) for x in v)


def dot(a, b):
    return sum((x * y for x, y in zip(a, b)), D(0))


def sub(a, b):
    return tuple(x - y for x, y in zip(a, b))


def add(a, b, t):
    return tuple(x + t * y for x, y in zip(a, b))


def norm(a):
    return dot(a, a).sqrt()


def unit(a):
    n = norm(a)
    return tuple(x / n for x in a)


def arctan(x: Decimal) -> Decimal:
    """By halving the angle until the series converges fast."""
    halvings = 0
    while abs(x) > D("0.01"):
        x = x / (1 + (1 + x * x).sqrt())
        halvings += 1
    total, term, k = D(0), x, 1
    while abs(term) > D(10) ** -58:
        total += term / k if k % 4 == 1 else -term / k
        term *= x * x
        k += 2
    return total * 2**halvings


PI = 16 * arctan(D(1) / 5) - 4 * arctan(D(1) / 239)


def arccos(c: Decimal) -> Decimal:
    """For 0 <= c <= 1, by the half angle: tan(a / 2)^2 = (1 - c) / (1 + c)."""
    return 2 * arctan(((1 - c) / (1 + c)).sqrt()) if c < 1 else D(0)


def power_of_ten(x: float) -> float:
    """`10 ** x`, rounded correctly. The one of the C library differs between platforms in the last bit."""
    return float(D(10) ** D(x))


def cos_sin(t: float) -> tuple[float, float]:
    """For a small angle, rounded correctly, for the same reason."""
    total, term, k = [D(0), D(0)], D(1), 0
    while abs(term) > D(10) ** -58:
        total[k % 2] += term if k % 4 < 2 else -term
        k += 1
        term *= D(t) / k
    return float(total[0]), float(total[1])


class Draw:
    def __init__(self, rng: random.Random, far: bool, i: int):
        self.rng = rng
        self.i = i
        self.base = tuple(rng.choice((-KM, KM)) for _ in range(3)) if far else (0.0, 0.0, 0.0)

    def direction(self):
        while True:
            v = tuple(self.rng.uniform(-1.0, 1.0) for _ in range(3))
            n = math.sqrt(sum(x * x for x in v))
            if 0.25 < n:
                return tuple(x / n for x in v)

    def stored(self, d):
        """`d` as a feature has it, or longer or shorter."""
        scale = power_of_ten(self.rng.uniform(-3.0, 3.0)) if self.rng.random() < 1 / 3 else 1.0
        return tuple(x * scale for x in d)

    def across(self, d):
        """A unit direction square to `d`, as far as doubles allow."""
        while True:
            v, u = dec(self.direction()), unit(dec(d))
            v = add(v, u, -dot(v, u))
            if norm(v) > D("0.1"):
                return tuple(float(x) for x in unit(v))

    def leaning(self, a, b, least, most):
        """`a`, turned toward `b`, which is square to it, by 10^least to 10^most rad."""
        cos, sin = cos_sin(power_of_ten(self.rng.uniform(least, most)))
        return tuple(x * cos + y * sin for x, y in zip(a, b))

    def second(self, a, i):
        """A direction for an angle with `a`: near parallel, near square, or any."""
        if i % 5 == 3:
            return self.leaning(a, self.across(a), -9.0, -2.0)
        if i % 5 == 4:
            return self.leaning(self.across(a), a, -9.0, -2.0)
        return self.direction()

    def point(self):
        return tuple(b + self.rng.uniform(-2.0, 2.0) for b in self.base)

    def radius(self):
        return power_of_ten(self.rng.uniform(-5.0, 0.2))


def angle_between(a, b):
    return arccos(min(D(1), abs(dot(unit(a), unit(b)))))


def foot(q, p, d):
    u = unit(d)
    return add(p, u, dot(sub(q, p), u))


def point_point(g):
    a, b = g.point(), g.point()
    return [a, b], [norm(sub(dec(a), dec(b)))]


def deviation_along(g):
    a, b, t = g.point(), g.point(), g.direction()
    return [a, b, t], [dot(sub(dec(a), dec(b)), unit(dec(t)))]


def point_line(g):
    q, p, d = g.point(), g.point(), g.stored(g.direction())
    return [q, p, d], [norm(sub(dec(q), foot(dec(q), dec(p), dec(d))))]


def point_plane(g):
    q, p, n = g.point(), g.point(), g.stored(g.direction())
    while True:
        t = g.direction()
        cosine = dot(unit(dec(t)), unit(dec(n)))
        if abs(cosine) > D("0.15"):
            break
    s = dot(sub(dec(q), dec(p)), unit(dec(n)))
    return [q, p, n, t], [s if cosine > 0 else -s]


def point_circle(g):
    q, c, n, r = g.point(), g.point(), g.stored(g.direction()), g.radius()
    dq, dc, un = dec(q), dec(c), unit(dec(n))
    axial = dot(sub(dq, dc), un)
    in_plane = add(dq, un, -axial)
    # The nearest point of the circle.
    nearest = add(dc, unit(sub(in_plane, dc)), D(r))
    return [q, c, n, (r,)], [norm(sub(dq, nearest)), norm(sub(in_plane, dc)) - D(r), abs(axial)]


def point_cylinder(g):
    q, p, d, r = g.point(), g.point(), g.stored(g.direction()), g.radius()
    return [q, p, d, (r,)], [norm(sub(dec(q), foot(dec(q), dec(p), dec(d)))) - D(r)]


def point_sphere(g):
    q, c, r = g.point(), g.point(), g.radius()
    return [q, c, (r,)], [norm(sub(dec(q), dec(c))) - D(r)]


def line_line(g):
    p, q, a, b = g.point(), g.point(), g.direction(), g.direction()
    while angle_between(dec(a), dec(b)) < D("0.1"):
        b = g.direction()
    if g.i % 5 == 3:
        b = g.leaning(a, g.across(a), -2.0, -1.0)
    return p, g.stored(a), q, g.stored(b)


def line_line_angle(g):
    p, a, q = g.point(), g.direction(), g.point()
    a, b = g.stored(a), g.stored(g.second(a, g.i))
    return [p, a, q, b], [angle_between(dec(a), dec(b))]


def line_line_distance(g):
    p, a, q, b = line_line(g)
    dp, dq, da, db = dec(p), dec(q), unit(dec(a)), unit(dec(b))
    # The two points that are nearest to each other, from the normal equations.
    w, c = sub(dp, dq), dot(da, db)
    s = (c * dot(db, w) - dot(da, w)) / (1 - c * c)
    t = (dot(db, w) - c * dot(da, w)) / (1 - c * c)
    length = norm(sub(add(dp, da, s), add(dq, db, t)))
    return [p, a, q, b], [length, angle_between(da, db)]


def line_plane_angle(g):
    p, d, q = g.point(), g.direction(), g.point()
    d, n = g.stored(d), g.stored(g.second(d, g.i))
    return [p, d, q, n], [PI / 2 - angle_between(dec(d), dec(n))]


def plane_plane_angle(g):
    p, m, q = g.point(), g.direction(), g.point()
    m, n = g.stored(m), g.stored(g.second(m, g.i))
    return [p, m, q, n], [angle_between(dec(m), dec(n))]


def line_plane_distance(g):
    """The direction lies in the plane as far as doubles allow, or leans out of it by up to 1e-3 rad."""
    p, q, n = g.point(), g.point(), g.direction()
    d = g.across(n)
    if g.i % 4 > 1:
        d = g.leaning(d, n, -6.0, -3.0)
    d, n = g.stored(d), g.stored(n)
    tilt = PI / 2 - angle_between(dec(d), dec(n))
    return [p, d, q, n], [abs(dot(sub(dec(p), dec(q)), unit(dec(n)))), tilt]


def plane_plane_distance(g):
    """The first normal has either sign, and leans from the second by up to 1e-3 rad in half of the cases."""
    p, q, n = g.point(), g.point(), g.direction()
    m = g.leaning(n, g.across(n), -6.0, -3.0) if g.i % 4 > 1 else n
    m = m if g.rng.random() < 0.5 else tuple(-x for x in m)
    m, n = g.stored(m), g.stored(n)
    tilt = angle_between(dec(m), dec(n))
    return [p, m, q, n], [abs(dot(sub(dec(p), dec(q)), unit(dec(n)))), tilt]


def centre_centre(g):
    return point_point(g)


VARIANTS = {
    "centre_centre": (centre_centre, "c1 c2 | distance"),
    "deviation_along": (deviation_along, "c1 c2 toward | deviation of c1 from c2"),
    "line_line_angle": (line_line_angle, "p1 d1 p2 d2 | angle"),
    "line_line_distance": (line_line_distance, "p1 d1 p2 d2 | distance angle"),
    "line_plane_angle": (line_plane_angle, "p d q n | angle"),
    "line_plane_distance": (line_plane_distance, "p d q n | distance tilt"),
    "plane_plane_angle": (plane_plane_angle, "p1 n1 p2 n2 | angle"),
    "plane_plane_distance": (plane_plane_distance, "p1 n1 p2 n2 | distance tilt"),
    "point_circle": (point_circle, "point c n r | distance radial axial"),
    "point_cylinder": (point_cylinder, "point p d r | distance"),
    "point_line": (point_line, "point p d | distance"),
    "point_plane": (point_plane, "point p n toward | distance"),
    "point_point": (point_point, "p1 p2 | distance"),
    "point_sphere": (point_sphere, "point c r | distance"),
}


def generate(name: str) -> str:
    make, columns = VARIANTS[name]
    # A generator of its own, so that a change to one relationship leaves the other files alone.
    rng = random.Random(f"{SEED}/{name}")
    lines = [f"# {columns}; metres and radians, vectors as three columns"]
    for i in range(N_CASES):
        inputs, outputs = make(Draw(rng, i % 2 == 1, i))
        values = [x for v in inputs for x in v] + [float(x) for x in outputs]
        lines.append("\t".join(f"{v:.17g}" for v in values))
    return "\n".join(lines) + "\n"


def main() -> int:
    files = {f"{name}.tsv": generate(name) for name in VARIANTS}
    if "--check" in sys.argv[1:]:
        for name, expected in files.items():
            path = HERE / name
            if not path.exists() or path.read_text(encoding="utf-8") != expected:
                print(f"mismatch: {path}", file=sys.stderr)
                return 1
        print(f"ok: {len(files)} fixture files verified")
        return 0
    HERE.mkdir(parents=True, exist_ok=True)
    for name, content in files.items():
        (HERE / name).write_text(content, encoding="utf-8", newline="\n")
    print(f"wrote {len(files)} fixture files")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
