#!/usr/bin/env python3
"""Writes wedge.3mf: a wedge of 120 x 70 x 60 mm without a symmetry, for the project tests of alignment.
wedge-mirrored.3mf holds the wedge mirrored in x and a build transform that mirrors it back: the same part in
the same place, with triangles that go round the wrong way unless the reader turns them.

The corners and faces stand here and, typed again, in crates/fid-compose/tests/alignment.rs. The archive
is stored without compression and with a fixed date, so every run writes the same bytes.
Project-authored, CC0-1.0.
"""
import pathlib
import zipfile

CORNERS = [(0, 0, 0), (120, 0, 0), (120, 70, 0), (0, 70, 0), (0, 0, 30), (120, 0, 45), (110, 65, 60), (5, 70, 38)]
FACES = [(0, 2, 1), (0, 3, 2), (4, 5, 6), (4, 6, 7), (0, 1, 5), (0, 5, 4),
         (1, 2, 6), (1, 6, 5), (2, 3, 7), (2, 7, 6), (3, 0, 4), (3, 4, 7)]
CORE = "http://schemas.microsoft.com/3dmanufacturing/core/2015/02"
OPC = "http://schemas.openxmlformats.org/package/2006"


def model(mirrored=False):
    side = -1 if mirrored else 1
    place = ' transform="-1 0 0 0 1 0 0 0 1 0 0 0"' if mirrored else ""
    vertices = "".join(f'<vertex x="{side * x}" y="{y}" z="{z}"/>' for x, y, z in CORNERS)
    triangles = "".join(f'<triangle v1="{a}" v2="{c if mirrored else b}" v3="{b if mirrored else c}"/>' for a, b, c in FACES)
    return (f'<?xml version="1.0" encoding="UTF-8"?><model unit="millimeter" xmlns="{CORE}"><resources>'
            f'<object id="1" type="model"><mesh><vertices>{vertices}</vertices><triangles>{triangles}</triangles>'
            f'</mesh></object></resources><build><item objectid="1"{place}/></build></model>')


PARTS = {
    "[Content_Types].xml": f'<Types xmlns="{OPC}/content-types"><Default Extension="rels" '
                           'ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                           '<Default Extension="model" '
                           'ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/></Types>',
    "_rels/.rels": f'<Relationships xmlns="{OPC}/relationships"><Relationship Target="/3D/3dmodel.model" Id="rel0" '
                   'Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>',
    "3D/3dmodel.model": model(),
}

if __name__ == "__main__":
    for file, mirrored in (("wedge.3mf", False), ("wedge-mirrored.3mf", True)):
        with zipfile.ZipFile(pathlib.Path(__file__).with_name(file), "w", zipfile.ZIP_STORED) as z:
            for name, text in PARTS.items():
                info = zipfile.ZipInfo(name, (2026, 1, 1, 0, 0, 0))
                info.create_system = 0
                z.writestr(info, model(mirrored) if name.startswith("3D/") else text)
