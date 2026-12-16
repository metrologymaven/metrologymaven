#!/usr/bin/env python3
"""Independent reference values for KRN.CONS.REL.MATH (AC-1, CC-BY-4.0).

Writes `fixtures/cons/rel-v1/<variant>.tsv`, 500 seeded cases for each of the 14 relationships.
Half of the cases lie about 1 km from the origin. The references are computed with 60 digits from the
doubles in the file, by other formulas than the program uses: feet of perpendiculars and the law of
cosines instead of cross products and atan2.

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


class Draw:
    def __init__(self, rng: random.Random, far: bool):
        self.rng = rng
        self.base = tuple(rng.choice((-KM, KM)) for _ in range(3)) if far else (0.0, 0.0, 0.0)

    def direction(self):
        while True:
            v = tuple(self.rng.uniform(-1.0, 1.0) for _ in range(3))
            n = math.sqrt(sum(x * x for x in v))
            if 0.25 < n:
                return tuple(x / n for x in v)

    def point(self):
        return tuple(b + self.rng.uniform(-2.0, 2.0) for b in self.base)

    def radius(self):
        return self.rng.uniform(0.005, 1.5)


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
    q, p, d = g.point(), g.point(), g.direction()
    return [q, p, d], [norm(sub(dec(q), foot(dec(q), dec(p), dec(d))))]


def point_plane(g):
    q, p, n = g.point(), g.point(), g.direction()
    while True:
        t = g.direction()
        cosine = dot(unit(dec(t)), unit(dec(n)))
        if abs(cosine) > D("0.15"):
            break
    s = dot(sub(dec(q), dec(p)), unit(dec(n)))
    return [q, p, n, t], [s if cosine > 0 else -s]


def point_circle(g):
    q, c, n, r = g.point(), g.point(), g.direction(), g.radius()
    dq, dc, un = dec(q), dec(c), unit(dec(n))
    axial = dot(sub(dq, dc), un)
    in_plane = add(dq, un, -axial)
    # The nearest point of the circle.
    nearest = add(dc, unit(sub(in_plane, dc)), D(r))
    return [q, c, n, (r,)], [norm(sub(dq, nearest)), norm(sub(in_plane, dc)) - D(r), abs(axial)]


def point_cylinder(g):
    q, p, d, r = g.point(), g.point(), g.direction(), g.radius()
    return [q, p, d, (r,)], [norm(sub(dec(q), foot(dec(q), dec(p), dec(d)))) - D(r)]


def point_sphere(g):
    q, c, r = g.point(), g.point(), g.radius()
    return [q, c, (r,)], [norm(sub(dec(q), dec(c))) - D(r)]


def line_line(g):
    p, q, a, b = g.point(), g.point(), g.direction(), g.direction()
    while angle_between(dec(a), dec(b)) < D("0.1"):
        b = g.direction()
    return p, a, q, b


def line_line_angle(g):
    p, a, q, b = line_line(g)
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
    p, d, q, n = g.point(), g.direction(), g.point(), g.direction()
    return [p, d, q, n], [PI / 2 - angle_between(dec(d), dec(n))]


def plane_plane_angle(g):
    p, m, q, n = g.point(), g.direction(), g.point(), g.direction()
    return [p, m, q, n], [angle_between(dec(m), dec(n))]


def line_plane_distance(g):
    """The direction is turned into the plane as far as doubles allow."""
    p, q, n = g.point(), g.point(), g.direction()
    while True:
        d = unit(dec(g.direction()))
        d = add(d, unit(dec(n)), -dot(d, unit(dec(n))))
        if norm(d) > D("0.1"):
            break
    d = tuple(float(x) for x in unit(d))
    return [p, d, q, n], [abs(dot(sub(dec(p), dec(q)), unit(dec(n))))]


def plane_plane_distance(g):
    """The second normal has the opposite sign in half of the cases."""
    p, q, n = g.point(), g.point(), g.direction()
    m = n if g.rng.random() < 0.5 else tuple(-x for x in n)
    return [p, m, q, n], [abs(dot(sub(dec(p), dec(q)), unit(dec(n))))]


def centre_centre(g):
    return point_point(g)


VARIANTS = {
    "centre_centre": (centre_centre, "c1 c2 | distance"),
    "deviation_along": (deviation_along, "c1 c2 toward | deviation of c1 from c2"),
    "line_line_angle": (line_line_angle, "p1 d1 p2 d2 | angle"),
    "line_line_distance": (line_line_distance, "p1 d1 p2 d2 | distance angle"),
    "line_plane_angle": (line_plane_angle, "p d q n | angle"),
    "line_plane_distance": (line_plane_distance, "p d q n | distance"),
    "plane_plane_angle": (plane_plane_angle, "p1 n1 p2 n2 | angle"),
    "plane_plane_distance": (plane_plane_distance, "p1 n1 p2 n2 | distance"),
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
        inputs, outputs = make(Draw(rng, far=i % 2 == 1))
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
