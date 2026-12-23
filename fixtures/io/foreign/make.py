#!/usr/bin/env python3
"""Writes one small part with programs that are not ours: make.py FOLDER.

A block of 40 x 20 x 10 mm as a mesh of 12 triangles, and 60 points on its top as a cloud. Meshes and text
are in millimetres, `lib3mf_inch.3mf` in inches, LAS and E57 in metres. The test is `foreign_writers` of
fid-compose. Some of the files have the time or a random number in them, so nothing compares them with
what this script writes.

Written with trimesh 5, meshio 5.3.5, numpy-stl, plyfile, Open3D 0.20.0, MeshLab (pymeshlab 2025.7),
lib3mf 2.5.0, laspy 2.7.0 (lazrs), libE57 (pye57 0.5.0) and Open CASCADE (cadquery-ocp-novtk 8.0.1.1.0).
"""

import sys
from pathlib import Path

import laspy
import lib3mf
import meshio
import numpy as np
from OCP.BRepMesh import BRepMesh_IncrementalMesh
from OCP.BRepPrimAPI import BRepPrimAPI_MakeBox
from OCP.gp import gp_Pnt
from OCP.StlAPI import StlAPI_Writer
import open3d as o3d
import plyfile
import pye57
import pymeshlab
from stl import mesh as npstl
import trimesh

out = Path(sys.argv[1])
box = trimesh.creation.box(extents=(40, 20, 10))
V, F = np.asarray(box.vertices, float), np.asarray(box.faces, int)
i = np.arange(60)
P = np.stack([(i % 10) * 4 - 18.0, (i // 10) * 3 - 7.5, np.full(60, 5.0)], 1)
RGB = np.stack([i * 4, 255 - i * 4, np.full(60, 128)], 1).astype(np.uint8)
N = np.tile([0.0, 0.0, 1.0], (60, 1))

for ext, more in [("stl", {}), ("ply", {}), ("obj", {}), ("3mf", {})]:
    box.export(out / f"trimesh.{ext}", **more)
box.export(out / "trimesh_ascii.stl", file_type="stl_ascii")
box.export(out / "trimesh_ascii.ply", encoding="ascii")
painted = box.copy()
painted.visual.face_colors = [[200, 30, 30, 255]] * 12
painted.export(out / "trimesh_colour.ply")

m = meshio.Mesh(V, [("triangle", F)])
meshio.write(out / "meshio.stl", m, binary=True)
meshio.write(out / "meshio_ascii.stl", m, binary=False)
meshio.write(out / "meshio.ply", m)
meshio.write(out / "meshio_ascii.ply", m, binary=False)
meshio.write(out / "meshio.obj", m)

s = npstl.Mesh(np.zeros(12, dtype=npstl.Mesh.dtype))
s.vectors[:] = V[F]
s.save(str(out / "numpy_stl.stl"))

vertex = np.array([tuple(v) for v in V], dtype=[("x", "f4"), ("y", "f4"), ("z", "f4")])
face = np.empty(12, dtype=[("vertex_indices", "i4", (3,))])
face["vertex_indices"] = F
elements = [plyfile.PlyElement.describe(vertex, "vertex"), plyfile.PlyElement.describe(face, "face")]
plyfile.PlyData(elements, byte_order=">").write(str(out / "plyfile_big_endian.ply"))
cloud = np.empty(60, dtype=[(n, "f4") for n in ("x", "y", "z", "nx", "ny", "nz")] + [(n, "u1") for n in ("red", "green", "blue")])
for k, n in enumerate("xyz"):
    cloud[n], cloud["n" + n] = P[:, k], N[:, k]
for k, n in enumerate(("red", "green", "blue")):
    cloud[n] = RGB[:, k]
plyfile.PlyData([plyfile.PlyElement.describe(cloud, "vertex")]).write(str(out / "plyfile_cloud.ply"))

t = o3d.geometry.TriangleMesh(o3d.utility.Vector3dVector(V), o3d.utility.Vector3iVector(F))
t.compute_vertex_normals()
t.compute_triangle_normals()
t.paint_uniform_color([0.8, 0.1, 0.1])
for ext in ("stl", "ply", "obj"):
    assert o3d.io.write_triangle_mesh(str(out / f"open3d.{ext}"), t)
assert o3d.io.write_triangle_mesh(str(out / "open3d_ascii.ply"), t, write_ascii=True)
c = o3d.geometry.PointCloud(o3d.utility.Vector3dVector(P))
c.normals, c.colors = o3d.utility.Vector3dVector(N), o3d.utility.Vector3dVector(RGB / 255)
for name in ("open3d_cloud.ply", "open3d_cloud.xyz", "open3d_cloud.xyzn", "open3d_cloud.xyzrgb", "open3d_cloud.pts"):
    assert o3d.io.write_point_cloud(str(out / name), c)

for name, version, fmt in [("laspy_12.las", "1.2", 3), ("laspy_14.las", "1.4", 7), ("laspy_14.laz", "1.4", 7)]:
    h = laspy.LasHeader(version=version, point_format=fmt)
    h.scales, h.offsets = [1e-6] * 3, P.min(0) / 1e3
    las = laspy.LasData(h)
    las.x, las.y, las.z = (P / 1e3).T
    las.intensity = (i * 100).astype(np.uint16)
    las.red, las.green, las.blue = (RGB.astype(np.uint16) * 257).T
    las.write(str(out / name))

w = lib3mf.get_wrapper()
for name, unit, size in [("lib3mf.3mf", lib3mf.ModelUnit.MilliMeter, 1.0), ("lib3mf_inch.3mf", lib3mf.ModelUnit.Inch, 1 / 25.4)]:
    model = w.CreateModel()
    model.SetUnit(unit)
    part = model.AddMeshObject()
    part.SetName("block")
    vertices, triangles = [], []
    for v in V:
        p = lib3mf.Position()
        p.Coordinates[0], p.Coordinates[1], p.Coordinates[2] = (float(c) * size for c in v)
        vertices.append(p)
    for f in F:
        t3 = lib3mf.Triangle()
        t3.Indices[0], t3.Indices[1], t3.Indices[2] = (int(k) for k in f)
        triangles.append(t3)
    part.SetGeometry(vertices, triangles)
    model.AddBuildItem(part, w.GetIdentityTransform())
    model.QueryWriter("3mf").WriteToFile(str(out / name))

ms = pymeshlab.MeshSet()
ms.add_mesh(pymeshlab.Mesh(V, F))
colours = {"save_vertex_normal": True, "save_vertex_color": True, "save_vertex_quality": True, "save_face_color": True}
for name, more in [
    ("meshlab.stl", {}),
    ("meshlab_ascii.stl", {"binary": False}),
    ("meshlab.ply", {}),
    ("meshlab_all.ply", colours),
    ("meshlab_ascii.ply", {"binary": False}),
    ("meshlab.obj", {}),
]:
    ms.save_current_mesh(str(out / name), **more)
ms.clear()
ms.add_mesh(pymeshlab.Mesh(P, v_normals_matrix=N))
ms.save_current_mesh(str(out / "meshlab_cloud.ply"))
ms.save_current_mesh(str(out / "meshlab_cloud.xyz"))

e = pye57.E57(str(out / "pye57.e57"), mode="w")
x, y, z = (P / 1e3).T
e.write_scan_raw({
    "cartesianX": x, "cartesianY": y, "cartesianZ": z, "intensity": i / 60.0,
    "colorRed": RGB[:, 0], "colorGreen": RGB[:, 1], "colorBlue": RGB[:, 2],
})
e.close()

shape = BRepPrimAPI_MakeBox(gp_Pnt(-20, -10, -5), gp_Pnt(20, 10, 5)).Shape()
BRepMesh_IncrementalMesh(shape, 0.1)
for name, ascii_ in [("occt.stl", False), ("occt_ascii.stl", True)]:
    writer = StlAPI_Writer()
    writer.ASCIIMode = ascii_
    writer.Write(shape, str(out / name))
