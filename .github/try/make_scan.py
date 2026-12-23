"""TEMPORARY. A box of 60 x 40 x 20 mm as nominal.3mf, and as scan.3mf turned, moved, with a bump of 0.3 mm
and a scatter of 5 um: the part of crates/fid-compose/tests/first_scan.rs."""
import math
import sys
import zipfile

SIZE = (60.0, 40.0, 20.0)


def box(n, put):
    ids, points, triangles = {}, [], []
    for a, b, c in ((0, 1, 2), (1, 2, 0), (2, 0, 1)):
        for i in range(n[a]):
            for j in range(n[b]):
                for top in (False, True):
                    corner = []
                    for u, v in ((i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)):
                        at = [0, 0, 0]
                        at[a], at[b], at[c] = u, v, n[c] if top else 0
                        if tuple(at) not in ids:
                            ids[tuple(at)] = len(points)
                            points.append(put([SIZE[k] * at[k] / n[k] for k in range(3)]))
                        corner.append(ids[tuple(at)])
                    p, q, r, s = corner
                    triangles += [(p, q, r), (p, r, s)] if top else [(p, r, q), (p, s, r)]
    return points, triangles


def measured(p):
    h = hash((round(p[0] * 1e4), round(p[1] * 1e4), round(p[2] * 1e4)))
    x, y, z = (p[k] + 0.005 * (((h >> (8 * k)) % 201) / 100 - 1) for k in range(3))
    far = math.hypot(p[0] - 40, p[1] - 25) / 5
    if p[2] == SIZE[2] and far < 1:
        z += 0.3 * math.cos(far * math.pi / 2) ** 2
    a, b = math.radians(4), math.radians(-3)
    x, y = x * math.cos(a) - y * math.sin(a), x * math.sin(a) + y * math.cos(a)
    y, z = y * math.cos(b) - z * math.sin(b), y * math.sin(b) + z * math.cos(b)
    return [x + 1.5, y - 0.8, z + 0.6]


def write(path, mesh):
    points, triangles = mesh
    model = ['<?xml version="1.0" encoding="UTF-8"?>\n<model unit="millimeter" xml:lang="en-US" '
             'xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources>'
             '<object id="1" type="model"><mesh><vertices>']
    model += [f'<vertex x="{x:.6f}" y="{y:.6f}" z="{z:.6f}"/>' for x, y, z in points]
    model.append("</vertices><triangles>")
    model += [f'<triangle v1="{a}" v2="{b}" v3="{c}"/>' for a, b, c in triangles]
    model.append('</triangles></mesh></object></resources><build><item objectid="1"/></build></model>')
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", '<?xml version="1.0" encoding="UTF-8"?>\n<Types xmlns="http://schemas.'
                   'openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application'
                   '/vnd.openxmlformats-package.relationships+xml"/><Default Extension="model" ContentType="application'
                   '/vnd.ms-package.3dmanufacturing-3dmodel+xml"/></Types>')
        z.writestr("_rels/.rels", '<?xml version="1.0" encoding="UTF-8"?>\n<Relationships xmlns="http://schemas.'
                   'openxmlformats.org/package/2006/relationships"><Relationship Target="/3D/3dmodel.model" Id="rel0" '
                   'Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>')
        z.writestr("3D/3dmodel.model", "".join(model))


write(sys.argv[1] + "/nominal.3mf", box((1, 1, 1), lambda p: p))
write(sys.argv[1] + "/scan.3mf", box((60, 40, 20), measured))
