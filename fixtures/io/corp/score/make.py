"""Original synthetic STL and scanner files, regenerated without the readers under test."""
from pathlib import Path
import hashlib
import struct

base = Path(__file__).resolve().parent
vertices = [(x,y,z) for z in range(2) for y in range(2) for x in range(2)]
faces = [
    ((0,0,-1), (0,2,3,1)), ((0,0,1), (4,5,7,6)),
    ((0,-1,0), (0,1,5,4)), ((0,1,0), (2,6,7,3)),
    ((-1,0,0), (0,4,6,2)), ((1,0,0), (1,3,7,5)),
]
binary = bytearray(struct.pack('<80sI',b'metrology synthetic cube',12))
ascii_stl = ['solid cube']
for normal, (a,b,c,d) in faces:
    for tri in ((a,b,c), (a,c,d)):
        binary.extend(struct.pack('<3f',*normal))
        ascii_stl.extend(['  facet normal %d %d %d' % normal,'    outer loop'])
        for i in tri:
            binary.extend(struct.pack('<3f',*vertices[i]))
            ascii_stl.append('      vertex %d %d %d' % vertices[i])
        binary.extend(b'\0\0')
        ascii_stl.extend(['    endloop','  endfacet'])
ascii_stl.extend(['endsolid cube',''])
ptx = b"""2
2
0 0 0
1 0 0
0 1 0
0 0 1
1 0 0 0
0 1 0 0
0 0 1 0
0 0 0 1
0 0 0 0
1 2 3 0.75
1 2 4 0.5
2 2 3 0.5
"""
def corpus(fmt,entries):
    manifest=[f'format = "{fmt}"']
    for filename, data, outcome in entries:
        (base / filename).write_bytes(data)
        manifest.extend(['','[[entry]]',f'path = "{filename}"','source = "synthetic, make.py"',
                         'licence = "CC-BY-4.0"',f'sha256 = "sha256:{hashlib.sha256(data).hexdigest()}"',f'expect = {{ {outcome} }}'])
    (base / (fmt+'.toml')).write_bytes(('\n'.join(manifest)+'\n').encode())
cube='accept = { counts = { facets = 12, meshes = 1 } }'
short='reject = { error = "truncated_file" }'
corpus('stl',[('cube_binary.stl',binary,cube),('cube_ascii.stl','\n'.join(ascii_stl).encode(),cube),('short.stl',binary[:-3],short)])
corpus('ptx',[('scan.ptx',ptx,'accept = { counts = { point_sets = 1, points = 3, missing_returns = 1 } }')])
