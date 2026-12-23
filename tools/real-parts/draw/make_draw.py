#!/usr/bin/env python3
"""Makes the bodies of `draw/` with CadQuery: parts whose picture takes long.

    python make_draw.py FOLDER

The files are too large for the repository. Each is made the same to the byte with CadQuery 2.8.0, because the date in
its header is set to a fixed one; the digests are in README.md, and this prints whether they fit.
"""
import hashlib
import math
import os
import re
import sys

import cadquery as cq


README = os.path.join(os.path.dirname(os.path.abspath(__file__)), "README.md")
DATE = rb"'\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d'"


def save(name, body):
    file = f"{name}.stp"
    cq.exporters.export(body, file, exportType="STEP")
    with open(file, "rb") as f:
        text = re.sub(DATE, b"'2026-12-23T00:00:00'", f.read(), count=1)
    with open(file, "wb") as f:
        f.write(text)
    digest = hashlib.sha256(text).hexdigest()
    with open(README, encoding="utf-8") as f:
        known = digest in f.read()
    solids = body.val()
    print(name, len(body.faces().vals()), "faces", "valid" if solids.isValid() else "NOT VALID")
    print(" ", digest, "as in README.md" if known else "NOT the body that was measured")


def plate():
    """126 countersunk holes and 9 pockets with rounded corners."""
    points = [(-137 + i * 21, -62 + j * 19) for i in range(14) for j in range(9)]
    body = cq.Workplane("XY").box(300, 220, 15, centered=(True, True, False))
    body = body.faces(">Z").workplane(origin=(0, 0, 15)).pushPoints(points).cskHole(6, 11, 90)
    pockets = cq.Workplane("XY", origin=(0, 0, 8)).pushPoints([(-120 + i * 30, -92) for i in range(9)])
    return body.cut(pockets.rect(22, 22).extrude(20).edges("|Z").fillet(4))


def fins():
    """32 fins with rounded edges and 20 holes."""
    base = cq.Workplane("XY").box(200, 120, 8, centered=(True, True, False))
    fin = cq.Workplane("XY", origin=(0, 0, 8)).pushPoints([(-93 + i * 6.0, 0) for i in range(32)])
    body = base.union(fin.rect(2.4, 110).extrude(30)).edges(">Z and |Y").fillet(0.8)
    holes = [(-90 + i * 20, s * 56.5) for i in range(10) for s in (-1, 1)]
    return body.faces("<Z").workplane().pushPoints(holes).hole(3)


def bosses():
    """16 bosses with a hole, four long holes across them."""
    places = [(-75 + i * 50, -75 + j * 50) for i in range(4) for j in range(4)]
    body = cq.Workplane("XY").box(200, 200, 10, centered=(True, True, False))
    body = body.union(cq.Workplane("XY", origin=(0, 0, 10)).pushPoints(places).circle(15).extrude(25))
    body = body.faces(">Z").edges().chamfer(1)
    body = body.faces(">Z").workplane(origin=(0, 0, 35)).pushPoints(places).hole(12, 20)
    for y in (-75, -25, 25, 75):
        body = body.cut(cq.Workplane("YZ", origin=(-110, y, 25)).circle(4).extrude(220))
    return body


def splines():
    """60 columns whose outlines are closed splines."""
    body = cq.Workplane("XY").box(200, 200, 6, centered=(True, True, False))
    for i in range(10):
        for j in range(6):
            x, y = -90 + i * 20, -80 + j * 32
            outline = [
                (
                    x + 6 * math.cos(t) * (1 + 0.2 * math.sin(3 * t + i)),
                    y + 10 * math.sin(t) * (1 + 0.15 * math.cos(2 * t + j)),
                )
                for t in [k * math.pi / 4 for k in range(8)]
            ]
            column = cq.Workplane("XY", origin=(0, 0, 6)).spline(outline, periodic=True).close()
            body = body.union(column.extrude(20 + i))
    corners = cq.selectors.BoxSelector((-101, -101, -1), (-99, 101, 7))
    return body.edges("|Z").edges(corners).fillet(5)


if __name__ == "__main__":
    os.makedirs(sys.argv[1], exist_ok=True)
    os.chdir(sys.argv[1])
    for make in (plate, fins, bosses, splines):
        save(make.__name__, make())
