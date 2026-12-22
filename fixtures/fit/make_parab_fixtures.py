#!/usr/bin/env python3
"""Independent reference for KRN.LSQ.CURVE.PARAB (least-squares paraboloid) fixtures (CC-BY-4.0 project data).

Writes fixtures/fit/parab-v1/cases.txt. Nothing here runs the Rust code: stdlib only, every value in Decimal
at 60 digits, never with the platform libm.

1. A planted reflector has a vertex V, a unit axis n into the dish, a focal length f and an aperture D. Points
   are drawn evenly over the aperture, moved along the normal by noise uniform in [-sqrt(3), sqrt(3)] times
   10 micrometres (standard deviation 10 um), and rounded once to binary64.
2. The reference is the least-squares paraboloid of the rounded points: Gauss-Newton from the planted one. The
   residual of a point is its distance from the nearest point of the surface, found by bisection of the
   derivative of the squared distance along the meridian and Newton steps in Decimal (the Rust module has
   Newton steps on a cubic in another variable). The Jacobian is that of central differences with a step of
   1e-20 over (rotation about two axes, shift, f), computed three times and then kept, until a step is below
   1e-35.
3. sigma is 1e-5 m times the square roots of the diagonal of (J^T J)^-1. The script checks the claim of AC-1
   on its own fit: every parameter is within 3 sigma of the planted one.

Lines (hex = 16 lowercase hex digits of an IEEE-754 double):
  case <name>
  points <x y z per point>
  focal <hex>                                      given focal length (optional)
  axis <3 hex>                                     given axis (optional)
  truth <V 3> <n 3> <f>
  ref <V 3> <n 3> <f> <rms>
  sigma <axis> <vertex across> <vertex along> <f>  axis and across: root of the sum of two squares
  expect ok | focal_length
  end
"""

import random
import sys
from decimal import Decimal
from pathlib import Path

from make_ell_fixtures import D0, D1, PI, basis, cross, dec, dot, dsum, hx, hxs, inverse, noise, norm, offset
from make_ell_fixtures import rand_dir, rounded, sin_cos, solve, u01, unit

HERE = Path(__file__).parent
H = Decimal(10) ** -20
UM = Decimal("1e-6")


def add(a, k, b):
    return [x + k * y for x, y in zip(a, b)]


def distance(q, c, n, focal):
    """From the nearest point of the surface, positive on the convex side."""
    w = add(q, -1, c)
    z = dot(w, n)
    rho = norm(add(w, -z, n))
    # s is the height of the foot, x = 2 sqrt(f s) its radius: half the derivative of the squared distance
    # by x is (x - rho) + (x^2 / 4f - z) x / 2f.
    slope = lambda x: (x - rho) + (x * x / (4 * focal) - z) * x / (2 * focal)
    low, high = D0, D1
    while slope(high) < 0:
        low, high = high, 2 * high
    for _ in range(12):
        x = (low + high) / 2
        low, high = (x, high) if slope(x) < 0 else (low, x)
    x = high
    for _ in range(60):
        step = slope(x) / (1 - z / (2 * focal) + 3 * x * x / (8 * focal * focal))
        x -= step
        if abs(step) < Decimal(10) ** -55:
            break
    foot = x * x / (4 * focal)
    far = ((x - rho) ** 2 + (foot - z) ** 2).sqrt()
    return far if z < rho * rho / (4 * focal) else -far


def moved(g, x, free):
    """The paraboloid g = (c, n, f) after the change x of the free parameters."""
    c, n, focal = g
    e1, e2 = basis(n)
    x = list(x)
    if free[0]:
        n = unit(add(add(n, x.pop(0), e1), x.pop(0), e2))
        c = add(add(add(c, x[0], e1), x[1], e2), x[2], g[1])
    else:
        c = add(add(add(c, x[0], e1), x[1], e2), x[2], n)
    return c, n, focal + (x[3] if free[1] else D0)


def gauss_newton(pts, g, free):
    n = 3 + 2 * free[0] + free[1]
    jac = None
    for step in range(200):
        r = [distance(q, *g) for q in pts]
        if step < 3:
            cols = []
            for k in range(n):
                up = moved(g, [H if i == k else D0 for i in range(n)], free)
                down = moved(g, [-H if i == k else D0 for i in range(n)], free)
                cols.append([(distance(q, *up) - distance(q, *down)) / (2 * H) for q in pts])
            jac = cols
            gram = [[dsum(a * b for a, b in zip(p, q)) for q in cols] for p in cols]
        dx = solve(gram, [-dsum(a * b for a, b in zip(col, r)) for col in jac])
        g = moved(g, dx, free)
        if max(abs(x) for x in dx) < Decimal(10) ** -35:
            u = inverse(gram)
            return g, (dsum(distance(q, *g) ** 2 for q in pts) / len(pts)).sqrt(), [u[k][k].sqrt() for k in range(n)]
    raise SystemExit("the reference does not converge")


def case(name, ratio, aperture, n, far, given=(False, False), expect="ok", part=None):
    """`part` is the fraction of the aperture about the vertex that is measured."""
    rng = random.Random(f"parab-v1/{name}")
    aperture = dec(aperture)
    focal = dec(ratio) * aperture
    axis = rand_dir(rng)
    c = offset(rng, dec(far))
    e1, e2 = basis(axis)
    pts = []
    for _ in range(n):
        sa, ca = sin_cos(2 * PI * u01(rng))
        rho = aperture / 2 * dec(part or 1) * u01(rng).sqrt()
        flat = add([ca * x for x in e1], sa, e2)
        slope = rho / (2 * focal)
        normal = unit(add([slope * x for x in flat], -1, axis))
        p = add(add(c, rho, flat), rho * rho / (4 * focal), axis)
        pts.append(rounded(add(p, 10 * noise(rng), normal)))
    lines = [f"case {name}", "points " + " ".join(hx(float(x)) for p in pts for x in p)]
    if given[1]:
        # A given value is a binary64 one.
        focal = dec(repr(float(focal)))
        lines.append(f"focal {hxs([focal])}")
    if given[0]:
        axis = unit([Decimal(float(x)) for x in axis])
        lines.append(f"axis {hxs(list(axis))}")
    if expect == "ok":
        truth = (c, axis, focal)
        free = [not x for x in given]
        fit, rms, u = gauss_newton([[dec(x) for x in p] for p in pts], truth, free)
        u = [10 * UM * x for x in u]
        turn = (u.pop(0) ** 2 + u.pop(0) ** 2).sqrt() if free[0] else D0
        sig = [turn, (u[0] ** 2 + u[1] ** 2).sqrt(), u[2], u[3] if free[1] else D0]
        w = add(fit[0], -1, c)
        off = [norm(cross(fit[1], axis)), norm(add(w, -dot(w, axis), axis)), abs(dot(w, axis)), abs(fit[2] - focal)]
        if any(a > 3 * b + Decimal(10) ** -30 for a, b in zip(off, sig)):
            raise SystemExit(f"{name}: the reference is not within 3 sigma")
        lines.append("truth " + hxs(list(c) + list(axis) + [focal]))
        lines.append("ref " + hxs(list(fit[0]) + list(fit[1]) + [fit[2], rms]))
        lines.append("sigma " + hxs(sig))
    lines += [f"expect {expect}", "end"]
    return "\n".join(lines)


def render():
    out = ["# Generated by make_parab_fixtures.py; do not edit."]
    for name, ratio, aperture, n, far in [
        ("deep-small", "0.25", "0.2", 150, "0.3"),
        ("deep-large", "0.25", "5", 150, "3"),
        ("deep-far", "0.3", "1", 150, "100"),
        ("common", "0.4", "1.2", 150, "2"),
        ("middle", "0.6", "2", 150, "5"),
        ("long-small", "1", "0.5", 200, "1"),
        ("long-large", "1.5", "5", 200, "10"),
        ("long-far", "1.5", "3", 200, "100"),
    ]:
        out.append(case(name, ratio, aperture, n, far))
    out.append(case("given-focal", "0.5", "1", 120, "1", given=(False, True)))
    out.append(case("given-axis", "0.5", "1", 120, "1", given=(True, False)))
    out.append(case("given-both", "0.5", "1", 120, "1", given=(True, True)))
    for k, aperture in enumerate(("0.2", "1", "5")):
        out.append(case(f"patch-{k}", "5", aperture, 200, "1", expect="focal_length", part="0.01"))
    return "\n".join(out) + "\n"


if __name__ == "__main__":
    path = HERE / "parab-v1" / "cases.txt"
    text = render()
    if "--check" in sys.argv:
        if not path.is_file() or path.read_text(encoding="ascii") != text:
            raise SystemExit("parab-v1: stale")
    else:
        path.parent.mkdir(exist_ok=True)
        path.write_text(text, encoding="ascii", newline="\n")
