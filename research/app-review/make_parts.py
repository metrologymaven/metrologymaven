"""Makes the parts for the review of the window (STEPS.md): python3 make_parts.py OUT_DIR
All synthetic, millimetres: an L bracket 100 x 60 x 50 with a mesh of 1 mm, noise of 0.004 mm, known dents and bumps."""
import os
import sys
import zipfile

import numpy as np

OUT = sys.argv[1]
os.makedirs(OUT, exist_ok=True)


def write(path,v,f,unit):
    m='<?xml version="1.0" encoding="UTF-8"?><model unit="%s" xml:lang="en-US" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources><object id="1" type="model"><mesh><vertices>'%unit
    m+=''.join('<vertex x="%.7f" y="%.7f" z="%.7f"/>'%tuple(p) for p in v)+'</vertices><triangles>'+''.join('<triangle v1="%d" v2="%d" v3="%d"/>'%tuple(t) for t in f)+'</triangles></mesh></object></resources><build><item objectid="1"/></build></model>'
    z=zipfile.ZipFile(os.path.join(OUT,path+'.3mf'),'w',zipfile.ZIP_DEFLATED)
    z.writestr('[Content_Types].xml','<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/></Types>')
    z.writestr('_rels/.rels','<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>')
    z.writestr('3D/3dmodel.model',m); z.close()


# The outline in x and z, and the width along y.
P = [(0, 0), (100, 0), (100, 20), (40, 20), (40, 50), (0, 50)]
W, H = 60.0, 1.0


def grid(o, u, v, nu, nv):
    o, u, v = map(np.array, (o, u, v))
    out = []
    for i in range(nu):
        for j in range(nv):
            a, b, c, d = [o + H * (i + s) * u + H * (j + t) * v for s, t in ((0, 0), (1, 0), (1, 1), (0, 1))]
            out += [(a, b, c), (a, c, d)]
    return out


T = []
for i in range(6):
    a, b = P[i], P[(i + 1) % 6]
    d = np.array([b[0] - a[0], 0, b[1] - a[1]], float)
    n = int(round(np.linalg.norm(d) / H))
    d /= np.linalg.norm(d)
    T += grid((a[0], 0, a[1]), (0, 1, 0), d, int(W / H), n)
for x0, x1, z0, z1 in ((0, 100, 0, 20), (0, 40, 20, 50)):
    T += grid((x0, 0, z0), (1, 0, 0), (0, 0, 1), int((x1 - x0) / H), int((z1 - z0) / H))
    T += grid((x0, W, z0), (0, 0, 1), (1, 0, 0), int((z1 - z0) / H), int((x1 - x0) / H))
v, inv = np.unique(np.round(np.array(T).reshape(-1, 3), 6), axis=0, return_inverse=True)
F = inv.reshape(-1, 3)
normal = np.cross(v[F[:, 1]] - v[F[:, 0]], v[F[:, 2]] - v[F[:, 0]])


def scan(seed, spots):
    """Noise, and for each spot (place, axis, height, radius) a bump or dent."""
    w = v + np.random.default_rng(seed).normal(0, 0.004, v.shape)
    for c, axis, a, r in spots:
        w[:, axis] += a * np.exp(-((v - np.array(c)) ** 2).sum(1) / (2 * r * r))
    return w


def rz(t):
    c, s = np.cos(t), np.sin(t)
    return np.array([[c, -s, 0], [s, c, 0], [0, 0, 1]])


def side(name, w, keep):
    used, index = np.unique(F[keep], return_inverse=True)
    write(name, w[used], index.reshape(-1, 3).tolist(), "millimeter")


f = F.tolist()
s1 = scan(1, [((75, 20, 20), 2, -0.25, 3), ((20, 40, 50), 2, 0.18, 3)])
s2 = scan(2, [((60, 45, 20), 2, 0.32, 3)])
s3 = scan(3, [((20, 15, 50), 2, -0.4, 3)])
s4 = scan(4, [((60, 30, 0), 2, -0.3, 4)])
write("L nominal", v, f, "millimeter")
write("L scan A", s1 @ rz(0.02).T + [1.5, -1, 0.8], f, "millimeter")
write("L scan B", s2 @ rz(-0.015).T + [-1, 1.2, 0.5], f, "millimeter")
write("L scan C turned", (s2 - [50, 30, 0]) @ rz(np.pi).T + [190, 40, 15], f, "millimeter")
write("L scan D", s3 @ rz(0.01).T + [0.5, 0.5, -0.6], f, "millimeter")
# Only what a scanner sees from above, and only the rest.
side("L scan top side", s1 @ rz(0.01).T + [1, 0, 0.5], normal[:, 2] > 0.1)
side("L scan bottom side", s4 @ rz(-0.01).T + [-0.5, 0.6, -0.4], normal[:, 2] <= 0.1)
# Scan A with every triangle facing inwards.
write("L scan inverted", s1 @ rz(0.01).T + [1, 0.4, 0.5], F[:, [0, 2, 1]].tolist(), "millimeter")
open(os.path.join(OUT, "broken.3mf"), "wb").write(b"PK\x03\x04 this is no 3mf")
