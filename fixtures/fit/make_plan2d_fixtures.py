#!/usr/bin/env python3
"""Independent reference for KRN.LSQ.PLAN2D.SLOT and KRN.LSQ.PLAN2D.RECT (least-squares slot and
rectangle) fixtures (CC-BY-4.0 project data).

Writes fixtures/fit/slot-v1/cases.txt and fixtures/fit/rect-v1/cases.txt. Nothing here runs the Rust
code: stdlib only, every value in Decimal at 60 digits, never with the platform libm.

1. A planted shape is sampled at places even along its boundary with a jitter of a third of a step, and
   every point is moved along the outward normal by noise uniform in [-sqrt(3), sqrt(3)] micrometres
   (standard deviation 1 um), then rounded once to binary64.
2. The reference is the least-squares shape of the rounded points. The Rust module has one closed
   formula for the distance from a rounded box; here the shape is a list of segments, the foot on every
   one of them is computed and the nearest one taken. Gauss-Newton runs from the planted shape with a
   Jacobian of central differences (step 1e-20) that is computed twice and then kept, until a step is
   below 1e-30.
3. sigma is 1e-6 m times the square roots of the diagonal of (J^T J)^-1, with the centre along and
   across the shape. The script checks the claim of AC-1 on its own fit: every parameter is within 3
   sigma of the planted one.

Lines (hex = 16 lowercase hex digits of an IEEE-754 double):
  case <name>
  points <x y z per point>
  plane <p 3 hex> <n 3 hex>              projection plane (optional: default z = 0)
  width <hex>                             given width of a slot (optional)
  corner sharp | fixed <hex> | free       rectangle
  truth_c <3> truth_d <3> truth_g <..>    planted centre, direction and lengths
  ref_c <3> ref_d <3> ref_g <..> ref_rms  the reference; lengths are the distance of the end centres and
                                          the width of a slot, and the length, width and corner radius
                                          (when free) of a rectangle
  sigma <along> <across> <angle> <..>     propagated noise, in the order centre, angle, lengths
  counts <n per segment>                  decimal
  expect ok | <words of the refusal>
  end
"""

import random
import sys
from decimal import Decimal
from pathlib import Path

import make_ell_fixtures as ell
from make_ell_fixtures import D0, D1, PI, dec, dot, dsum, fl, hx, hxs, inverse, plane_frame, rounded, sign_norm
from make_ell_fixtures import sin_cos, solve, to_plane, to_space, u01

HERE = Path(__file__).parent
H = Decimal(10) ** -20
HALF = Decimal("0.5")


class Shape:
    """g = (cu, cv, angle, lengths...): `kind` says what the lengths are."""

    def __init__(self, kind, g, fixed=None):
        self.kind, self.fixed = kind, fixed
        self.c = (g[0], g[1])
        self.sn, self.cs = sin_cos(g[2])
        if kind == "slot":
            w = g[4] if fixed is None else fixed
            self.p, self.q, self.r = g[3] / 2, D0, w / 2
        else:
            self.r = g[5] if fixed is None else fixed
            self.p, self.q = g[3] / 2 - self.r, g[4] / 2 - self.r
        p, q, r = self.p, self.q, self.r
        # ("line", from, to, outward normal, length) and ("arc", centre, first direction, quarters, length)
        self.segs = []
        corners = [(p, -q), (p, q), (-p, q), (-p, -q)]
        dirs = [(D0, -D1), (D1, D0), (D0, D1), (-D1, D0)]
        if kind == "slot":
            for k in (0, 2):
                n = dirs[k]
                a, b = corners[(k + 3) % 4], corners[k]
                self.line(a, b, n)
                self.segs.append(("arc", b, n, 2, PI * r))
        else:
            for k in range(4):
                n = dirs[k]
                a, b = corners[(k + 3) % 4], corners[k]
                self.line(a, b, n)
                if r > 0:
                    self.segs.append(("arc", b, n, 1, PI * r / 2))

    def line(self, a, b, n):
        r = self.r
        a = (a[0] + r * n[0], a[1] + r * n[1])
        b = (b[0] + r * n[0], b[1] + r * n[1])
        self.segs.append(("line", a, b, n, abs(b[0] - a[0]) + abs(b[1] - a[1])))

    def place(self, s):
        """The point at the length s along the boundary and its outward normal, in the plane."""
        for seg in self.segs:
            if s <= seg[4]:
                break
            s -= seg[4]
        if seg[0] == "line":
            t = s / seg[4]
            x = tuple(seg[1][k] + t * (seg[2][k] - seg[1][k]) for k in range(2))
            n = seg[3]
        else:
            sn, cs = sin_cos(s / self.r)
            n = (cs * seg[2][0] - sn * seg[2][1], sn * seg[2][0] + cs * seg[2][1])
            x = (seg[1][0] + self.r * n[0], seg[1][1] + self.r * n[1])
        return self.out(x, self.c), self.out(n, (D0, D0))

    def out(self, x, c):
        return (c[0] + self.cs * x[0] - self.sn * x[1], c[1] + self.sn * x[0] + self.cs * x[1])

    def distance(self, u, v):
        """Signed distance from the nearest segment, and its number."""
        du, dv = u - self.c[0], v - self.c[1]
        x = (self.cs * du + self.sn * dv, self.cs * dv - self.sn * du)
        best = None
        for k, seg in enumerate(self.segs):
            if seg[0] == "line":
                a, b, n = seg[1], seg[2], seg[3]
                t = ((x[0] - a[0]) * (b[0] - a[0]) + (x[1] - a[1]) * (b[1] - a[1])) / (seg[4] * seg[4])
                t = min(max(t, D0), D1)
                foot = (a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1]))
                side = (x[0] - a[0]) * n[0] + (x[1] - a[1]) * n[1]
                d = ((x[0] - foot[0]) ** 2 + (x[1] - foot[1]) ** 2).sqrt()
                d = d if side >= 0 else -d
            else:
                y = (x[0] - seg[1][0], x[1] - seg[1][1])
                f = seg[2]
                g = (-f[1], f[0])
                along, turn = y[0] * f[0] + y[1] * f[1], y[0] * g[0] + y[1] * g[1]
                rho = (y[0] * y[0] + y[1] * y[1]).sqrt()
                inside = turn >= 0 and (seg[3] == 2 or along >= 0)
                if inside:
                    d = rho - self.r
                else:
                    ends = [f, g if seg[3] == 1 else (-f[0], -f[1])]
                    d = min(((y[0] - self.r * e[0]) ** 2 + (y[1] - self.r * e[1]) ** 2).sqrt() for e in ends)
                    d = d if rho >= self.r else -d
            if best is None or abs(d) < abs(best[0]):
                best = (d, k)
        return best


def distances(kind, g, fixed, uv):
    s = Shape(kind, g, fixed)
    return [s.distance(u, v) for u, v in uv]


def jacobian(kind, g, fixed, uv):
    cols = []
    for k in range(len(g)):
        up, down = list(g), list(g)
        up[k] += H
        down[k] -= H
        a, b = distances(kind, up, fixed, uv), distances(kind, down, fixed, uv)
        cols.append([(x[0] - y[0]) / (2 * H) for x, y in zip(a, b)])
    return cols


def reference(kind, g, fixed, uv):
    g = list(g)
    for it in range(60):
        if it in (0, 2):
            cols = jacobian(kind, g, fixed, uv)
            m = [[dot(a, b) for b in cols] for a in cols]
        d = [x[0] for x in distances(kind, g, fixed, uv)]
        step = solve([row[:] for row in m], [-dot(c, d) for c in cols])
        g = [a + b for a, b in zip(g, step)]
        if max(abs(x) for x in step) < Decimal(10) ** -30:
            break
    else:
        raise SystemExit("the reference does not converge")
    found = distances(kind, g, fixed, uv)
    s = Shape(kind, g, fixed)
    # The centre along and across the shape.
    a = [[s.cs * u + s.sn * v for u, v in zip(cols[0], cols[1])], [s.cs * v - s.sn * u for u, v in zip(cols[0], cols[1])]]
    a += cols[2:]
    inv = inverse([[dot(x, y) for y in a] for x in a])
    sigma = [ell.SIGMA * inv[k][k].sqrt() for k in range(len(a))]
    rms = (dsum([x[0] * x[0] for x in found]) / len(found)).sqrt()
    counts = [sum(1 for x in found if x[1] == k) for k in range(len(s.segs))]
    return g, sigma, rms, counts


def sample(rng, kind, g, fixed, n, keep=lambda k: True, noisy=True):
    """Points in the plane; `keep` says which segments are measured."""
    s = Shape(kind, g, fixed)
    total = dsum([x[4] for x in s.segs])
    out = []
    for i in range(n):
        at = total * (Decimal(i) + HALF + (u01(rng) - HALF) / 3) / n
        rest = at
        for k, seg in enumerate(s.segs):
            if rest <= seg[4]:
                break
            rest -= seg[4]
        e = ell.noise(rng) if noisy else D0
        if not keep(k):
            continue
        x, m = s.place(at)
        out.append((x[0] + e * m[0], x[1] + e * m[1]))
    return out


def emit(out, name, pts, extra, body, expect):
    out.append(f"case {name}")
    out.append("points " + " ".join(hx(c) for p in pts for c in p))
    out += extra + body + ["expect " + expect, "end"]


def in_space(rng, uv, frame):
    """Rounded points: in the plane of `frame`, or in z = 0 with a height that the projection removes."""
    if frame is None:
        return [rounded([u, v, (u01(rng) - HALF) / 100]) for u, v in uv]
    p0, e1, e2 = frame[:3]
    return [rounded([p0[k] + u * e1[k] + v * e2[k] for k in range(3)]) for u, v in uv]


def case(out, kind, name, lengths, angle, centre, n=120, fixed=None, tilt=False, noisy=True, corner=None):
    rng = random.Random(f"plan2d-v1/{kind}/{name}")
    g = [*centre, dec(angle), *lengths]
    extra, frame = [], None
    if tilt:
        p0 = [Decimal("0.2"), Decimal("-0.1"), Decimal("0.15")]
        nrm = ell.unit([Decimal(1), Decimal(2), Decimal(2)])
        pf, nf = rounded(p0), rounded(nrm)
        frame = plane_frame([dec(x) for x in pf], ell.unit([dec(x) for x in nf]))
        extra.append("plane " + " ".join(hx(x) for x in pf + nf))
    if corner:
        extra.append("corner " + corner + (" " + hx(fl(fixed)) if corner == "fixed" else ""))
    elif fixed is not None:
        extra.append("width " + hx(fl(fixed)))
    fixed = None if fixed is None else dec(fl(fixed))
    pts = in_space(rng, sample(rng, kind, g, fixed, n, noisy=noisy), frame)
    if frame is None:
        uv = [(dec(p[0]), dec(p[1])) for p in pts]
    else:
        uv = to_plane([[dec(c) for c in p] for p in pts], frame)
    ref, sigma, rms, counts = reference(kind, g, fixed, uv)

    def space(h):
        sn, cs = sin_cos(h[2])
        if frame is None:
            return [h[0], h[1], D0], sign_norm([cs, sn, D0])
        p0, e1, e2 = frame[:3]
        c = [p0[k] + h[0] * e1[k] + h[1] * e2[k] for k in range(3)]
        return c, sign_norm([cs * e1[k] + sn * e2[k] for k in range(3)])

    off = [a - b for a, b in zip(ref, g)]
    sn, cs = sin_cos(ref[2])
    off[0], off[1] = cs * off[0] + sn * off[1], cs * off[1] - sn * off[0]
    if noisy:
        for k, (o, s) in enumerate(zip(off, sigma)):
            if abs(o) > 3 * s:
                raise SystemExit(f"{kind} {name}: parameter {k} is {o / s:.2f} sigma off")
    body = []
    for label, h in (("truth", g), ("ref", ref)):
        c, d = space(h)
        body += [f"{label}_c " + hxs(c), f"{label}_d " + hxs(d), f"{label}_g " + hxs(h[3:])]
    body += ["ref_rms " + hx(fl(rms)), "sigma " + hxs(sigma), "counts " + " ".join(map(str, counts))]
    emit(out, name, pts, extra, body, "ok")


def refused(out, kind, name, lengths, expect, keep=lambda k: True, fixed=None, corner=None, n=120, of=None):
    """`of` is the kind of the shape that is sampled, when it is another one."""
    rng = random.Random(f"plan2d-v1/{kind}/{name}")
    g = [Decimal("0.01"), Decimal("-0.02"), Decimal("0.3"), *lengths]
    pts = in_space(rng, sample(rng, of or kind, g, fixed, n, keep), None)
    emit(out, name, pts, ["corner " + corner] if corner else [], [], expect)


def mm(*v):
    return [Decimal(str(x)) / 1000 for x in v]


def render_slot():
    out = ["# KRN.LSQ.PLAN2D.SLOT fixtures (CC-BY-4.0), generated by make_plan2d_fixtures.py; do not edit."]
    # The first length is that between the end centres.
    case(out, "slot", "small", mm(3, 2), "0.2", mm(4, 7), n=50)
    case(out, "slot", "usual", mm(20, 8), "1.1", mm(-30, 12))
    case(out, "slot", "long", mm(192, 8), "2.9", mm(300, -100), n=200)
    case(out, "slot", "wide", mm(60, 40), "0.7", mm(10, 0))
    case(out, "slot", "short", mm(4, 20), "1.9", mm(5, 5))
    case(out, "slot", "along-y", mm(20, 8), PI / 2, mm(0, 0))
    case(out, "slot", "given-width", mm(20), "2.2", mm(10, 20), fixed=Decimal("0.008"))
    case(out, "slot", "tilted", mm(20, 8), "0.4", mm(3, 4), tilt=True)
    case(out, "slot", "far", mm(20, 8), "0.9", [Decimal(100), Decimal(-50)])
    case(out, "slot", "exact", mm(20, 8), "0.9", mm(1, 2), noisy=False)
    # Hand-labelled refusals.
    refused(out, "slot", "sides-only", mm(20, 8), "under_sampled 1", keep=lambda k: k % 2 == 0)
    refused(out, "slot", "one-end", mm(20, 8), "under_sampled 3", keep=lambda k: k != 3)
    refused(out, "slot", "round", mm("0.2", 20), "ill_conditioned length_over_width")
    refused(out, "slot", "few", mm(20, 8), "too_few_points", n=4)
    return out


def render_rect():
    out = ["# KRN.LSQ.PLAN2D.RECT fixtures (CC-BY-4.0), generated by make_plan2d_fixtures.py; do not edit."]
    case(out, "rect", "small", mm(10, 6), "0.2", mm(4, 7), fixed=D0, corner="sharp", n=60)
    case(out, "rect", "large", mm(500, 200), "2.8", mm(700, 300), fixed=D0, corner="sharp", n=200)
    case(out, "rect", "narrow", mm(200, 8), "1.3", mm(20, 10), fixed=D0, corner="sharp", n=300)
    case(out, "rect", "given-corner", mm(40, 25), "0.9", mm(-5, 10), fixed=Decimal("0.005"), corner="fixed")
    case(out, "rect", "free-corner", mm(40, 25, 5), "2.0", mm(-5, 10), corner="free")
    case(out, "rect", "large-corner", mm(60, 30, 11), "0.1", mm(50, 10), corner="free")
    case(out, "rect", "small-corner", mm(60, 30, 2), "1.6", mm(50, 10), corner="free", n=300)
    case(out, "rect", "tilted", mm(40, 25, 5), "0.4", mm(3, 4), corner="free", tilt=True)
    case(out, "rect", "far", mm(40, 25), "0.9", [Decimal(100), Decimal(-50)], fixed=D0, corner="sharp")
    case(out, "rect", "exact", mm(40, 25, 5), "0.9", mm(1, 2), corner="free", noisy=False)
    # Hand-labelled refusals.
    three = {"keep": lambda k: k != 1, "fixed": D0, "corner": "sharp"}
    refused(out, "rect", "three-sides", mm(40, 25), "under_sampled 1", **three)
    refused(out, "rect", "a-slot", mm(20, 8), "ill_conditioned corner_radius", corner="free", of="slot")
    refused(out, "rect", "no-corners", mm(40, 25, 5), "under_sampled", keep=lambda k: k % 2 == 0, corner="free")
    return out


def main():
    bad = 0
    for name, render in (("slot-v1", render_slot), ("rect-v1", render_rect)):
        path, text = HERE / name / "cases.txt", "\n".join(render()) + "\n"
        if "--check" in sys.argv[1:]:
            ok = path.exists() and path.read_text(encoding="utf-8") == text
            print(f"{path} is {'up to date' if ok else 'stale; rerun without --check'}")
            bad += not ok
        else:
            path.parent.mkdir(exist_ok=True)
            path.write_text(text, encoding="utf-8", newline="\n")
            print(f"wrote {path}")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
