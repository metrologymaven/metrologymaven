#!/usr/bin/env python3
"""The synthetic flanged hub of video 1 and a simulated scan of it.

Everything here is made up: the part is a project-authored shape, and the "scan" is the same shape
sampled at other points, with the errors listed in TRUTH, seeded noise and a known pose. No measured
data and no third-party model is used.

    python3 make_part.py OUT_DIR

writes nominal.3mf, scan.3mf and truth.json. Needs numpy and scipy. Lengths are millimetres.
"""
import json
import math
import sys
import zipfile
from pathlib import Path

import numpy as np
from scipy.spatial import Delaunay

RIM, THICK, HUB, TOP, BORE = 60.0, 12.0, 28.0, 40.0, 14.0
FILLET, CHAMFER = 4.0, 1.0
HOLES, HOLE_R, PITCH_R = 6, 5.0, 45.0
SEED = 20261222

TRUTH = {
    "flange_warp_mm": 0.12,  # saddle: height error at the rim, times cos(2 theta) (r / rim)^2
    "bump_mm": 0.18,  # outward on the hub wall
    "bump_at": {"theta_deg": 130.0, "z_mm": 26.0, "sigma_mm": 5.0},
    "bore_oversize_mm": 0.035,  # radius
    "noise_sigma_mm": 0.003,
    "pose_scan_from_part": {"rotation_deg_xyz": [0.4, -0.3, 0.7], "translation_mm": [0.6, -0.4, 0.3]},
    "seed": SEED,
}


def ring(r, n, phase, cx=0.0, cy=0.0):
    a = phase + 2 * np.pi * np.arange(n) / n
    return np.c_[cx + r * np.cos(a), cy + r * np.sin(a)]


class Mesh:
    def __init__(self):
        self.points, self.normals, self.faces, self.index = [], [], [], {}

    def add(self, p, n):
        key = tuple(np.round(p, 7) + 0.0)
        if key not in self.index:
            self.index[key] = len(self.points)
            self.points.append(p)
            self.normals.append(np.zeros(3))
        i = self.index[key]
        self.normals[i] = self.normals[i] + n
        return i

    def tri(self, ids, want):
        a, b, c = (self.points[i] for i in ids)
        n = np.cross(b - a, c - a)
        if np.linalg.norm(n) < 1e-10:
            return
        self.faces.append(ids if np.dot(n, want) > 0 else [ids[0], ids[2], ids[1]])

    def strip(self, lower, upper, nl, nu):
        """Quads between two closed rings of the same length."""
        k = len(lower)
        a = [self.add(p, n) for p, n in zip(lower, nl)]
        b = [self.add(p, n) for p, n in zip(upper, nu)]
        for i in range(k):
            j = (i + 1) % k
            want = nl[i] + nu[i]
            self.tri([a[i], a[j], b[j]], want)
            self.tri([a[i], b[j], b[i]], want)

    def revolve(self, profile, normals, k, phase, centre=(0.0, 0.0)):
        """Profile points (r, z) with outward normals (nr, nz)."""
        a = phase + 2 * np.pi * np.arange(k) / k
        c, s = np.cos(a), np.sin(a)
        rows = [np.c_[centre[0] + r * c, centre[1] + r * s, np.full(k, z)] for r, z in profile]
        ns = [np.c_[nr * c, nr * s, np.full(k, nz)] for nr, nz in normals]
        for i in range(len(rows) - 1):
            self.strip(rows[i], rows[i + 1], ns[i], ns[i + 1])

    def flat(self, inner, outer, z, up, step, k, kh, phase, rng):
        """A plane annulus with the bolt holes, triangulated through its boundary rings."""
        rim = [ring(inner, k, phase), ring(outer, k, phase)]
        centres = [(PITCH_R * math.cos(2 * math.pi * i / HOLES), PITCH_R * math.sin(2 * math.pi * i / HOLES))
                   for i in range(HOLES)] if outer > PITCH_R else []
        rim += [ring(HOLE_R, kh, phase, *c) for c in centres]
        g = np.arange(-outer, outer + step, step)
        x, y = np.meshgrid(g, g * math.sqrt(3) / 2)
        x = x + (np.arange(len(g)) % 2)[:, None] * step / 2
        pts = np.c_[x.ravel(), y.ravel()]
        pts = pts + rng.uniform(-0.12, 0.12, pts.shape) * step
        r = np.hypot(*pts.T)
        keep = (r > inner + 0.55 * step) & (r < outer - 0.55 * step)
        for c in centres:
            keep &= np.hypot(pts[:, 0] - c[0], pts[:, 1] - c[1]) > HOLE_R + 0.55 * step
        pts = np.vstack(rim + [pts[keep]])
        normal = np.array([0.0, 0.0, 1.0 if up else -1.0])
        ids = [self.add(np.array([p[0], p[1], z]), normal) for p in pts]
        for t in Delaunay(pts).simplices:
            m = pts[t].mean(axis=0)
            rr = math.hypot(*m)
            if rr < inner or rr > outer * math.cos(math.pi / k) or any(
                    math.hypot(m[0] - c[0], m[1] - c[1]) < HOLE_R for c in centres):
                continue
            self.tri([ids[i] for i in t], normal)


def line(a, b, step):
    n = max(1, round(math.dist(a, b) / step))
    return [(a[0] + (b[0] - a[0]) * i / n, a[1] + (b[1] - a[1]) * i / n) for i in range(n + 1)]


def build(step, k, kh, phase, rng):
    m = Mesh()
    d = math.sqrt(0.5)

    def wall(a, b, n):
        p = line(a, b, step)
        m.revolve(p, [n] * len(p), k, phase)

    c = CHAMFER
    m.flat(BORE, RIM - c, 0.0, False, step, k, kh, phase, rng)
    wall((RIM - c, 0), (RIM, c), (d, -d))
    wall((RIM, c), (RIM, THICK - c), (1, 0))
    wall((RIM, THICK - c), (RIM - c, THICK), (d, d))
    m.flat(HUB + FILLET, RIM - c, THICK, True, step, k, kh, phase, rng)
    turn = [math.pi * i / 16 for i in range(9)]
    m.revolve([(HUB + FILLET - FILLET * math.sin(t), THICK + FILLET - FILLET * math.cos(t)) for t in turn],
              [(math.sin(t), math.cos(t)) for t in turn], k, phase)
    wall((HUB, THICK + FILLET), (HUB, TOP - c), (1, 0))
    wall((HUB, TOP - c), (HUB - c, TOP), (d, d))
    wall((HUB - c, TOP), (BORE, TOP), (0, 1))
    wall((BORE, TOP), (BORE, 0), (-1, 0))
    for i in range(HOLES):
        a = 2 * math.pi * i / HOLES
        p = line((HOLE_R, 0), (HOLE_R, THICK), step)
        m.revolve(p, [(-1, 0)] * len(p), kh, phase, (PITCH_R * math.cos(a), PITCH_R * math.sin(a)))
    p = np.array(m.points)
    n = np.array(m.normals)
    return p, n / np.linalg.norm(n, axis=1, keepdims=True), np.array(m.faces)


def rotation(deg):
    x, y, z = np.radians(deg)
    rx = np.array([[1, 0, 0], [0, math.cos(x), -math.sin(x)], [0, math.sin(x), math.cos(x)]])
    ry = np.array([[math.cos(y), 0, math.sin(y)], [0, 1, 0], [-math.sin(y), 0, math.cos(y)]])
    rz = np.array([[math.cos(z), -math.sin(z), 0], [math.sin(z), math.cos(z), 0], [0, 0, 1]])
    return rz @ ry @ rx


def errors(p, n):
    """The seeded shape errors, before noise and pose."""
    r, theta = np.hypot(p[:, 0], p[:, 1]), np.arctan2(p[:, 1], p[:, 0])
    out = p.copy()
    beyond = np.clip((r - HUB) / (RIM - HUB), 0, None)
    out[:, 2] += TRUTH["flange_warp_mm"] * beyond**2 * np.cos(2 * theta) * (p[:, 2] <= THICK + 1e-9)
    b = TRUTH["bump_at"]
    away = np.angle(np.exp(1j * (theta - math.radians(b["theta_deg"])))) * HUB
    on_hub = np.abs(r - HUB) < 1e-6
    height = TRUTH["bump_mm"] * np.exp(-(away**2 + (p[:, 2] - b["z_mm"]) ** 2) / (2 * b["sigma_mm"] ** 2)) * on_hub
    bore = TRUTH["bore_oversize_mm"] * (np.abs(r - BORE) < 1e-6)
    radial = np.c_[np.cos(theta), np.sin(theta), np.zeros(len(p))]
    return out + radial * (height + bore)[:, None]


def write(path, points, faces):
    rows = "".join(f'<vertex x="{x:.6f}" y="{y:.6f}" z="{z:.6f}"/>' for x, y, z in points)
    tris = "".join(f'<triangle v1="{a}" v2="{b}" v3="{c}"/>' for a, b, c in faces)
    parts = {
        "[Content_Types].xml": '<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/'
        'package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.'
        'relationships+xml"/><Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-'
        '3dmodel+xml"/></Types>',
        "_rels/.rels": '<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/'
        'package/2006/relationships"><Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft'
        '.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>',
        "3D/3dmodel.model": '<?xml version="1.0" encoding="UTF-8"?><model unit="millimeter" xml:lang="en-US" xmlns='
        '"http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources><object id="1" type="model"><mesh>'
        f"<vertices>{rows}</vertices><triangles>{tris}</triangles></mesh></object></resources><build>"
        '<item objectid="1"/></build></model>',
    }
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for name, text in parts.items():
            info = zipfile.ZipInfo(name, (2026, 12, 22, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(info, text)


def open_edges(faces):
    e = np.sort(np.vstack([faces[:, [0, 1]], faces[:, [1, 2]], faces[:, [2, 0]]]), axis=1)
    return int((np.unique(e, axis=0, return_counts=True)[1] != 2).sum())


def main(out):
    out = Path(out)
    out.mkdir(parents=True, exist_ok=True)
    rng = np.random.default_rng(SEED)
    # The nominal is a fine tessellation: its chord error is below 0.4 micrometres.
    p, _, f = build(2.0, 900, 180, 0.0, rng)
    assert open_edges(f) == 0
    write(out / "nominal.3mf", p, f)
    q, n, g = build(1.05, 420, 60, 0.0037, rng)
    assert open_edges(g) == 0
    q = errors(q, n) + rng.normal(0, TRUTH["noise_sigma_mm"], len(q))[:, None] * n
    pose = TRUTH["pose_scan_from_part"]
    q = q @ rotation(pose["rotation_deg_xyz"]).T + np.array(pose["translation_mm"])
    write(out / "scan.3mf", q, g)
    text = json.dumps({**TRUTH, "nominal_points": len(p), "scan_points": len(q)}, indent=2) + "\n"
    (out / "truth.json").write_text(text)
    print(len(p), "nominal points,", len(f), "triangles;", len(q), "scan points,", len(g), "triangles")


if __name__ == "__main__":
    main(sys.argv[1])
