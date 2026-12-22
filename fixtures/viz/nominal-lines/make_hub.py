#!/usr/bin/env python3
"""Writes hub.3mf, a flange with a hub and a rounding between them, as a nominal shape, and scan.3mf, the
same shape in other triangles that lies 0.05 mm towards -x, as a measured one.

The flange has a radius of 60 mm and is 12 mm high, the hub has a radius of 28 mm up to 40 mm. The
rounding of 4 mm begins at radius 32, height 12 and ends at radius 28, height 16. The archive is stored
without compression and with a fixed date, so every run writes the same bytes. Project-authored, CC0-1.0.
"""
import math
import pathlib
import zipfile

FILES = {"hub.3mf": (48, 6, 0.0), "scan.3mf": (40, 5, -0.05)}
CORE = "http://schemas.microsoft.com/3dmanufacturing/core/2015/02"
OPC = "http://schemas.openxmlformats.org/package/2006"


def profile(steps):
    quarter = [math.pi / 2 * i / steps for i in range(steps + 1)]
    round_ = [(32 - 4 * math.sin(a), 16 - 4 * math.cos(a)) for a in quarter]
    return [(60, 0), (60, 12), (45, 12), *round_, (28, 40)]


def mesh(turn, steps, aside):
    rings = profile(steps)
    points = [(aside, 0, 0)]
    for r, z in rings:
        for i in range(turn):
            a = 2 * math.pi * i / turn
            points.append((aside + r * math.cos(a), r * math.sin(a), z))
    points.append((aside, 0, 40))
    faces, top = [], len(points) - 1
    at = lambda ring, i: 1 + ring * turn + i % turn
    for i in range(turn):
        faces.append((0, at(0, i + 1), at(0, i)))
        for k in range(len(rings) - 1):
            a, b, c, d = at(k, i), at(k, i + 1), at(k + 1, i + 1), at(k + 1, i)
            faces += [(a, b, c), (a, c, d)]
        faces.append((top, at(len(rings) - 1, i), at(len(rings) - 1, i + 1)))
    return points, faces


def model(shape):
    points, faces = mesh(*shape)
    vertices = "".join('<vertex x="%.6f" y="%.6f" z="%.6f"/>' % p for p in points)
    triangles = "".join('<triangle v1="%d" v2="%d" v3="%d"/>' % f for f in faces)
    return (f'<?xml version="1.0" encoding="UTF-8"?><model unit="millimeter" xmlns="{CORE}"><resources>'
            f'<object id="1" type="model"><mesh><vertices>{vertices}</vertices><triangles>{triangles}</triangles>'
            '</mesh></object></resources><build><item objectid="1"/></build></model>')


PARTS = {
    "[Content_Types].xml": f'<Types xmlns="{OPC}/content-types"><Default Extension="rels" '
                           'ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                           '<Default Extension="model" '
                           'ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/></Types>',
    "_rels/.rels": f'<Relationships xmlns="{OPC}/relationships"><Relationship Target="/3D/3dmodel.model" Id="rel0" '
                   'Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>',
}

if __name__ == "__main__":
    for file, shape in FILES.items():
        with zipfile.ZipFile(pathlib.Path(__file__).with_name(file), "w", zipfile.ZIP_STORED) as z:
            for name, text in {**PARTS, "3D/3dmodel.model": model(shape)}.items():
                info = zipfile.ZipInfo(name, (2026, 1, 1, 0, 0, 0))
                info.create_system = 0
                z.writestr(info, text)
