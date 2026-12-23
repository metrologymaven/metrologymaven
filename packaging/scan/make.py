#!/usr/bin/env python3
"""Makes nominal.3mf and scan.3mf, the files that packaging/scan/page.md compares.

The part is a block of 40 x 30 x 10 mm. In the scan its top is 0.05 mm too high, with a bump of 0.2 mm more
around the point 25, 10. The files do not change from run to run."""
import pathlib
import zipfile

SIZE, CELL = (40, 30, 10), 5
HEAD = '<?xml version="1.0" encoding="UTF-8"?>\n'
TYPES = HEAD + (
    '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
    '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
    '<Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/></Types>'
)
RELS = HEAD + (
    '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
    '<Relationship Id="rel0" Target="/3D/3dmodel.model" '
    'Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>'
)


def model(top):
    """The surface of the block in triangles, `top(x, y)` higher where the top is."""
    n, ids, triangles = [s // CELL for s in SIZE], {}, []
    for a, b, c in ((0, 1, 2), (1, 2, 0), (2, 0, 1)):
        for i in range(n[a]):
            for j in range(n[b]):
                for k in (0, n[c]):
                    corners = []
                    for u, v in ((i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)):
                        at = [0, 0, 0]
                        at[a], at[b], at[c] = u, v, k
                        corners.append(ids.setdefault(tuple(at), len(ids)))
                    p, q, r, s = corners
                    triangles += [(p, q, r), (p, r, s)] if k else [(p, r, q), (p, s, r)]
    points = []
    for at in ids:
        x, y, z = (i * CELL for i in at)
        points.append((x, y, z + (top(x, y) if z == SIZE[2] else 0)))
    vertices = "".join(f'<vertex x="{x}" y="{y}" z="{z:.3f}"/>' for x, y, z in points)
    faces = "".join(f'<triangle v1="{p}" v2="{q}" v3="{r}"/>' for p, q, r in triangles)
    return HEAD + (
        '<model unit="millimeter" xml:lang="en-US" '
        'xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources><object id="1" type="model">'
        f"<mesh><vertices>{vertices}</vertices><triangles>{faces}</triangles></mesh></object></resources>"
        '<build><item objectid="1"/></build></model>'
    )


def write(path, text):
    with zipfile.ZipFile(path, "w", zipfile.ZIP_STORED) as out:
        for name, part in (("[Content_Types].xml", TYPES), ("_rels/.rels", RELS), ("3D/3dmodel.model", text)):
            out.writestr(zipfile.ZipInfo(name, (1980, 1, 1, 0, 0, 0)), part)


here = pathlib.Path(__file__).parent
write(here / "nominal.3mf", model(lambda x, y: 0))
write(here / "scan.3mf", model(lambda x, y: 0.25 if (x, y) == (25, 10) else 0.05))
