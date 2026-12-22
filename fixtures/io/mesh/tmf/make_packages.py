"""Independent core packages using the Python ZIP writer, including a non-default part path."""
from pathlib import Path
from zipfile import ZipFile, ZipInfo, ZIP_DEFLATED

here = Path(__file__).parent
ns = "http://schemas.microsoft.com/3dmanufacturing/core/2015/02"
opc = "http://schemas.openxmlformats.org/package/2006/relationships"
model_type = "http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"
rels = f'<Relationships xmlns="{opc}"><Relationship Id="r1" Type="{model_type}" Target="/Models/cube.model"/></Relationships>'
types = ('<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
         '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
         '<Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/></Types>')
vertices = [(x,y,z) for z in range(2) for y in range(2) for x in range(2)]
faces = [(0,2,1),(2,3,1),(4,5,6),(6,5,7),(0,1,4),(4,1,5),
         (1,3,5),(5,3,7),(3,2,7),(7,2,6),(2,0,6),(6,0,4)]
mesh = '<object id="1" type="model"><mesh><vertices>'
mesh += ''.join(f'<vertex x="{x}" y="{y}" z="{z}"/>' for x,y,z in vertices)
mesh += '</vertices><triangles>'
mesh += ''.join(f'<triangle v1="{a}" v2="{b}" v3="{c}"/>' for a,b,c in faces)
mesh += '</triangles></mesh></object>'
first = '1 0 0 0 1 0 0 0 1 10 0 0'
second = '0 1 0 -1 0 0 0 0 1 0 15 0'


def make(name, unit='millimeter', build='<item objectid="1"/>', extra='', prefix='', bomb=False, wide=False):
    body = f'{prefix}<model xmlns="{ns}" unit="{unit}"><resources>{mesh}{extra}</resources><build>{build}</build></model>'
    with ZipFile(here / f'{name}.3mf', 'w') as z:
        for key, data in [('[Content_Types].xml', types), ('_rels/.rels', rels), ('Models/cube.model', body)]:
            if wide:
                info = ZipInfo(key)
                info.compress_type = ZIP_DEFLATED
                with z.open(info, 'w', force_zip64=True) as part:
                    part.write(data.encode())
            else:
                z.writestr(ZipInfo(key), data.encode(), compress_type=ZIP_DEFLATED)
        if bomb:
            z.writestr(ZipInfo('unused.bin'), bytes(8 << 20), compress_type=ZIP_DEFLATED)


make('cube_mm')
make('cube_inch', 'inch')
# Sizes of 64 bits in the headers before the parts, as writers use that do not know the size beforehand.
make('zip64', wide=True)
make('doctype', prefix='<!DOCTYPE model [<!ENTITY sample "ignored">]>')
make('bomb', bomb=True)
make('two_items_transformed', build=f'<item objectid="1" transform="{first}"/><item objectid="1" transform="{second}"/>')
make('component', extra=f'<object id="2"><components><component objectid="1" transform="{first}"/></components></object>',
     build=f'<item objectid="2" transform="{second}"/>')
make('cycle', extra='<object id="2"><components><component objectid="2"/></components></object>',
     build='<item objectid="2"/>')

make('optional', extra='<ex:optional xmlns:ex="urn:example"><item objectid="99"/></ex:optional>')

# A few objects that stand for 2^22 parts: one component a level at the top, then two a level.
levels = range(2, 64)
chain = ''.join(f'<object id="{i}"><components>' + f'<component objectid="{i - 1}"/>' * (2 if i < 24 else 1)
                + '</components></object>' for i in levels)
make('component_bomb', extra=chain, build='<item objectid="63"/>')

# An object without a name, a named one placed twice, and a named group of the first.
named = mesh.replace('id="1"', 'id="2" name="Bolt M8"')
group = '<object id="3" name="Bracket"><components><component objectid="1"/></components></object>'
make('names', extra=named + group,
     build=''.join(f'<item objectid="{i}"/>' for i in (1, 2, 2, 3)))

# One name placed twice, and another object that is called what the first of the two would be.
bolt = mesh.replace('id="1"', 'id="2" name="Bolt"') + mesh.replace('id="1"', 'id="3" name="Bolt 1"')
make('names_taken', extra=bolt, build=''.join(f'<item objectid="{i}"/>' for i in (2, 2, 3)))
