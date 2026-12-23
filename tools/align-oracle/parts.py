"""The parts, in millimetres, and the motions that leave them as they are.

A part is a function of the number of facets of a full turn: 96 for the nominal mesh, 360 for the surface that is
scanned, so the two never share their triangles. New parts go to the end, because the place in PARTS seeds the scans.
"""
from functools import lru_cache

import manifold3d as m
import numpy as np
from scipy.spatial.transform import Rotation

M = m.Manifold
NOMINAL, SCANNED = 96, 360

def box(x0, y0, z0, x1, y1, z1):
    return M.cube([x1 - x0, y1 - y0, z1 - z0]).translate([x0, y0, z0])

def cylz(r, h, x, y, z, n):
    return M.cylinder(h, r, r, n).translate([x, y, z])

def cylx(r, x0, x1, n, y=0, z=0):
    return M.cylinder(x1 - x0, r, r, n).rotate([0, 90, 0]).translate([x0, y, z])

def extrude(outline, height):
    return m.CrossSection([np.asarray(outline, float)]).extrude(height)

def solid(v, f):
    return M(m.Mesh(np.asarray(v, 'f4'), np.asarray(f, 'u4')))

def loft(rings):
    """A closed solid through rings of the same number of points, each seen anticlockwise from the next ring."""
    n, k = len(rings), len(rings[0])
    v = np.concatenate([*rings, [np.mean(rings[0], 0)], [np.mean(rings[-1], 0)]])
    f = []
    for i in range(k):
        j = (i + 1) % k
        f += [[n * k, j, i], [n * k + 1, (n - 1) * k + i, (n - 1) * k + j]]
        for a in range(0, (n - 1) * k, k):
            f += [[a + i, a + j, a + k + j], [a + i, a + k + j, a + k + i]]
    return solid(v, f)

def strip(corners, t, r, n):
    """The outline of a sheet of thickness t along a line whose corners are bent with the radius r at the middle."""
    c = np.asarray(corners, float)
    line = [c[0]]
    for a, b, d in zip(c, c[1:], c[2:]):
        u, w = (b - a) / np.linalg.norm(b - a), (d - b) / np.linalg.norm(d - b)
        turn = np.arctan2(u[0] * w[1] - u[1] * w[0], u @ w)
        side = np.sign(turn) * np.array([-u[1], u[0]])
        start = b - u * r * np.tan(abs(turn) / 2)
        for s in np.linspace(0, abs(turn), max(4, n // 8) + 1):
            line.append(start + r * (np.sin(s) * u + (1 - np.cos(s)) * side))
    line = np.array([*line, c[-1]])
    along = np.gradient(line, axis=0)
    along[1:-1] = [(p := (b - a) / np.linalg.norm(b - a)) + (q := (d - b) / np.linalg.norm(d - b))
                   for a, b, d in zip(line, line[1:], line[2:])]
    along /= np.linalg.norm(along, axis=1)[:, None]
    across = np.stack([along[:, 1], -along[:, 0]], 1) * t / 2
    return np.concatenate([line + across, (line - across)[::-1]])

def shaft(n):
    return cylx(15, 0, 60, n) + cylx(25, 60, 110, n) + cylx(20, 110, 200, n)

def groove(off):
    return lambda n: box(0, 0, 0, 120, 80, 12) - box(-1, 16 + off, 9, 121, 24 + off, 20) - box(-1, 56 + off, 9, 121, 64 + off, 20)

def lbracket(n):
    b = box(0, 0, 0, 100, 50, 8) + box(0, 0, 0, 8, 50, 70)
    return b - cylz(5, 20, 40, 25, -5, n // 2) - cylz(5, 20, 75, 25, -5, n // 2) - cylx(6, -5, 15, n // 2, 25, 50)

def ubracket(n):
    b = box(0, 0, 0, 120, 60, 10) + box(0, 0, 0, 10, 60, 60) + box(110, 0, 0, 120, 60, 60)
    return b - cylz(6, 20, 35, 30, -5, n // 2) - cylz(6, 20, 85, 30, -5, n // 2) + cylx(9, 118, 130, n // 2, 30, 40)

def housing(n):
    h = box(0, 0, 0, 250, 160, 90) - box(6, 6, 8, 244, 154, 100)
    for x, y in ((25, 25), (225, 25), (25, 135), (225, 135)):
        h = h + cylz(8, 60, x, y, 5, n // 2)
    return h + box(110, 30, 5, 140, 80, 30) - cylx(15, -5, 15, n // 2, 80, 50)

def bentsheet(n):
    t, r, k = 1.5, 4, max(4, n // 8)
    a = np.linspace(-np.pi / 2, 0, k + 1)
    arc = np.stack([np.cos(a), np.sin(a)], 1)
    p = [[0, 0], *([100 - r, r] + r * arc), [100, 50], [100 - t, 50], *([100 - r, r] + (r - t) * arc[::-1]), [0, t]]
    return extrude(p, 200).rotate([90, 0, 0]).translate([0, 200, 0]) - cylz(8, 20, 30, 50, -5, n // 2)

def block(n):
    return box(0, 0, 0, 80, 50, 30)

def ringseg(n):
    a = np.linspace(-np.radians(35), np.radians(35), max(6, n // 3) + 1)
    arc = np.stack([np.cos(a), np.sin(a)], 1)
    return extrude(np.concatenate([200 * arc, 150 * arc[::-1]]), 30)

def flange(n):
    f = cylz(60, 12, 0, 0, 0, n) + cylz(30, 30, 0, 0, 0, n) - cylz(18, 50, 0, 0, -5, n)
    for i in range(6):
        f = f - cylz(5, 30, 45 * np.cos(i * np.pi / 3), 45 * np.sin(i * np.pi / 3), -5, n // 3)
    return f - cylz(3, 30, 45 * np.cos(np.pi / 6), 45 * np.sin(np.pi / 6), -5, n // 3)

def ribs(n):
    p = box(0, 0, 0, 200, 80, 6)
    for i in range(7):
        p = p + box(16 + 26 * i, 0, 5, 20 + 26 * i, 80, 24)
    return p

def sheet(X, Y, Z, thick):
    """The solid under a height field, down to 0 or as thick as given."""
    (nx, ny), low = X.shape, 0 * Z if thick is None else Z - thick
    v = np.concatenate([np.stack([X, Y, z], -1).reshape(-1, 3) for z in (Z, low)])
    N, at = nx * ny, np.arange(nx * ny).reshape(nx, ny)
    a, b, c, d = (g.ravel() for g in (at[:-1, :-1], at[1:, :-1], at[1:, 1:], at[:-1, 1:]))
    f = [np.stack(t, 1) for t in ((a, b, c), (a, c, d), (N + a, N + c, N + b), (N + a, N + d, N + c))]
    r = np.concatenate([at[:-1, 0], at[-1, :-1], at[:0:-1, -1], at[0, :0:-1]])
    s = np.roll(r, -1)
    return solid(v, np.concatenate([*f, np.stack([r, N + r, N + s], 1), np.stack([r, N + s, s], 1)]))

def hump(n):
    # The steps are so small that the flat facets of the nominal are at most 0.02 mm off the true surface.
    k = 150 if n < 200 else 190
    x, y = np.linspace(0, 500, k + 1), np.linspace(0, 300, int(k * .6) + 1)
    X, Y = np.meshgrid(x, y, indexing='ij')
    Z = 30 + 45 * np.exp(-((X - 200) / 90)**2 - ((Y - 170) / 60)**2) + 12 * np.exp(-((X - 390) / 60)**2 - ((Y - 90) / 70)**2)
    return sheet(X, Y, Z, None)

def gear(n):
    """20 teeth and one drilled mark."""
    p = [[r * np.cos(a), r * np.sin(a)] for i in range(20) for r, s in ((35, -6), (40, -2.5), (40, 2.5), (35, 6))
         for a in [np.radians(18 * i + s)]]
    return extrude(p, 15) - cylz(10, 25, 0, 0, -5, n) - cylz(2.5, 10, 22, 0, 11, n // 3)

def blade(n):
    """A twisted, tapering, cambered profile on a foot."""
    a = np.arange(n) * 2 * np.pi / n
    rings = []
    for s in np.linspace(0, 1, n // 3):
        x = (1 - .35 * s) * 30 * np.cos(a)
        y = (1 - .35 * s) * (5 * np.sin(a) * (1 + .5 * np.cos(a)) + 3.5 * np.sin(a)**2)
        t = np.radians(35 * s)
        rings.append(np.stack([x * np.cos(t) - y * np.sin(t), x * np.sin(t) + y * np.cos(t) + 8 * s * s, np.full(n, 8 + 112 * s)], 1))
    return loft(rings) + box(-36, -14, 0, 36, 18, 10)

def casting(n):
    """An open box with 2 to 3 degrees of draft, three ribs, two bosses."""
    def drafted(x, y, h, by):
        r = [[-x, -y], [x, -y], [x, y], [-x, y]]
        return m.CrossSection([np.array(r, float)]).extrude(h, 0, 0, [1 + by * h / x, 1 + by * h / y])
    c = drafted(75, 50, 50, -.05) - drafted(66, 41, 50, .05).translate([0, 0, 6])
    for x in (-35, 0, 30):
        c = c + drafted(2.5, 43, 25, -.03).translate([x, 0, 5])
    for x, y in ((-52, 20), (48, -22)):
        c = c + M.cylinder(30, 8, 7, n // 2).translate([x, y, 5]) - cylz(3, 30, x, y, 15, n // 3)
    return c

def tube(n):
    """Legs of 120 and 80 mm, bent by 70 degrees with a radius of 50 mm, 20 mm wide, wall 2 mm."""
    b = np.radians(70)
    a = np.linspace(0, b, n // 3)
    line = np.stack([50 * np.sin(a), 50 - 50 * np.cos(a)], 1)
    line = np.array([[-120, 0], *line, line[-1] + 80 * np.array([np.cos(b), np.sin(b)])])
    way, w = np.array([0, *a, b]), np.arange(n) * 2 * np.pi / n

    def sweep(r, more):
        ends = np.zeros(len(line))
        ends[[0, -1]] = -more, more
        return loft([np.stack([p[0] + e * np.cos(t) - r * np.cos(w) * np.sin(t), p[1] + e * np.sin(t) + r * np.cos(w) * np.cos(t),
                               r * np.sin(w)], 1) for p, t, e in zip(line, way, ends)])
    return sweep(10, 0) - sweep(8, 1)

def perforated(n):
    """Holes with a pitch of 12 mm, 1.5 mm off the middle in x."""
    hole = m.CrossSection.circle(3, n // 3)
    holes = [hole.translate([15.5 + 12 * i, 14 + 12 * j]) for i in range(12) for j in range(7)]
    return (m.CrossSection.square([160, 100]) - m.CrossSection.batch_boolean(holes, m.OpType.Add)).extrude(3)

def nearsquare(n):
    p = box(0, 0, 0, 100, 99, 8)
    for x, y in ((12, 12), (88, 12), (12, 87), (88, 87)):
        p = p - cylz(4, 20, x, y, -5, n // 3)
    return p

def flangedsheet(n):
    """A sheet of 1.5 mm with one flange up and a lower one down."""
    p = strip([[0, 25], [0, 0], [120, 0], [120, -15]], 1.5, 3, n)
    s = extrude(p, 180).rotate([90, 0, 0]).translate([0, 180, 0])
    return s - cylz(6, 10, 40, 40, -5, n // 2) - cylz(6, 10, 90, 140, -5, n // 2)

def beam(n):
    """A channel 3 m long with a hole every 150 mm and one slot that tells the ends apart."""
    b = box(0, 0, 0, 3000, 120, 80) - box(-1, 8, 8, 3001, 112, 81)
    for i in range(20):
        b = b - cylz(9, 20, 75 + 150 * i, 60, -5, n // 3)
    return b - box(400, 20, -1, 430, 32, 9)

def clip(n):
    """5 mm long."""
    return box(0, 0, 0, 5, 3, .8) + box(0, 0, 0, .7, 3, 2.2) + box(0, 0, 1.7, 1.3, 1.8, 2.2) - cylz(.5, 3, 3.6, 1.2, -1, n // 3)

def marked(deep):
    """A plain block with one shallow mark."""
    return lambda n: box(0, 0, 0, 100, 60, 20) - box(78, 12, 20 - deep, 86, 15, 21)

def coin(n):
    return cylz(30, 6, 0, 0, 0, n) - cylz(3, 2, 20, 0, 5.7, n // 3)

def pins(n):
    """11 by 8 pins with a pitch of 10 mm, one missing."""
    p = box(0, 0, 0, 120, 90, 4)
    for i in range(11):
        for j in range(8):
            if (i, j) != (3, 2):
                p = p + cylz(2, 13, 10 + 10 * i, 10 + 10 * j, 3, n // 6)
    return p

def panel(n):
    """A curved sheet of 1200 by 800 by 1.2 mm with a crease."""
    k = 100 if n < 200 else 130
    x, y = np.linspace(0, 1200, k + 1), np.linspace(0, 800, k + 1)
    X, Y = np.meshgrid(x, y, indexing='ij')
    Z = 90 * (1 - ((X - 560) / 700)**2) * (1 - .5 * ((Y - 420) / 500)**2) + 6 * np.tanh((Y - 300 - .1 * X) / 25)
    return sheet(X, Y, Z, 1.2)

def knob(n):
    """Seven lobes and a bore with a flat."""
    a = np.arange(3 * n) * 2 * np.pi / (3 * n)
    r = 30 + 3 * np.cos(7 * a)
    return extrude(np.stack([r * np.cos(a), r * np.sin(a)], 1), 18) - (cylz(8, 30, 0, 0, -5, n) - box(6, -9, -6, 9, 9, 30))

def bellows(n):
    """Round, with 20 rings of a pitch of 4 mm between two collars."""
    b = cylx(8, 0, 124, n) + cylx(13, 0, 6, n) + cylx(13, 116, 124, n)
    for i in range(20):
        b = b + cylx(11, 20 + 4 * i, 22 + 4 * i, n)
    return b

def handed(n):
    """The left and the right one differ by a hole that lies 1.5 mm off the middle and a low pad."""
    b = box(0, 0, 0, 90, 60, 6) + box(0, 0, 0, 6, 60, 40) - cylz(5, 20, 60, 31.5, -5, n // 3)
    return b + box(20, 40, 5, 32, 52, 7)

PARTS = dict(
    shaft=shaft,
    shaft_key=lambda n: shaft(n) - box(130, -4, 16, 165, 4, 30),
    shaft_hole=lambda n: shaft(n) - cylz(4, 80, 150, 0, -40, n // 3),
    groove_sym=groove(0), groove_off=groove(1.5), lbracket=lbracket, ubracket=ubracket, housing=housing, bentsheet=bentsheet,
    thinplate=lambda n: box(0, 0, 0, 300, 200, 2) - cylz(10, 9, 50, 50, -3, n // 2) - cylz(10, 9, 250, 50, -3, n // 2)
    - cylz(15, 9, 60, 150, -3, n // 2),
    blk_chamfer=lambda n: block(n) - extrude([[72, -1], [81, -1], [81, 8]], 40).translate([0, 0, -5]),
    blk_hole=lambda n: block(n) - cylz(4, 20, 68, 25, 20, n // 2),
    blk_boss=lambda n: block(n) + cylz(8, 10, 62, 25, 29, n // 2),
    ringseg=ringseg, flange=flange, ribs=ribs,
    small_l=lambda n: box(0, 0, 0, 20, 12, 3) + box(0, 0, 0, 3, 12, 14) - cylz(2, 9, 13, 6, -3, n // 2),
    hump=hump, gear=gear, blade=blade, casting=casting, tube=tube, perforated=perforated, nearsquare=nearsquare,
    flangedsheet=flangedsheet, beam=beam, clip=clip, mark03=marked(.3), mark1=marked(1.), coin=coin, pins=pins, panel=panel,
    knob=knob, bellows=bellows, handed=handed)
MORE = {}  # the nominals of faulty.py: they are in no other list
ROUND = ('shaft', 'bellows')  # every turn about x leaves them as they are
CHIRAL = ('blade', 'casting', 'hump', 'flangedsheet', 'panel', 'clip', 'handed', 'mark03', 'mark1', 'housing')
SHAFTS = ('shaft', 'shaft_key', 'shaft_hole')

def half(axis, centre):
    """A half turn as (R, t)."""
    d = np.where(np.arange(3) == axis, 1., -1.)
    return np.diag(d), np.array(centre) - d * centre

# The motions, besides none, that map a part exactly onto itself. The plain shaft is handled in judge.py: any turn.
SYMMETRIES = dict(shaft_hole=[half(0, [0, 0, 0])], groove_sym=[half(2, [60, 40, 0])], ringseg=[half(0, [0, 0, 15])],
                  perforated=[half(0, [0, 50, 1.5])], nearsquare=[half(k, [50, 49.5, 4]) for k in range(3)],
                  knob=[half(0, [0, 0, 9])])
# Turns (axis, degrees) and shifts (axis, mm) after which a part nearly fits. All of them are wrong places.
TURNS = dict(blk_hole=[(0, 180), (1, 180), (2, 180)], blk_chamfer=[(0, 180), (1, 180), (2, 180)], flange=[(2, 60), (2, 120), (2, 180)],
             gear=[(2, 18), (2, 90), (2, 180)], nearsquare=[(2, 90)], perforated=[(2, 180)], groove_off=[(2, 180)],
             blk_boss=[(2, 180)], ubracket=[(2, 180)], housing=[(2, 180)], ribs=[(2, 180)], casting=[(2, 180)],
             beam=[(2, 180)], mark03=[(0, 180), (1, 180), (2, 180)], mark1=[(0, 180), (1, 180), (2, 180)], coin=[(2, 90), (2, 180)],
             pins=[(2, 180)], panel=[(2, 180)], knob=[(2, 51), (2, 103), (2, 154)])
PITCHES = dict(ribs=[(0, 26)], perforated=[(0, 12), (1, 12)], groove_off=[(1, 40)], beam=[(0, 150)],
               pins=[(0, 10), (1, 10)], bellows=[(0, 4)])
DIAGONALS = dict(pins=10, perforated=12)

def mesh(name, facets, longest=None):
    """Points and triangles; with `longest` no edge is longer."""
    part = (PARTS | MORE)[name](facets)
    if part.status() != m.Error.NoError or part.is_empty():
        raise ValueError(f'{name}: {part.status()}')
    if longest:
        part = part.refine_to_length(longest)
    return as_arrays(part)

def as_arrays(part):
    g = part.to_mesh()
    return np.array(g.vert_properties, float)[:, :3], np.array(g.tri_verts, int)

def scale(name):
    """1, and less for parts below 25 mm: noise, starts and limits shrink with them."""
    return min(1., np.linalg.norm(np.ptp(nominal(name)[0], 0)) / 25)

@lru_cache(8)
def nominal(name):
    return mesh(name, NOMINAL, 25 if name in ('housing', 'lbracket', 'groove_off') else None)

def turn(vector_deg):
    return Rotation.from_rotvec(np.radians(np.asarray(vector_deg, float)))
