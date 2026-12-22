#!/usr/bin/env python3
"""Writes wedge.3mf: a wedge of 120 x 70 x 60 mm without a symmetry, for the project tests of alignment.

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


def model():
    vertices = "".join(f'<vertex x="{x}" y="{y}" z="{z}"/>' for x, y, z in CORNERS)
    triangles = "".join(f'<triangle v1="{a}" v2="{b}" v3="{c}"/>' for a, b, c in FACES)
    return (f'<?xml version="1.0" encoding="UTF-8"?><model unit="millimeter" xmlns="{CORE}"><resources>'
            f'<object id="1" type="model"><mesh><vertices>{vertices}</vertices><triangles>{triangles}</triangles>'
            f'</mesh></object></resources><build><item objectid="1"/></build></model>')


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
    with zipfile.ZipFile(pathlib.Path(__file__).with_name("wedge.3mf"), "w", zipfile.ZIP_STORED) as z:
        for name, text in PARTS.items():
            info = zipfile.ZipInfo(name, (2026, 1, 1, 0, 0, 0))
            info.create_system = 0
            z.writestr(info, text)
